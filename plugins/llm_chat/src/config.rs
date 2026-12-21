//! \file
//! \brief Plugin settings: endpoint, model, system prompt and sampling limits.

use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

/// \brief `max_tokens` of a fresh configuration.
pub const MAX_TOKENS_DEFAULT: u32 = 512;
/// \brief Largest `max_tokens` the settings offer.
pub const MAX_TOKENS_LIMIT: u32 = 4096;
/// \brief `max_tokens` value that leaves the field out of the request.
pub const MAX_TOKENS_UNSET: u32 = 0;
/// \brief `temp_x10` value that leaves `temperature` out of the request.
pub const TEMP_UNSET: i32 = -1;
/// \brief Largest `temp_x10` (temperature 2.0).
pub const TEMP_X10_LIMIT: i32 = 20;
/// \brief Largest temperature slider value; the slider runs from 0
///        (server default) over 1 (0.0) to this value (2.0).
pub const TEMP_SLIDER_MAX: i32 = TEMP_X10_LIMIT + 1;
/// \brief System prompt of a fresh configuration.
pub const SYSTEM_DEFAULT: &str = "You are a helpful assistant on a small e-paper badge. \
Answer briefly and to the point, in the language of the question. \
Use plain text or simple Markdown: no tables, images or emoji.";

/// \brief Settings stored as one JSON value. Missing fields take their
///        defaults.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    /// Base URL up to and including the API version, e.g. `https://api.openai.com/v1`.
    pub endpoint: String,
    pub model: String,
    /// Empty: no system message.
    pub system: String,
    /// [`MAX_TOKENS_UNSET`]: server default.
    pub max_tokens: u32,
    /// Temperature times ten; [`TEMP_UNSET`]: server default.
    pub temp_x10: i32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            model: String::new(),
            system: SYSTEM_DEFAULT.into(),
            max_tokens: MAX_TOKENS_DEFAULT,
            temp_x10: TEMP_UNSET,
        }
    }
}

impl Config {
    /// \brief Parse stored settings; unreadable data gives the defaults.
    pub fn decode(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("config serializes")
    }

    /// \brief Endpoint and model are set, so a chat request can be sent.
    pub fn is_ready(&self) -> bool {
        !self.endpoint.is_empty() && !self.model.is_empty()
    }

    /// \brief `max_tokens` for the request, `None` to leave it out.
    pub fn max_tokens(&self) -> Option<u32> {
        (self.max_tokens != MAX_TOKENS_UNSET).then_some(self.max_tokens)
    }

    /// \brief `temperature` for the request, `None` to leave it out.
    pub fn temperature(&self) -> Option<f32> {
        (self.temp_x10 >= 0).then(|| self.temp_x10 as f32 / 10.0)
    }
}

/// \brief Temperature slider value of a `temp_x10`.
pub fn temp_to_slider(temp_x10: i32) -> i32 {
    temp_x10.clamp(TEMP_UNSET, TEMP_X10_LIMIT) + 1
}

/// \brief `temp_x10` of a temperature slider value.
pub fn temp_from_slider(value: i32) -> i32 {
    (value - 1).clamp(TEMP_UNSET, TEMP_X10_LIMIT)
}

/// \brief Normalize an endpoint as typed: trimmed, without trailing
///        slashes. `None` unless it is an `http://` or `https://` URL with a
///        host.
pub fn normalize_endpoint(input: &str) -> Option<String> {
    let url = input.trim().trim_end_matches('/');
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    (!rest.is_empty() && !rest.contains(char::is_whitespace)).then(|| url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_json() {
        let c = Config::decode(b"{\"model\":\"m\"}");
        assert_eq!(c.model, "m");
        assert_eq!(c.system, SYSTEM_DEFAULT);
        assert_eq!(c.max_tokens, MAX_TOKENS_DEFAULT);
        assert!(Config::decode(b"{\"system\":\"\"}").system.is_empty());
        assert_eq!(c.temp_x10, TEMP_UNSET);
        assert_eq!(Config::decode(b"garbage"), Config::default());
    }

    #[test]
    fn round_trip() {
        let c = Config {
            endpoint: "http://h:11434/v1".into(),
            model: "llama3".into(),
            system: "Be \"brief\"".into(),
            max_tokens: 256,
            temp_x10: 7,
        };
        assert_eq!(Config::decode(&c.encode()), c);
    }

    #[test]
    fn ready_and_optional_params() {
        let mut c = Config::default();
        assert!(!c.is_ready());
        c.endpoint = "https://x/v1".into();
        c.model = "m".into();
        assert!(c.is_ready());
        assert_eq!(c.max_tokens(), Some(MAX_TOKENS_DEFAULT));
        assert_eq!(c.temperature(), None);
        c.max_tokens = MAX_TOKENS_UNSET;
        c.temp_x10 = 0;
        assert_eq!(c.max_tokens(), None);
        assert_eq!(c.temperature(), Some(0.0));
    }

    #[test]
    fn temp_slider_mapping() {
        assert_eq!(temp_to_slider(TEMP_UNSET), 0);
        assert_eq!(temp_to_slider(0), 1);
        assert_eq!(temp_to_slider(7), 8);
        assert_eq!(temp_to_slider(TEMP_X10_LIMIT), TEMP_SLIDER_MAX);
        for t in TEMP_UNSET..=TEMP_X10_LIMIT {
            assert_eq!(temp_from_slider(temp_to_slider(t)), t);
        }
        assert_eq!(temp_from_slider(0), TEMP_UNSET);
        assert_eq!(temp_from_slider(TEMP_SLIDER_MAX + 5), TEMP_X10_LIMIT);
    }

    #[test]
    fn endpoint_normalization() {
        assert_eq!(
            normalize_endpoint(" https://api.openai.com/v1/ ").as_deref(),
            Some("https://api.openai.com/v1")
        );
        assert_eq!(
            normalize_endpoint("http://10.0.0.2:11434/v1").as_deref(),
            Some("http://10.0.0.2:11434/v1")
        );
        assert_eq!(normalize_endpoint("api.openai.com/v1"), None);
        assert_eq!(normalize_endpoint("https://"), None);
        assert_eq!(normalize_endpoint("https://a b"), None);
        assert_eq!(normalize_endpoint("ftp://x"), None);
    }
}
