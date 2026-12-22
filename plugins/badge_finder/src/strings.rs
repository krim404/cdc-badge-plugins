//! \file
//! \brief Translation lookup used by the views, so they render on the host too.

use alloc::string::String;

/// Placeholder in a translation that `fill` replaces.
const PLACEHOLDER: &str = "{}";

/// \brief Source of translated UI strings by i18n key.
pub trait Tr {
    /// \brief Text of `key` in the current language.
    fn tr<'a>(&'a self, key: &'a str) -> &'a str;
}

/// \brief `template` with its first `{}` replaced by `value`.
pub fn fill(template: &str, value: &str) -> String {
    template.replacen(PLACEHOLDER, value, 1)
}

#[cfg(test)]
pub mod test_support {
    use super::Tr;

    /// \brief Translation that answers every key with the key itself.
    pub struct KeyTr;

    impl Tr for KeyTr {
        fn tr<'a>(&'a self, key: &'a str) -> &'a str {
            match key {
                "waiting_for"
                | "looking_for"
                | "seconds_left"
                | "wait_hint_delivered"
                | "a11y_strength"
                | "a11y_sector" => "{}",
                _ => key,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_first_placeholder() {
        assert_eq!(fill("Waiting for {}...", "krim"), "Waiting for krim...");
        assert_eq!(fill("no placeholder", "x"), "no placeholder");
        assert_eq!(fill("{} {}", "a"), "a {}");
    }
}
