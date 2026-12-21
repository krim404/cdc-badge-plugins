//! \file
//! \brief Command line grammar (`PLUGIN CMD llm_chat ...`) and its reply
//! lines.

use crate::chat::{truncate_bytes, Chat, Line, Role};
use crate::config::{self, Config, MAX_TOKENS_LIMIT, MAX_TOKENS_UNSET, TEMP_UNSET, TEMP_X10_LIMIT};
use crate::index::Index;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// \brief Prefix of every reply line.
pub const PREFIX: &str = "LC";
/// \brief Bytes of message text in one reply line.
const TEXT_CHUNK: usize = 180;
/// \brief Bytes kept free for the closing `LC MORE`/`LC END` line.
const CLOSING_RESERVE: usize = 32;
/// \brief Argument that clears a setting or removes the key.
const CLEAR: &str = "-";
const DEFAULT: &str = "default";
const NEW: &str = "new";
const NONE_SHOWN: &str = "-";

/// \brief A setting `set` changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Endpoint,
    Model,
    System,
    MaxTokens,
    Temp,
}

/// \brief One parsed command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentCmd {
    Config,
    Set(Field, String),
    /// `None` removes the key.
    Key(Option<String>),
    List,
    /// Chat id and first line of the page.
    Show(u32, usize),
    /// Chat id (`None`: new chat) and the question.
    Ask(Option<u32>, String),
    Clear(u32),
    Delete(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentError {
    Unknown,
    Args,
    Range,
    Endpoint,
}

impl AgentError {
    pub fn reason(self) -> &'static str {
        match self {
            AgentError::Unknown => "unknown command",
            AgentError::Args => "bad arguments",
            AgentError::Range => "out of range",
            AgentError::Endpoint => "endpoint must be an http:// or https:// url",
        }
    }
}

/// \brief First word and the trimmed rest.
fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim();
    match s.split_once(char::is_whitespace) {
        Some((w, rest)) => (w, rest.trim()),
        None => (s, ""),
    }
}

fn chat_id(s: &str) -> Result<u32, AgentError> {
    s.parse().ok().filter(|&id| id > 0).ok_or(AgentError::Args)
}

/// \brief Parse `config`, `set <field> <value>`, `key <key|->`, `list`,
///        `show <id> [offset]`, `ask <id|new> <text>`, `clear <id>` or
///        `delete <id>`. Text arguments keep their inner spaces.
pub fn parse(line: &str) -> Result<AgentCmd, AgentError> {
    let (verb, rest) = split_word(line);
    let no_args = |c: AgentCmd| {
        if rest.is_empty() {
            Ok(c)
        } else {
            Err(AgentError::Args)
        }
    };
    match verb {
        "config" => no_args(AgentCmd::Config),
        "list" => no_args(AgentCmd::List),
        "set" => {
            let (name, value) = split_word(rest);
            let field = match name {
                "endpoint" => Field::Endpoint,
                "model" => Field::Model,
                "system" => Field::System,
                "max_tokens" => Field::MaxTokens,
                "temp" => Field::Temp,
                _ => return Err(AgentError::Args),
            };
            if value.is_empty() {
                return Err(AgentError::Args);
            }
            Ok(AgentCmd::Set(field, value.into()))
        }
        "key" => match rest {
            "" => Err(AgentError::Args),
            CLEAR => Ok(AgentCmd::Key(None)),
            k if k.contains(char::is_whitespace) => Err(AgentError::Args),
            k => Ok(AgentCmd::Key(Some(k.into()))),
        },
        "show" => {
            let (id, offset) = split_word(rest);
            let offset = match offset {
                "" => 0,
                n => n.parse().map_err(|_| AgentError::Args)?,
            };
            Ok(AgentCmd::Show(chat_id(id)?, offset))
        }
        "ask" => {
            let (target, text) = split_word(rest);
            let id = if target == NEW {
                None
            } else {
                Some(chat_id(target)?)
            };
            if text.is_empty() {
                return Err(AgentError::Args);
            }
            Ok(AgentCmd::Ask(id, text.into()))
        }
        "clear" => chat_id(rest).map(AgentCmd::Clear),
        "delete" => chat_id(rest).map(AgentCmd::Delete),
        _ => Err(AgentError::Unknown),
    }
}

/// \brief Apply `set <field> <value>`; `-` clears a text field, `-` or
///        `default` leaves a number to the server.
pub fn apply_set(cfg: &mut Config, field: Field, value: &str) -> Result<(), AgentError> {
    let clear = value == CLEAR;
    let unset = clear || value == DEFAULT;
    match field {
        Field::Endpoint if clear => cfg.endpoint.clear(),
        Field::Endpoint => {
            cfg.endpoint = config::normalize_endpoint(value).ok_or(AgentError::Endpoint)?
        }
        Field::Model if clear => cfg.model.clear(),
        Field::Model => cfg.model = value.into(),
        Field::System if clear => cfg.system.clear(),
        Field::System => cfg.system = value.into(),
        Field::MaxTokens if unset => cfg.max_tokens = MAX_TOKENS_UNSET,
        Field::MaxTokens => {
            let n: u32 = value.parse().map_err(|_| AgentError::Args)?;
            if n > MAX_TOKENS_LIMIT {
                return Err(AgentError::Range);
            }
            cfg.max_tokens = n;
        }
        Field::Temp if unset => cfg.temp_x10 = TEMP_UNSET,
        Field::Temp => {
            let t: f32 = value.parse().map_err(|_| AgentError::Args)?;
            let x10 = t * 10.0;
            if !(0.0..=TEMP_X10_LIMIT as f32).contains(&x10) {
                return Err(AgentError::Range);
            }
            cfg.temp_x10 = (x10 + 0.5) as i32;
        }
    }
    Ok(())
}

fn or_none(v: &str) -> &str {
    if v.is_empty() {
        NONE_SHOWN
    } else {
        v
    }
}

/// \brief `config` reply: one `LC <name> <value>` line per setting. The key
///        shows only as `set` or `-`.
pub fn config_lines(cfg: &Config, key_set: bool) -> Vec<String> {
    let max_tokens = match cfg.max_tokens() {
        Some(n) => n.to_string(),
        None => DEFAULT.into(),
    };
    let temp = if cfg.temp_x10 == TEMP_UNSET {
        DEFAULT.into()
    } else {
        format!("{}.{}", cfg.temp_x10 / 10, cfg.temp_x10 % 10)
    };
    alloc::vec![
        format!("{PREFIX} endpoint {}", or_none(&cfg.endpoint)),
        format!("{PREFIX} model {}", or_none(&cfg.model)),
        format!("{PREFIX} system {}", or_none(&cfg.system)),
        format!("{PREFIX} max_tokens {max_tokens}"),
        format!("{PREFIX} temp {temp}"),
        format!("{PREFIX} key {}", if key_set { "set" } else { NONE_SHOWN }),
    ]
}

/// \brief `list` reply: `LC <id> <title>` per chat, newest first, then
///        `LC END <count>`.
pub fn list_lines(idx: &Index) -> Vec<String> {
    let mut out: Vec<String> = idx
        .chats
        .iter()
        .map(|e| format!("{PREFIX} {} {}", e.id, or_none(&e.title)))
        .collect();
    out.push(format!("{PREFIX} END {}", idx.chats.len()));
    out
}

/// \brief The chat as reply lines `LC <msg> user|ai <text>`: one per text
///        line, long lines split into chunks of at most 180 bytes.
pub fn chat_lines(chat: &Chat) -> Vec<Line> {
    let mut out = Vec::new();
    for (i, m) in chat.msgs.iter().enumerate() {
        let role = if m.role == Role::User { "user" } else { "ai" };
        for text_line in m.content.split('\n') {
            let mut rest = text_line;
            loop {
                let chunk = truncate_bytes(rest, TEXT_CHUNK);
                out.push(Line {
                    msg: i,
                    text: format!("{PREFIX} {i} {role} {chunk}"),
                });
                rest = &rest[chunk.len()..];
                if rest.is_empty() {
                    break;
                }
            }
        }
    }
    out
}

/// \brief Index of the first line of message `msg`; `lines.len()` when it
///        has none.
pub fn first_line_of(lines: &[Line], msg: usize) -> usize {
    lines
        .iter()
        .position(|l| l.msg == msg)
        .unwrap_or(lines.len())
}

/// \brief Lines from `offset` that fit `budget` reply bytes, closed by
///        `LC MORE <next offset>` or `LC END <total lines>`.
pub fn page(lines: &[Line], offset: usize, budget: usize) -> Vec<String> {
    let budget = budget.saturating_sub(CLOSING_RESERVE);
    let mut out = Vec::new();
    let mut used = 0;
    let mut i = offset.min(lines.len());
    while let Some(l) = lines.get(i) {
        if used + l.text.len() + 1 > budget {
            break;
        }
        used += l.text.len() + 1;
        out.push(l.text.clone());
        i += 1;
    }
    out.push(if i < lines.len() {
        format!("{PREFIX} MORE {i}")
    } else {
        format!("{PREFIX} END {}", lines.len())
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn parses_commands() {
        assert_eq!(parse(" config "), Ok(AgentCmd::Config));
        assert_eq!(parse("list"), Ok(AgentCmd::List));
        assert_eq!(
            parse("set system  Answer in  German. "),
            Ok(AgentCmd::Set(Field::System, "Answer in  German.".into()))
        );
        assert_eq!(
            parse("set max_tokens 256"),
            Ok(AgentCmd::Set(Field::MaxTokens, "256".into()))
        );
        assert_eq!(
            parse("key sk-abc"),
            Ok(AgentCmd::Key(Some("sk-abc".into())))
        );
        assert_eq!(parse("key -"), Ok(AgentCmd::Key(None)));
        assert_eq!(parse("show 3"), Ok(AgentCmd::Show(3, 0)));
        assert_eq!(parse("show 3 12"), Ok(AgentCmd::Show(3, 12)));
        assert_eq!(
            parse("ask new What is  2+2?"),
            Ok(AgentCmd::Ask(None, "What is  2+2?".into()))
        );
        assert_eq!(
            parse("ask 4 more"),
            Ok(AgentCmd::Ask(Some(4), "more".into()))
        );
        assert_eq!(parse("clear 2"), Ok(AgentCmd::Clear(2)));
        assert_eq!(parse("delete 2"), Ok(AgentCmd::Delete(2)));
    }

    #[test]
    fn rejects_bad_commands() {
        assert_eq!(parse(""), Err(AgentError::Unknown));
        assert_eq!(parse("hello"), Err(AgentError::Unknown));
        assert_eq!(parse("config x"), Err(AgentError::Args));
        assert_eq!(parse("set colour red"), Err(AgentError::Args));
        assert_eq!(parse("set model"), Err(AgentError::Args));
        assert_eq!(parse("key"), Err(AgentError::Args));
        assert_eq!(parse("key a b"), Err(AgentError::Args));
        assert_eq!(parse("show x"), Err(AgentError::Args));
        assert_eq!(parse("show 0"), Err(AgentError::Args));
        assert_eq!(parse("show 1 x"), Err(AgentError::Args));
        assert_eq!(parse("ask new"), Err(AgentError::Args));
        assert_eq!(parse("ask x hi"), Err(AgentError::Args));
        assert_eq!(parse("clear"), Err(AgentError::Args));
        assert_eq!(parse("delete -1"), Err(AgentError::Args));
    }

    #[test]
    fn applies_settings() {
        let mut c = Config::default();
        apply_set(&mut c, Field::Endpoint, "https://h/v1/").unwrap();
        assert_eq!(c.endpoint, "https://h/v1");
        assert_eq!(
            apply_set(&mut c, Field::Endpoint, "h/v1"),
            Err(AgentError::Endpoint)
        );
        apply_set(&mut c, Field::Model, "gpt-x").unwrap();
        apply_set(&mut c, Field::System, "Be brief.").unwrap();
        apply_set(&mut c, Field::MaxTokens, "4096").unwrap();
        assert_eq!(c.max_tokens, 4096);
        assert_eq!(
            apply_set(&mut c, Field::MaxTokens, "4097"),
            Err(AgentError::Range)
        );
        apply_set(&mut c, Field::MaxTokens, "default").unwrap();
        assert_eq!(c.max_tokens(), None);
        apply_set(&mut c, Field::Temp, "0.7").unwrap();
        assert_eq!(c.temp_x10, 7);
        apply_set(&mut c, Field::Temp, "2").unwrap();
        assert_eq!(c.temp_x10, 20);
        assert_eq!(
            apply_set(&mut c, Field::Temp, "2.1"),
            Err(AgentError::Range)
        );
        assert_eq!(
            apply_set(&mut c, Field::Temp, "-0.1"),
            Err(AgentError::Range)
        );
        assert_eq!(
            apply_set(&mut c, Field::Temp, "warm"),
            Err(AgentError::Args)
        );
        apply_set(&mut c, Field::Temp, "-").unwrap();
        assert_eq!(c.temp_x10, TEMP_UNSET);
        apply_set(&mut c, Field::System, "-").unwrap();
        apply_set(&mut c, Field::Endpoint, "-").unwrap();
        assert!(c.system.is_empty() && c.endpoint.is_empty());
    }

    #[test]
    fn config_reply_hides_key() {
        let c = Config {
            model: "m".into(),
            system: String::new(),
            temp_x10: 7,
            ..Config::default()
        };
        assert_eq!(
            config_lines(&c, true),
            vec![
                "LC endpoint -",
                "LC model m",
                "LC system -",
                "LC max_tokens 512",
                "LC temp 0.7",
                "LC key set",
            ]
        );
        assert_eq!(config_lines(&c, false)[5], "LC key -");
    }

    #[test]
    fn list_reply() {
        let mut idx = Index::default();
        idx.add("first");
        idx.add("");
        assert_eq!(list_lines(&idx), vec!["LC 2 -", "LC 1 first", "LC END 2"]);
    }

    #[test]
    fn chat_reply_lines_and_paging() {
        let mut chat = Chat::default();
        chat.push_user("q");
        chat.push_assistant(format!("a\n{}", "x".repeat(200)));
        let lines = chat_lines(&chat);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts[0], "LC 0 user q");
        assert_eq!(texts[1], "LC 1 ai a");
        assert_eq!(texts[2], format!("LC 1 ai {}", "x".repeat(TEXT_CHUNK)));
        assert_eq!(texts[3], format!("LC 1 ai {}", "x".repeat(20)));
        assert_eq!(first_line_of(&lines, 1), 1);
        assert_eq!(first_line_of(&lines, 5), lines.len());

        assert_eq!(page(&lines, 0, 4096).last().unwrap(), "LC END 4");
        let small = page(&lines, 0, CLOSING_RESERVE + 30);
        assert_eq!(small, vec!["LC 0 user q", "LC 1 ai a", "LC MORE 2"]);
        assert_eq!(page(&lines, 9, 4096), vec!["LC END 4"]);
    }

    #[test]
    fn chunks_keep_utf8() {
        let mut chat = Chat::default();
        chat.push_user(&"ä".repeat(100));
        let lines = chat_lines(&chat);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.text.len() <= TEXT_CHUNK + 12));
    }
}
