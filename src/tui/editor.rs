use std::{collections::VecDeque, ops::Range};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;

const LIMIT: usize = 64 * 1024;

/// Split one line into display-width chunks without dropping whitespace or
/// separating an emoji sequence. Also used for code and approval arguments.
pub(super) fn cell_chunks(mut line: &str, width: usize) -> impl Iterator<Item = &str> {
    let ascii = line.is_ascii();
    let width = width.max(1);
    let mut finished = false;
    std::iter::from_fn(move || {
        if finished {
            return None;
        }
        let end = if ascii {
            line.len().min(width)
        } else {
            let mut used = 0;
            line.grapheme_indices(true)
                .find_map(|(i, g)| {
                    used += g.width();
                    (i > 0 && used > width).then_some(i)
                })
                .unwrap_or(line.len())
        };
        let (chunk, rest) = line.split_at(end);
        line = rest;
        finished = rest.is_empty();
        Some(chunk)
    })
}

#[derive(Default)]
pub struct Editor {
    pub text: String,
    at: usize,
    preferred_col: Option<usize>,
    width: usize,
    rows: Vec<Range<usize>>,
    history: VecDeque<String>,
    recalled: Option<usize>,
    draft: (String, usize),
}

impl Editor {
    pub fn forget_history(&mut self) {
        self.history.clear();
        self.recalled = None;
        self.draft = Default::default();
    }

    pub fn replace(&mut self, text: String) {
        self.at = text.len();
        self.text = text;
        self.rows.clear();
        self.preferred_col = None;
        self.recalled = None;
        self.draft = Default::default();
    }

    /// A failed paste must leave the entire draft, including the cursor, intact.
    pub fn insert(&mut self, s: &str) -> bool {
        if s.len() > LIMIT {
            return false;
        }
        let clean =
            crate::printable(&s.replace("\r\n", "\n").replace('\r', "\n")).replace('\t', "    ");
        if self.text.len() + clean.len() > LIMIT {
            return false;
        }
        self.text.insert_str(self.at, &clean);
        self.at += clean.len();
        self.edited();
        true
    }

    fn edited(&mut self) {
        self.rows.clear();
        self.preferred_col = None;
        // Edits can join adjacent graphemes, e.g. inserting a zero-width joiner.
        let mut cursor = GraphemeCursor::new(self.at, self.text.len(), true);
        if cursor.is_boundary(&self.text, 0) == Ok(false) {
            self.at = cursor
                .next_boundary(&self.text, 0)
                .ok()
                .flatten()
                .unwrap_or(self.text.len());
        }
    }

    pub fn remember(&mut self, text: &str) {
        if !text.is_empty() && text.len() <= LIMIT && self.history.back().is_none_or(|s| s != text)
        {
            if self.history.len() == 100 {
                self.history.pop_front();
            }
            self.history.push_back(text.to_owned());
        }
    }

    pub fn recall(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let i = if older {
            match self.recalled {
                Some(i) => i.saturating_sub(1),
                None => {
                    self.draft = (std::mem::take(&mut self.text), self.at);
                    self.history.len() - 1
                }
            }
        } else if let Some(i) = self.recalled {
            i + 1
        } else {
            return;
        };
        if i == self.history.len() {
            self.recalled = None;
            (self.text, self.at) = std::mem::take(&mut self.draft);
        } else {
            self.recalled = Some(i);
            self.text.clone_from(&self.history[i]);
            self.at = self.text.len();
        }
        self.rows.clear();
        self.preferred_col = None;
    }

    pub fn left(&mut self) {
        self.preferred_col = None;
        if let Some((i, _)) = self.text[..self.at].grapheme_indices(true).next_back() {
            self.at = i;
        }
    }
    pub fn right(&mut self) {
        self.preferred_col = None;
        if let Some(g) = self.text[self.at..].graphemes(true).next() {
            self.at += g.len();
        }
    }
    pub fn backspace(&mut self) {
        let end = self.at;
        self.left();
        self.text.drain(self.at..end);
        self.edited();
    }
    pub fn delete(&mut self) {
        let start = self.at;
        self.right();
        self.text.drain(start..self.at);
        self.at = start;
        self.edited();
    }
    pub fn home(&mut self) {
        self.preferred_col = None;
        self.at = self.text[..self.at].rfind('\n').map_or(0, |i| i + 1);
    }
    pub fn end(&mut self) {
        self.preferred_col = None;
        self.at += self.text[self.at..]
            .find('\n')
            .unwrap_or(self.text.len() - self.at);
    }
    fn word_start(&self) -> usize {
        let before = self.text[..self.at].trim_end();
        before
            .rfind(char::is_whitespace)
            .map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8())
    }
    pub fn erase_word(&mut self) {
        let start = self.word_start();
        self.text.drain(start..self.at);
        self.at = start;
        self.edited();
    }
    pub fn word(&mut self, forward: bool) {
        if forward {
            let after = self.text[self.at..].trim_start();
            self.at = self.text.len() - after.len()
                + after.find(char::is_whitespace).unwrap_or(after.len());
        } else {
            self.at = self.word_start();
        }
        self.preferred_col = None;
    }

    /// Use the same display-cell boundaries for rendering and vertical movement.
    /// Cache byte ranges only, so a large paste doesn't allocate a string per row.
    pub fn layout(&mut self, width: usize) -> (usize, usize, usize) {
        let width = width.max(1);
        if self.rows.is_empty() || self.width != width {
            self.width = width;
            self.rows.clear();
            let mut offset = 0;
            for line in self.text.split('\n') {
                for chunk in cell_chunks(line, width) {
                    let end = offset + chunk.len();
                    self.rows.push(offset..end);
                    offset = end;
                }
                offset += 1;
            }
            if self.row(self.rows.len() - 1).width() >= width {
                let end = self.text.len();
                self.rows.push(end..end);
            }
        }
        let y = self.rows.partition_point(|r| r.start <= self.at) - 1;
        let x = self.text[self.rows[y].start..self.at].width();
        (self.rows.len(), y, x)
    }

    pub fn row(&self, index: usize) -> &str {
        &self.text[self.rows[index].clone()]
    }

    pub fn vertical(&mut self, up: bool) {
        let (count, y, x) = self.layout(self.width);
        if (up && y == 0) || (!up && y + 1 == count) {
            if count == 1 || self.recalled.is_some() {
                self.recall(up);
            }
            return;
        }
        let target = if up { y - 1 } else { y + 1 };
        let preferred = *self.preferred_col.get_or_insert(x);
        let range = &self.rows[target];
        let soft_wrap = self
            .rows
            .get(target + 1)
            .is_some_and(|r| r.start == range.end);
        let mut col = 0;
        self.at = range.start;
        for g in self.text[range.clone()].graphemes(true) {
            col += g.width();
            if col > preferred || (soft_wrap && self.at + g.len() == range.end) {
                break;
            }
            self.at += g.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_edit() {
        let mut ed = Editor::default();
        ed.insert("📎a\u{301}界");
        assert_eq!(ed.layout(3), (2, 1, 2));
        assert_eq!(ed.row(0), "📎a\u{301}");
        assert_eq!(ed.row(1), "界");
        ed.left();
        ed.backspace();
        assert_eq!(ed.text, "📎界");
        ed.delete();
        assert_eq!(ed.text, "📎");
        ed.insert("\r\nhello");
        ed.home();
        ed.insert("say ");
        ed.end();
        ed.erase_word();
        assert_eq!(ed.text, "📎\nsay ");
        ed.replace("👩💻".into());
        ed.left();
        ed.insert("\u{200d}");
        ed.backspace();
        assert_eq!(ed.text, "");
    }

    #[test]
    fn history_restores_draft_and_cursor() {
        let mut ed = Editor::default();
        ed.remember("one");
        ed.remember("one");
        ed.insert("two");
        ed.left();
        ed.recall(true);
        assert_eq!(ed.text, "one");
        ed.recall(false);
        ed.insert(".");
        assert_eq!(ed.text, "tw.o");
    }

    #[test]
    fn vertical_navigation_uses_display_cells_and_keeps_preferred_column() {
        let mut ed = Editor::default();
        ed.remember("other");
        ed.insert("界abc\nx\na\u{301}bcd");
        ed.layout(8);
        ed.vertical(true);
        assert_eq!(ed.layout(8), (3, 1, 1));
        ed.vertical(true);
        assert_eq!(ed.layout(8), (3, 0, 4));
        ed.vertical(true);
        ed.insert("!");
        assert_eq!(ed.text, "界ab!c\nx\na\u{301}bcd");
        ed.replace("abcdef".into());
        assert_eq!(ed.layout(3), (3, 2, 0));
        ed.vertical(true);
        ed.vertical(true);
        ed.right();
        ed.vertical(false);
        assert_eq!(ed.layout(3), (3, 1, 1));
        assert_eq!(ed.layout(8), (1, 0, 4));
    }

    #[test]
    fn no_partial_paste_and_word_navigation() {
        let mut ed = Editor::default();
        ed.insert("one 界 two");
        ed.word(false);
        assert!(!ed.insert(&"x".repeat(LIMIT)));
        ed.erase_word();
        assert_eq!(ed.text, "one two");
        ed.word(true);
        assert_eq!(ed.at, ed.text.len());
    }
}
