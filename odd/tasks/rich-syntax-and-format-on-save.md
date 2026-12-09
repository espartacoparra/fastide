# Feature: Rich Pure-Rust Syntax Highlighting & Language-Aware Format on Save

Status: in_progress
Scope: `crates/syntax`, `crates/theme`, `crates/workspace`, `crates/app`, `crates/tui`.

## Specs

- **S1 (Rich Pure-Rust Syntax Highlighting Engine):**
  1. Expand `crates/syntax` with granular `TokenKind`s (control vs declaration keywords, variables, properties, parameters, constants, operators, punctuation, tags, tag attributes, macros/decorators, lifetimes, namespaces, escapes) while keeping all existing 9 `TokenKind` variants compatible.
  2. Add `Language::Vue` (`.vue` SFCs with stateful `<template>`/`<script>`/`<style>` section switching and Vue directives/interpolations) and `Language::Php` (`.php`/`.phtml` with stateful HTML + `<?php ... ?>` switching, `$variables`, attributes, interpolations).
  3. Upgrade highlighting detail for Rust, TypeScript/TSX (React, Next.js, NestJS decorators), JavaScript/JSX, HTML, CSS/SCSS, and Go, plus multi-line state tracking (`highlight_document` / `LineState`).
  4. Provide `validate_syntax(lang, text) -> Result<(), String>` to verify syntax structure per file type before formatting.
- **S2 (Theme & Frontend Integration):**
  1. Map all new `TokenKind`s in `crates/theme` across built-in themes (Dark+, Monokai, Tokyo Night, Gruvbox, Light+, etc.) and wire stateful document highlighting in both `crates/app` (GUI) and `crates/tui` (TUI).
- **S3 (Shared Language-Aware Formatter with Prettier & ESLint):**
  1. Add `crates/workspace/src/formatter.rs` (zero blocking on UI thread, `CREATE_NO_WINDOW` on Windows) that verifies syntax first, detects project-local Prettier (`node_modules/.bin/prettier` + config) and ESLint (`eslint.config.*`/`.eslintrc*` -> `--fix`) for JS/TS/JSX/TSX/Vue/HTML/CSS/JSON, plus `rustfmt` for Rust, `gofmt` for Go, and `pint`/`php-cs-fixer` for PHP, falling back to LSP when no CLI formatter applies.
- **S4 (Format on Save Toggle & Async Execution in GUI and TUI):**
  1. Add `"editor.action.toggleFormatOnSave"` command (and persist/reflect `editor.formatOnSave`) in both GUI and TUI.
  2. Run language-aware format-on-save asynchronously (with edit-version guards so stale format outputs never overwrite newer edits) in both GUI and TUI, falling back to LSP formatting when `NoFormatter` is returned.
- **S5 (Reveal Active File in Explorer on Open from Search / Quick Open):**
  1. Add `FileTree::reveal_path(&mut self, target: &Path) -> Option<usize>` in `crates/workspace/src/tree.rs` that expands every ancestor directory down to `target` and returns its visible row index.
  2. Automatically expand, select, and scroll the Explorer tree to the opened file in both GUI (`crates/app`) and TUI (`crates/tui`) when opening a file from search/quick open (`open_or_focus_file`).

## Tasks

- [x] **T1** (S1) — Expand `crates/syntax` with granular `TokenKind`s, Vue/PHP, stateful highlighting, `validate_syntax`, and tests | route: inline | commit: pending (user commits manually)
- [x] **T2** (S2) — Map new `TokenKind`s in `crates/theme` and wire stateful highlighting in GUI (`crates/app`) and TUI (`crates/tui`) | route: inline | commit: pending
- [x] **T3** (S3) — Implement shared language-aware formatter (`Prettier`, `ESLint`, `rustfmt`, `gofmt`, `PHP`) + syntax check in `crates/workspace` | route: inline | commit: pending
- [x] **T4** (S4) — Wire Format on Save + Toggle command asynchronously in GUI (`crates/app`) and TUI (`crates/tui`) | route: inline | commit: pending
- [x] **T5** (S5) — Reveal opened file in Explorer tree (expand ancestors, select, scroll) in `workspace`, GUI, and TUI | route: inline | commit: pending
- [ ] **T6** (S1-S5) — Full workspace verification (`cargo test --workspace`, warnings check, independent verify) | route: inline + verify | commit: pending

## Log

- **L1:** "quiero que despues agreguemos que el codigo se vea bien detallado como pro ejemplo en rust, typescript, js html,css, vue, next, nuxt, nest, reatc, php, go"
- **L2:** "que cuando duardemos podamos habilitar el formateo al guardar, y que verifique la sintaxsis que le coresponde a cada tipo de archivo, para formatearlo de forma correcta, y los que tengan el prettier y el eslint usasar esos"
- **L3:** "si dale"
- **L4:** User selected: "Motor Rust puro enriquecido (Recomendado)" + "Ambos en secuencia (Syntax + Format on Save)".
- **L5:** "tambien quiero que cuando abra un archivo luego de buscarlo en la seccion de los archivos donde se muestran se despliegue hata la ubicacion del archivo"
