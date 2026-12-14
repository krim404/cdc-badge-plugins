//! \file
//! \brief Versioned binary encoding of the info cache (`info.bin`).

use super::{InfoCache, Post, Weather};
use crate::consts::{ICON_MAX, MASTO_ACCOUNT_MAX, MASTO_ID_MAX, POSTS_MAX, POST_TEXT_MAX};
use crate::core::bytes::{seal, unseal, Reader};
use alloc::string::String;
use alloc::vec::Vec;

pub const FILE_NAME: &str = "info.bin";
const MAGIC: &[u8; 2] = b"CI";
const VERSION: u8 = 2;
const FLAG_MEDIA_ONLY: u8 = 1;

fn put_opt<T>(out: &mut Vec<u8>, v: Option<T>, put: impl FnOnce(&mut Vec<u8>, T)) {
    out.push(u8::from(v.is_some()));
    if let Some(v) = v {
        put(out, v);
    }
}

fn get_opt<'a, T>(
    r: &mut Reader<'a>,
    get: impl FnOnce(&mut Reader<'a>) -> Option<T>,
) -> Option<Option<T>> {
    match r.u8()? {
        0 => Some(None),
        1 => get(r).map(Some),
        _ => None,
    }
}

fn put_str8(out: &mut Vec<u8>, s: &str) {
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

fn get_str8(r: &mut Reader, max: usize) -> Option<String> {
    let n = usize::from(r.u8()?);
    r.text(n, max)
}

fn put_weather(out: &mut Vec<u8>, w: &Weather) {
    for v in [w.temp_dc, w.later_min_dc, w.later_max_dc] {
        put_opt(out, v, |o, v| o.extend_from_slice(&v.to_le_bytes()));
    }
    put_opt(out, w.wind_kmh, |o, v| {
        o.extend_from_slice(&v.to_le_bytes())
    });
    put_str8(out, &w.icon);
}

fn get_weather(r: &mut Reader) -> Option<Weather> {
    let temp_dc = get_opt(r, Reader::i16)?;
    let later_min_dc = get_opt(r, Reader::i16)?;
    let later_max_dc = get_opt(r, Reader::i16)?;
    let wind_kmh = get_opt(r, Reader::u16)?;
    Some(Weather {
        temp_dc,
        icon: get_str8(r, ICON_MAX)?,
        wind_kmh,
        later_min_dc,
        later_max_dc,
    })
}

/// \brief Encode; weather icons and ids beyond their limits are dropped and the account is cut, so the result always decodes.
pub fn encode(c: &InfoCache) -> Vec<u8> {
    let mut o = Vec::new();
    o.extend_from_slice(MAGIC);
    o.push(VERSION);
    o.extend_from_slice(&c.fetched_at.to_le_bytes());
    let weather = c.weather.as_ref().filter(|w| w.icon.len() <= ICON_MAX);
    put_opt(&mut o, weather, put_weather);
    let posts = &c.posts[..c.posts.len().min(POSTS_MAX)];
    o.push(posts.len() as u8);
    for p in posts {
        let text = crate::core::bytes::truncate_utf8(&p.text, POST_TEXT_MAX);
        o.extend_from_slice(&p.created_at.to_le_bytes());
        o.push(if p.media_only { FLAG_MEDIA_ONLY } else { 0 });
        o.extend_from_slice(&(text.len() as u16).to_le_bytes());
        o.extend_from_slice(text.as_bytes());
    }
    let id = c.masto_id.as_deref().filter(|s| s.len() <= MASTO_ID_MAX);
    put_opt(&mut o, id, put_str8);
    put_str8(
        &mut o,
        crate::core::bytes::truncate_utf8(&c.account, MASTO_ACCOUNT_MAX),
    );
    seal(o)
}

fn get_post(r: &mut Reader) -> Option<Post> {
    let created_at = r.i64()?;
    let media_only = match r.u8()? {
        0 => false,
        FLAG_MEDIA_ONLY => true,
        _ => return None,
    };
    let n = usize::from(r.u16()?);
    Some(Post {
        created_at,
        text: r.text(n, POST_TEXT_MAX)?,
        media_only,
    })
}

/// \brief Decode; `None` on any corruption, truncation or version mismatch.
pub fn decode(b: &[u8]) -> Option<InfoCache> {
    let mut r = Reader(unseal(b)?);
    if r.take(MAGIC.len())? != MAGIC || r.u8()? != VERSION {
        return None;
    }
    let fetched_at = r.i64()?;
    let weather = get_opt(&mut r, get_weather)?;
    let count = usize::from(r.u8()?);
    if count > POSTS_MAX {
        return None;
    }
    let posts = (0..count)
        .map(|_| get_post(&mut r))
        .collect::<Option<Vec<_>>>()?;
    let masto_id = get_opt(&mut r, |r| get_str8(r, MASTO_ID_MAX))?;
    let account = get_str8(&mut r, MASTO_ACCOUNT_MAX)?;
    (r.remaining() == 0).then_some(InfoCache {
        fetched_at,
        weather,
        posts,
        masto_id,
        account,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> InfoCache {
        InfoCache {
            fetched_at: 1_798_466_280,
            weather: Some(Weather {
                temp_dc: Some(-12),
                icon: "snow".into(),
                wind_kmh: Some(9),
                later_min_dc: None,
                later_max_dc: Some(40),
            }),
            posts: alloc::vec![
                Post {
                    created_at: 5,
                    text: "Grüße\nzwei".into(),
                    media_only: false
                },
                Post {
                    created_at: 6,
                    text: String::new(),
                    media_only: true
                },
            ],
            masto_id: Some("115000000000000001".into()),
            account: "c3infodesk@chaos.social".into(),
        }
    }

    #[test]
    fn roundtrip() {
        assert_eq!(decode(&encode(&sample())), Some(sample()));
        let empty = InfoCache::default();
        assert_eq!(decode(&encode(&empty)), Some(empty));
    }

    #[test]
    fn long_account_is_cut_and_decodes() {
        let c = InfoCache {
            account: "ä".repeat(MASTO_ACCOUNT_MAX),
            ..sample()
        };
        let back = decode(&encode(&c)).unwrap();
        assert!(back.account.len() <= MASTO_ACCOUNT_MAX);
        assert!(c.account.starts_with(&back.account));
    }

    #[test]
    fn corrupt_and_truncated_never_panic() {
        let b = encode(&sample());
        for n in 0..b.len() {
            assert_eq!(decode(&b[..n]), None);
        }
        for i in 0..b.len() {
            let mut bad = b.clone();
            bad[i] ^= 0x55;
            assert_eq!(decode(&bad), None);
        }
    }

    #[test]
    fn version_mismatch() {
        let mut body = encode(&sample());
        body.truncate(body.len() - 8);
        body[2] = VERSION + 1;
        assert_eq!(decode(&seal(body)), None);
    }
}
