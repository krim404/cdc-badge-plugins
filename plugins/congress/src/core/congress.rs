//! \file
//! \brief Congress identity derived from the local date.

use super::civil::local_to_utc;
use alloc::string::{String, ToString};

/// First Chaos Communication Congress year; congress number = year - this.
const FIRST_CONGRESS_YEAR: i32 = 1986;
/// First month of the congress year (December falls in it, January does not).
const CONGRESS_YEAR_START_MONTH: u8 = 7;
const SPAN_MONTH: u8 = 12;
const SPAN_START_DAY: u8 = 27;
const SPAN_END_DAY: u8 = 30;
const SPAN_END_HOUR: u8 = 23;
const SPAN_END_MINUTE: u8 = 59;

/// \brief A congress edition, identified by its year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Congress {
    pub year: i32,
}

impl Congress {
    /// \brief Congress year for a local date: July to December keep the year, else year - 1.
    pub fn from_local_date(year: i32, month: u8) -> Self {
        Self {
            year: if month >= CONGRESS_YEAR_START_MONTH {
                year
            } else {
                year - 1
            },
        }
    }

    pub fn number(&self) -> i32 {
        self.year - FIRST_CONGRESS_YEAR
    }

    /// \brief Replace `{year}` in a template.
    pub fn fill(&self, tpl: &str) -> String {
        tpl.replace("{year}", &self.year.to_string())
    }

    /// \brief UTC span from local midnight 27 Dec to local 23:59 30 Dec.
    pub fn default_span(&self, offset_s: i32) -> (i64, i64) {
        (
            local_to_utc(self.year, SPAN_MONTH, SPAN_START_DAY, 0, 0, offset_s),
            local_to_utc(
                self.year,
                SPAN_MONTH,
                SPAN_END_DAY,
                SPAN_END_HOUR,
                SPAN_END_MINUTE,
                offset_s,
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn congress_ids() {
        let c = Congress::from_local_date(2026, 12);
        assert_eq!(c.number(), 40);
        assert_eq!(Congress::from_local_date(2027, 1).year, 2026);
        assert_eq!(c.fill("/c/{year}/"), "/c/2026/");
    }

    #[test]
    fn span() {
        let (a, b) = Congress { year: 2026 }.default_span(3600);
        assert_eq!(a, 1_798_326_000);
        assert_eq!(b - a, 4 * 86_400 - 60);
    }
}
