//! \file
//! \brief brightsky weather parsing.

use super::FirstN;
use crate::consts::{FORECAST_HOURS, ICON_MAX};
use crate::core::bytes::truncate_utf8;
use alloc::string::String;
use serde::Deserialize;

const TENTHS: f64 = 10.0;

/// \brief Current conditions with the min/max of the next hours.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Weather {
    /// Tenths of a degree Celsius.
    pub temp_dc: Option<i16>,
    /// brightsky icon id; empty when unknown.
    pub icon: String,
    pub wind_kmh: Option<u16>,
    pub later_min_dc: Option<i16>,
    pub later_max_dc: Option<i16>,
}

#[derive(Deserialize)]
struct CurrentDoc {
    weather: Option<Current>,
}

#[derive(Deserialize)]
struct Current {
    temperature: Option<f64>,
    icon: Option<String>,
    wind_speed_10: Option<f64>,
    wind_speed_30: Option<f64>,
}

#[derive(Deserialize)]
struct ForecastDoc {
    weather: FirstN<Hour, FORECAST_HOURS>,
}

#[derive(Deserialize)]
struct Hour {
    temperature: Option<f64>,
}

fn round_half_away(x: f64) -> i64 {
    (if x < 0.0 { x - 0.5 } else { x + 0.5 }) as i64
}

fn tenths(celsius: f64) -> Option<i16> {
    if !celsius.is_finite() {
        return None;
    }
    i16::try_from(round_half_away(celsius * TENTHS)).ok()
}

fn kmh(v: f64) -> Option<u16> {
    if !v.is_finite() {
        return None;
    }
    u16::try_from(round_half_away(v).max(0)).ok()
}

/// \brief Parse a brightsky `current_weather` response.
pub fn parse_current(json: &[u8]) -> Option<Weather> {
    let c = serde_json::from_slice::<CurrentDoc>(json).ok()?.weather?;
    Some(Weather {
        temp_dc: c.temperature.and_then(tenths),
        icon: truncate_utf8(&c.icon.unwrap_or_default(), ICON_MAX).into(),
        wind_kmh: c.wind_speed_10.or(c.wind_speed_30).and_then(kmh),
        ..Weather::default()
    })
}

/// \brief Set the min/max temperature of the first hours of a brightsky `weather` response; unchanged on a parse error.
pub fn merge_forecast(w: &mut Weather, json: &[u8]) {
    let Ok(doc) = serde_json::from_slice::<ForecastDoc>(json) else {
        return;
    };
    let temps = || {
        doc.weather
            .0
            .iter()
            .filter_map(|h| h.temperature.and_then(tenths))
    };
    w.later_min_dc = temps().min();
    w.later_max_dc = temps().max();
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRIGHTSKY_CURRENT: &[u8] = br#"{"weather":{"source_id":1,"timestamp":"2026-12-28T12:00:00+00:00","temperature":3.1,"icon":"rain","wind_speed_10":22.3,"wind_speed_30":30.0,"condition":"rain"},"sources":[{"id":1}]}"#;
    const BRIGHTSKY_NULL_TEMP: &[u8] =
        br#"{"weather":{"temperature":null,"icon":null,"wind_speed_10":null,"wind_speed_30":18.6},"sources":[]}"#;
    const BRIGHTSKY_HOURLY: &[u8] = br#"{"weather":[{"timestamp":"2026-12-28T15:00:00+00:00","temperature":2.4},{"timestamp":"2026-12-28T16:00:00+00:00","temperature":null},{"timestamp":"2026-12-28T17:00:00+00:00","temperature":-0.25},{"timestamp":"2026-12-28T18:00:00+00:00","temperature":4.96}]}"#;

    #[test]
    fn weather_current() {
        let w = parse_current(BRIGHTSKY_CURRENT).unwrap();
        assert_eq!(w.temp_dc, Some(31));
        assert_eq!(w.icon, "rain");
        assert_eq!(w.wind_kmh, Some(22));
    }

    #[test]
    fn weather_nulls() {
        let w = parse_current(BRIGHTSKY_NULL_TEMP).unwrap();
        assert_eq!(w.temp_dc, None);
        assert_eq!(w.icon, "");
        assert_eq!(w.wind_kmh, Some(19));
    }

    #[test]
    fn weather_garbage() {
        assert_eq!(parse_current(b"{}"), None);
        assert_eq!(parse_current(b"nope"), None);
    }

    #[test]
    fn rounding_half_away_from_zero() {
        assert_eq!(tenths(-0.25), Some(-3));
        assert_eq!(tenths(0.25), Some(3));
        assert_eq!(tenths(1e9), None);
    }

    #[test]
    fn forecast_min_max() {
        let mut w = parse_current(BRIGHTSKY_CURRENT).unwrap();
        merge_forecast(&mut w, BRIGHTSKY_HOURLY);
        assert_eq!(w.later_min_dc, Some(-3));
        assert_eq!(w.later_max_dc, Some(50));
        merge_forecast(&mut w, b"bad");
        assert_eq!(w.later_max_dc, Some(50));
    }
}
