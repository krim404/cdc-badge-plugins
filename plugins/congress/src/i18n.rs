//! \file
//! \brief Translation lookup and text formatting.

use crate::core::civil::LocalDateTime;
use alloc::string::{String, ToString};

const KEY_DAY_FORMAT: &str = "fmt_day";
const KEY_DAY_TIME_FORMAT: &str = "fmt_day_time";
const KEY_WEEKDAY_PREFIX: &str = "wd_";

/// \brief Source of translated strings by key.
pub trait Tr {
    fn tr(&self, key: &str) -> String;
}

/// \brief Replace each `{name}` of `tpl` in one pass with its value from `args`; substituted values are never expanded again.
pub fn fill(tpl: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open + 1..];
        let hit = tail.find('}').and_then(|close| {
            args.iter()
                .find(|(name, _)| *name == &tail[..close])
                .map(|(_, value)| (close, *value))
        });
        match hit {
            Some((close, value)) => {
                out.push_str(value);
                rest = &tail[close + 1..];
            }
            None => {
                out.push('{');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// \brief `HH:MM` with two digits each.
pub fn fmt_hhmm(t: &LocalDateTime) -> String {
    alloc::format!("{:02}:{:02}", t.hour, t.minute)
}

/// \brief Localized short day label from `wd_N` and the `fmt_day` pattern.
pub fn fmt_day(tr: &dyn Tr, t: &LocalDateTime) -> String {
    let wd = tr.tr(&alloc::format!("{}{}", KEY_WEEKDAY_PREFIX, t.weekday));
    fill(
        &tr.tr(KEY_DAY_FORMAT),
        &[
            ("wd", &wd),
            ("d", &t.day.to_string()),
            ("m", &t.month.to_string()),
        ],
    )
}

/// \brief Localized day label followed by `HH:MM`.
pub fn fmt_day_time(tr: &dyn Tr, t: &LocalDateTime) -> String {
    fill(
        &tr.tr(KEY_DAY_TIME_FORMAT),
        &[("day", &fmt_day(tr, t)), ("time", &fmt_hhmm(t))],
    )
}

/// \brief Lookup through the host's manifest i18n table.
#[cfg(target_arch = "wasm32")]
pub struct SdkTr;

#[cfg(target_arch = "wasm32")]
impl Tr for SdkTr {
    fn tr(&self, key: &str) -> String {
        String::from(cdc_badge_plugin::i18n::tr_key(key))
    }
}

/// \brief Lookup from a static key/value slice; missing keys yield the key.
#[cfg(test)]
pub struct MapTr<'a>(pub &'a [(&'a str, &'a str)]);

#[cfg(test)]
impl Tr for MapTr<'_> {
    fn tr(&self, key: &str) -> String {
        self.0
            .iter()
            .find(|(k, _)| *k == key)
            .map_or_else(|| String::from(key), |(_, v)| String::from(*v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::civil::to_local;

    const DE: MapTr = MapTr(&[("wd_1", "Mo"), ("fmt_day", "{wd} {d}.{m}.")]);
    const EN: MapTr = MapTr(&[("wd_1", "Mon"), ("fmt_day", "{wd} {m}/{d}")]);

    #[test]
    fn day_label_de_en() {
        let t = to_local(1_798_452_000, 3600);
        assert_eq!(fmt_day(&DE, &t), "Mo 28.12.");
        assert_eq!(fmt_day(&EN, &t), "Mon 12/28");
    }

    #[test]
    fn fill_placeholders() {
        assert_eq!(fill("in {n} min", &[("n", "48")]), "in 48 min");
    }

    #[test]
    fn fill_does_not_expand_values() {
        assert_eq!(fill("{a} {b}", &[("a", "{b}"), ("b", "x")]), "{b} x");
    }

    #[test]
    fn hhmm() {
        let t = to_local(1_798_365_600 - 3600 * 4, 3600);
        assert_eq!(fmt_hhmm(&t), "07:00");
    }
}
