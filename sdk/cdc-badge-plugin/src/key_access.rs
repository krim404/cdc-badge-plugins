//! \file
//! \brief SSH login signatures with the badge's existing keys.
//!
//! Requires the manifest capability `key_access: true`; only the foreground
//! plugin of the unlocked badge may call. The keys are the OpenPGP AUT key
//! (when it is Ed25519) and the FIDO2 resident credentials whose application
//! starts with `ssh:`. The plugin gets public keys and signatures only: it
//! cannot create or change a key and never sees a PIN.
//!
//! [`sign`] accepts nothing but the data an SSH client signs for a publickey
//! login (RFC 4252 section 7) naming the chosen key; anything else is
//! [`Error::InvalidArg`]. The firmware then asks the user on its own screens
//! (Y, then the PIN the key needs) and fires `plugin_on_action(action_id, 0,
//! status)`; take the outcome once with [`sign_result`].

use crate::{check, ffi, Error, Result};
use alloc::string::String;
use alloc::vec::Vec;

/// Longest data [`sign`] accepts.
pub const MSG_MAX: usize = ffi::HOST_KEY_MSG_MAX as usize;
/// Most keys [`list`] reports.
pub const LIST_MAX: usize = ffi::HOST_KEY_LIST_MAX as usize;

/// \brief Where a key lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// OpenPGP authentication key; signing asks for the OpenPGP user PIN.
    GpgAut,
    /// FIDO2 resident credential; signing asks for Y, and for the badge PIN
    /// when the credential needs user verification.
    Fido2,
}

impl Source {
    fn from_raw(v: u8) -> Option<Self> {
        match core::ffi::c_int::from(v) {
            ffi::HOST_KEY_SRC_GPG_AUT => Some(Source::GpgAut),
            ffi::HOST_KEY_SRC_FIDO2 => Some(Source::Fido2),
            _ => None,
        }
    }

    fn raw(self) -> u8 {
        match self {
            Source::GpgAut => ffi::HOST_KEY_SRC_GPG_AUT as u8,
            Source::Fido2 => ffi::HOST_KEY_SRC_FIDO2 as u8,
        }
    }
}

/// \brief SSH key algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    /// `ssh-ed25519`
    Ed25519,
    /// `sk-ssh-ed25519@openssh.com`
    SkEd25519,
    /// `sk-ecdsa-sha2-nistp256@openssh.com`
    SkP256,
}

impl Algo {
    fn from_raw(v: u8) -> Option<Self> {
        match core::ffi::c_int::from(v) {
            ffi::HOST_KEY_ALG_ED25519 => Some(Algo::Ed25519),
            ffi::HOST_KEY_ALG_SK_ED25519 => Some(Algo::SkEd25519),
            ffi::HOST_KEY_ALG_SK_P256 => Some(Algo::SkP256),
            _ => None,
        }
    }

    /// \brief SSH algorithm name, as in the login request and the signature.
    pub fn ssh_name(self) -> &'static str {
        match self {
            Algo::Ed25519 => "ssh-ed25519",
            Algo::SkEd25519 => "sk-ssh-ed25519@openssh.com",
            Algo::SkP256 => "sk-ecdsa-sha2-nistp256@openssh.com",
        }
    }
}

/// \brief A badge key usable for an SSH login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// Position in [`list`], the index [`sign`] passes.
    pub index: u32,
    pub source: Source,
    pub algo: Algo,
    /// Ed25519: 32 bytes; P-256: 65 bytes (`0x04 || X || Y`).
    pub public_key: Vec<u8>,
    /// FIDO2 application (rpId, `ssh:...`); empty for OpenPGP.
    pub application: String,
}

fn put_string(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

/// SSH mpint (RFC 4251 section 5) of a big-endian unsigned integer.
fn put_mpint(out: &mut Vec<u8>, be: &[u8]) {
    let start = be.iter().position(|&b| b != 0).unwrap_or(be.len());
    let digits = &be[start..];
    let pad = digits.first().is_some_and(|&b| b & 0x80 != 0);
    out.extend_from_slice(&((digits.len() + usize::from(pad)) as u32).to_be_bytes());
    if pad {
        out.push(0);
    }
    out.extend_from_slice(digits);
}

impl Key {
    /// \brief The SSH public key blob: what the login request names and
    ///        `authorized_keys` holds base64-encoded after [`Algo::ssh_name`].
    pub fn ssh_public_key_blob(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_string(&mut out, self.algo.ssh_name().as_bytes());
        if self.algo == Algo::SkP256 {
            put_string(&mut out, b"nistp256");
        }
        put_string(&mut out, &self.public_key);
        if self.algo != Algo::Ed25519 {
            put_string(&mut out, self.application.as_bytes());
        }
        out
    }
}

/// \brief A signature from [`sign_result`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// Ed25519 signature, or P-256 `r || s` (32 bytes each, big endian).
    pub sig: [u8; 64],
    /// FIDO2 flags (`0x01` user present, `0x04` user verified); 0 for OpenPGP.
    pub flags: u8,
    /// FIDO2 signature counter; 0 for OpenPGP.
    pub counter: u32,
}

impl Signature {
    /// \brief The SSH signature blob for a key of `algo` (RFC 8709,
    ///        OpenSSH PROTOCOL.u2f), as the SSH client sends it.
    pub fn ssh_signature_blob(&self, algo: Algo) -> Vec<u8> {
        let mut out = Vec::new();
        put_string(&mut out, algo.ssh_name().as_bytes());
        if algo == Algo::SkP256 {
            let mut rs = Vec::new();
            put_mpint(&mut rs, &self.sig[..32]);
            put_mpint(&mut rs, &self.sig[32..]);
            put_string(&mut out, &rs);
        } else {
            put_string(&mut out, &self.sig);
        }
        if algo != Algo::Ed25519 {
            out.push(self.flags);
            out.extend_from_slice(&self.counter.to_be_bytes());
        }
        out
    }
}

/// \brief Outcome of a [`sign`] request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignOutcome {
    Signed(Signature),
    /// The user answered N.
    Declined,
    /// PIN entry cancelled, long N, badge lock or the plugin left the foreground.
    Cancelled,
    /// No PIN attempt left.
    PinBlocked,
    /// No answer within 90 s on one screen.
    Timeout,
    /// Key changed or gone, or the signature failed.
    Failed,
}

impl SignOutcome {
    /// \brief Outcome of a status without signature, as the action's
    ///        `user_data` carries it; `None` for [`ffi::HOST_KEY_SIGN_OK`] or an
    ///        unknown status.
    pub fn from_status(status: u32) -> Option<Self> {
        match status as core::ffi::c_int {
            ffi::HOST_KEY_SIGN_DECLINED => Some(SignOutcome::Declined),
            ffi::HOST_KEY_SIGN_CANCELLED => Some(SignOutcome::Cancelled),
            ffi::HOST_KEY_SIGN_PIN_BLOCKED => Some(SignOutcome::PinBlocked),
            ffi::HOST_KEY_SIGN_TIMEOUT => Some(SignOutcome::Timeout),
            ffi::HOST_KEY_SIGN_FAILED => Some(SignOutcome::Failed),
            _ => None,
        }
    }
}

/// \brief The keys usable for an SSH login: the OpenPGP AUT key first, then
///        the FIDO2 `ssh:` credentials. Within 1 s of the last call the same
///        list comes back; `Err(Error::Busy)` while a key source serves USB.
pub fn list() -> Result<Vec<Key>> {
    let mut raw: Vec<ffi::HostKeyRaw> = crate::zeroed_vec(LIST_MAX);
    let mut count: usize = LIST_MAX;
    check(unsafe { ffi::host_key_list(raw.as_mut_ptr(), &mut count) })?;
    raw.truncate(count.min(LIST_MAX));
    Ok(raw
        .iter()
        .enumerate()
        .filter_map(|(i, k)| {
            let len = usize::from(k.pub_len).min(k.pubkey.len());
            let end = k
                .application
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(k.application.len());
            Some(Key {
                index: i as u32,
                source: Source::from_raw(k.source)?,
                algo: Algo::from_raw(k.algo)?,
                public_key: k.pubkey[..len].to_vec(),
                application: String::from_utf8_lossy(&k.application[..end]).into_owned(),
            })
        })
        .collect())
}

/// \brief Ask the user to sign an SSH login with `key`.
/// \param msg The data the SSH client signs: string session_id, byte 50,
///        string user, string "ssh-connection", string "publickey", byte 1,
///        string [`Algo::ssh_name`], string [`Key::ssh_public_key_blob`].
/// \param action_id Fired with the `HOST_KEY_SIGN_*` status when it ended.
/// \return `Ok` once the request is queued; `Err(Error::InvalidArg)` when `key`
///         is not in this plugin's last [`list`] or `msg` is not a login
///         request for it; `Err(Error::Busy)` unless one of the plugin's own
///         views is on top with no prompt, modal or exclusive screen open (a
///         self-closing toast does not count), and while another request runs
///         or a USB FIDO2 / OpenPGP touch request waits: worth a retry a little
///         later; `Err(Error::Cooldown)` for 10 s after the last request of a
///         plugin with this id ended without a signature.
pub fn sign(key: &Key, msg: &[u8], action_id: u32) -> Result<()> {
    if msg.is_empty() || msg.len() > MSG_MAX {
        return Err(Error::InvalidArg);
    }
    check(unsafe {
        ffi::host_key_sign(
            key.source.raw(),
            key.index,
            msg.as_ptr(),
            msg.len(),
            action_id,
        )
    })
}

/// \brief Take the outcome of this plugin's finished [`sign`].
/// \return `Err(Error::Busy)` while the user is asked, `Err(Error::NotFound)`
///         without an outcome.
pub fn sign_result() -> Result<SignOutcome> {
    let mut sig = [0u8; 64];
    let mut flags: u8 = 0;
    let mut counter: u32 = 0;
    let rc = unsafe { ffi::host_key_sign_result(sig.as_mut_ptr(), &mut flags, &mut counter) };
    if rc < 0 {
        return Err(Error::from_code(rc));
    }
    if rc == ffi::HOST_KEY_SIGN_OK {
        return Ok(SignOutcome::Signed(Signature {
            sig,
            flags,
            counter,
        }));
    }
    SignOutcome::from_status(rc as u32).ok_or(Error::Other(rc))
}
