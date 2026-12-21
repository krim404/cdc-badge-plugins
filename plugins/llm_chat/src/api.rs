//! \file
//! \brief OpenAI-compatible chat completions API: request body and response
//! parsing.

use crate::chat::{strip_think, truncate_bytes, Msg, Role};
use crate::config::Config;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

pub const CHAT_PATH: &str = "chat/completions";
pub const MODELS_PATH: &str = "models";
/// \brief Most model ids offered for selection.
pub const MODELS_MAX: usize = 100;
/// \brief Bytes of a server error text kept in a [`Failure::reason`].
const ERROR_TEXT_MAX: usize = 160;

#[derive(Serialize)]
struct OutMsg<'a> {
    role: Role,
    content: &'a str,
}

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    messages: Vec<OutMsg<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    stream: bool,
}

#[derive(Deserialize)]
struct Completion {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: InMsg,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct InMsg {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct Models {
    data: Vec<ModelId>,
}

#[derive(Deserialize)]
struct ModelId {
    id: String,
}

/// \brief The text of a completion.
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    /// Content without `<think>` blocks; may be empty.
    pub text: String,
    /// The server stopped at the token limit.
    pub truncated: bool,
}

/// \brief Why a request gave no usable answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Timeout,
    Network,
    /// HTTP 401.
    KeyRejected,
    /// Any other non-2xx status, with the server's error text when it sent one.
    Status(i32, Option<String>),
    /// The body is not a completion.
    BadAnswer,
    /// The completion has no text.
    Empty,
    /// The completion has no text because the token limit was reached.
    Truncated,
}

impl Failure {
    /// \brief Fixed English reason for the command line.
    pub fn reason(&self) -> String {
        match self {
            Failure::Timeout => "timeout".into(),
            Failure::Network => "network error".into(),
            Failure::KeyRejected => "api key rejected".into(),
            Failure::Status(s, Some(m)) => {
                format!("http {s}: {}", truncate_bytes(m, ERROR_TEXT_MAX))
            }
            Failure::Status(s, None) => format!("http {s}"),
            Failure::BadAnswer => "bad answer".into(),
            Failure::Empty => "empty answer".into(),
            Failure::Truncated => "answer cut off by max_tokens".into(),
        }
    }
}

/// \brief Answer of a completion body, or why there is none.
pub fn answer_from(body: &str) -> Result<Answer, Failure> {
    let a = parse_answer(body).ok_or(Failure::BadAnswer)?;
    match (a.text.is_empty(), a.truncated) {
        (true, true) => Err(Failure::Truncated),
        (true, false) => Err(Failure::Empty),
        _ => Ok(a),
    }
}

/// \brief `base` joined with `path` by exactly one slash.
pub fn url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path)
}

/// \brief JSON body of a non-streaming chat completion: the system prompt
///        (when set), then the chat history.
pub fn request_body(cfg: &Config, history: &[Msg]) -> Vec<u8> {
    let system = (!cfg.system.is_empty()).then(|| OutMsg {
        role: Role::System,
        content: &cfg.system,
    });
    let messages = system
        .into_iter()
        .chain(history.iter().map(|m| OutMsg {
            role: m.role,
            content: &m.content,
        }))
        .collect();
    let body = Body {
        model: &cfg.model,
        messages,
        max_tokens: cfg.max_tokens(),
        temperature: cfg.temperature(),
        stream: false,
    };
    serde_json::to_vec(&body).expect("request serializes")
}

/// \brief The first choice of a completion response; `None` when the body
///        is not one.
pub fn parse_answer(body: &str) -> Option<Answer> {
    let choice = serde_json::from_str::<Completion>(body)
        .ok()?
        .choices
        .into_iter()
        .next()?;
    Some(Answer {
        text: strip_think(&choice.message.content.unwrap_or_default()),
        truncated: choice.finish_reason.as_deref() == Some("length"),
    })
}

/// \brief Error text of an error response: `error.message` or a plain
///        `error` string.
pub fn parse_error(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let e = v.get("error")?;
    e.get("message")
        .and_then(|m| m.as_str())
        .or_else(|| e.as_str())
        .filter(|m| !m.is_empty())
        .map(String::from)
}

/// \brief Model ids of a `/models` response, sorted, at most
///        [`MODELS_MAX`].
pub fn parse_models(body: &str) -> Option<Vec<String>> {
    let mut ids: Vec<String> = serde_json::from_str::<Models>(body)
        .ok()?
        .data
        .into_iter()
        .map(|m| m.id)
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    ids.truncate(MODELS_MAX);
    Some(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Chat;
    use crate::config::{MAX_TOKENS_UNSET, TEMP_UNSET};

    fn cfg() -> Config {
        Config {
            endpoint: "https://x/v1".into(),
            model: "gpt-x".into(),
            system: String::new(),
            max_tokens: 256,
            temp_x10: 7,
        }
    }

    fn json(bytes: &[u8]) -> serde_json::Value {
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn joins_urls() {
        assert_eq!(
            url("https://x/v1", CHAT_PATH),
            "https://x/v1/chat/completions"
        );
        assert_eq!(url("https://x/v1//", MODELS_PATH), "https://x/v1/models");
    }

    #[test]
    fn body_with_history_and_params() {
        let mut chat = Chat::default();
        chat.push_user("say \"hi\"\n");
        chat.push_assistant("hi".into());
        chat.push_user("again");
        let v = json(&request_body(&cfg(), &chat.msgs));
        assert_eq!(v["model"], "gpt-x");
        assert_eq!(v["stream"], false);
        assert_eq!(v["max_tokens"], 256);
        assert_eq!(v["temperature"].as_f64().unwrap() as f32, 0.7);
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["content"], "say \"hi\"\n");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[2]["content"], "again");
    }

    #[test]
    fn body_with_system_prompt_and_server_defaults() {
        let mut c = cfg();
        c.system = "Be brief.".into();
        c.max_tokens = MAX_TOKENS_UNSET;
        c.temp_x10 = TEMP_UNSET;
        let v = json(&request_body(&c, &[]));
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[0]["content"], "Be brief.");
        assert!(v.get("max_tokens").is_none());
        assert!(v.get("temperature").is_none());
    }

    #[test]
    fn parses_answers() {
        let body = r#"{"id":"x","choices":[{"index":0,"message":{"role":"assistant","content":"<think>hm</think>Paris."},"finish_reason":"stop"}],"usage":{}}"#;
        assert_eq!(
            parse_answer(body),
            Some(Answer {
                text: "Paris.".into(),
                truncated: false
            })
        );
        let cut = r#"{"choices":[{"message":{"content":null},"finish_reason":"length"}]}"#;
        assert_eq!(
            parse_answer(cut),
            Some(Answer {
                text: "".into(),
                truncated: true
            })
        );
        assert_eq!(parse_answer(r#"{"choices":[]}"#), None);
        assert_eq!(parse_answer("<html>"), None);
        assert_eq!(
            parse_answer(r#"{"choices":[{"message":{"content":"tr"#),
            None
        );
    }

    #[test]
    fn answer_or_failure() {
        let ok = r#"{"choices":[{"message":{"content":"hi"},"finish_reason":"length"}]}"#;
        assert_eq!(
            answer_from(ok),
            Ok(Answer {
                text: "hi".into(),
                truncated: true
            })
        );
        let cut = r#"{"choices":[{"message":{"content":""},"finish_reason":"length"}]}"#;
        assert_eq!(answer_from(cut), Err(Failure::Truncated));
        let empty = r#"{"choices":[{"message":{}}]}"#;
        assert_eq!(answer_from(empty), Err(Failure::Empty));
        assert_eq!(answer_from("x"), Err(Failure::BadAnswer));
    }

    #[test]
    fn failure_reasons() {
        assert_eq!(Failure::Status(404, None).reason(), "http 404");
        let long = "x".repeat(500);
        let r = Failure::Status(400, Some(long)).reason();
        assert_eq!(r.len(), "http 400: ".len() + ERROR_TEXT_MAX);
        assert_eq!(Failure::KeyRejected.reason(), "api key rejected");
    }

    #[test]
    fn parses_errors() {
        let openai = r#"{"error":{"message":"Incorrect API key","type":"invalid_request_error"}}"#;
        assert_eq!(parse_error(openai).as_deref(), Some("Incorrect API key"));
        assert_eq!(
            parse_error(r#"{"error":"model not found"}"#).as_deref(),
            Some("model not found")
        );
        assert_eq!(parse_error(r#"{"error":{}}"#), None);
        assert_eq!(parse_error(r#"{"detail":"x"}"#), None);
        assert_eq!(parse_error("Bad Gateway"), None);
    }

    #[test]
    fn parses_models() {
        let body = r#"{"object":"list","data":[{"id":"b","object":"model"},{"id":"a"},{"id":"b"},{"id":""}]}"#;
        assert_eq!(
            parse_models(body),
            Some(alloc::vec!["a".into(), "b".into()])
        );
        assert_eq!(parse_models(r#"{"data":[]}"#), Some(Vec::new()));
        assert_eq!(parse_models(r#"{"models":[]}"#), None);

        let many: Vec<String> = (0..MODELS_MAX + 5)
            .map(|n| format!("{{\"id\":\"m{n:03}\"}}"))
            .collect();
        let body = format!("{{\"data\":[{}]}}", many.join(","));
        let ids = parse_models(&body).unwrap();
        assert_eq!(ids.len(), MODELS_MAX);
        assert_eq!(ids[0], "m000");
    }
}
