//! \file
//! \brief Alarm book operations against the firmware alarm API.

use super::alarms::AlarmError;
use cdc_badge_plugin::ffi::{HOST_ERR_BUSY, HOST_ERR_INVALID_ARG, HOST_ERR_NO_MEMORY};

/// \brief Map a failed `add_once` host code to an [`AlarmError`].
pub fn map_add_error(code: i32) -> AlarmError {
    match code {
        HOST_ERR_BUSY => AlarmError::ClockUnset,
        HOST_ERR_NO_MEMORY => AlarmError::Full,
        HOST_ERR_INVALID_ARG => AlarmError::TooLate,
        other => AlarmError::Host(other),
    }
}

/// \brief An alarm can only be set while the clock is set.
pub fn require_clock(clock_set: bool) -> Result<(), AlarmError> {
    if clock_set {
        Ok(())
    } else {
        Err(AlarmError::ClockUnset)
    }
}

#[cfg(target_arch = "wasm32")]
mod sdk {
    use super::{map_add_error, require_clock};
    use crate::i18n::Tr;
    use crate::mine::alarms::{label, ring_time, AlarmBook, AlarmChange, AlarmEntry, AlarmError};
    use crate::schedule::model::Schedule;
    use alloc::vec::Vec;
    use cdc_badge_plugin::{alarm, time, Error};

    fn remove_id(id: u32) -> Result<(), AlarmError> {
        match alarm::remove(id) {
            Ok(()) | Err(Error::NotFound) => Ok(()),
            Err(e) => Err(AlarmError::Host(e.code())),
        }
    }

    /// \brief Set the alarm of event `i`, replacing an existing one of the same event.
    pub fn set(
        book: &mut AlarmBook,
        s: &Schedule,
        i: usize,
        travel_min: u16,
        tr: &dyn Tr,
        offset_s: i32,
    ) -> Result<(), AlarmError> {
        require_clock(time::is_time_set())?;
        let ev = s.events.get(i).ok_or(AlarmError::TooLate)?;
        let ring = ring_time(ev.start, travel_min);
        if ring <= time::unix_time() {
            return Err(AlarmError::TooLate);
        }
        let text = label(tr, s, i, offset_s);
        let old = book.get(ev.key).copied();
        clear(book, ev.key)?;
        match alarm::add_once(ring, &text) {
            Ok(id) => {
                book.upsert(AlarmEntry {
                    key: ev.key,
                    travel_min,
                    id,
                    ring,
                });
                Ok(())
            }
            Err(e) => {
                if let Some(old) = old {
                    restore(book, old, &text);
                }
                Err(map_add_error(e.code()))
            }
        }
    }

    /// \brief Best effort: add the alarm of `old` again after a failed replace.
    fn restore(book: &mut AlarmBook, old: AlarmEntry, text: &str) {
        if old.ring <= time::unix_time() {
            return;
        }
        if let Ok(id) = alarm::add_once(old.ring, text) {
            book.upsert(AlarmEntry { id, ..old });
        }
    }

    /// \brief Whether the user disabled the firmware alarm `id`; the SDK cannot disable a new alarm.
    fn user_disabled(id: u32) -> bool {
        alarm::list().is_ok_and(|live| live.iter().any(|a| a.id == id && !a.enabled))
    }

    /// \brief Delete the alarm of event `key`, if any.
    pub fn clear(book: &mut AlarmBook, key: u64) -> Result<(), AlarmError> {
        if let Some(e) = book.get(key) {
            remove_id(e.id)?;
            book.remove(key);
        }
        Ok(())
    }

    /// \brief Carry out `changes` from `after_sync`; returns (moved, removed).
    pub fn apply(
        book: &mut AlarmBook,
        changes: &[AlarmChange],
        s: &Schedule,
        tr: &dyn Tr,
        offset_s: i32,
    ) -> (u16, u16) {
        let (mut moved, mut removed) = (0, 0);
        for change in changes {
            match *change {
                AlarmChange::Keep => {}
                AlarmChange::Remove(e) => {
                    if clear(book, e.key).is_ok() {
                        removed += 1;
                    }
                }
                AlarmChange::Move { idx, entry } => {
                    if user_disabled(entry.id) {
                        continue;
                    }
                    if set(book, s, idx, entry.travel_min, tr, offset_s).is_ok() {
                        moved += 1;
                    } else if clear(book, entry.key).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
        (moved, removed)
    }

    /// \brief Drop entries whose alarm is gone from the firmware (rung or deleted by the user).
    pub fn prune(book: &mut AlarmBook) {
        if let Ok(live) = alarm::list() {
            let live: Vec<(u32, i64)> = live.iter().map(|a| (a.id, a.unix_time)).collect();
            book.retain_live(&live);
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use sdk::{apply, clear, prune, set};

#[cfg(test)]
mod tests {
    use super::*;
    use cdc_badge_plugin::ffi::{HOST_ERR_BUSY, HOST_ERR_INVALID_ARG, HOST_ERR_NO_MEMORY};

    #[test]
    fn busy_maps_to_clock_unset() {
        assert_eq!(map_add_error(HOST_ERR_BUSY), AlarmError::ClockUnset);
        assert_eq!(map_add_error(HOST_ERR_NO_MEMORY), AlarmError::Full);
        assert_eq!(map_add_error(HOST_ERR_INVALID_ARG), AlarmError::TooLate);
        assert_eq!(map_add_error(-99), AlarmError::Host(-99));
    }

    #[test]
    fn unset_clock_blocks_setting() {
        assert_eq!(require_clock(false), Err(AlarmError::ClockUnset));
        assert_eq!(require_clock(true), Ok(()));
    }
}
