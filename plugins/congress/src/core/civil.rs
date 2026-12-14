//! \file
//! \brief Civil calendar arithmetic (Hinnant era algorithm) and local time.

pub const SECS_PER_MIN: i64 = 60;
pub const SECS_PER_HOUR: i64 = 3600;
pub const SECS_PER_DAY: i64 = 86_400;
const DAYS_PER_WEEK: i64 = 7;
/// Weekday of 1970-01-01 (Thursday) with 0 = Sunday.
const EPOCH_WEEKDAY: i64 = 4;
const DAYS_PER_ERA: i64 = 146_097;
const YEARS_PER_ERA: i64 = 400;
/// Days from 0000-03-01 to 1970-01-01.
const EPOCH_SHIFT: i64 = 719_468;
const DAYS_PER_YEAR: i64 = 365;
/// Years per leap cycle and per century of the Gregorian leap rule.
const YEARS_PER_LEAP: i64 = 4;
const YEARS_PER_CENTURY: i64 = 100;
const MONTHS_PER_YEAR: i64 = 12;
/// Months from March (month index 0 of the shifted year) to January.
const MARCH_TO_JANUARY: i64 = 10;
/// Days per 4-year cycle without the leap-day correction (4 * 365 + 1).
const DAYS_PER_4Y: i64 = 1460;
/// Days per 100-year cycle (not divisible by 400).
const DAYS_PER_100Y: i64 = 36_524;
/// Days per 400-year era minus one.
const DAYS_PER_ERA_LAST: i64 = 146_096;
/// Month-length fit: days of the first `mp` months of a March-based year is `(153 * mp + 2) / 5`.
const MONTH_FIT_MUL: i64 = 153;
const MONTH_FIT_ADD: i64 = 2;
const MONTH_FIT_DIV: i64 = 5;

/// \brief Broken-down local time. `weekday` 0 = Sunday.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub weekday: u8,
}

/// \brief Days since 1970-01-01 for a proleptic Gregorian date.
pub fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let (y, m, d) = (i64::from(y), i64::from(m), i64::from(d));
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(YEARS_PER_ERA);
    let yoe = y - era * YEARS_PER_ERA;
    let mp = (m + MONTHS_PER_YEAR - 3) % MONTHS_PER_YEAR;
    let doy = (MONTH_FIT_MUL * mp + MONTH_FIT_ADD) / MONTH_FIT_DIV + d - 1;
    let doe = yoe * DAYS_PER_YEAR + yoe / YEARS_PER_LEAP - yoe / YEARS_PER_CENTURY + doy;
    era * DAYS_PER_ERA + doe - EPOCH_SHIFT
}

/// \brief Proleptic Gregorian date `(year, month, day)` for days since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + EPOCH_SHIFT;
    let era = z.div_euclid(DAYS_PER_ERA);
    let doe = z - era * DAYS_PER_ERA;
    let yoe =
        (doe - doe / DAYS_PER_4Y + doe / DAYS_PER_100Y - doe / DAYS_PER_ERA_LAST) / DAYS_PER_YEAR;
    let doy = doe - (DAYS_PER_YEAR * yoe + yoe / YEARS_PER_LEAP - yoe / YEARS_PER_CENTURY);
    let mp = (MONTH_FIT_DIV * doy + MONTH_FIT_ADD) / MONTH_FIT_MUL;
    let d = doy - (MONTH_FIT_MUL * mp + MONTH_FIT_ADD) / MONTH_FIT_DIV + 1;
    let m = if mp < MARCH_TO_JANUARY {
        mp + 3
    } else {
        mp - MARCH_TO_JANUARY + 1
    };
    let y = yoe + era * YEARS_PER_ERA + i64::from(m <= 2);
    (y as i32, m as u8, d as u8)
}

/// \brief Convert a UTC epoch to local civil time at a fixed UTC offset.
pub fn to_local(utc: i64, offset_s: i32) -> LocalDateTime {
    let t = utc + i64::from(offset_s);
    let days = t.div_euclid(SECS_PER_DAY);
    let sod = t.rem_euclid(SECS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    LocalDateTime {
        year,
        month,
        day,
        hour: (sod / SECS_PER_HOUR) as u8,
        minute: (sod % SECS_PER_HOUR / SECS_PER_MIN) as u8,
        weekday: (days + EPOCH_WEEKDAY).rem_euclid(DAYS_PER_WEEK) as u8,
    }
}

/// \brief Convert local civil time at a fixed UTC offset to a UTC epoch.
pub fn local_to_utc(y: i32, m: u8, d: u8, hh: u8, mm: u8, offset_s: i32) -> i64 {
    days_from_civil(y, m, d) * SECS_PER_DAY
        + i64::from(hh) * SECS_PER_HOUR
        + i64::from(mm) * SECS_PER_MIN
        - i64::from(offset_s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_range() {
        for d in -800_000..800_000i64 {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
    }

    #[test]
    fn opening_local() {
        let t = to_local(1_798_365_600, 3600);
        assert_eq!(
            (t.year, t.month, t.day, t.hour, t.minute, t.weekday),
            (2026, 12, 27, 11, 0, 0)
        );
    }

    #[test]
    fn new_year() {
        let t = to_local(local_to_utc(2026, 12, 31, 23, 30, 3600) + 3600, 3600);
        assert_eq!((t.year, t.month, t.day, t.hour), (2027, 1, 1, 0));
    }
}
