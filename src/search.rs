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
    pub lazy: bool,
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
                lazy: false,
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
            lazy: false,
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

    pub fn lazy(word: String, literal: bool, backward: bool) -> Self {
        Self {
            word,
            matches: Vec::new(),
            backward,
            literal,
            lazy: true,
        }
    }

    /// Scan with constant match storage, and return the selected match, its
    /// one-based ordinal and the total. Counted repeats need at most two passes.
    pub fn next_lazy(
        &self,
        preview: &crate::preview::Preview,
        cursor: (usize, usize),
        reverse: bool,
        count: usize,
    ) -> Option<(Match, usize, usize)> {
        let mut total = 0usize;
        let mut less = 0usize;
        let mut through = 0usize;
        scan_lazy(preview, &self.word, self.literal, None, |hit| {
            total += 1;
            less += usize::from((hit.row, hit.start) < cursor);
            through += usize::from((hit.row, hit.start) <= cursor);
        });
        if total == 0 {
            return None;
        }
        let target = if self.backward ^ reverse {
            (less + total - count % total) % total
        } else {
            (through + count.saturating_sub(1) % total) % total
        };
        let mut index = 0;
        let mut found = None;
        scan_lazy(preview, &self.word, self.literal, None, |hit| {
            if index == target {
                found = Some(hit);
            }
            index += 1;
        });
        found.map(|hit| (hit, target + 1, total))
    }

    pub fn current_lazy(
        &self,
        preview: &crate::preview::Preview,
        cursor: (usize, usize),
    ) -> Option<Match> {
        let mut current = None;
        scan_lazy(preview, &self.word, self.literal, Some(cursor.0), |hit| {
            if hit.start <= cursor.1 && cursor.1 < hit.end {
                current = Some(hit);
            }
        });
        current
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

// Visit rendered characters without creating a rendered copy or a cell map.
fn rendered_chars(raw: &str, mut emit: impl FnMut(char, usize, usize)) {
    use unicode_width::UnicodeWidthChar;
    let mut column = 0usize;
    for grapheme in raw.graphemes(true) {
        let width = crate::preview::Preview::source_width(grapheme, column);
        if grapheme == "\t" {
            for i in 0..width {
                emit(' ', column + i, column + i + 1);
            }
        } else if grapheme.chars().any(|c| c == '\\' || c.is_control()) {
            let mut cell = column;
            for c in grapheme.chars() {
                if c == '\\' {
                    emit('\\', cell, cell + 1);
                    emit('\\', cell + 1, cell + 2);
                    cell += 2;
                } else if c.is_control() {
                    for escaped in c.escape_default() {
                        emit(escaped, cell, cell + 1);
                        cell += 1;
                    }
                } else {
                    let end = cell + c.width().unwrap_or(0);
                    emit(c, cell, end);
                    cell = end;
                }
            }
        } else {
            for c in grapheme.chars() {
                emit(c, column, column + width);
            }
        }
        column = column.saturating_add(width);
    }
}

/// Stream search hits rather than retaining a file-sized match index.
pub fn scan_lazy(
    preview: &crate::preview::Preview,
    query: &str,
    literal: bool,
    only_row: Option<usize>,
    mut visit: impl FnMut(Match),
) {
    if query.is_empty() {
        return;
    }
    let ignore_case = literal && !query.chars().any(char::is_uppercase);
    let needle: Vec<char> = if ignore_case {
        query.chars().flat_map(char::to_lowercase).collect()
    } else {
        query.chars().collect()
    };
    if needle.is_empty() {
        return;
    }
    let rows = only_row.map_or(0..preview.row_count(), |row| {
        row..row.saturating_add(1).min(preview.row_count())
    });
    for row in rows {
        let Some(raw) = preview.lazy_row(row) else {
            continue;
        };
        let mut window = std::collections::VecDeque::with_capacity(needle.len());
        let mut word_start = 0;
        let mut word_end = 0;
        let mut word_len = 0;
        let mut word_matches = true;
        let mut previous_end = 0;
        let mut finish_word = |start, end, len, matches| {
            if matches && len == needle.len() && start >= previous_end {
                visit(Match { row, start, end });
                previous_end = end;
            }
        };
        rendered_chars(raw, |c, start, end| {
            if literal {
                let mut feed = |folded| {
                    window.push_back((folded, start, end));
                    if window.len() > needle.len() {
                        window.pop_front();
                    }
                    if window.len() == needle.len()
                        && window
                            .iter()
                            .zip(&needle)
                            .all(|((candidate, _, _), expected)| candidate == expected)
                    {
                        let hit = Match {
                            row,
                            start: window.front().unwrap().1,
                            end: window.back().unwrap().2,
                        };
                        finish_word(hit.start, hit.end, needle.len(), true);
                        window.clear();
                    }
                };
                if ignore_case {
                    for folded in c.to_lowercase() {
                        feed(folded);
                    }
                } else {
                    feed(c);
                }
            } else if c.is_alphanumeric() || c == '_' {
                if word_len == 0 {
                    word_start = start;
                    word_matches = true;
                }
                word_end = end;
                if needle.get(word_len) != Some(&c) {
                    word_matches = false;
                }
                word_len += 1;
            } else if word_len > 0 {
                finish_word(word_start, word_end, word_len, word_matches);
                word_len = 0;
            }
        });
        if !literal && word_len > 0 {
            finish_word(word_start, word_end, word_len, word_matches);
        }
    }
}

pub fn lazy_word_at(
    preview: &crate::preview::Preview,
    cursor: (usize, usize),
) -> Option<(String, usize)> {
    let raw = preview.lazy_row(cursor.0)?;
    let mut word = String::new();
    let mut start = 0;
    let mut end = 0;
    let mut in_word = false;
    let mut overflow = false;
    let mut found = None;
    rendered_chars(raw, |c, first, last| {
        if found.is_some() {
            return;
        }
        if c.is_alphanumeric() || c == '_' {
            if !in_word {
                word.clear();
                start = first;
                in_word = true;
                overflow = false;
            }
            if word.len() < 1024 {
                word.push(c);
            } else {
                overflow = true;
            }
            end = last;
        } else if in_word {
            if end > cursor.1 && !overflow {
                found = Some((word.clone(), start));
            }
            in_word = false;
        }
    });
    if found.is_none() && in_word && end > cursor.1 && !overflow {
        found = Some((word, start));
    }
    found
}

/// Move across streamed runs of rendered word, punctuation, and whitespace.
/// Only the current run is kept, including when a file contains huge lines.
pub fn lazy_motion(
    preview: &crate::preview::Preview,
    mut cursor: (usize, usize),
    motion: char,
    count: usize,
) -> (usize, usize) {
    let big = motion.is_ascii_uppercase();
    let backward = motion.eq_ignore_ascii_case(&'b');
    for _ in 0..count {
        let rows: Box<dyn Iterator<Item = usize>> = if backward {
            Box::new((0..=cursor.0).rev())
        } else {
            Box::new(cursor.0..preview.row_count())
        };
        let mut candidate = None;
        for row in rows {
            let Some(raw) = preview.lazy_row(row) else {
                continue;
            };
            let mut class = None;
            let mut first = (row, 0);
            let mut last = first;
            let mut column = 0;
            let mut finish = |kind: Option<u8>, first, last| {
                if kind.unwrap_or(0) == 0 {
                    return false;
                }
                match motion.to_ascii_lowercase() {
                    'w' if first > cursor && candidate.is_none() => candidate = Some(first),
                    'b' if first < cursor => candidate = Some(first),
                    'e' if last > cursor && candidate.is_none() => candidate = Some(last),
                    _ => {}
                }
                !backward && candidate.is_some()
            };
            let mut done = false;
            for source in raw.graphemes(true) {
                // Classify rendered graphemes, exactly as ordinary motions do.
                // Combining marks and ZWJ sequences must stay with their base.
                let rendered: std::borrow::Cow<'_, str> = if source == "\t" {
                    " ".repeat(4 - column % 4).into()
                } else if source.chars().any(|c| c == '\\' || c.is_control()) {
                    source
                        .chars()
                        .map(|c| {
                            if c == '\\' {
                                "\\\\".to_owned()
                            } else if c.is_control() {
                                c.escape_default().to_string()
                            } else {
                                c.to_string()
                            }
                        })
                        .collect::<String>()
                        .into()
                } else {
                    source.into()
                };
                for g in rendered.graphemes(true) {
                    let width = g.width();
                    if width == 0 {
                        continue;
                    }
                    let position = (row, column);
                    if backward && position >= cursor {
                        done = true;
                        break;
                    }
                    let next = if g.chars().all(char::is_whitespace) {
                        0
                    } else if big || g.chars().any(|c| c.is_alphanumeric() || c == '_') {
                        1
                    } else {
                        2
                    };
                    if class != Some(next) {
                        if finish(class, first, last) {
                            done = true;
                            break;
                        }
                        class = Some(next);
                        first = position;
                    }
                    last = position;
                    column += width;
                    // Once the first following run starts, a forward motion
                    // cannot need any later row or the rest of this long line.
                    if !backward && first > cursor && next != 0 && motion.eq_ignore_ascii_case(&'w')
                    {
                        finish(class, first, last);
                        done = true;
                        break;
                    }
                }
                if done {
                    break;
                }
            }
            finish(class, first, last);
            if candidate.is_some() {
                break;
            }
        }
        let Some(next) = candidate else { break };
        if next == cursor {
            break;
        }
        cursor = next;
    }
    cursor
}

#[cfg(test)]
mod lazy_motion_tests {
    use super::*;
    #[test]
    fn combining_graphemes_do_not_split_words() {
        let mut catalog = crate::source::Catalog::default();
        catalog.insert(
            crate::source::ComparedSide::New,
            b"test.txt".to_vec(),
            format!("e\u{301}x next\n{}", "padding\n".repeat(40000)).into_bytes(),
        );
        let preview = crate::preview::Preview::full_source(
            &catalog.sources[0],
            &crate::theme::Theme::default(),
        );
        assert_eq!(lazy_motion(&preview, (0, 0), 'w', 1), (0, 3));
        assert_eq!(lazy_motion(&preview, (0, 0), 'e', 1), (0, 1));
        assert_eq!(lazy_motion(&preview, (0, 3), 'b', 1), (0, 0));
        assert_eq!(lazy_motion(&preview, (0, 0), 'w', 2), (1, 0));
    }
}
