use ratatui::text::Line;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub row: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct BufferSearch {
    /// The searched text as shown in the status: a whole word for `*`/`#`,
    /// the typed query for a literal `/` search.
    pub word: String,
    pub matches: Vec<Match>,
    pub backward: bool,
    /// Literal smartcase text anywhere in a row rather than a whole word.
    pub literal: bool,
}

/// Non-overlapping literal occurrences of `query` in `text`, scanned left to
/// right, as display-cell ranges. An all-lowercase query ignores case
/// (Unicode lowercase comparison); any uppercase character makes it exact.
fn literal_matches(text: &str, query: &str) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let ignore_case = !query.chars().any(char::is_uppercase);
    let query: String = if ignore_case {
        query.chars().flat_map(char::to_lowercase).collect()
    } else {
        query.into()
    };
    // Each character of `text`, its grapheme's display cells, and its
    // (possibly lowercased) text in `folded`.
    let mut folded = String::new();
    let mut chars = Vec::new();
    let mut column = 0;
    for grapheme in text.graphemes(true) {
        let end = column + grapheme.width();
        for c in grapheme.chars() {
            chars.push((folded.len(), column, end));
            if ignore_case {
                folded.extend(c.to_lowercase());
            } else {
                folded.push(c);
            }
        }
        column = end;
    }
    let containing = |byte: usize| chars.partition_point(|(start, _, _)| *start <= byte) - 1;
    let mut found: Vec<(usize, usize)> = Vec::new();
    for (byte, hit) in folded.match_indices(query.as_str()) {
        let start = chars[containing(byte)].1;
        let end = chars[containing(byte + hit.len() - 1)].2;
        // Hits inside one grapheme share its cells; keep the first.
        if found.last().is_none_or(|(_, previous)| start >= *previous) {
            found.push((start, end));
        }
    }
    found
}

// Use the same display-cell coordinates as rendering, including wide/combining
// Unicode. Search literal whole words, so punctuation never becomes a regex.
fn words(text: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    let mut column = 0;
    for (byte, grapheme) in text.grapheme_indices(true) {
        let keyword = grapheme.chars().any(|c| c.is_alphanumeric() || c == '_');
        if keyword {
            start.get_or_insert((byte, column));
        } else if let Some((byte_start, cell_start)) = start.take() {
            found.push((cell_start, column, &text[byte_start..byte]));
        }
        column += grapheme.width();
    }
    if let Some((byte, cell)) = start {
        found.push((cell, column, &text[byte..]));
    }
    found.into_iter()
}

impl BufferSearch {
    pub fn at_cursor(
        lines: &[Line<'_>],
        cursor: (usize, usize),
        backward: bool,
    ) -> Option<(Self, (usize, usize))> {
        let text = lines.get(cursor.0)?.to_string();
        // Like Vim *, a cursor on whitespace/punctuation can use the next word
        // on this line. A cursor inside a word searches for that complete word.
        let (start, _, word) = words(&text).find(|(_, end, _)| *end > cursor.1)?;
        let mut matches = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            let text = line.to_string();
            for (start, end, candidate) in words(&text) {
                if candidate == word {
                    matches.push(Match { row, start, end });
                }
            }
        }
        Some((
            Self {
                word: word.into(),
                matches,
                backward,
                literal: false,
            },
            (cursor.0, start),
        ))
    }

    /// A forward literal smartcase search for `query` over the displayed rows.
    pub fn literal(lines: &[Line<'_>], query: &str) -> Self {
        let mut search = Self {
            word: query.into(),
            matches: Vec::new(),
            backward: false,
            literal: true,
        };
        search.refresh(lines);
        search
    }

    pub fn refresh(&mut self, lines: &[Line<'_>]) {
        self.matches.clear();
        for (row, line) in lines.iter().enumerate() {
            let text = line.to_string();
            if self.literal {
                for (start, end) in literal_matches(&text, &self.word) {
                    self.matches.push(Match { row, start, end });
                }
                continue;
            }
            for (start, end, word) in words(&text) {
                if word == self.word {
                    self.matches.push(Match { row, start, end });
                }
            }
        }
    }

    /// The match containing the `cursor` cell: the current match, drawn
    /// distinctly. Matches are sorted and never overlap.
    pub fn current(&self, (row, column): (usize, usize)) -> Option<Match> {
        let before = self
            .matches
            .partition_point(|m| (m.row, m.start) <= (row, column));
        let candidate = self.matches.get(before.checked_sub(1)?)?;
        (candidate.row == row && column < candidate.end).then_some(*candidate)
    }

    pub fn next(&self, cursor: (usize, usize), reverse: bool, count: usize) -> Option<Match> {
        let len = self.matches.len();
        if len == 0 {
            return None;
        }
        let index = if self.backward ^ reverse {
            let before = self.matches.partition_point(|m| (m.row, m.start) < cursor);
            (before + len - count % len) % len
        } else {
            let after = self.matches.partition_point(|m| (m.row, m.start) <= cursor);
            (after + count.saturating_sub(1) % len) % len
        };
        Some(self.matches[index])
    }
}
