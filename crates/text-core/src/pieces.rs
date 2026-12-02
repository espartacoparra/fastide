use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Original,
    Added,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Piece {
    pub source: Source,
    pub start: usize,
    pub len: usize,
}

/// Max pieces per block before it is split in two.
const MAX_BLOCK: usize = 128;

#[derive(Debug, Clone, Default)]
struct Block {
    pieces: Vec<Piece>,
    len: usize,
}

/// Ordered sequence of pieces, chunked into blocks that cache their byte
/// length. Lookups skip whole blocks, so cost is O(blocks + block size)
/// instead of O(pieces). Kept behind this type so it can later be swapped
/// for a real balanced tree without touching `Buffer`.
#[derive(Debug, Clone, Default)]
pub(crate) struct PieceList {
    blocks: Vec<Block>,
    len: usize,
}

impl PieceList {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn push_initial(&mut self, piece: Piece) {
        debug_assert!(self.blocks.is_empty());
        self.len = piece.len;
        self.blocks.push(Block {
            pieces: vec![piece],
            len: piece.len,
        });
    }

    pub fn iter(&self) -> impl Iterator<Item = &Piece> {
        self.blocks.iter().flat_map(|b| b.pieces.iter())
    }

    /// The piece containing byte `offset` and the offset inside that piece.
    pub fn piece_at(&self, offset: usize) -> Option<(Piece, usize)> {
        if offset >= self.len {
            return None;
        }
        let mut pos = 0;
        for b in &self.blocks {
            if offset < pos + b.len {
                let mut p = pos;
                for pc in &b.pieces {
                    if offset < p + pc.len {
                        return Some((*pc, offset - p));
                    }
                    p += pc.len;
                }
            }
            pos += b.len;
        }
        None
    }

    /// Calls `f(piece, from, to)` for every piece overlapping `range`, where
    /// `from..to` is the overlapping part relative to the piece.
    pub fn for_each_in(&self, range: Range<usize>, mut f: impl FnMut(&Piece, usize, usize)) {
        let mut pos = 0;
        for b in &self.blocks {
            let (b_start, b_end) = (pos, pos + b.len);
            pos = b_end;
            if b_end <= range.start {
                continue;
            }
            if b_start >= range.end {
                break;
            }
            let mut p = b_start;
            for pc in &b.pieces {
                let (p_start, p_end) = (p, p + pc.len);
                p = p_end;
                if p_end <= range.start || p_start >= range.end {
                    continue;
                }
                let from = range.start.saturating_sub(p_start);
                let to = (range.end - p_start).min(pc.len);
                f(pc, from, to);
            }
        }
    }

    pub fn remove_range(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let mut pos = 0;
        for b in &mut self.blocks {
            let (b_start, b_end) = (pos, pos + b.len);
            pos = b_end;
            if b_end <= range.start {
                continue;
            }
            if b_start >= range.end {
                break;
            }
            if range.start <= b_start && b_end <= range.end {
                b.pieces.clear();
                b.len = 0;
                continue;
            }
            let mut out = Vec::with_capacity(b.pieces.len() + 1);
            let mut p = b_start;
            for pc in &b.pieces {
                let (p_start, p_end) = (p, p + pc.len);
                p = p_end;
                if p_end <= range.start || p_start >= range.end {
                    out.push(*pc);
                    continue;
                }
                if p_start < range.start {
                    out.push(Piece {
                        len: range.start - p_start,
                        ..*pc
                    });
                }
                if p_end > range.end {
                    let cut = range.end - p_start;
                    out.push(Piece {
                        source: pc.source,
                        start: pc.start + cut,
                        len: pc.len - cut,
                    });
                }
            }
            b.len = out.iter().map(|p| p.len).sum();
            b.pieces = out;
        }
        self.blocks.retain(|b| !b.pieces.is_empty());
        self.len -= range.len();
    }

    pub fn insert(&mut self, offset: usize, piece: Piece) {
        debug_assert!(offset <= self.len);
        self.len += piece.len;
        if self.blocks.is_empty() {
            self.blocks.push(Block {
                pieces: vec![piece],
                len: piece.len,
            });
            return;
        }
        let mut pos = 0;
        let mut bi = self.blocks.len() - 1;
        for (i, b) in self.blocks.iter().enumerate() {
            if offset <= pos + b.len {
                bi = i;
                break;
            }
            pos += b.len;
        }
        let block = &mut self.blocks[bi];
        let rel = offset - pos;
        block.len += piece.len;

        let mut p = 0;
        let mut idx = block.pieces.len() - 1;
        for (i, pc) in block.pieces.iter().enumerate() {
            if rel <= p + pc.len {
                idx = i;
                break;
            }
            p += pc.len;
        }
        let pc = block.pieces[idx];
        let split = rel - p;

        // Typing continues the previous run of added text: extend it.
        if split == pc.len && pc.source == Source::Added && pc.start + pc.len == piece.start {
            block.pieces[idx].len += piece.len;
            return;
        }

        let mut replacement = Vec::with_capacity(3);
        if split > 0 {
            replacement.push(Piece { len: split, ..pc });
        }
        replacement.push(piece);
        if split < pc.len {
            replacement.push(Piece {
                source: pc.source,
                start: pc.start + split,
                len: pc.len - split,
            });
        }
        block.pieces.splice(idx..=idx, replacement);

        if block.pieces.len() > MAX_BLOCK {
            let tail = block.pieces.split_off(block.pieces.len() / 2);
            let tail_len: usize = tail.iter().map(|p| p.len).sum();
            block.len -= tail_len;
            self.blocks.insert(
                bi + 1,
                Block {
                    pieces: tail,
                    len: tail_len,
                },
            );
        }
    }
}
