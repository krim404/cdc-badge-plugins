//! \file
//! \brief Scrollback of filtered terminal output as lines of characters, with
//! a cursor column on the last line.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

/// Lines kept; older ones are dropped.
pub const MAX_LINES: usize = 200;

const TAB_STOP: usize = 8;
const REPLACEMENT: char = '?';
const MAX_UTF8_LEN: usize = 4;

/// \brief Line buffer fed with `AnsiFilter` output.
pub struct Screen {
    lines: VecDeque<Vec<char>>,
    cols: usize,
    cursor: usize,
    scroll: usize,
    utf8: Vec<u8>,
    dirty: bool,
}

impl Screen {
    /// \brief Empty screen that wraps at `cols` characters (at least 1).
    pub fn new(cols: usize) -> Self {
        let mut lines = VecDeque::new();
        lines.push_back(Vec::new());
        Self {
            lines,
            cols: cols.max(1),
            cursor: 0,
            scroll: 0,
            utf8: Vec::new(),
            dirty: false,
        }
    }

    /// \brief Applies filtered output: text, `\r`, `\n`, `\b`, `\t`.
    pub fn write(&mut self, filtered: &[u8]) {
        if filtered.is_empty() {
            return;
        }
        self.scroll = 0;
        self.dirty = true;
        for &b in filtered {
            self.byte(b);
        }
    }

    /// \brief Writes `text`, breaking the line at a space where the next word
    /// would cross the right edge; a longer word wraps as in `write`.
    pub fn write_words(&mut self, text: &str) {
        for (i, word) in text.split(' ').enumerate() {
            if i > 0 {
                let fits = self.cursor + 1 + word.chars().count() <= self.cols;
                self.write(if fits { b" " } else { b"\r\n" });
            }
            self.write(word.as_bytes());
        }
    }

    fn byte(&mut self, b: u8) {
        if b >= 0x80 || !self.utf8.is_empty() {
            self.utf8_byte(b);
        } else {
            self.ascii(b);
        }
    }

    fn ascii(&mut self, b: u8) {
        match b {
            b'\n' => self.new_line(),
            b'\r' => self.cursor = 0,
            0x08 => self.cursor = self.cursor.saturating_sub(1),
            b'\t' => {
                let stop = ((self.cursor / TAB_STOP + 1) * TAB_STOP).min(self.cols);
                while self.cursor < stop {
                    self.put(' ');
                }
            }
            _ => self.put(b as char),
        }
    }

    fn utf8_byte(&mut self, b: u8) {
        let continuation = b & 0xC0 == 0x80;
        if !self.utf8.is_empty() && !continuation {
            self.utf8.clear();
            self.put(REPLACEMENT);
            self.byte(b);
            return;
        }
        self.utf8.push(b);
        let want = match self.utf8[0] {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 0,
        };
        if want == 0 || self.utf8.len() > MAX_UTF8_LEN {
            self.utf8.clear();
            self.put(REPLACEMENT);
        } else if self.utf8.len() == want {
            let c = core::str::from_utf8(&self.utf8)
                .ok()
                .and_then(|t| t.chars().next())
                .unwrap_or(REPLACEMENT);
            self.utf8.clear();
            self.put(c);
        }
    }

    fn put(&mut self, c: char) {
        if self.cursor >= self.cols {
            self.new_line();
        }
        let line = self.lines.back_mut().expect("screen keeps one line");
        if self.cursor < line.len() {
            line[self.cursor] = c;
        } else {
            line.push(c);
        }
        self.cursor += 1;
    }

    fn new_line(&mut self) {
        self.lines.push_back(Vec::new());
        if self.lines.len() > MAX_LINES {
            self.lines.pop_front();
        }
        self.cursor = 0;
    }

    /// \brief The `rows` lines ending `scroll` lines above the newest one.
    pub fn visible(&self, rows: usize) -> Vec<String> {
        let end = self.lines.len() - self.scroll;
        let start = end.saturating_sub(rows);
        self.lines
            .range(start..end)
            .map(|l| l.iter().collect())
            .collect()
    }

    /// \brief Moves the view up (positive) or down (negative), clamped; 0 is
    /// the newest output.
    pub fn scroll_by(&mut self, delta: isize) {
        let max = self.lines.len() - 1;
        let next = (self.scroll as isize + delta).clamp(0, max as isize) as usize;
        if next != self.scroll {
            self.scroll = next;
            self.dirty = true;
        }
    }

    /// \brief Whether the screen changed since the last call.
    pub fn take_dirty(&mut self) -> bool {
        core::mem::take(&mut self.dirty)
    }

    #[cfg(test)]
    fn line_count(&self) -> usize {
        self.lines.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec;

    #[test]
    fn cr_overwrites() {
        let mut s = Screen::new(10);
        s.write(b"abc\rX");
        assert_eq!(s.visible(1), vec!["Xbc"]);
    }

    #[test]
    fn backspace_then_space() {
        let mut s = Screen::new(10);
        s.write(b"ab\x08 ");
        assert_eq!(s.visible(1), vec!["a "]);
    }

    #[test]
    fn newline_starts_line() {
        let mut s = Screen::new(10);
        s.write(b"a\r\nb");
        assert_eq!(s.visible(2), vec!["a", "b"]);
    }

    #[test]
    fn tab_to_next_stop() {
        let mut s = Screen::new(20);
        s.write(b"ab\tc");
        assert_eq!(s.visible(1), vec!["ab      c"]);
    }

    #[test]
    fn wraps_at_cols() {
        let mut s = Screen::new(3);
        s.write(b"abcdef");
        assert_eq!(s.visible(2), vec!["abc", "def"]);
    }

    #[test]
    fn words_wrap_at_spaces() {
        let mut s = Screen::new(12);
        s.write_words("[Verbindung fehlgeschlagen: Server]");
        assert_eq!(s.visible(4), vec!["[Verbindung", "fehlgeschlag", "en: Server]"]);
        let mut s = Screen::new(10);
        s.write(b"ab");
        s.write_words("cd efgh ijk");
        assert_eq!(s.visible(2), vec!["abcd efgh", "ijk"]);
    }

    #[test]
    fn bounded_lines() {
        let mut s = Screen::new(10);
        for i in 0..100_000 {
            s.write(format!("{i}\n").as_bytes());
        }
        assert!(s.line_count() <= MAX_LINES);
    }

    #[test]
    fn utf8_split_across_writes() {
        let mut s = Screen::new(10);
        let b = "ä".as_bytes();
        s.write(&b[..1]);
        s.write(&b[1..]);
        assert_eq!(s.visible(1), vec!["ä"]);
    }

    #[test]
    fn invalid_utf8_becomes_question_mark() {
        let mut s = Screen::new(10);
        s.write(b"a\xffb");
        assert_eq!(s.visible(1), vec!["a?b"]);
    }

    #[test]
    fn scroll_clamps() {
        let mut s = Screen::new(10);
        s.write(b"1\n2\n3");
        s.scroll_by(5);
        assert_eq!(s.visible(1), vec!["1"]);
        s.scroll_by(-9);
        assert_eq!(s.visible(1), vec!["3"]);
    }

    #[test]
    fn new_output_resets_scroll() {
        let mut s = Screen::new(10);
        s.write(b"1\n2\n3");
        s.scroll_by(2);
        s.write(b"4");
        assert_eq!(s.visible(1), vec!["34"]);
    }

    #[test]
    fn dirty_after_write_only() {
        let mut s = Screen::new(10);
        s.write(b"x");
        assert!(s.take_dirty());
        assert!(!s.take_dirty());
    }
}
