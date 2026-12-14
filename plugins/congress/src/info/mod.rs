//! \file
//! \brief Info screen data: weather, infodesk posts, countdown and cache.

pub mod countdown;
pub mod posts;
pub mod store;
pub mod weather;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;
use serde::de::{Deserialize, Deserializer, IgnoredAny, SeqAccess, Visitor};

pub use countdown::Phase;
pub use posts::Post;
pub use weather::Weather;

/// \brief Everything the info screen shows, as cached between visits.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InfoCache {
    pub fetched_at: i64,
    pub weather: Option<Weather>,
    pub posts: Vec<Post>,
    pub masto_id: Option<String>,
    /// Mastodon account the posts belong to, `user@host`.
    pub account: String,
}

/// \brief The first `N` elements of a JSON array; the other elements are skipped without being stored.
#[derive(Debug)]
pub struct FirstN<T, const N: usize>(pub Vec<T>);

impl<T, const N: usize> Default for FirstN<T, N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for FirstN<T, N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Seq<T, const N: usize>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for Seq<T, N> {
            type Value = FirstN<T, N>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while out.len() < N {
                    match seq.next_element()? {
                        Some(v) => out.push(v),
                        None => return Ok(FirstN(out)),
                    }
                }
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(FirstN(out))
            }
        }

        d.deserialize_seq(Seq(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_n_keeps_the_head_and_skips_the_rest() {
        let v: FirstN<u8, 2> = serde_json::from_str("[1,2,[3],{\"a\":4}]").unwrap();
        assert_eq!(v.0, [1, 2]);
        let v: FirstN<u8, 5> = serde_json::from_str("[1]").unwrap();
        assert_eq!(v.0, [1]);
        assert!(serde_json::from_str::<FirstN<u8, 2>>("{}").is_err());
    }
}
