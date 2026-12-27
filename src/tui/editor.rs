use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const LIMIT: usize = 64 * 1024;

#[derive(Default)]
pub struct Editor {
    pub text: String,
    at: usize,
    undo: Vec<String>,
    history: Option<usize>,
    draft: String,
}

impl Editor {
    pub fn replace(&mut self, text: String) {
        self.at = text.len();
        self.text = text;
    }
    pub fn insert(&mut self, s: &str) {
        let clean =
            crate::printable(&s.replace("\r\n", "\n").replace('\r', "\n")).replace('\t', "    ");
        if self.text.len() + clean.len() <= LIMIT {
            self.text.insert_str(self.at, &clean);
            self.at += clean.len();
            self.align();
        }
    }
    pub fn submit(&mut self) -> String {
        let text = self.text.trim().to_owned();
        if !text.is_empty() && self.undo.last() != Some(&text) {
            if self.undo.len() >= 100 {
                self.undo.remove(0);
            }
            self.undo.push(text.clone());
        }
        self.history = None;
        self.replace(String::new());
        text
    }
    pub fn recall(&mut self, older: bool) {
        if self.undo.is_empty() {
            return;
        }
        let i = if older {
            match self.history {
                Some(i) => i.saturating_sub(1),
                None => {
                    self.draft = self.text.clone();
                    self.undo.len() - 1
                }
            }
        } else if let Some(i) = self.history {
            i + 1
        } else {
            return;
        };
        if i == self.undo.len() {
            self.history = None;
            self.replace(self.draft.clone());
        } else {
            self.history = Some(i);
            self.replace(self.undo[i].clone());
        }
    }
    fn align(&mut self) {
        self.at = self
            .text
            .grapheme_indices(true)
            .find(|(i, _)| *i >= self.at)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len());
    }
    pub fn left(&mut self) {
        if let Some((i, _)) = self.text[..self.at].grapheme_indices(true).next_back() {
            self.at = i;
        }
    }
    pub fn right(&mut self) {
        if let Some(g) = self.text[self.at..].graphemes(true).next() {
            self.at += g.len();
        }
    }
    pub fn backspace(&mut self) {
        let end = self.at;
        self.left();
        self.text.drain(self.at..end);
        self.align();
    }
    pub fn delete(&mut self) {
        let start = self.at;
        self.right();
        self.text.drain(start..self.at);
        self.at = start;
        self.align();
    }
    pub fn home(&mut self) {
        self.at = self.text[..self.at].rfind('\n').map_or(0, |i| i + 1);
    }
    pub fn end(&mut self) {
        self.at += self.text[self.at..]
            .find('\n')
            .unwrap_or(self.text.len() - self.at);
    }
    pub fn erase_word(&mut self) {
        let before = &self.text[..self.at];
        let start = before
            .trim_end()
            .rfind(char::is_whitespace)
            .map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8());
        self.text.drain(start..self.at);
        self.at = start;
    }
    pub fn rows(&self, width: usize) -> (Vec<String>, usize, usize) {
        let mut lines = vec![];
        let mut line = String::new();
        let mut x = 0;
        let mut cursor = (0, 0);
        for (i, g) in self.text.grapheme_indices(true) {
            let w = g.width();
            if x + w > width && x > 0 && g != "\n" {
                lines.push(std::mem::take(&mut line));
                x = 0;
            }
            if i == self.at {
                cursor = (lines.len(), x);
            }
            if g == "\n" {
                lines.push(std::mem::take(&mut line));
                x = 0;
            } else {
                line.push_str(g);
                x += w;
            }
        }
        if x >= width && self.at == self.text.len() {
            lines.push(std::mem::take(&mut line));
            x = 0;
        }
        if self.at == self.text.len() {
            cursor = (lines.len(), x);
        }
        lines.push(line);
        (lines, cursor.0, cursor.1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_edit() {
        let mut ed = Editor::default();
        ed.insert("📎a\u{301}界");
        assert_eq!(ed.rows(3), (vec!["📎a\u{301}".into(), "界".into()], 1, 2));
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
    }
    #[test]
    fn history_restores_draft() {
        let mut ed = Editor::default();
        ed.insert("one");
        ed.submit();
        ed.insert("two");
        ed.recall(true);
        assert_eq!(ed.text, "one");
        ed.recall(false);
        assert_eq!(ed.text, "two");
    }
}
