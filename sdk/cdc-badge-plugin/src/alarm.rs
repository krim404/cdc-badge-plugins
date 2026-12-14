//! \file
//! \brief Alarms of the plugin, stored and rung by the firmware.
//!
//! Requires the manifest capability `alarm: true`. An alarm rings whether the
//! plugin is loaded or not: the frontlight blinks and an alarm view shows the
//! time and the label, also on the locked badge. The user stops it with Y or a
//! long press of N and snoozes it with N; the plugin is not notified. While the
//! clock is not set no alarm rings and adding fails with [`Error::Busy`]. A
//! one-shot alarm is deleted once it has rung. The user can disable and delete
//! plugin alarms in the Alarms menu; uninstalling the plugin deletes them. The
//! user and all plugins share one pool of [`MAX_ALARMS`] alarms. A plugin sees
//! and changes only its own.

use crate::{check, cstring, ffi, Error, Result};
use alloc::string::String;
use alloc::vec::Vec;

/// Label characters the firmware keeps (CP437; control characters and
/// characters without a CP437 glyph are dropped).
pub const LABEL_MAX: usize = ffi::HOST_ALARM_LABEL_MAX as usize;
/// Alarms of the user and all plugins together.
pub const MAX_ALARMS: usize = ffi::HOST_ALARM_MAX as usize;

/// Weekday bit for [`add_repeat`].
pub const SUNDAY: u8 = ffi::HOST_ALARM_DAY_SUN as u8;
/// Weekday bit for [`add_repeat`].
pub const MONDAY: u8 = ffi::HOST_ALARM_DAY_MON as u8;
/// Weekday bit for [`add_repeat`].
pub const TUESDAY: u8 = ffi::HOST_ALARM_DAY_TUE as u8;
/// Weekday bit for [`add_repeat`].
pub const WEDNESDAY: u8 = ffi::HOST_ALARM_DAY_WED as u8;
/// Weekday bit for [`add_repeat`].
pub const THURSDAY: u8 = ffi::HOST_ALARM_DAY_THU as u8;
/// Weekday bit for [`add_repeat`].
pub const FRIDAY: u8 = ffi::HOST_ALARM_DAY_FRI as u8;
/// Weekday bit for [`add_repeat`].
pub const SATURDAY: u8 = ffi::HOST_ALARM_DAY_SAT as u8;
/// Every day of the week.
pub const EVERY_DAY: u8 = ffi::HOST_ALARM_DAYS_ALL as u8;

const LABEL_BYTES: usize = ffi::HOST_ALARM_LABEL_BYTES as usize;

/// \brief One alarm of the plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alarm {
    /// Id returned when the alarm was added.
    pub id: u32,
    /// One-shot alarm: ring time in Unix seconds; repeating alarm: 0.
    pub unix_time: i64,
    /// Local ring time.
    pub hour: u8,
    pub minute: u8,
    /// Weekday bits ([`SUNDAY`] ... [`SATURDAY`]); 0 for a one-shot alarm.
    pub days: u8,
    /// `false` after the user disabled it.
    pub enabled: bool,
    /// Label as the firmware stored it.
    pub label: String,
}

fn id_result(rc: i32) -> Result<u32> {
    if rc > 0 {
        Ok(rc as u32)
    } else {
        Err(Error::from_code(rc))
    }
}

/// \brief Add a one-shot alarm.
/// \param unix_time Ring time in Unix seconds, after now.
/// \param label Shown when the alarm rings; may be empty.
/// \return The alarm id; `Err(Error::Busy)` while the clock is not set,
///         `Err(Error::InvalidArg)` for a time not after now,
///         `Err(Error::NoMemory)` when the pool of [`MAX_ALARMS`] is full.
pub fn add_once(unix_time: i64, label: &str) -> Result<u32> {
    let l = cstring(label)?;
    id_result(unsafe { ffi::host_alarm_add_once(unix_time, l.as_ptr()) })
}

/// \brief Add an alarm that rings at local `hour`:`minute` on the given days.
/// \param days Weekday bits, at least one (e.g. `MONDAY | FRIDAY`, [`EVERY_DAY`]).
/// \param label Shown when the alarm rings; may be empty.
/// \return The alarm id; `Err(Error::Busy)` while the clock is not set,
///         `Err(Error::InvalidArg)` for an invalid time or no day,
///         `Err(Error::NoMemory)` when the pool of [`MAX_ALARMS`] is full.
pub fn add_repeat(hour: u8, minute: u8, days: u8, label: &str) -> Result<u32> {
    let l = cstring(label)?;
    id_result(unsafe { ffi::host_alarm_add_repeat(hour, minute, days, l.as_ptr()) })
}

/// \brief Delete alarm `id`; `Err(Error::NotFound)` if the plugin has no such alarm.
pub fn remove(id: u32) -> Result<()> {
    check(unsafe { ffi::host_alarm_remove(id) })
}

/// \brief Delete every alarm of the plugin.
pub fn clear() -> Result<()> {
    check(unsafe { ffi::host_alarm_clear() })
}

/// \brief The alarms of the plugin.
pub fn list() -> Result<Vec<Alarm>> {
    let mut raw: Vec<ffi::HostAlarm> = crate::zeroed_vec(MAX_ALARMS);
    let mut count: usize = MAX_ALARMS;
    check(unsafe { ffi::host_alarm_list(raw.as_mut_ptr(), &mut count) })?;
    raw.truncate(count.min(MAX_ALARMS));
    Ok(raw
        .iter()
        .map(|a| {
            let end = a.label.iter().position(|&b| b == 0).unwrap_or(LABEL_BYTES);
            Alarm {
                id: a.id,
                unix_time: a.unix_time,
                hour: a.hour,
                minute: a.minute,
                days: a.day_mask,
                enabled: a.enabled != 0,
                label: String::from_utf8_lossy(&a.label[..end]).into_owned(),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    // host_alarm_t layout on wasm32 and in the firmware.
    #[test]
    fn host_alarm_layout_matches_c() {
        assert_eq!(offset_of!(ffi::HostAlarm, id), 8);
        assert_eq!(offset_of!(ffi::HostAlarm, hour), 12);
        assert_eq!(offset_of!(ffi::HostAlarm, enabled), 15);
        assert_eq!(offset_of!(ffi::HostAlarm, label), 16);
        assert_eq!(
            size_of::<ffi::HostAlarm>(),
            (16 + LABEL_BYTES).next_multiple_of(8)
        );
    }
}
