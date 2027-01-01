//! \file
//! \brief Display text cleanup for the badge CP437 pipeline: ASCII fallback
//!        transliteration, whitespace collapse and budgeted truncation.

use alloc::string::String;

const ELLIPSIS: &str = "...";

/// \brief Maps one character to its ASCII replacement; `None` drops it.
fn map_char(ch: char) -> Option<&'static str> {
    let mapped = match ch {
        // German umlauts and sharp s.
        'ä' => "ae",
        'ö' => "oe",
        'ü' => "ue",
        'Ä' => "Ae",
        'Ö' => "Oe",
        'Ü' => "Ue",
        'ß' => "ss",
        'ẞ' => "SS",
        // Latin ligatures.
        'æ' | 'Æ' => "ae",
        'œ' | 'Œ' => "oe",
        'ø' | 'Ø' => "o",
        'ł' => "l",
        'Ł' => "L",
        'đ' | 'ð' => "d",
        'Đ' | 'Ð' => "D",
        'þ' => "th",
        'Þ' => "Th",
        // Common accents.
        'á' | 'à' | 'â' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'Á' | 'À' | 'Â' | 'Ã' | 'Å' | 'Ā' | 'Ă' | 'Ą' => "A",
        'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' => "e",
        'É' | 'È' | 'Ê' | 'Ë' | 'Ē' | 'Ė' | 'Ę' => "E",
        'í' | 'ì' | 'î' | 'ï' | 'ī' | 'į' => "i",
        'Í' | 'Ì' | 'Î' | 'Ï' | 'Ī' | 'Į' => "I",
        'ó' | 'ò' | 'ô' | 'õ' | 'ō' | 'ő' => "o",
        'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ō' | 'Ő' => "O",
        'ú' | 'ù' | 'û' | 'ū' | 'ů' | 'ű' => "u",
        'Ú' | 'Ù' | 'Û' | 'Ū' | 'Ů' | 'Ű' => "U",
        'ý' | 'ÿ' => "y",
        'Ý' | 'Ÿ' => "Y",
        'ç' | 'ć' | 'č' => "c",
        'Ç' | 'Ć' | 'Č' => "C",
        'ñ' | 'ń' | 'ň' => "n",
        'Ñ' | 'Ń' | 'Ň' => "N",
        'š' | 'ś' | 'ş' => "s",
        'Š' | 'Ś' | 'Ş' => "S",
        'ž' | 'ź' | 'ż' => "z",
        'Ž' | 'Ź' | 'Ż' => "Z",
        'ť' | 'ţ' => "t",
        'Ť' | 'Ţ' => "T",
        'ř' => "r",
        'Ř' => "R",
        'ď' => "d",
        'Ď' => "D",
        // Punctuation and symbols.
        '–' | '—' | '−' | '‒' | '―' | '‑' => "-",
        '‘' | '’' | '‚' | '‛' | '´' => "'",
        '“' | '”' | '„' | '‟' => "\"",
        '«' | '»' => "\"",
        '…' => "...",
        '•' | '·' | '‧' => "*",
        '°' => "deg",
        '©' => "(c)",
        '®' => "(R)",
        '™' => "TM",
        '×' => "x",
        '÷' => "/",
        '€' => "EUR",
        '£' => "GBP",
        '±' => "+/-",
        '½' => "1/2",
        '¼' => "1/4",
        '¾' => "3/4",
        _ => return None,
    };
    Some(mapped)
}

/// \brief True for characters that act as space separators (all Unicode
///        whitespace, non-breaking spaces and non-whitespace ASCII controls).
fn is_space(ch: char) -> bool {
    ch.is_whitespace() || ch.is_ascii_control()
}

/// \brief CP437-safe ASCII rendering: transliterates common Latin accents
///        and typographic punctuation, drops characters without a fallback,
///        collapses every whitespace run to a single space and trims.
pub fn sanitize(s: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in s.chars() {
        if is_space(ch) {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if ch.is_ascii_graphic() {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        } else if let Some(text) = map_char(ch) {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push_str(text);
        }
    }
    out
}

/// \brief Truncates `s` to at most `max_chars` characters, never splitting
///        UTF-8. When it does not fit, the result ends in `...` and stays
///        within `max_chars`; budgets smaller than the marker yield that many
///        dots (`max_chars == 0` yields an empty string).
pub fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return String::from(s);
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars <= ELLIPSIS.len() {
        let mut out = String::new();
        for _ in 0..max_chars {
            out.push('.');
        }
        return out;
    }
    let keep = max_chars - ELLIPSIS.len();
    let prefix: String = s.chars().take(keep).collect();
    let mut out = String::from(prefix.trim_end());
    out.push_str(ELLIPSIS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn umlauts_transliterate() {
        assert_eq!(sanitize("Grüße aus München"), "Gruesse aus Muenchen");
        assert_eq!(sanitize("ÄÖÜ äöü ß"), "AeOeUe aeoeue ss");
    }

    #[test]
    fn latin_accents_transliterate() {
        assert_eq!(
            sanitize("café crème naïve façade"),
            "cafe creme naive facade"
        );
        assert_eq!(
            sanitize("Zürich Genève São Paulo Łódź"),
            "Zuerich Geneve Sao Paulo Lodz"
        );
        assert_eq!(sanitize("ÐŽŠČŘ"), "DZSCR");
    }

    #[test]
    fn typographic_dashes_and_quotes() {
        assert_eq!(sanitize("30 Oct – 1 Nov"), "30 Oct - 1 Nov");
        assert_eq!(sanitize("A — B"), "A - B");
        assert_eq!(sanitize("„Hallo“"), "\"Hallo\"");
        assert_eq!(sanitize("it’s"), "it's");
        assert_eq!(sanitize("wait…"), "wait...");
    }

    #[test]
    fn whitespace_collapses_and_trims() {
        assert_eq!(sanitize("  a\t\n  b\r\nc  "), "a b c");
        assert_eq!(sanitize("\u{0001}foo\u{0002}bar\u{0003}"), "foo bar");
        assert_eq!(sanitize("a\u{00A0}b"), "a b");
        assert_eq!(sanitize("   "), "");
        assert_eq!(sanitize(""), "");
    }

    #[test]
    fn unsupported_characters_drop() {
        assert_eq!(sanitize("Tür 🚀 東京 Tag"), "Tuer Tag");
        assert_eq!(sanitize("box ── here"), "box here");
        // Control chars that are not whitespace separate words.
        assert_eq!(sanitize("left\u{0007}right"), "left right");
    }

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcde", 5), "abcde");
        assert_eq!(truncate("", 3), "");
        assert_eq!(truncate("", 0), "");
    }

    #[test]
    fn truncate_marks_elision_within_budget() {
        assert_eq!(truncate("abcdefghij", 8), "abcde...");
        assert_eq!(truncate("abcdefghij", 10), "abcdefghij");
        assert_eq!(truncate("abcdefghij", 6), "abc...");
        let t = truncate("hello world again", 10);
        assert_eq!(t, "hello w...");
        assert!(t.chars().count() <= 10);
        let t2 = truncate("hello world", 9);
        assert_eq!(t2, "hello...");
        assert!(t2.chars().count() <= 9);
    }

    #[test]
    fn truncate_never_splits_utf8() {
        let s = "überlange Grüße";
        for max in 0..=s.chars().count() + 2 {
            let t = truncate(s, max);
            assert!(t.chars().count() <= max, "max={} -> {:?}", max, t);
            // Suffix is either the untouched string or ends in `...`.
            if max >= 3 && t.chars().count() == max {
                assert!(t.ends_with("...") || t == s);
            }
        }
        let t = truncate("ÄÖÜäöü", 5);
        assert_eq!(t.chars().count(), 5);
        assert!(t.ends_with("..."));
    }

    #[test]
    fn truncate_budgets_below_marker() {
        assert_eq!(truncate("abcdef", 0), "");
        assert_eq!(truncate("abcdef", 1), ".");
        assert_eq!(truncate("abcdef", 2), "..");
        assert_eq!(truncate("abcdef", 3), "...");
    }

    #[test]
    fn sanitize_then_truncate_fits() {
        let s = sanitize("Ein sehr langer   Veranstaltungstitel – 36C3");
        let t = truncate(&s, 20);
        assert!(t.chars().count() <= 20);
        assert!(t.is_ascii());
        assert!(t.ends_with("..."));
    }
}
