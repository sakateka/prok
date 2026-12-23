//! Copying selected text: original-text extraction and the OSC 52 sequence.

use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Selections with more text than this are refused rather than sent.
pub const LIMIT: usize = 1024 * 1024;

/// Standard base64 (RFC 4648) with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for index in 0..4 {
            if index <= chunk.len() {
                encoded.push(char::from(
                    ALPHABET[(value >> (18 - 6 * index)) as usize & 63],
                ));
            } else {
                encoded.push('=');
            }
        }
    }
    encoded
}

/// The OSC 52 sequence asking the terminal to put `text` on the clipboard.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

/// The original text behind a displayed row.
pub struct Row<'a> {
    pub text: Cow<'a, str>,
    /// Display cell to Unicode scalar column of `text`; `None` cells (and
    /// cells beyond the map) lie past the row's end. Without a map, `text` is
    /// the rendered row and cells follow its grapheme widths.
    pub cells: Option<Cow<'a, [Option<usize>]>>,
    pub source_display: bool,
}

pub struct Copied {
    pub text: String,
    pub lines: usize,
}

/// Scalar column of the grapheme under `cell`, or `None` past the row's end.
fn scalar(row: &Row, cell: usize) -> Option<usize> {
    match &row.cells {
        Some(cells) => cells.get(cell).copied().flatten(),
        None => {
            let mut start = 0;
            let mut scalars = 0;
            for grapheme in row.text.graphemes(true) {
                let end = start
                    + if row.source_display {
                        crate::preview::Preview::source_width(grapheme, start)
                    } else {
                        grapheme.width()
                    };
                if cell < end {
                    return Some(scalars);
                }
                start = end;
                scalars += grapheme.chars().count();
            }
            None
        }
    }
}

/// Text from the grapheme holding scalar `first` through the grapheme holding
/// scalar `last`, inclusive; `None` means past the row's end for either.
fn graphemes(text: &str, first: Option<usize>, last: Option<usize>) -> &str {
    let mut start = text.len();
    let mut end = text.len();
    let mut scalars = 0;
    let mut found_start = false;
    for (byte, grapheme) in text.grapheme_indices(true) {
        let next = scalars + grapheme.chars().count();
        if !found_start && first.is_some_and(|first| first < next) {
            start = byte;
            found_start = true;
        }
        if last.is_some_and(|last| last < next) {
            end = byte + grapheme.len();
            break;
        }
        scalars = next;
    }
    &text[start.min(end)..end]
}

/// Text between two display positions, inclusive and ordered (`start <= end`).
/// Rows for which `row` returns `None` are skipped entirely. Characterwise
/// rows are joined by `\n` without a trailing newline; linewise rows each
/// end with `\n`. Fails once the text exceeds [`LIMIT`].
pub fn extract<'a>(
    start: (usize, usize),
    end: (usize, usize),
    linewise: bool,
    mut row: impl FnMut(usize) -> Option<Row<'a>>,
) -> Result<Copied, String> {
    let mut text = String::new();
    let mut lines = 0;
    for index in start.0..=end.0 {
        let Some(row) = row(index) else {
            continue;
        };
        let part = if linewise {
            &row.text[..]
        } else {
            let first = if index == start.0 {
                scalar(&row, start.1)
            } else {
                Some(0)
            };
            let last = if index == end.0 {
                scalar(&row, end.1)
            } else {
                None
            };
            // A start past the row's end selects nothing from it.
            graphemes(&row.text, first, last)
        };
        let separator = usize::from((!linewise && lines > 0) || linewise);
        if text
            .len()
            .saturating_add(part.len())
            .saturating_add(separator)
            > LIMIT
        {
            return Err(format!(
                "Selection exceeds {} MiB; nothing copied",
                LIMIT / 1024 / 1024
            ));
        }
        if !linewise && lines > 0 {
            text.push('\n');
        }
        text.push_str(part);
        if linewise {
            text.push('\n');
        }
        lines += 1;
        if text.len() > LIMIT {
            return Err(format!(
                "Selection exceeds {} MiB; nothing copied",
                LIMIT / 1024 / 1024
            ));
        }
    }
    Ok(Copied { text, lines })
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), encoded, "{plain:?}");
        }
        assert_eq!(base64(&[0xff, 0xfe, 0xfd, 0x00]), "//79AA==");
        assert_eq!(base64("漢\t\\".as_bytes()), "5ryiCVw=");
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
    }

    fn rendered(text: &str) -> Option<Row<'_>> {
        Some(Row {
            text: Cow::Borrowed(text),
            cells: None,
            source_display: false,
        })
    }

    #[test]
    fn rendered_rows_use_grapheme_cells_and_whole_graphemes() {
        let rows = ["ab漢cd", "", "e\u{301}f"];
        let copy = |start, end, linewise| {
            extract(start, end, linewise, |row| {
                rows.get(row).and_then(|t| rendered(t))
            })
            .unwrap()
            .text
        };
        // The second cell of 漢 still copies the whole grapheme.
        assert_eq!(copy((0, 1), (0, 3), false), "b漢");
        assert_eq!(copy((0, 3), (0, 3), false), "漢");
        assert_eq!(copy((0, 4), (2, 0), false), "cd\n\ne\u{301}");
        assert_eq!(copy((0, 9), (1, 0), false), "\n");
        assert_eq!(copy((0, 5), (2, 9), true), "ab漢cd\n\ne\u{301}f\n");
    }
}
