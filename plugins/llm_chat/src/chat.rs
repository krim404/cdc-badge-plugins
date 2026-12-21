//! \file
//! \brief Chat transcript: messages, title, size budget and display layout.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

/// \brief Characters of the first question that become the chat title.
pub const TITLE_CHARS: usize = 24;

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";

/// \brief Author of a message, serialized as the OpenAI role name.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

/// \brief One message of a chat.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    pub role: Role,
    pub content: String,
}

/// \brief A chat as stored in its file: title and messages, oldest first.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Chat {
    pub title: String,
    pub msgs: Vec<Msg>,
}

impl Chat {
    /// \brief Parse a chat file; `None` for anything that is not a chat.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }

    /// \brief Serialize the chat, dropping the oldest messages until it fits
    ///        `budget` bytes. The kept history never starts with an answer.
    ///        A single message larger than `budget` is kept whole.
    pub fn encode_within(&mut self, budget: usize) -> Vec<u8> {
        loop {
            let bytes = serde_json::to_vec(self).expect("chat serializes");
            if bytes.len() <= budget || self.msgs.len() <= 1 {
                return bytes;
            }
            self.msgs.remove(0);
            while self.msgs.len() > 1 && self.msgs[0].role == Role::Assistant {
                self.msgs.remove(0);
            }
        }
    }

    /// \brief Append a question; the first question of a chat names it.
    pub fn push_user(&mut self, text: &str) {
        if self.title.is_empty() {
            self.title = title_from(text);
        }
        self.msgs.push(Msg {
            role: Role::User,
            content: text.to_string(),
        });
    }

    /// \brief Append an answer.
    pub fn push_assistant(&mut self, text: String) {
        self.msgs.push(Msg {
            role: Role::Assistant,
            content: text,
        });
    }

    /// \brief Whether the newest message is a question without an answer.
    pub fn ends_with_question(&self) -> bool {
        self.msgs.last().is_some_and(|m| m.role == Role::User)
    }

    /// \brief Remove the newest message if it is an answer.
    pub fn drop_last_answer(&mut self) {
        if self.msgs.last().is_some_and(|m| m.role == Role::Assistant) {
            self.msgs.pop();
        }
    }

    /// \brief The newest question.
    pub fn last_question(&self) -> Option<&str> {
        self.msgs
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.content.as_str())
    }

    /// \brief Remove the newest question and everything after it. Without a
    ///        question left the title goes too, so the next question names
    ///        the chat.
    pub fn take_last_question(&mut self) {
        if let Some(i) = self.msgs.iter().rposition(|m| m.role == Role::User) {
            self.msgs.truncate(i);
        }
        if !self.msgs.iter().any(|m| m.role == Role::User) {
            self.title.clear();
        }
    }

    /// \brief Remove all messages and the title.
    pub fn clear(&mut self) {
        self.title.clear();
        self.msgs.clear();
    }
}

/// \brief Chat title from a question: its first line, at most
///        [`TITLE_CHARS`] characters.
pub fn title_from(text: &str) -> String {
    text.trim()
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .map(printable)
        .take(TITLE_CHARS)
        .collect()
}

/// \brief Remove `<think>` blocks of reasoning models. An unclosed block
///        runs to the end. When nothing else is left, the trimmed original
///        is returned.
pub fn strip_think(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(THINK_OPEN) {
        out.push_str(&rest[..start]);
        rest = match rest[start..].find(THINK_CLOSE) {
            Some(end) => &rest[start + end + THINK_CLOSE.len()..],
            None => "",
        };
    }
    out.push_str(rest);
    let kept = out.trim();
    if kept.is_empty() {
        text.trim().to_string()
    } else {
        kept.to_string()
    }
}

/// \brief The longest prefix of `s` that fits `max` bytes, cut at a
///        character boundary.
pub fn truncate_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// \brief One display line and the index of the message it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub msg: usize,
    pub text: String,
}

/// \brief Wrap the messages into display lines of at most `cols`
///        characters, each prefixed with its author label and followed by
///        an empty line except the last.
pub fn layout(msgs: &[Msg], cols: usize, you: &str, ai: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut wrapped = Vec::new();
    for (i, m) in msgs.iter().enumerate() {
        if i > 0 {
            lines.push(Line {
                msg: i - 1,
                text: String::new(),
            });
        }
        let label = if m.role == Role::User { you } else { ai };
        wrapped.clear();
        wrap(
            &alloc::format!("{label}: {}", m.content),
            cols,
            &mut wrapped,
        );
        lines.extend(wrapped.drain(..).map(|text| Line { msg: i, text }));
    }
    lines
}

/// \brief A chat with its display lines, wrapped again only after a change
///        through [`Wrapped::chat_mut`] or for another width.
#[derive(Default)]
pub struct Wrapped {
    chat: Chat,
    cols: usize,
    lines: Option<Vec<Line>>,
}

impl Wrapped {
    pub fn new(chat: Chat) -> Self {
        Self {
            chat,
            cols: 0,
            lines: None,
        }
    }

    pub fn chat(&self) -> &Chat {
        &self.chat
    }

    /// \brief The chat for a change; drops the display lines.
    pub fn chat_mut(&mut self) -> &mut Chat {
        self.lines = None;
        &mut self.chat
    }

    /// \brief The chat and its [`layout`] for `cols` columns.
    pub fn lines(&mut self, cols: usize, you: &str, ai: &str) -> (&Chat, &[Line]) {
        if self.cols != cols {
            self.lines = None;
        }
        self.cols = cols;
        let lines = self
            .lines
            .get_or_insert_with(|| layout(&self.chat.msgs, cols, you, ai));
        (&self.chat, lines)
    }
}

/// \brief The answer to show for a view scrolled `scroll` lines up from the
///        newest: the newest answer at or above the bottom visible line.
pub fn answer_near<'a>(msgs: &'a [Msg], lines: &[Line], scroll: usize) -> Option<&'a str> {
    let upto = lines
        .len()
        .checked_sub(scroll + 1)
        .and_then(|i| lines.get(i))
        .map_or(msgs.len(), |l| (l.msg + 1).min(msgs.len()));
    msgs[..upto]
        .iter()
        .rev()
        .find(|m| m.role == Role::Assistant)
        .map(|m| m.content.as_str())
}

/// \brief Word-wrap `text` into lines of at most `cols` characters; words
///        longer than a line are split. Control characters become spaces.
fn wrap(text: &str, cols: usize, out: &mut Vec<String>) {
    let cols = cols.max(1);
    for para in text.split('\n') {
        let mut line = String::new();
        let mut len = 0;
        for word in para.split(' ') {
            let word_len = word.chars().count();
            if len > 0 && len + 1 + word_len > cols {
                out.push(core::mem::take(&mut line));
                len = 0;
            }
            if len > 0 {
                line.push(' ');
                len += 1;
            }
            for c in word.chars() {
                if len == cols {
                    out.push(core::mem::take(&mut line));
                    len = 0;
                }
                line.push(printable(c));
                len += 1;
            }
        }
        out.push(line);
    }
}

fn printable(c: char) -> char {
    if c.is_control() {
        ' '
    } else {
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn texts(lines: &[Line]) -> Vec<&str> {
        lines.iter().map(|l| l.text.as_str()).collect()
    }

    fn qa() -> Chat {
        let mut c = Chat::default();
        c.push_user("first question");
        c.push_assistant("first answer".into());
        c.push_user("second question");
        c.push_assistant("second answer".into());
        c
    }

    #[test]
    fn first_question_names_chat() {
        let mut c = Chat::default();
        c.push_user("  What is the capital of France?\nmore");
        c.push_user("other");
        assert_eq!(c.title, "What is the capital of F");
        assert_eq!(c.title.chars().count(), TITLE_CHARS);
    }

    #[test]
    fn round_trip_and_bad_file() {
        let mut c = qa();
        let bytes = c.encode_within(usize::MAX);
        assert_eq!(Chat::decode(&bytes), Some(qa()));
        assert_eq!(Chat::decode(b"{\"msgs\":[{\"role\":\"bot\"}]}"), None);
        assert_eq!(Chat::decode(b"{}"), Some(Chat::default()));
    }

    #[test]
    fn role_names_match_openai() {
        let json = serde_json::to_string(&qa().msgs[1]).unwrap();
        assert_eq!(json, r#"{"role":"assistant","content":"first answer"}"#);
    }

    #[test]
    fn budget_drops_oldest_and_never_starts_with_answer() {
        let mut c = qa();
        let full = c.clone().encode_within(usize::MAX).len();
        let bytes = c.encode_within(full - 1);
        assert!(bytes.len() < full);
        assert_eq!(c.msgs[0].role, Role::User);
        assert_eq!(c.msgs[0].content, "second question");
        assert_eq!(c.msgs.len(), 2);
    }

    #[test]
    fn budget_keeps_single_oversized_message() {
        let mut c = Chat::default();
        c.push_user("a long question");
        let bytes = c.encode_within(4);
        assert!(bytes.len() > 4);
        assert_eq!(c.msgs.len(), 1);
    }

    #[test]
    fn regenerate_and_edit_helpers() {
        let mut c = qa();
        assert!(!c.ends_with_question());
        c.drop_last_answer();
        assert!(c.ends_with_question());
        c.drop_last_answer();
        assert_eq!(c.msgs.len(), 3);
        assert_eq!(c.last_question(), Some("second question"));

        let mut c = qa();
        c.take_last_question();
        assert_eq!(c.msgs.len(), 2);
        assert_eq!(c.last_question(), Some("first question"));

        c.clear();
        assert!(c.msgs.is_empty() && c.title.is_empty());
        assert_eq!(c.last_question(), None);
    }

    #[test]
    fn editing_first_question_renames_chat() {
        let mut c = qa();
        c.take_last_question();
        assert_eq!(c.title, "first question");
        c.take_last_question();
        assert!(c.msgs.is_empty() && c.title.is_empty());
        c.push_user("edited question");
        assert_eq!(c.title, "edited question");
    }

    #[test]
    fn wrapped_rebuilds_only_on_change() {
        let mut w = Wrapped::new(qa());
        let first = w.lines(80, "You", "AI").1.as_ptr();
        assert_eq!(w.lines(80, "You", "AI").1.as_ptr(), first);
        assert_eq!(w.lines(80, "You", "AI").1.len(), 7);

        w.chat_mut().push_user("third");
        let (chat, lines) = w.lines(80, "You", "AI");
        assert_eq!(chat.msgs.len(), 5);
        assert_eq!(lines.last().map(|l| l.text.as_str()), Some("You: third"));

        let wide = w.lines(80, "You", "AI").1.len();
        assert!(w.lines(8, "You", "AI").1.len() > wide);
    }

    #[test]
    fn strips_think_blocks() {
        assert_eq!(strip_think("<think>hmm</think>\n\nHello"), "Hello");
        assert_eq!(strip_think("a<think>x</think>b<think>y</think>c"), "abc");
        assert_eq!(strip_think("Answer<think>cut off"), "Answer");
        assert_eq!(strip_think("<think>only thoughts"), "<think>only thoughts");
        assert_eq!(strip_think("  plain  "), "plain");
    }

    #[test]
    fn truncates_at_char_boundary() {
        assert_eq!(truncate_bytes("abc", 5), "abc");
        assert_eq!(truncate_bytes("aäb", 2), "a");
        assert_eq!(truncate_bytes("aäb", 3), "aä");
    }

    #[test]
    fn wraps_words_and_splits_long_ones() {
        let mut out = Vec::new();
        wrap("hello world foo\nabcdefghij\tx", 8, &mut out);
        assert_eq!(out, vec!["hello", "world", "foo", "abcdefgh", "ij x"]);
        out.clear();
        wrap("", 8, &mut out);
        assert_eq!(out, vec![""]);
    }

    #[test]
    fn layout_labels_and_maps_lines() {
        let c = qa();
        let lines = layout(&c.msgs[..2], 12, "You", "AI");
        assert_eq!(
            texts(&lines),
            vec!["You: first", "question", "", "AI: first", "answer"]
        );
        let owners: Vec<usize> = lines.iter().map(|l| l.msg).collect();
        assert_eq!(owners, vec![0, 0, 0, 1, 1]);
    }

    #[test]
    fn answer_near_follows_scroll() {
        let c = qa();
        let lines = layout(&c.msgs, 80, "You", "AI");
        assert_eq!(answer_near(&c.msgs, &lines, 0), Some("second answer"));
        // Bottom line is the second question: the answer above it.
        assert_eq!(answer_near(&c.msgs, &lines, 2), Some("first answer"));
        assert_eq!(answer_near(&c.msgs, &lines, 6), None);
        assert_eq!(answer_near(&[], &[], 0), None);
    }
}
