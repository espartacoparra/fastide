//! Recursive-descent parser and evaluator for VSCode `when` clauses.
//!
//! Grammar (lowest to highest precedence):
//!   expr  := or
//!   or    := and ( '||' and )*
//!   and   := unary ( '&&' unary )*
//!   unary := '!' unary | primary
//!   primary := '(' expr ')' | ident ( ('==' | '!=') literal )?

use commands::{ContextMap, ContextValue};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhenExpr {
    Key(String),
    Not(Box<WhenExpr>),
    And(Box<WhenExpr>, Box<WhenExpr>),
    Or(Box<WhenExpr>, Box<WhenExpr>),
    Eq(String, String),
    Ne(String, String),
}

impl WhenExpr {
    pub fn parse(input: &str) -> Result<Self, String> {
        let tokens = tokenize(input)?;
        if tokens.is_empty() {
            return Err("empty `when` expression".to_string());
        }
        let mut parser = Parser {
            tokens,
            pos: 0,
            depth: 0,
        };
        let expr = parser.parse_or()?;
        if parser.pos < parser.tokens.len() {
            return Err(format!(
                "unexpected token {:?} in `when` expression",
                parser.tokens[parser.pos]
            ));
        }
        Ok(expr)
    }

    pub fn eval(&self, ctx: &ContextMap) -> bool {
        match self {
            Self::Key(k) => ctx.is_truthy(k),
            Self::Not(inner) => !inner.eval(ctx),
            Self::And(a, b) => a.eval(ctx) && b.eval(ctx),
            Self::Or(a, b) => a.eval(ctx) || b.eval(ctx),
            Self::Eq(k, expected) => matches_value(ctx.get(k), expected),
            Self::Ne(k, expected) => !matches_value(ctx.get(k), expected),
        }
    }
}

fn matches_value(actual: Option<&ContextValue>, expected: &str) -> bool {
    match actual {
        Some(ContextValue::Str(s)) => s == expected,
        Some(ContextValue::Bool(b)) => (*b && expected == "true") || (!*b && expected == "false"),
        None => expected == "false" || expected.is_empty(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    And,
    Or,
    Not,
    Eq,
    Ne,
    LParen,
    RParen,
    Ident(String),
    Str(String),
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'(' => {
                out.push(Token::LParen);
                i += 1;
            }
            b')' => {
                out.push(Token::RParen);
                i += 1;
            }
            b'&' if i + 1 < len && bytes[i + 1] == b'&' => {
                out.push(Token::And);
                i += 2;
            }
            b'|' if i + 1 < len && bytes[i + 1] == b'|' => {
                out.push(Token::Or);
                i += 2;
            }
            b'=' if i + 1 < len && bytes[i + 1] == b'=' => {
                out.push(Token::Eq);
                i += 2;
            }
            b'!' if i + 1 < len && bytes[i + 1] == b'=' => {
                out.push(Token::Ne);
                i += 2;
            }
            b'!' => {
                out.push(Token::Not);
                i += 1;
            }
            b'\'' | b'"' => {
                let quote = b;
                i += 1;
                let start = i;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                if i >= len {
                    return Err("unterminated string literal in `when`".to_string());
                }
                let s = std::str::from_utf8(&bytes[start..i])
                    .map_err(|e| e.to_string())?
                    .to_string();
                out.push(Token::Str(s));
                i += 1;
            }
            _ if is_ident_char(b) => {
                let start = i;
                while i < len && is_ident_char(bytes[i]) {
                    i += 1;
                }
                let ident = std::str::from_utf8(&bytes[start..i])
                    .map_err(|e| e.to_string())?
                    .to_string();
                out.push(Token::Ident(ident));
            }
            _ => {
                return Err(format!("unexpected character '{}' in `when`", b as char));
            }
        }
    }
    Ok(out)
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b':')
}

const MAX_WHEN_DEPTH: usize = 64;

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn enter_depth(&mut self) -> Result<(), String> {
        if self.depth >= MAX_WHEN_DEPTH {
            return Err(format!(
                "`when` expression exceeds maximum nesting depth ({MAX_WHEN_DEPTH})"
            ));
        }
        self.depth += 1;
        Ok(())
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn parse_or(&mut self) -> Result<WhenExpr, String> {
        let mut left = self.parse_and()?;
        while self.peek() == Some(&Token::Or) {
            self.next();
            let right = self.parse_and()?;
            left = WhenExpr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<WhenExpr, String> {
        let mut left = self.parse_unary()?;
        while self.peek() == Some(&Token::And) {
            self.next();
            let right = self.parse_unary()?;
            left = WhenExpr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<WhenExpr, String> {
        if self.peek() == Some(&Token::Not) {
            self.enter_depth()?;
            self.next();
            let res = self
                .parse_unary()
                .map(|inner| WhenExpr::Not(Box::new(inner)));
            self.leave_depth();
            return res;
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<WhenExpr, String> {
        match self.next() {
            Some(Token::LParen) => {
                self.enter_depth()?;
                let res = self.parse_or();
                self.leave_depth();
                let expr = res?;
                if self.next() != Some(Token::RParen) {
                    return Err("expected ')' in `when` expression".to_string());
                }
                Ok(expr)
            }
            Some(Token::Ident(key)) => match self.peek() {
                Some(Token::Eq) => {
                    self.next();
                    let val = self.parse_value()?;
                    Ok(WhenExpr::Eq(key, val))
                }
                Some(Token::Ne) => {
                    self.next();
                    let val = self.parse_value()?;
                    Ok(WhenExpr::Ne(key, val))
                }
                _ => Ok(WhenExpr::Key(key)),
            },
            other => Err(format!("unexpected token {other:?} in `when` expression")),
        }
    }

    fn parse_value(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Token::Str(s)) | Some(Token::Ident(s)) => Ok(s),
            other => Err(format!("expected value after comparison, got {other:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deeply_nested_when_expression_returns_error_without_overflow() {
        let deep_not = format!("{}editorTextFocus", "!".repeat(200));
        assert!(WhenExpr::parse(&deep_not).is_err());

        let deep_parens = format!("{}editorTextFocus{}", "(".repeat(200), ")".repeat(200));
        assert!(WhenExpr::parse(&deep_parens).is_err());

        assert!(WhenExpr::parse("!editorTextFocus && (foo || bar)").is_ok());
    }
}
