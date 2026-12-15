//! \file
//! \brief Pure distance, direction and find-me code logic of the badge finder.
//!
//! Host-free so it can be unit-tested on the build host. All radio and UI
//! access lives in `app`.

use alloc::string::String;

/// Number of recent FTM distances the estimate is taken from.
pub const FTM_WINDOW: usize = 5;

/// Fractional bits of the fixed-point RSSI average.
const RSSI_FRAC_BITS: u32 = 4;
/// EMA weight of a new RSSI sample: 1 / 2^RSSI_ALPHA_SHIFT.
const RSSI_ALPHA_SHIFT: u32 = 2;
/// One half in the fixed-point RSSI format, for rounding.
const RSSI_HALF: i32 = 1 << (RSSI_FRAC_BITS - 1);

/// RSSI change in dB that counts as a trend.
pub const RSSI_HYSTERESIS_DB: i32 = 3;
/// FTM distance change in cm that counts as a trend.
pub const FTM_HYSTERESIS_CM: i32 = 100;

/// Lowest RSSI in dBm still classed as near.
pub const NEAR_MIN_DBM: i8 = -60;
/// Lowest RSSI in dBm still classed as mid range.
pub const MID_MIN_DBM: i8 = -75;

/// Direction slots of a full turn.
pub const BEARING_SLOTS: usize = 8;
/// Angle covered by one direction slot.
pub const DEGREES_PER_SLOT: u16 = 45;
/// Slot offset of the opposite direction.
const OPPOSITE_OFFSET: usize = BEARING_SLOTS / 2;

/// Crockford base32 alphabet of find-me codes.
pub const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Characters of a find-me code.
pub const CODE_LEN: usize = 4;
/// Bits encoded by one code character.
const CODE_BITS_PER_CHAR: usize = 5;
/// Mask of one code character's bits.
const CODE_CHAR_MASK: u32 = (1 << CODE_BITS_PER_CHAR) - 1;
/// Bits of the source bytes a code carries.
const CODE_BITS: usize = CODE_LEN * CODE_BITS_PER_CHAR;

/// Prefix of a find-me SSID.
pub const SSID_PREFIX: &str = "FM:";
/// Separator between code and name in a find-me SSID.
const SSID_SEPARATOR: char = ':';
/// Maximum SSID length in bytes (IEEE 802.11).
pub const SSID_MAX_LEN: usize = 32;
/// Shown in place of a control character in a badge name.
const CONTROL_MARK: char = '?';

/// Version byte of a find-me request payload.
pub const REQUEST_VERSION: u8 = 1;
/// Bytes of a find-me request nonce.
pub const NONCE_LEN: usize = 4;
/// Bytes of an encoded find-me request: version, then nonce.
pub const REQUEST_LEN: usize = 1 + NONCE_LEN;

/// Highest proximity score.
pub const SCORE_MAX: u8 = 100;
/// FTM distance in cm and below that scores `SCORE_MAX`.
pub const FTM_NEAR_CM: i32 = 50;
/// FTM distance in cm and above that scores 0.
pub const FTM_FAR_CM: i32 = 3000;
/// RSSI in dBm and above that scores `SCORE_MAX`.
pub const RSSI_STRONG_DBM: i8 = -40;
/// RSSI in dBm and below that scores 0.
pub const RSSI_WEAK_DBM: i8 = -95;
/// Fractional bits of the fixed-point base-2 logarithm.
const LOG2_FRAC_BITS: u32 = 16;
/// Fractional bits of the mantissa while the logarithm is computed.
const LOG2_MANT_BITS: u32 = 30;

/// Lowest score of `Level::RightHere` (about 0.9 m FTM, -48 dBm).
pub const RIGHT_HERE_MIN: u8 = 85;
/// Lowest score of `Level::VeryClose` (about 2 m FTM, -59 dBm).
pub const VERY_CLOSE_MIN: u8 = 66;
/// Lowest score of `Level::Close` (about 5 m FTM, -71 dBm).
pub const CLOSE_MIN: u8 = 44;
/// Lowest score of `Level::Nearby` (about 10 m FTM, -80 dBm).
pub const NEARBY_MIN: u8 = 27;

/// \brief Find-me code as ASCII characters of `CODE_ALPHABET`.
pub type Code = [u8; CODE_LEN];

/// \brief Lower-percentile filter over recent FTM distances.
///
/// FTM nearly always overestimates the distance because of multipath, so the
/// estimate is the minimum of the window, not its mean.
#[derive(Default)]
pub struct FtmFilter {
    window: [i32; FTM_WINDOW],
    len: usize,
    next: usize,
}

impl FtmFilter {
    /// \brief Creates an empty filter.
    pub const fn new() -> Self {
        Self {
            window: [0; FTM_WINDOW],
            len: 0,
            next: 0,
        }
    }

    /// \brief Adds a valid distance, replacing the oldest one when full.
    /// \param cm Distance in cm; negative values count as 0.
    pub fn push(&mut self, cm: i32) {
        self.window[self.next] = cm.max(0);
        self.next = (self.next + 1) % FTM_WINDOW;
        self.len = (self.len + 1).min(FTM_WINDOW);
    }

    /// \brief Distance estimate in cm, `None` before the first sample.
    pub fn estimate(&self) -> Option<i32> {
        self.window[..self.len].iter().copied().min()
    }
}

/// \brief Exponential moving average over RSSI samples in fixed point.
#[derive(Default)]
pub struct RssiFilter {
    avg: Option<i32>,
}

impl RssiFilter {
    /// \brief Creates an empty filter.
    pub const fn new() -> Self {
        Self { avg: None }
    }

    /// \brief Adds a sample; the first one seeds the average.
    /// \param dbm RSSI in dBm.
    pub fn push(&mut self, dbm: i8) {
        let sample = i32::from(dbm) << RSSI_FRAC_BITS;
        self.avg = Some(match self.avg {
            None => sample,
            Some(avg) => avg + ((sample - avg) >> RSSI_ALPHA_SHIFT),
        });
    }

    /// \brief Averaged RSSI in dBm, `None` before the first sample.
    pub fn value(&self) -> Option<i8> {
        self.avg
            .map(|avg| ((avg + RSSI_HALF) >> RSSI_FRAC_BITS) as i8)
    }
}

/// \brief Which direction of a measured value means closer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Polarity {
    /// RSSI: a higher value is closer.
    HigherIsCloser,
    /// Distance: a lower value is closer.
    LowerIsCloser,
}

impl Polarity {
    /// \brief How much closer `value` is than `reference`, in their unit.
    fn closer_by(self, value: i32, reference: i32) -> i32 {
        match self {
            Self::HigherIsCloser => value - reference,
            Self::LowerIsCloser => reference - value,
        }
    }
}

/// \brief Change of the target distance since the reference value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trend {
    Warmer,
    Colder,
    Steady,
}

/// \brief Warmer/colder detection with hysteresis.
///
/// The reference is the first value and moves to each value whose change
/// reaches the hysteresis, so slow drift below it never flips the trend.
pub struct TrendTracker {
    polarity: Polarity,
    hysteresis: i32,
    reference: Option<i32>,
}

impl TrendTracker {
    /// \brief Creates a tracker.
    /// \param polarity Which direction of the value means closer.
    /// \param hysteresis Change that counts as a trend, in the value's unit.
    pub const fn new(polarity: Polarity, hysteresis: i32) -> Self {
        Self {
            polarity,
            hysteresis,
            reference: None,
        }
    }

    /// \brief Tracker for filtered RSSI in dBm.
    pub const fn rssi() -> Self {
        Self::new(Polarity::HigherIsCloser, RSSI_HYSTERESIS_DB)
    }

    /// \brief Tracker for filtered FTM distance in cm.
    pub const fn distance() -> Self {
        Self::new(Polarity::LowerIsCloser, FTM_HYSTERESIS_CM)
    }

    /// \brief Compares a filtered value against the reference.
    /// \return `Steady` for the first value and for changes below the
    /// hysteresis, otherwise the trend; the value becomes the new reference.
    pub fn update(&mut self, value: i32) -> Trend {
        let Some(reference) = self.reference else {
            self.reference = Some(value);
            return Trend::Steady;
        };
        let closer = self.polarity.closer_by(value, reference);
        let trend = if closer >= self.hysteresis {
            Trend::Warmer
        } else if closer <= -self.hysteresis {
            Trend::Colder
        } else {
            return Trend::Steady;
        };
        self.reference = Some(value);
        trend
    }
}

/// \brief Coarse distance class from RSSI.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Proximity {
    Near,
    Mid,
    Far,
}

/// \brief Classifies an RSSI in dBm.
pub fn proximity(dbm: i8) -> Proximity {
    if dbm >= NEAR_MIN_DBM {
        Proximity::Near
    } else if dbm >= MID_MIN_DBM {
        Proximity::Mid
    } else {
        Proximity::Far
    }
}

/// \brief Direction finder over `BEARING_SLOTS` slots of `DEGREES_PER_SLOT`.
///
/// Each slot keeps the mean of its samples.
pub struct Bearing {
    polarity: Polarity,
    sum: [i64; BEARING_SLOTS],
    count: [u32; BEARING_SLOTS],
}

impl Bearing {
    /// \brief Creates a finder without samples.
    /// \param polarity `HigherIsCloser` for RSSI, `LowerIsCloser` for distance.
    pub const fn new(polarity: Polarity) -> Self {
        Self {
            polarity,
            sum: [0; BEARING_SLOTS],
            count: [0; BEARING_SLOTS],
        }
    }

    /// \brief Adds a sample to a slot; a slot outside the range is ignored.
    pub fn add(&mut self, slot: usize, value: i32) {
        if slot < BEARING_SLOTS {
            self.sum[slot] += i64::from(value);
            self.count[slot] += 1;
        }
    }

    /// \brief Mean of a slot, `None` without samples.
    pub fn mean(&self, slot: usize) -> Option<i32> {
        let count = *self.count.get(slot)?;
        (count > 0).then(|| (self.sum[slot] / i64::from(count)) as i32)
    }

    /// \brief Slot pointing at the target and its confidence.
    /// \return The closest slot (first one on a tie) and how much closer it is
    /// than the opposite slot, or `None` while a slot has no sample.
    pub fn best(&self) -> Option<(usize, i32)> {
        let mut means = [0; BEARING_SLOTS];
        for (slot, mean) in means.iter_mut().enumerate() {
            *mean = self.mean(slot)?;
        }
        let mut best = 0;
        for slot in 1..BEARING_SLOTS {
            if self.polarity.closer_by(means[slot], means[best]) > 0 {
                best = slot;
            }
        }
        let opposite = (best + OPPOSITE_OFFSET) % BEARING_SLOTS;
        Some((best, self.polarity.closer_by(means[best], means[opposite])))
    }
}

/// \brief Base-2 logarithm in fixed point with `LOG2_FRAC_BITS` fraction bits.
/// \param x Value, at least 1.
fn log2_fixed(x: u32) -> u32 {
    let int = u32::BITS - 1 - x.leading_zeros();
    let one = 1u64 << LOG2_MANT_BITS;
    let mut mant = (u64::from(x) << LOG2_MANT_BITS) >> int;
    let mut frac = 0;
    for bit in (0..LOG2_FRAC_BITS).rev() {
        mant = (mant * mant) >> LOG2_MANT_BITS;
        if mant >= 2 * one {
            mant >>= 1;
            frac |= 1 << bit;
        }
    }
    (int << LOG2_FRAC_BITS) | frac
}

/// \brief Proximity score of an FTM distance on a log scale.
/// \param cm Distance in cm.
/// \return `SCORE_MAX` at `FTM_NEAR_CM` and below, 0 at `FTM_FAR_CM` and above.
pub fn ftm_score(cm: i32) -> u8 {
    let log = |cm: i32| u64::from(log2_fixed(cm.clamp(FTM_NEAR_CM, FTM_FAR_CM) as u32));
    let span = log(FTM_FAR_CM) - log(FTM_NEAR_CM);
    let num = (log(FTM_FAR_CM) - log(cm)) * u64::from(SCORE_MAX);
    ((num + span / 2) / span) as u8
}

/// \brief Proximity score of an RSSI, linear in dB.
/// \param dbm RSSI in dBm.
/// \return `SCORE_MAX` at `RSSI_STRONG_DBM` and above, 0 at `RSSI_WEAK_DBM` and below.
pub fn rssi_score(dbm: i8) -> u8 {
    let span = i32::from(RSSI_STRONG_DBM) - i32::from(RSSI_WEAK_DBM);
    let above = i32::from(dbm.clamp(RSSI_WEAK_DBM, RSSI_STRONG_DBM)) - i32::from(RSSI_WEAK_DBM);
    ((above * i32::from(SCORE_MAX) + span / 2) / span) as u8
}

/// \brief Proximity level shown to the user.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    RightHere,
    VeryClose,
    Close,
    Nearby,
    Far,
    NoSignal,
}

/// \brief Level of a proximity score; `None` is `Level::NoSignal`.
pub fn level(score: Option<u8>) -> Level {
    match score {
        None => Level::NoSignal,
        Some(s) if s >= RIGHT_HERE_MIN => Level::RightHere,
        Some(s) if s >= VERY_CLOSE_MIN => Level::VeryClose,
        Some(s) if s >= CLOSE_MIN => Level::Close,
        Some(s) if s >= NEARBY_MIN => Level::Nearby,
        Some(_) => Level::Far,
    }
}

/// \brief Find-me code from the leading `CODE_BITS` bits of four bytes.
pub fn code_from_bytes(bytes: &[u8; 4]) -> Code {
    let bits = u32::from_be_bytes(*bytes) >> (u32::BITS as usize - CODE_BITS);
    core::array::from_fn(|i| {
        let shift = (CODE_LEN - 1 - i) * CODE_BITS_PER_CHAR;
        CODE_ALPHABET[((bits >> shift) & CODE_CHAR_MASK) as usize]
    })
}

/// \brief Find-me code a target derives from the nonce of a request.
pub fn code_from_nonce(nonce: &[u8; NONCE_LEN]) -> Code {
    code_from_bytes(nonce)
}

/// \brief Parses a code case-insensitively, reading O as 0 and I or L as 1.
/// \return The canonical upper-case code, `None` on a wrong length or
/// character.
pub fn parse_code(text: &str) -> Option<Code> {
    let bytes = text.as_bytes();
    if bytes.len() != CODE_LEN {
        return None;
    }
    let mut code = [0; CODE_LEN];
    for (out, &byte) in code.iter_mut().zip(bytes) {
        let canonical = match byte.to_ascii_uppercase() {
            b'O' => b'0',
            b'I' | b'L' => b'1',
            other => other,
        };
        if !CODE_ALPHABET.contains(&canonical) {
            return None;
        }
        *out = canonical;
    }
    Some(code)
}

/// \brief Builds `FM:<code>:<name>` within `SSID_MAX_LEN` bytes.
///
/// The name is cut at a character boundary; control characters in it become
/// `CONTROL_MARK`.
pub fn build_ssid(code: &Code, name: &str) -> String {
    let mut ssid = String::with_capacity(SSID_MAX_LEN);
    ssid.push_str(SSID_PREFIX);
    ssid.extend(code.iter().map(|&b| char::from(b)));
    ssid.push(SSID_SEPARATOR);
    for c in name.chars() {
        let c = if c.is_control() { CONTROL_MARK } else { c };
        if ssid.len() + c.len_utf8() > SSID_MAX_LEN {
            break;
        }
        ssid.push(c);
    }
    ssid
}

/// \brief Splits a find-me SSID into code and name.
/// \return `None` for an SSID without prefix, separator or valid code.
pub fn parse_ssid(ssid: &str) -> Option<(Code, &str)> {
    let (code, name) = ssid.strip_prefix(SSID_PREFIX)?.split_once(SSID_SEPARATOR)?;
    Some((parse_code(code)?, name))
}

/// \brief Reasons a find-me request payload is rejected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PayloadError {
    /// The payload is not `REQUEST_LEN` bytes long.
    Length,
    /// The version byte is not `REQUEST_VERSION`.
    Version,
}

/// \brief Encodes a find-me request: version byte, then the nonce.
pub fn encode_request(nonce: [u8; NONCE_LEN]) -> [u8; REQUEST_LEN] {
    let mut payload = [REQUEST_VERSION; REQUEST_LEN];
    payload[1..].copy_from_slice(&nonce);
    payload
}

/// \brief Decodes a find-me request.
/// \return The nonce, or why the payload is rejected.
pub fn decode_request(payload: &[u8]) -> Result<[u8; NONCE_LEN], PayloadError> {
    let (&version, nonce) = payload.split_first().ok_or(PayloadError::Length)?;
    let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| PayloadError::Length)?;
    if version != REQUEST_VERSION {
        return Err(PayloadError::Version);
    }
    Ok(nonce)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ftm_empty_window_has_no_estimate() {
        assert_eq!(FtmFilter::new().estimate(), None);
    }

    #[test]
    fn ftm_estimate_is_window_minimum() {
        let mut f = FtmFilter::new();
        for cm in [500, 320, 410] {
            f.push(cm);
        }
        assert_eq!(f.estimate(), Some(320));
    }

    #[test]
    fn ftm_drops_oldest_sample() {
        let mut f = FtmFilter::new();
        f.push(100);
        for _ in 0..FTM_WINDOW {
            f.push(700);
        }
        assert_eq!(f.estimate(), Some(700));
    }

    #[test]
    fn ftm_clamps_negative_to_zero() {
        let mut f = FtmFilter::new();
        f.push(250);
        f.push(-40);
        assert_eq!(f.estimate(), Some(0));
    }

    #[test]
    fn rssi_empty_has_no_value() {
        assert_eq!(RssiFilter::new().value(), None);
    }

    #[test]
    fn rssi_first_sample_seeds_average() {
        let mut f = RssiFilter::new();
        f.push(-70);
        assert_eq!(f.value(), Some(-70));
    }

    #[test]
    fn rssi_smooths_and_converges() {
        let mut f = RssiFilter::new();
        f.push(-80);
        f.push(-40);
        assert_eq!(f.value(), Some(-70));
        for _ in 0..50 {
            f.push(-40);
        }
        assert_eq!(f.value(), Some(-40));
    }

    #[test]
    fn trend_first_value_is_steady() {
        assert_eq!(TrendTracker::rssi().update(-70), Trend::Steady);
    }

    #[test]
    fn trend_rssi_hysteresis() {
        let mut t = TrendTracker::rssi();
        t.update(-70);
        assert_eq!(t.update(-68), Trend::Steady);
        assert_eq!(t.update(-72), Trend::Steady);
        assert_eq!(t.update(-67), Trend::Warmer);
        assert_eq!(t.update(-69), Trend::Steady);
        assert_eq!(t.update(-70), Trend::Colder);
    }

    #[test]
    fn trend_distance_lower_is_warmer() {
        let mut t = TrendTracker::distance();
        t.update(1000);
        assert_eq!(t.update(950), Trend::Steady);
        assert_eq!(t.update(900), Trend::Warmer);
        assert_eq!(t.update(1000), Trend::Colder);
    }

    #[test]
    fn trend_slow_drift_does_not_flip() {
        let mut t = TrendTracker::distance();
        t.update(1000);
        for cm in [1030, 1060, 1090] {
            assert_eq!(t.update(cm), Trend::Steady);
        }
    }

    #[test]
    fn proximity_thresholds() {
        assert_eq!(proximity(-45), Proximity::Near);
        assert_eq!(proximity(NEAR_MIN_DBM), Proximity::Near);
        assert_eq!(proximity(NEAR_MIN_DBM - 1), Proximity::Mid);
        assert_eq!(proximity(MID_MIN_DBM), Proximity::Mid);
        assert_eq!(proximity(MID_MIN_DBM - 1), Proximity::Far);
    }

    fn filled(polarity: Polarity, values: [i32; BEARING_SLOTS]) -> Bearing {
        let mut b = Bearing::new(polarity);
        for (slot, v) in values.into_iter().enumerate() {
            b.add(slot, v);
        }
        b
    }

    #[test]
    fn bearing_needs_every_slot() {
        let mut b = Bearing::new(Polarity::HigherIsCloser);
        for slot in 0..BEARING_SLOTS - 1 {
            b.add(slot, -60);
        }
        assert_eq!(b.best(), None);
        b.add(BEARING_SLOTS - 1, -60);
        assert!(b.best().is_some());
    }

    #[test]
    fn bearing_ignores_out_of_range_slot() {
        let mut b = Bearing::new(Polarity::HigherIsCloser);
        b.add(BEARING_SLOTS, -60);
        assert_eq!(b.mean(BEARING_SLOTS), None);
    }

    #[test]
    fn bearing_rssi_strongest_slot_and_opposite_confidence() {
        let b = filled(
            Polarity::HigherIsCloser,
            [-70, -65, -55, -62, -68, -75, -80, -72],
        );
        assert_eq!(b.best(), Some((2, 25)));
    }

    #[test]
    fn bearing_distance_shortest_slot_and_wraparound_opposite() {
        let b = filled(
            Polarity::LowerIsCloser,
            [900, 800, 700, 650, 600, 550, 300, 850],
        );
        assert_eq!(b.best(), Some((6, 400)));
    }

    #[test]
    fn bearing_slot_uses_mean() {
        let mut b = Bearing::new(Polarity::HigherIsCloser);
        b.add(0, -50);
        b.add(0, -70);
        assert_eq!(b.mean(0), Some(-60));
    }

    #[test]
    fn code_from_bytes_uses_leading_20_bits() {
        assert_eq!(&code_from_bytes(&[0, 0, 0, 0]), b"0000");
        assert_eq!(&code_from_bytes(&[0xFF, 0xFF, 0xF0, 0x00]), b"ZZZZ");
        assert_eq!(
            code_from_bytes(&[0x12, 0x34, 0x5F, 0xFF]),
            code_from_bytes(&[0x12, 0x34, 0x50, 0x00])
        );
        assert_eq!(&code_from_bytes(&[0x08, 0x86, 0x40, 0x00]), b"1234");
    }

    #[test]
    fn code_from_nonce_matches_bytes() {
        let nonce = [0xDE, 0xAD, 0xBE, 0xEF];
        assert_eq!(code_from_nonce(&nonce), code_from_bytes(&nonce));
    }

    #[test]
    fn code_roundtrip() {
        let code = code_from_bytes(&[0xA5, 0x3C, 0x96, 0x01]);
        let text = core::str::from_utf8(&code).unwrap();
        assert_eq!(parse_code(text), Some(code));
    }

    #[test]
    fn parse_code_lowercase_and_substitutions() {
        assert_eq!(parse_code("abcz"), Some(*b"ABCZ"));
        assert_eq!(parse_code("oIlO"), Some(*b"0110"));
    }

    #[test]
    fn parse_code_rejects_bad_input() {
        assert_eq!(parse_code("ABC"), None);
        assert_eq!(parse_code("ABCDE"), None);
        assert_eq!(parse_code("ABU0"), None);
        assert_eq!(parse_code("AB-0"), None);
        assert_eq!(parse_code("ÄBC"), None);
    }

    #[test]
    fn ssid_build_and_parse() {
        let ssid = build_ssid(b"7K2Q", "krim");
        assert_eq!(ssid, "FM:7K2Q:krim");
        assert_eq!(parse_ssid(&ssid), Some((*b"7K2Q", "krim")));
    }

    #[test]
    fn ssid_truncates_to_max_len() {
        let ssid = build_ssid(b"7K2Q", "abcdefghijklmnopqrstuvwxyz0123456789");
        assert_eq!(ssid.len(), SSID_MAX_LEN);
        assert_eq!(ssid, "FM:7K2Q:abcdefghijklmnopqrstuvwx");
    }

    #[test]
    fn ssid_truncates_at_char_boundary() {
        // 8 header bytes + 23 ASCII bytes leaves 1 byte, too few for 'ü'.
        let name = "abcdefghijklmnopqrstuvwü";
        let ssid = build_ssid(b"7K2Q", name);
        assert_eq!(ssid, "FM:7K2Q:abcdefghijklmnopqrstuvw");
        assert_eq!(ssid.len(), SSID_MAX_LEN - 1);
    }

    #[test]
    fn ssid_replaces_control_chars() {
        assert_eq!(build_ssid(b"0000", "a\nb\x07"), "FM:0000:a?b?");
    }

    #[test]
    fn parse_ssid_keeps_separator_in_name() {
        assert_eq!(parse_ssid("FM:0000:a:b"), Some((*b"0000", "a:b")));
    }

    #[test]
    fn parse_foreign_ssid_is_none() {
        assert_eq!(parse_ssid("eduroam"), None);
        assert_eq!(parse_ssid("FM:radio"), None);
        assert_eq!(parse_ssid("FM:UUUU:name"), None);
        assert_eq!(parse_ssid("FM:12345:name"), None);
        assert_eq!(parse_ssid("fm:1234:name"), None);
    }

    #[test]
    fn request_roundtrip() {
        let nonce = [1, 2, 3, 4];
        let payload = encode_request(nonce);
        assert_eq!(payload, [REQUEST_VERSION, 1, 2, 3, 4]);
        assert_eq!(decode_request(&payload), Ok(nonce));
    }

    #[test]
    fn request_errors() {
        assert_eq!(decode_request(&[]), Err(PayloadError::Length));
        assert_eq!(
            decode_request(&[REQUEST_VERSION, 1, 2, 3]),
            Err(PayloadError::Length)
        );
        assert_eq!(
            decode_request(&[REQUEST_VERSION, 1, 2, 3, 4, 5]),
            Err(PayloadError::Length)
        );
        assert_eq!(
            decode_request(&[REQUEST_VERSION + 1, 1, 2, 3, 4]),
            Err(PayloadError::Version)
        );
    }

    #[test]
    fn log2_fixed_exact_powers_and_fraction() {
        assert_eq!(log2_fixed(1), 0);
        assert_eq!(log2_fixed(1024), 10 << LOG2_FRAC_BITS);
        // log2(3) = 1.58496 -> 103872.5 in Q16.
        assert!(log2_fixed(3).abs_diff(103_872) <= 1);
    }

    #[test]
    fn ftm_score_log_scale() {
        assert_eq!(ftm_score(0), SCORE_MAX);
        assert_eq!(ftm_score(FTM_NEAR_CM), SCORE_MAX);
        assert_eq!(ftm_score(100), 83);
        assert_eq!(ftm_score(200), 66);
        assert_eq!(ftm_score(500), 44);
        assert_eq!(ftm_score(1000), 27);
        assert_eq!(ftm_score(FTM_FAR_CM), 0);
        assert_eq!(ftm_score(-5), SCORE_MAX);
        assert_eq!(ftm_score(i32::MAX), 0);
    }

    #[test]
    fn ftm_score_falls_with_distance() {
        let mut last = SCORE_MAX;
        for cm in (FTM_NEAR_CM..=FTM_FAR_CM).step_by(10) {
            let s = ftm_score(cm);
            assert!(s <= last, "{cm}");
            last = s;
        }
    }

    #[test]
    fn rssi_score_linear() {
        assert_eq!(rssi_score(RSSI_STRONG_DBM), SCORE_MAX);
        assert_eq!(rssi_score(-20), SCORE_MAX);
        assert_eq!(rssi_score(-60), 64);
        assert_eq!(rssi_score(-80), 27);
        assert_eq!(rssi_score(RSSI_WEAK_DBM), 0);
        assert_eq!(rssi_score(i8::MIN), 0);
    }

    #[test]
    fn level_thresholds() {
        assert_eq!(level(None), Level::NoSignal);
        assert_eq!(level(Some(SCORE_MAX)), Level::RightHere);
        assert_eq!(level(Some(RIGHT_HERE_MIN)), Level::RightHere);
        assert_eq!(level(Some(RIGHT_HERE_MIN - 1)), Level::VeryClose);
        assert_eq!(level(Some(VERY_CLOSE_MIN)), Level::VeryClose);
        assert_eq!(level(Some(VERY_CLOSE_MIN - 1)), Level::Close);
        assert_eq!(level(Some(CLOSE_MIN)), Level::Close);
        assert_eq!(level(Some(CLOSE_MIN - 1)), Level::Nearby);
        assert_eq!(level(Some(NEARBY_MIN)), Level::Nearby);
        assert_eq!(level(Some(NEARBY_MIN - 1)), Level::Far);
        assert_eq!(level(Some(0)), Level::Far);
    }

    #[test]
    fn level_thresholds_match_mappings() {
        assert_eq!(level(Some(ftm_score(90))), Level::RightHere);
        assert_eq!(level(Some(ftm_score(200))), Level::VeryClose);
        assert_eq!(level(Some(ftm_score(500))), Level::Close);
        assert_eq!(level(Some(ftm_score(1000))), Level::Nearby);
        assert_eq!(level(Some(rssi_score(-48))), Level::RightHere);
        assert_eq!(level(Some(rssi_score(-90))), Level::Far);
    }
}
