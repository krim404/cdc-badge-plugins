//! \file
//! \brief Saved connection profiles in fixed store slots.

use crate::store::{Kv, StoreError};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sunset::config::MAX_USERNAME;

/// Number of profile slots.
pub const MAX_PROFILES: usize = 8;

/// \brief Why a profile cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileError {
    EmptyHost,
    EmptyUser,
    UserTooLong,
    BadPort,
}

/// \brief A profile field, in the order the editor asks for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Host,
    Port,
    User,
}

impl ProfileError {
    /// \brief The field to ask for again.
    pub fn field(self) -> Field {
        match self {
            ProfileError::EmptyHost => Field::Host,
            ProfileError::EmptyUser | ProfileError::UserTooLong => Field::User,
            ProfileError::BadPort => Field::Port,
        }
    }
}

/// \brief Where a badge key lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    GpgAut,
    Fido2,
}

/// \brief How a profile logs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Login {
    /// Password typed on the badge at each connect.
    Password,
    /// The badge key of this source with this SSH public key blob.
    Key { source: KeySource, blob: Vec<u8> },
}

/// \brief One saved server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub login: Login,
}

const RECORD_VERSION: u8 = 2;
const KEY_PREFIX: &str = "prof_";
const DEFAULT_PORT: u16 = 22;
const LOGIN_PASSWORD: u8 = 0;
const LOGIN_GPG_AUT: u8 = 1;
const LOGIN_FIDO2: u8 = 2;

fn slot_key(slot: usize) -> String {
    format!("{KEY_PREFIX}{slot}")
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// \brief Reader over record bytes; every read fails past the end.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u16()? as usize;
        self.take(len)
    }

    fn string(&mut self) -> Option<String> {
        core::str::from_utf8(self.bytes()?).ok().map(String::from)
    }

    fn login(&mut self) -> Option<Login> {
        let source = match self.take(1)?[0] {
            LOGIN_PASSWORD => return Some(Login::Password),
            LOGIN_GPG_AUT => KeySource::GpgAut,
            LOGIN_FIDO2 => KeySource::Fido2,
            _ => return None,
        };
        Some(Login::Key {
            source,
            blob: self.bytes()?.to_vec(),
        })
    }
}

impl Profile {
    /// \brief Record bytes of the profile.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = alloc::vec![RECORD_VERSION];
        put_str(&mut out, &self.name);
        put_str(&mut out, &self.host);
        out.extend_from_slice(&self.port.to_le_bytes());
        put_str(&mut out, &self.user);
        match &self.login {
            Login::Password => out.push(LOGIN_PASSWORD),
            Login::Key { source, blob } => {
                out.push(match source {
                    KeySource::GpgAut => LOGIN_GPG_AUT,
                    KeySource::Fido2 => LOGIN_FIDO2,
                });
                out.extend_from_slice(&(blob.len() as u16).to_le_bytes());
                out.extend_from_slice(blob);
            }
        }
        out
    }

    /// \brief Profile from record bytes, `None` for an unknown or broken record.
    pub fn decode(b: &[u8]) -> Option<Profile> {
        let mut c = Cursor(b);
        if c.take(1)? != [RECORD_VERSION] {
            return None;
        }
        let p = Profile {
            name: c.string()?,
            host: c.string()?,
            port: c.u16()?,
            user: c.string()?,
            login: c.login()?,
        };
        c.0.is_empty().then_some(p)
    }

    /// \brief The problem of one field; the name has none.
    pub fn field_error(&self, field: Field) -> Option<ProfileError> {
        match field {
            Field::Name => None,
            Field::Host if self.host.trim().is_empty() => Some(ProfileError::EmptyHost),
            Field::User if self.user.is_empty() => Some(ProfileError::EmptyUser),
            Field::User if self.user.len() > MAX_USERNAME => Some(ProfileError::UserTooLong),
            Field::Port if self.port == 0 => Some(ProfileError::BadPort),
            _ => None,
        }
    }

    /// \brief Checks the fields a connection needs.
    pub fn validate(&self) -> Result<(), ProfileError> {
        [Field::Host, Field::User, Field::Port]
            .into_iter()
            .find_map(|f| self.field_error(f))
            .map_or(Ok(()), Err)
    }

    /// \brief `user@host`, with `:port` when the port is not 22.
    pub fn target(&self) -> String {
        if self.port == DEFAULT_PORT {
            format!("{}@{}", self.user, self.host)
        } else {
            format!("{}@{}:{}", self.user, self.host, self.port)
        }
    }
}

/// \brief Profiles of all used slots with their slot numbers, in slot order.
pub fn load_all(kv: &dyn Kv) -> Vec<(usize, Profile)> {
    (0..MAX_PROFILES)
        .filter_map(|s| {
            kv.get(&slot_key(s))
                .and_then(|b| Profile::decode(&b))
                .map(|p| (s, p))
        })
        .collect()
}

/// \brief Stores `p` in `slot`.
pub fn save(kv: &mut dyn Kv, slot: usize, p: &Profile) -> Result<(), StoreError> {
    kv.set(&slot_key(slot), &p.encode())
}

/// \brief Clears `slot`.
pub fn delete(kv: &mut dyn Kv, slot: usize) {
    kv.erase(&slot_key(slot));
}

/// \brief First slot without a readable profile, `None` when all hold one.
pub fn free_slot(kv: &dyn Kv) -> Option<usize> {
    (0..MAX_PROFILES).find(|s| {
        kv.get(&slot_key(*s))
            .and_then(|b| Profile::decode(&b))
            .is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_support::MemKv;
    use alloc::string::ToString;

    fn lab() -> Profile {
        Profile {
            name: "lab".into(),
            host: "10.0.0.1".into(),
            port: 22,
            user: "root".into(),
            login: Login::Password,
        }
    }

    #[test]
    fn profile_roundtrip() {
        assert_eq!(Profile::decode(&lab().encode()), Some(lab()));
        let key = Profile {
            login: Login::Key {
                source: KeySource::Fido2,
                blob: alloc::vec![1, 2, 3],
            },
            ..lab()
        };
        assert_eq!(Profile::decode(&key.encode()), Some(key));
    }

    #[test]
    fn unknown_login_is_none() {
        let mut rec = lab().encode();
        *rec.last_mut().unwrap() = 9;
        assert_eq!(Profile::decode(&rec), None);
    }

    #[test]
    fn target_shows_port_only_when_not_22() {
        assert_eq!(lab().target(), "root@10.0.0.1");
        assert_eq!(
            Profile {
                port: 2222,
                ..lab()
            }
            .target(),
            "root@10.0.0.1:2222"
        );
    }

    #[test]
    fn field_errors() {
        let empty = Profile {
            name: String::new(),
            host: " ".into(),
            port: 0,
            user: String::new(),
            login: Login::Password,
        };
        assert_eq!(empty.field_error(Field::Name), None);
        assert_eq!(
            empty.field_error(Field::Host),
            Some(ProfileError::EmptyHost)
        );
        assert_eq!(empty.field_error(Field::Port), Some(ProfileError::BadPort));
        assert_eq!(
            empty.field_error(Field::User),
            Some(ProfileError::EmptyUser)
        );
        assert_eq!(lab().field_error(Field::Host), None);
    }

    #[test]
    fn profile_garbage_is_none() {
        assert_eq!(Profile::decode(&[9, 9]), None);
        assert_eq!(Profile::decode(&[]), None);
        let mut cut = lab().encode();
        cut.truncate(cut.len() - 1);
        assert_eq!(Profile::decode(&cut), None);
    }

    #[test]
    fn validate_rules() {
        assert_eq!(lab().validate(), Ok(()));
        assert_eq!(
            Profile {
                host: String::new(),
                ..lab()
            }
            .validate(),
            Err(ProfileError::EmptyHost)
        );
        assert_eq!(
            Profile {
                user: String::new(),
                ..lab()
            }
            .validate(),
            Err(ProfileError::EmptyUser)
        );
        assert_eq!(
            Profile {
                user: "u".repeat(32),
                ..lab()
            }
            .validate(),
            Err(ProfileError::UserTooLong)
        );
        assert_eq!(
            Profile {
                user: "u".repeat(31),
                ..lab()
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            Profile { port: 0, ..lab() }.validate(),
            Err(ProfileError::BadPort)
        );
    }

    #[test]
    fn error_names_its_field() {
        assert_eq!(ProfileError::EmptyHost.field(), Field::Host);
        assert_eq!(ProfileError::EmptyUser.field(), Field::User);
        assert_eq!(ProfileError::UserTooLong.field(), Field::User);
        assert_eq!(ProfileError::BadPort.field(), Field::Port);
    }

    #[test]
    fn slots() {
        let mut kv = MemKv::default();
        assert_eq!(free_slot(&kv), Some(0));
        save(&mut kv, 0, &lab()).unwrap();
        save(
            &mut kv,
            2,
            &Profile {
                name: "b".to_string(),
                ..lab()
            },
        )
        .unwrap();
        assert_eq!(free_slot(&kv), Some(1));
        let all = load_all(&kv);
        assert_eq!(
            all.iter()
                .map(|(s, p)| (*s, p.name.as_str()))
                .collect::<Vec<_>>(),
            [(0, "lab"), (2, "b")]
        );
        delete(&mut kv, 0);
        assert_eq!(free_slot(&kv), Some(0));
        for s in 0..MAX_PROFILES {
            save(&mut kv, s, &lab()).unwrap();
        }
        assert_eq!(free_slot(&kv), None);
    }

    #[test]
    fn broken_slot_skipped() {
        let mut kv = MemKv::default();
        kv.set("prof_1", &[0xFF]).unwrap();
        assert!(load_all(&kv).is_empty());
    }

    #[test]
    fn broken_slot_is_free() {
        let mut kv = MemKv::default();
        kv.set("prof_0", &[0xFF]).unwrap();
        assert_eq!(free_slot(&kv), Some(0));
    }
}
