//! \file
//! \brief "Find me" session of the target badge: code and shown name. It
//! runs until it is stopped or the plugin is left.

use crate::estimate::{build_ssid, code_from_bytes, Code};
use alloc::string::String;

/// Shown name when the badge has no device name.
pub const DEFAULT_NAME: &str = "Badge";

/// \brief A running find-me session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindMe {
    pub code: Code,
    pub name: String,
}

impl FindMe {
    /// \brief Session with `code`, shown as `name`.
    pub fn new(code: Code, name: String) -> Self {
        Self { code, name }
    }

    /// \brief SSID of the FTM responder.
    pub fn ssid(&self) -> String {
        build_ssid(&self.code, &self.name)
    }
}

/// \brief Name shown in the SSID: the device name, or `DEFAULT_NAME` when
/// it is missing or blank.
pub fn display_name(device_name: Option<&str>) -> String {
    match device_name.map(str::trim) {
        Some(n) if !n.is_empty() => String::from(n),
        _ => String::from(DEFAULT_NAME),
    }
}

/// \brief Fresh code from four random bytes.
pub fn fresh_code(random: [u8; 4]) -> Code {
    code_from_bytes(&random)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssid_and_name() {
        let f = FindMe::new(*b"7K2Q", display_name(Some(" krim ")));
        assert_eq!(f.ssid(), "FM:7K2Q:krim");
        assert_eq!(display_name(None), DEFAULT_NAME);
        assert_eq!(display_name(Some("  ")), DEFAULT_NAME);
    }
}
