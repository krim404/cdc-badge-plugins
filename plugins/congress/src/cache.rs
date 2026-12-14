//! \file
//! \brief On-badge cache of schedule and info: vFAT files plus the sync time in NVS.

use crate::core::hash::{fnv1a64, FNV_SEED};
use crate::schedule::model::Schedule;

/// \brief Whether `u.bin` belongs to the index: every non-empty UID hashes to its event key.
pub fn uids_match(s: &Schedule) -> bool {
    s.uids.len() == s.events.len()
        && s.uids
            .iter()
            .zip(&s.events)
            .all(|(u, e)| u.is_empty() || fnv1a64(FNV_SEED, u.as_bytes()) == e.key)
}

use crate::consts::BUCKET_TAG_LEN as TAG_LEN;

/// \brief Bucket file content: the schedule's `src_hash` followed by the descriptions.
pub fn tag_bucket(src_hash: u64, body: &[u8]) -> alloc::vec::Vec<u8> {
    let mut f = alloc::vec::Vec::with_capacity(TAG_LEN + body.len());
    f.extend_from_slice(&src_hash.to_le_bytes());
    f.extend_from_slice(body);
    f
}

/// \brief The descriptions of a bucket file, `None` when it belongs to another schedule.
pub fn untag_bucket(src_hash: u64, file: &[u8]) -> Option<&[u8]> {
    let (tag, body) = file.split_first_chunk::<TAG_LEN>()?;
    (u64::from_le_bytes(*tag) == src_hash).then_some(body)
}

#[cfg(target_arch = "wasm32")]
mod io {
    use super::{tag_bucket, uids_match, untag_bucket, TAG_LEN};
    use crate::consts::{
        BUCKETS_MAX, BUCKET_MAX, FILE_INDEX, FILE_UIDS, INDEX_MAX_BYTES, INFO_MAX_BYTES,
        NVS_SCHED_AT, UIDS_MAX_BYTES,
    };
    use crate::info::store::{self, FILE_NAME as FILE_INFO};
    use crate::info::InfoCache;
    use crate::prefs::{self, absent_ok, or_log};
    use crate::schedule::model::Schedule;
    use crate::schedule::store::{decode_index, decode_uids, encode_index, encode_uids};
    use alloc::vec::Vec;
    use cdc_badge_plugin::{fs, nvs, Error, Result};

    fn bucket_name(i: usize) -> alloc::string::String {
        alloc::format!("d{i}.bin")
    }

    /// \brief Whole file up to `max` bytes; `None` when missing, unreadable or larger than `max`.
    fn read_file(name: &str, max: usize) -> Option<Vec<u8>> {
        let size = or_log(name, fs::size(name)).filter(|&n| n <= max)?;
        or_log(name, fs::read(name, size))
    }

    /// \brief The cached index without UIDs.
    pub fn load_index() -> Option<Schedule> {
        decode_index(&read_file(FILE_INDEX, INDEX_MAX_BYTES)?).ok()
    }

    /// \brief The cached schedule; the UIDs are empty when `u.bin` is missing, damaged or belongs to another index.
    pub fn load_schedule() -> Option<Schedule> {
        let mut s = load_index()?;
        s.uids = read_file(FILE_UIDS, UIDS_MAX_BYTES)
            .and_then(|b| decode_uids(&b, s.events.len()).ok())
            .unwrap_or_default();
        if !uids_match(&s) {
            s.uids.clear();
        }
        Some(s)
    }

    /// \brief Description bucket `i` of the schedule with `src_hash`; `None` when it is of another one.
    pub fn load_bucket(i: u8, src_hash: u64) -> Option<Vec<u8>> {
        let i = usize::from(i);
        (i < BUCKETS_MAX).then_some(())?;
        let file = read_file(&bucket_name(i), BUCKET_MAX + TAG_LEN)?;
        untag_bucket(src_hash, &file).map(<[u8]>::to_vec)
    }

    /// \brief Store buckets and UIDs first and the index last, then delete unused bucket files.
    pub fn save_schedule(s: &Schedule, buckets: &[Vec<u8>]) -> Result<()> {
        if buckets.len() > BUCKETS_MAX {
            return Err(Error::InvalidArg);
        }
        for (i, b) in buckets.iter().enumerate() {
            fs::write(&bucket_name(i), &tag_bucket(s.src_hash, b))?;
        }
        fs::write(FILE_UIDS, &encode_uids(s))?;
        fs::write(FILE_INDEX, &encode_index(s))?;
        for i in buckets.len()..BUCKETS_MAX {
            absent_ok(fs::remove(&bucket_name(i)))?;
        }
        Ok(())
    }

    /// \brief Bytes of all cache files.
    pub fn bytes() -> usize {
        [FILE_INDEX, FILE_UIDS, FILE_INFO]
            .into_iter()
            .map(alloc::string::String::from)
            .chain((0..BUCKETS_MAX).map(bucket_name))
            .filter_map(|name| or_log(&name, fs::size(&name)))
            .sum()
    }

    pub fn load_info() -> Option<InfoCache> {
        store::decode(&read_file(FILE_INFO, INFO_MAX_BYTES)?)
    }

    pub fn save_info(c: &InfoCache) -> Result<()> {
        fs::write(FILE_INFO, &store::encode(c))
    }

    /// \brief Unix time of the last successful schedule sync.
    pub fn schedule_at() -> Option<i64> {
        prefs::get_u32(NVS_SCHED_AT).map(i64::from)
    }

    pub fn set_schedule_at(t: i64) -> Result<()> {
        nvs::set_u32(
            NVS_SCHED_AT,
            u32::try_from(t).map_err(|_| Error::InvalidArg)?,
        )
    }
}

#[cfg(target_arch = "wasm32")]
pub use io::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::ical::IcalEvent;
    use crate::schedule::model::ScheduleBuilder;

    fn schedule(uids: &[&str]) -> Schedule {
        let mut b = ScheduleBuilder::new(2026);
        for (i, u) in uids.iter().enumerate() {
            b.add(
                IcalEvent {
                    uid: (*u).into(),
                    summary: "t".into(),
                    start: i as i64,
                    ..IcalEvent::default()
                },
                0,
            );
        }
        b.finish(0).0
    }

    #[test]
    fn bucket_tag_checked() {
        let f = tag_bucket(7, b"desc");
        assert_eq!(untag_bucket(7, &f), Some(&b"desc"[..]));
        assert_eq!(untag_bucket(8, &f), None);
        assert_eq!(untag_bucket(7, &f[..4]), None);
        assert_eq!(untag_bucket(0, &tag_bucket(0, b"")), Some(&b""[..]));
    }

    #[test]
    fn largest_cache_fits_the_quota() {
        use crate::consts::{
            quota_bytes, BUCKETS_MAX, BUCKET_MAX, FILES_QUOTA, INDEX_MAX_BYTES, INFO_MAX_BYTES,
            UIDS_MAX_BYTES,
        };
        let files = [INDEX_MAX_BYTES, UIDS_MAX_BYTES, INFO_MAX_BYTES]
            .map(quota_bytes)
            .iter()
            .sum::<usize>()
            + BUCKETS_MAX * quota_bytes(BUCKET_MAX + TAG_LEN);
        assert!(files <= FILES_QUOTA, "{files}");
    }

    #[test]
    fn uids_belong_to_index() {
        let mut s = schedule(&["a", "b"]);
        assert!(uids_match(&s));
        s.uids.swap(0, 1);
        assert!(!uids_match(&s));
        s.uids.pop();
        assert!(!uids_match(&s));
    }
}
