//! Translate source byte offsets into scalar and UTF-16 positions.
//! Lines exclude their terminator. Sparse checkpoints bound work on long,
//! non-ASCII SQL lines without allocating a mapping for each code point.

use std::{borrow::Cow, ops::Range};

const STRIDE: usize = 128;

/// Zero-based position in the original SQL text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourcePosition {
    /// Logical line, counting CRLF as a single terminator.
    pub line: usize,
    /// Unicode scalar values since the start of the line.
    pub scalar_column: usize,
    /// UTF-16 code units since the start of the line.
    pub utf16_column: usize,
}

#[derive(Clone, Copy)]
struct Checkpoint {
    byte: usize,
    position: SourcePosition,
}

/// A reusable index for one immutable document revision. Borrow a string
/// slice or move an owned `String` into the index. Rebuild after edits.
///
/// ```
/// use banshee_syntax::SourceIndex;
/// let index = SourceIndex::new("SELECT '😀';");
/// let cursor = index.position("SELECT '😀".len());
/// assert_eq!((cursor.line, cursor.scalar_column, cursor.utf16_column), (0, 9, 10));
/// assert_eq!(index.utf16_offset(0, 10), Some(12));
/// assert_eq!(index.utf16_offset(0, 9), None); // split surrogate pair
/// ```
#[derive(Clone)]
pub struct SourceIndex<'src> {
    text: Cow<'src, str>,
    lines: Vec<Range<usize>>,
    checkpoints: Vec<Checkpoint>,
    ascii: bool,
}

impl<'src> SourceIndex<'src> {
    /// Index LF, CRLF and CR, including an empty final line after a terminator.
    pub fn new(text: impl Into<Cow<'src, str>>) -> Self {
        let text = text.into();
        let mut lines = Vec::new();
        let mut bytes = text.bytes().enumerate().peekable();
        let mut start = 0;
        while let Some((end, byte)) = bytes.next() {
            let width = match byte {
                b'\n' => 1,
                b'\r' => 1 + usize::from(bytes.next_if(|&(_, b)| b == b'\n').is_some()),
                _ => continue,
            };
            lines.push(start..end);
            start = end + width;
        }
        lines.push(start..text.len());

        let ascii = text.is_ascii();
        let mut checkpoints = Vec::new();
        if !ascii {
            for (line, range) in lines.iter().enumerate().filter(|(_, r)| r.len() > STRIDE) {
                let mut utf16_column = 0;
                for (scalar_column, (offset, ch)) in text[range.clone()].char_indices().enumerate()
                {
                    if scalar_column != 0 && scalar_column.is_multiple_of(STRIDE) {
                        checkpoints.push(Checkpoint {
                            byte: range.start + offset,
                            position: SourcePosition {
                                line,
                                scalar_column,
                                utf16_column,
                            },
                        });
                    }
                    utf16_column += ch.len_utf16();
                }
            }
        }
        Self {
            text,
            lines,
            checkpoints,
            ascii,
        }
    }

    /// Source used for all byte offsets.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Reuse the underlying string when preparing the next revision.
    pub fn into_text(self) -> String {
        self.text.into_owned()
    }

    /// Byte range of the given line, excluding its terminator.
    pub fn line_range(&self, line: usize) -> Option<Range<usize>> {
        self.lines.get(line).cloned()
    }

    /// Zero-based line containing this byte, clamped to the final line.
    pub fn line_at(&self, byte: usize) -> usize {
        self.lines.partition_point(|line| line.start <= byte) - 1
    }

    fn previous(&self, limit: usize, line: usize) -> Checkpoint {
        self.checkpoints[..limit]
            .last()
            .copied()
            .filter(|point| point.position.line == line)
            .unwrap_or(Checkpoint {
                byte: self.lines[line].start,
                position: SourcePosition {
                    line,
                    ..SourcePosition::default()
                },
            })
    }

    /// Clamp past EOF to EOF, within a UTF-8 sequence to its start, and
    /// between CR and LF to the preceding line's end.
    pub fn position(&self, byte: usize) -> SourcePosition {
        let line = self.line_at(byte);
        let range = &self.lines[line];
        let byte = byte.min(range.end);
        if self.ascii {
            let column = byte - range.start;
            return SourcePosition {
                line,
                scalar_column: column,
                utf16_column: column,
            };
        }
        let byte = self.text.floor_char_boundary(byte);
        let limit = self.checkpoints.partition_point(|point| point.byte <= byte);
        let point = self.previous(limit, line);
        let mut position = point.position;
        for ch in self.text[point.byte..byte].chars() {
            position.scalar_column += 1;
            position.utf16_column += ch.len_utf16();
        }
        position
    }

    /// Byte offset at a zero-based UTF-16 position. Returns `None` for
    /// unknown lines or a split surrogate pair. Extra columns clamp to
    /// the end of the line, as required by language server clients.
    pub fn utf16_offset(&self, line: usize, column: usize) -> Option<usize> {
        let range = self.lines.get(line)?;
        if self.ascii {
            return Some(range.start + column.min(range.len()));
        }
        let limit = self.checkpoints.partition_point(|point| {
            (point.position.line, point.position.utf16_column) <= (line, column)
        });
        let point = self.previous(limit, line);
        let mut remaining = column - point.position.utf16_column;
        for (offset, ch) in self.text[point.byte..range.end].char_indices() {
            if remaining == 0 {
                return Some(point.byte + offset);
            }
            remaining = remaining.checked_sub(ch.len_utf16())?;
        }
        Some(range.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_boundary_matches_a_direct_character_count() {
        let lines = [
            "a😀é旧".repeat(123),
            String::new(),
            "x".repeat(STRIDE),
            "é😀".repeat(342),
            "done".into(),
        ];
        let sql = format!(
            "{}\r\n{}\r{}\n{}\r\n{}",
            lines[0], lines[1], lines[2], lines[3], lines[4]
        );
        let index = SourceIndex::new(sql.as_str());
        for (line, expected) in lines.iter().enumerate() {
            let range = index.line_range(line).unwrap();
            assert_eq!(&sql[range.clone()], expected);
            for offset in 0..=expected.len() {
                let byte = range.start + offset;
                let boundary = expected.floor_char_boundary(offset);
                let prefix = &expected[..boundary];
                let position = index.position(byte);
                assert_eq!(position.line, line);
                assert_eq!(position.scalar_column, prefix.chars().count());
                assert_eq!(position.utf16_column, prefix.encode_utf16().count());
                assert_eq!(
                    index.utf16_offset(line, position.utf16_column),
                    Some(range.start + boundary)
                );
                if expected[boundary..].starts_with('😀') {
                    assert_eq!(index.utf16_offset(line, position.utf16_column + 1), None);
                }
            }
            assert_eq!(index.utf16_offset(line, usize::MAX), Some(range.end));
        }
        assert_eq!(index.line_range(lines.len()), None);
        assert_eq!(index.utf16_offset(lines.len(), 0), None);
        assert_eq!(index.position(usize::MAX), index.position(sql.len()));
    }

    #[test]
    fn crlf_and_empty_lines_round_trip() {
        for text in ["", "one\r\n", "a\rb\n\n", "ø\r\n"] {
            let index = SourceIndex::new(text.to_owned());
            assert_eq!(index.utf16_offset(0, 0), Some(0));
            let eof = index.position(text.len());
            assert_eq!(
                index.utf16_offset(eof.line, eof.utf16_column),
                Some(text.len())
            );
            if text.ends_with("\r\n") {
                assert_eq!(
                    index.position(text.len() - 1),
                    index.position(text.len() - 2)
                );
            }
            assert_eq!(index.into_text(), text);
        }
    }
}
