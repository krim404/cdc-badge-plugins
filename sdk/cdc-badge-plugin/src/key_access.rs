//! \file
//! \brief Use the badge's secrets in the secure element with the user's consent.
//!
//! Requires the manifest capability `key_access: true`, which gets a second
//! warning before the plugin's first start. Only the foreground plugin of the
//! unlocked badge may start a request. What a plugin can do:
//!
//! - SSH login: [`list`] the usable public keys (the OpenPGP AUT key when it is
//!   Ed25519, the FIDO2 resident credentials whose application starts with
//!   `ssh:`), [`sign`] an SSH publickey login with one, [`sign_result`].
//! - TOTP: [`totp_add`] an entry (for example from a scanned otpauth:// QR
//!   code, see [`TotpEntry::from_otpauth`]), and [`totp_list`], [`totp_edit`]
//!   and [`totp_delete`] the entries this plugin added.
//!
//! It cannot create, import, export or change a key, reach a 2FA entry it did
//! not add, read a 2FA secret or code, or see a PIN. Every request runs the
//! same consent flow: the call only queues it, the firmware asks the user on
//! its own screens (Y, then the PIN the operation needs; always the badge PIN
//! for TOTP) and fires `plugin_on_action(action_id, 0, status)` with a
//! `HOST_KEY_STATUS_*` status ([`Outcome::from_status`]). One request runs at a
//! time over all plugins; after an outcome other than OK the plugin waits 10 s
//! ([`Error::Cooldown`]).

use crate::{check, ffi, Error, Result};
use alloc::ffi::CString;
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

/// \brief Outcome of a request, from the action's `user_data`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Signed, or the TOTP change stored.
    Done,
    /// The user answered N.
    Declined,
    /// PIN entry cancelled, long N, badge lock or the plugin left the foreground.
    Cancelled,
    /// No PIN attempt left.
    PinBlocked,
    /// No answer within 90 s on one screen.
    Timeout,
    /// Key changed or gone, signature failed, or the store refused the entry.
    Failed,
}

impl Outcome {
    /// \brief Outcome of a `HOST_KEY_STATUS_*` status; `None` for an unknown one.
    pub fn from_status(status: u32) -> Option<Self> {
        match status as core::ffi::c_int {
            ffi::HOST_KEY_STATUS_OK => Some(Outcome::Done),
            ffi::HOST_KEY_STATUS_DECLINED => Some(Outcome::Declined),
            ffi::HOST_KEY_STATUS_CANCELLED => Some(Outcome::Cancelled),
            ffi::HOST_KEY_STATUS_PIN_BLOCKED => Some(Outcome::PinBlocked),
            ffi::HOST_KEY_STATUS_TIMEOUT => Some(Outcome::Timeout),
            ffi::HOST_KEY_STATUS_FAILED => Some(Outcome::Failed),
            _ => None,
        }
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
    ///        `user_data` carries it; `None` for [`ffi::HOST_KEY_STATUS_OK`] or an
    ///        unknown status.
    pub fn from_status(status: u32) -> Option<Self> {
        match Outcome::from_status(status)? {
            Outcome::Done => None,
            Outcome::Declined => Some(SignOutcome::Declined),
            Outcome::Cancelled => Some(SignOutcome::Cancelled),
            Outcome::PinBlocked => Some(SignOutcome::PinBlocked),
            Outcome::Timeout => Some(SignOutcome::Timeout),
            Outcome::Failed => Some(SignOutcome::Failed),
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
/// \param action_id Fired with the `HOST_KEY_STATUS_*` status when it ended.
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
    if rc == ffi::HOST_KEY_STATUS_OK {
        return Ok(SignOutcome::Signed(Signature {
            sig,
            flags,
            counter,
        }));
    }
    SignOutcome::from_status(rc as u32).ok_or(Error::Other(rc))
}

/// Most TOTP entries [`totp_list`] reports.
pub const TOTP_LIST_MAX: usize = ffi::HOST_KEY_TOTP_LIST_MAX as usize;

/// \brief Hash algorithm of a TOTP entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotpAlgo {
    Sha1,
    Sha256,
    Sha512,
}

impl TotpAlgo {
    fn raw(self) -> u8 {
        match self {
            TotpAlgo::Sha1 => ffi::HOST_KEY_TOTP_SHA1 as u8,
            TotpAlgo::Sha256 => ffi::HOST_KEY_TOTP_SHA256 as u8,
            TotpAlgo::Sha512 => ffi::HOST_KEY_TOTP_SHA512 as u8,
        }
    }

    fn from_raw(v: u8) -> Option<Self> {
        match core::ffi::c_int::from(v) {
            ffi::HOST_KEY_TOTP_SHA1 => Some(TotpAlgo::Sha1),
            ffi::HOST_KEY_TOTP_SHA256 => Some(TotpAlgo::Sha256),
            ffi::HOST_KEY_TOTP_SHA512 => Some(TotpAlgo::Sha512),
            _ => None,
        }
    }
}

/// \brief A TOTP entry to add or the new fields of an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotpEntry {
    /// Account label, 1-64 bytes.
    pub name: String,
    /// Issuer, 0-32 bytes.
    pub issuer: String,
    /// Shared secret in Base32; empty in an edit keeps the stored secret.
    pub secret: String,
    /// 6-8; 0 selects 6.
    pub digits: u8,
    /// Seconds per code; 0 selects 30.
    pub period: u32,
    pub algorithm: TotpAlgo,
}

impl TotpEntry {
    /// \brief Parse an `otpauth://totp/` URI as a QR code carries it
    ///        (Key Uri Format): label `issuer:account` or `account`, the
    ///        parameters `secret` (required), `issuer`, `digits`, `period`
    ///        and `algorithm`.
    /// \return `Err(Error::InvalidArg)` for another scheme or type (HOTP),
    ///         a missing secret or a malformed field.
    pub fn from_otpauth(uri: &str) -> Result<Self> {
        const PREFIX: &str = "otpauth://totp/";
        let head = uri.get(..PREFIX.len()).ok_or(Error::InvalidArg)?;
        if !head.eq_ignore_ascii_case(PREFIX) {
            return Err(Error::InvalidArg);
        }
        let rest = &uri[PREFIX.len()..];
        let (label, query) = rest.split_once('?').unwrap_or((rest, ""));
        let label = percent_decode(label)?;
        let (mut issuer, name) = match label.split_once(':') {
            Some((i, n)) => (String::from(i), String::from(n.trim_start())),
            None => (String::new(), label),
        };
        let mut entry = TotpEntry {
            name,
            issuer: String::new(),
            secret: String::new(),
            digits: 0,
            period: 0,
            algorithm: TotpAlgo::Sha1,
        };
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = percent_decode(value)?;
            match key.to_ascii_lowercase().as_str() {
                "secret" => entry.secret = value,
                "issuer" => issuer = value,
                "digits" => entry.digits = value.parse().map_err(|_| Error::InvalidArg)?,
                "period" => entry.period = value.parse().map_err(|_| Error::InvalidArg)?,
                "algorithm" => {
                    entry.algorithm = match value.to_ascii_uppercase().as_str() {
                        "SHA1" => TotpAlgo::Sha1,
                        "SHA256" => TotpAlgo::Sha256,
                        "SHA512" => TotpAlgo::Sha512,
                        _ => return Err(Error::InvalidArg),
                    }
                }
                _ => {}
            }
        }
        if entry.secret.is_empty() || entry.name.is_empty() {
            return Err(Error::InvalidArg);
        }
        entry.issuer = issuer;
        Ok(entry)
    }
}

/// Decodes `%XX` escapes of a URI component as UTF-8.
fn percent_decode(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3).ok_or(Error::InvalidArg)?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| Error::InvalidArg)?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::InvalidArg)
}

/// \brief A TOTP entry this plugin owns, without its secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotpInfo {
    /// Handle for [`totp_edit`] and [`totp_delete`].
    pub id: u32,
    pub name: String,
    pub issuer: String,
    pub digits: u8,
    pub period: u32,
    pub algorithm: TotpAlgo,
}

/// \brief Ask the user to add `entry` to the 2FA store (Y, then the badge PIN).
/// \return `Ok` once queued; `Err(Error::InvalidArg)` for a field out of range
///         or an invalid secret; `Err(Error::Busy)` and `Err(Error::Cooldown)`
///         as for [`sign`]. An entry with this label and issuer is found only
///         after the user confirmed and ends the request as [`Outcome::Failed`].
pub fn totp_add(entry: &TotpEntry, action_id: u32) -> Result<()> {
    let (name, issuer, secret) = totp_strings(entry)?;
    check(unsafe {
        ffi::host_key_totp_add(
            name.as_ptr(),
            issuer.as_ptr(),
            secret.as_ptr(),
            entry.digits,
            entry.period,
            entry.algorithm.raw(),
            action_id,
        )
    })
}

/// \brief The TOTP entries this plugin added and still owns.
pub fn totp_list() -> Result<Vec<TotpInfo>> {
    let mut raw: Vec<ffi::HostKeyTotpRaw> = crate::zeroed_vec(TOTP_LIST_MAX);
    let mut count: usize = TOTP_LIST_MAX;
    check(unsafe { ffi::host_key_totp_list(raw.as_mut_ptr(), &mut count) })?;
    raw.truncate(count.min(TOTP_LIST_MAX));
    Ok(raw
        .iter()
        .filter_map(|e| {
            Some(TotpInfo {
                id: e.id,
                name: c_text(&e.name),
                issuer: c_text(&e.issuer),
                digits: e.digits,
                period: e.period,
                algorithm: TotpAlgo::from_raw(e.algorithm)?,
            })
        })
        .collect())
}

/// \brief Ask the user to change entry `id` to `entry` (Y, then the badge
///        PIN); an empty `entry.secret` keeps the stored secret.
/// \return As [`totp_add`], and `Err(Error::NotFound)` when this plugin does
///         not own entry `id`.
pub fn totp_edit(id: u32, entry: &TotpEntry, action_id: u32) -> Result<()> {
    let (name, issuer, secret) = totp_strings(entry)?;
    check(unsafe {
        ffi::host_key_totp_edit(
            id,
            name.as_ptr(),
            issuer.as_ptr(),
            secret.as_ptr(),
            entry.digits,
            entry.period,
            entry.algorithm.raw(),
            action_id,
        )
    })
}

/// \brief Ask the user to delete entry `id` (Y, then the badge PIN).
/// \return `Ok` once queued; `Err(Error::NotFound)` when this plugin does not
///         own entry `id`; `Err(Error::Busy)` and `Err(Error::Cooldown)` as
///         for [`sign`].
pub fn totp_delete(id: u32, action_id: u32) -> Result<()> {
    check(unsafe { ffi::host_key_totp_delete(id, action_id) })
}

fn totp_strings(entry: &TotpEntry) -> Result<(CString, CString, CString)> {
    Ok((
        crate::cstring(&entry.name)?,
        crate::cstring(&entry.issuer)?,
        crate::cstring(&entry.secret)?,
    ))
}

/// Text of a NUL-terminated byte buffer.
fn c_text(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}
