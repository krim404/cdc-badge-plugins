//! \file
//! \brief Calendar maths without time crates: civil day numbers, the
//!        Europe/Berlin offset and the display date formats.

use alloc::format;
use alloc::string::String;

const SECS_PER_DAY: i64 = 86_400;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// \brief Whether `y` is a leap year in the proleptic Gregorian calendar.
fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// \brief Days in month `m` (1-12) of year `y`.
fn days_in_month(y: i32, m: u8) -> u8 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// \brief Proleptic Gregorian day number, days since 1970-01-01.
pub fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// \brief Inverse of `days_from_civil`: civil year, month and day.
pub fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u8, d as u8)
}

/// \brief Day number of the last Sunday of month `m` in year `y`.
fn last_sunday(y: i32, m: u8) -> i64 {
    let last = days_from_civil(y, m, days_in_month(y, m));
    // 1970-01-01 was a Thursday, so day 0 has weekday 4 (Sunday = 0).
    last - (last + 4).rem_euclid(7)
}

/// \brief Europe/Berlin UTC offset in seconds at `utc_secs`: 3600 in
///        winter, 7200 in summer (last Sunday of March to last Sunday of
///        October, each at 01:00 UTC).
pub fn berlin_offset_secs(utc_secs: i64) -> i32 {
    let day = utc_secs.div_euclid(SECS_PER_DAY);
    let (y, _, _) = civil_from_days(day);
    let start = last_sunday(y, 3) * SECS_PER_DAY + 3600;
    let end = last_sunday(y, 10) * SECS_PER_DAY + 3600;
    if utc_secs >= start && utc_secs < end {
        7200
    } else {
        3600
    }
}

/// \brief Local Berlin date for a unix timestamp.
pub fn berlin_today(unix_secs: i64) -> (i32, u8, u8) {
    let local = unix_secs + berlin_offset_secs(unix_secs) as i64;
    civil_from_days(local.div_euclid(SECS_PER_DAY))
}

/// \brief Formats a day number as `20 Mar 2027`.
pub fn format_day(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{} {} {}", d, MONTHS[(m - 1) as usize], y)
}

/// \brief Formats an event range. `end_day_excl` is exclusive (ICS `DTEND`
///        semantics); the visible last day is `end_day_excl - 1`.
///
/// Same month: `20-21 Mar 2027`. Same year, other month:
/// `30 Oct - 1 Nov 2026`. Cross year: `30 Dec 2026 - 2 Jan 2027`.
/// Single day: `20 Mar 2027`.
pub fn format_range(start_day: i64, end_day_excl: i64) -> String {
    let last_day = end_day_excl - 1;
    if last_day <= start_day {
        return format_day(start_day);
    }
    let (sy, sm, sd) = civil_from_days(start_day);
    let (ey, em, ed) = civil_from_days(last_day);
    if sy == ey {
        if sm == em {
            format!("{}-{} {} {}", sd, ed, MONTHS[(sm - 1) as usize], sy)
        } else {
            format!(
                "{} {} - {} {} {}",
                sd,
                MONTHS[(sm - 1) as usize],
                ed,
                MONTHS[(em - 1) as usize],
                sy
            )
        }
    } else {
        format!(
            "{} {} {} - {} {} {}",
            sd,
            MONTHS[(sm - 1) as usize],
            sy,
            ed,
            MONTHS[(em - 1) as usize],
            ey
        )
    }
}

/// \brief Day wording: `1 day`, `5 days`.
pub fn days_phrase(n: i64) -> String {
    if n == 1 || n == -1 {
        format!("{} day", n)
    } else {
        format!("{} days", n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_zero_is_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
    }

    #[test]
    fn conversions_round_trip_across_years_and_leap_days() {
        let cases = [
            (1969, 12, 31),
            (1970, 1, 1),
            (1972, 2, 29),
            (1999, 12, 31),
            (2000, 2, 29),
            (2024, 2, 29),
            (2027, 1, 1),
            (2027, 3, 20),
            (2100, 2, 28),
            (2100, 3, 1),
        ];
        for (y, m, d) in cases {
            let z = days_from_civil(y, m, d);
            assert_eq!(
                civil_from_days(z),
                (y, m, d),
                "round trip {}-{}-{}",
                y,
                m,
                d
            );
        }
    }

    #[test]
    fn day_arithmetic_across_year_boundary() {
        let dec31 = days_from_civil(2026, 12, 31);
        let jan1 = days_from_civil(2027, 1, 1);
        assert_eq!(jan1 - dec31, 1);

        let feb28 = days_from_civil(2027, 2, 28);
        let mar1 = days_from_civil(2027, 3, 1);
        assert_eq!(mar1 - feb28, 1);

        let leap_feb28 = days_from_civil(2028, 2, 28);
        let leap_mar1 = days_from_civil(2028, 3, 1);
        assert_eq!(leap_mar1 - leap_feb28, 2);
    }

    #[test]
    fn leap_year_rules() {
        assert!(is_leap(2024));
        assert!(is_leap(2000));
        assert!(!is_leap(2027));
        assert!(!is_leap(2100));
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2027, 2), 28);
    }

    #[test]
    fn berlin_winter_and_summer_offsets() {
        // 2027-01-15 12:00 UTC, winter.
        assert_eq!(
            berlin_offset_secs(days_from_civil(2027, 1, 15) * SECS_PER_DAY + 12 * 3600),
            3600
        );
        // 2027-07-15 12:00 UTC, summer.
        assert_eq!(
            berlin_offset_secs(days_from_civil(2027, 7, 15) * SECS_PER_DAY + 12 * 3600),
            7200
        );
    }

    #[test]
    fn last_sunday_dates() {
        // 2026-03-29 which is the last Sunday of March 2026,
        // 2026-10-25 last Sunday of October 2026.
        assert_eq!(last_sunday(2026, 3), days_from_civil(2026, 3, 29));
        assert_eq!(last_sunday(2026, 10), days_from_civil(2026, 10, 25));
        // 2027-03-28 and 2027-10-31.
        assert_eq!(last_sunday(2027, 3), days_from_civil(2027, 3, 28));
        assert_eq!(last_sunday(2027, 10), days_from_civil(2027, 10, 31));
    }

    #[test]
    fn berlin_dst_transition_boundaries() {
        // Spring: 2026-03-29 01:00 UTC switches 3600 -> 7200.
        let spring = days_from_civil(2026, 3, 29) * SECS_PER_DAY + 3600;
        assert_eq!(berlin_offset_secs(spring - 1), 3600);
        assert_eq!(berlin_offset_secs(spring), 7200);

        // Autumn: 2026-10-25 01:00 UTC switches 7200 -> 3600.
        let autumn = days_from_civil(2026, 10, 25) * SECS_PER_DAY + 3600;
        assert_eq!(berlin_offset_secs(autumn - 1), 7200);
        assert_eq!(berlin_offset_secs(autumn), 3600);
    }

    #[test]
    fn berlin_today_uses_the_local_date() {
        // 2027-03-20 23:30 UTC is 2027-03-21 00:30 CET.
        let t = days_from_civil(2027, 3, 20) * SECS_PER_DAY + 23 * 3600 + 1800;
        assert_eq!(berlin_today(t), (2027, 3, 21));
        // 2027-07-20 22:30 UTC is 2027-07-21 00:30 CEST.
        let s = days_from_civil(2027, 7, 20) * SECS_PER_DAY + 22 * 3600 + 1800;
        assert_eq!(berlin_today(s), (2027, 7, 21));
    }

    #[test]
    fn format_day_example() {
        assert_eq!(format_day(days_from_civil(2027, 3, 20)), "20 Mar 2027");
    }

    #[test]
    fn format_range_examples() {
        // Single day: 20 Mar, DTEND exclusive 21 Mar.
        assert_eq!(
            format_range(days_from_civil(2027, 3, 20), days_from_civil(2027, 3, 21)),
            "20 Mar 2027"
        );
        // Same month: 20-21 Mar 2027 (DTEND 22 Mar).
        assert_eq!(
            format_range(days_from_civil(2027, 3, 20), days_from_civil(2027, 3, 22)),
            "20-21 Mar 2027"
        );
        // Cross month: 30 Oct - 1 Nov 2026 (DTEND 2 Nov).
        assert_eq!(
            format_range(days_from_civil(2026, 10, 30), days_from_civil(2026, 11, 2)),
            "30 Oct - 1 Nov 2026"
        );
        // Cross year: 30 Dec 2026 - 2 Jan 2027 (DTEND 3 Jan).
        assert_eq!(
            format_range(days_from_civil(2026, 12, 30), days_from_civil(2027, 1, 3)),
            "30 Dec 2026 - 2 Jan 2027"
        );
        // Degenerate end <= start falls back to one day.
        let d = days_from_civil(2027, 3, 20);
        assert_eq!(format_range(d, d), "20 Mar 2027");
    }

    #[test]
    fn day_wording_singular_and_plural() {
        assert_eq!(days_phrase(1), "1 day");
        assert_eq!(days_phrase(0), "0 days");
        assert_eq!(days_phrase(2), "2 days");
        assert_eq!(days_phrase(5), "5 days");
        assert_eq!(days_phrase(-1), "-1 day");
    }
}
