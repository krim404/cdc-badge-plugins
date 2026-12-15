//! \file
//! \brief Badge-to-badge message transfer: register typed-payload handlers and
//!        push payloads to nearby badges.
//!
//! A plugin registers one or more MIME types it can receive with
//! [`register_handler`]. When a transfer of that type completes (after the
//! local user consented and the encrypted transfer finished), the firmware
//! fires the `action_id` passed at registration; the `plugin_on_action` handler
//! then pulls the bytes with [`consume`] and the sender with [`sender`]. To
//! send, hand a typed payload to
//! [`send_interactive`], which opens the firmware-owned peer picker and
//! consent/progress UI. Sending requires the `ble` capability plus at least one
//! `message_types` entry in the manifest.
//!
//! Payload bytes are opaque. For text MIME types they are UTF-8; render them
//! through the normal `ui` functions, which convert to the display codepage.

use crate::{check, cstring, ffi, Result};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Maximum payload bytes in one transfer (`HOST_MSG_PAYLOAD_MAX`,
/// generated from the header by build.rs so it cannot drift).
pub const PAYLOAD_MAX: usize = ffi::HOST_MSG_PAYLOAD_MAX as usize;
/// MIME buffer size including the NUL (`HOST_MSG_MIME_MAX`, generated from the header).
pub const MIME_MAX: usize = ffi::HOST_MSG_MIME_MAX as usize;
/// Sender name buffer size including the NUL (`HOST_MSG_SENDER_NAME_MAX`,
/// generated from the header); [`Sender::name`] holds at most one byte less.
pub const SENDER_NAME_MAX: usize = ffi::HOST_MSG_SENDER_NAME_MAX as usize;

/// Send flag (`HOST_MSG_FLAG_PERSIST`, generated from the header): remember
/// the peer for this runtime session. Every send still shows the numeric
/// comparison; once the link is encrypted, this badge accepts that peer's
/// offers without its consent prompt while it is unlocked. The trust is held
/// in RAM only and dropped on reboot.
pub const FLAG_PERSIST: u32 = ffi::HOST_MSG_FLAG_PERSIST as u32;

/// \brief A payload pulled from a completed inbound transfer.
pub struct Received {
    pub mime: String,
    pub data: Vec<u8>,
}

/// \brief Sender of an inbound message, see [`sender`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    /// Stored name of a known badge, else the name of the offer. The other
    /// badge's owner chose it; it proves nothing.
    pub name: String,
    /// Identity address; all zero if the link reported none.
    pub addr: [u8; 6],
    /// 0 = public, 1 = random.
    pub addr_type: u8,
    /// The link was encrypted with the stored key of a known (paired) badge.
    pub known: bool,
}

/// \brief Register that this plugin handles an inbound MIME type.
///
/// On a completed transfer of `mime_type` the firmware fires `action_id` via
/// `plugin_on_action`; read the payload with [`consume`]. Registering the same
/// type again replaces the action id.
/// \return `Err(Error::NoCapability)` without the `ble` capability or for a
///         type missing from the manifest's `message_types` or reserved for the
///         firmware (`text/vcard`, `application/pgp-keys`,
///         `application/pgp-signature`); `Err(Error::Busy)` while a firmware
///         module or another loaded plugin handles the type;
///         `Err(Error::NoMemory)` when the handler table is full.
pub fn register_handler(mime_type: &str, action_id: u32) -> Result<()> {
    let c = cstring(mime_type)?;
    check(unsafe { ffi::host_msg_register_handler(c.as_ptr(), action_id) })
}

/// \brief Drop a handler registered with [`register_handler`].
pub fn unregister_handler(mime_type: &str) -> Result<()> {
    let c = cstring(mime_type)?;
    check(unsafe { ffi::host_msg_unregister_handler(c.as_ptr()) })
}

/// \brief Pull the payload delivered by the most recent inbound message action.
/// \param max_len Maximum payload bytes to read; a longer payload is cut.
/// \return The received message, or `Err` with the host's error. Outside a
///         message action the host reports an empty payload, which is returned
///         as a `Received` with empty `data`.
pub fn consume(max_len: usize) -> Result<Received> {
    let mut mime = vec![0u8; MIME_MAX];
    let data = crate::host_read(max_len, |buf, cap| unsafe {
        ffi::host_msg_consume(buf, cap, mime.as_mut_ptr().cast(), MIME_MAX)
    })?;
    let mend = mime.iter().position(|&b| b == 0).unwrap_or(mime.len());
    mime.truncate(mend);
    Ok(Received {
        mime: String::from_utf8_lossy(&mime).into_owned(),
        data,
    })
}

/// \brief Read the sender of the message delivered by the most recent inbound
///        message action. Call from the handler action, like [`consume`].
/// \return `Err(Error::NotFound)` outside the handler action,
///         `Err(Error::NoCapability)` without the `ble` capability and
///         `message_types`.
pub fn sender() -> Result<Sender> {
    let mut raw: Vec<ffi::MsgSenderRaw> = crate::zeroed_vec(1);
    check(unsafe { ffi::host_msg_sender(raw.as_mut_ptr()) })?;
    let r = &raw[0];
    let end = r.name.iter().position(|&b| b == 0).unwrap_or(r.name.len());
    Ok(Sender {
        name: String::from_utf8_lossy(&r.name[..end]).into_owned(),
        addr: r.addr,
        addr_type: r.addr_type,
        known: r.known != 0,
    })
}

/// \brief Consume and decode the payload as UTF-8 text.
/// \return `(mime, text)`, or `Err` as for [`consume`].
pub fn consume_text(max_len: usize) -> Result<(String, String)> {
    let r = consume(max_len)?;
    Ok((r.mime, String::from_utf8_lossy(&r.data).into_owned()))
}

/// \brief Send a typed payload via the firmware peer picker + consent UI.
/// \param flags Bitwise OR of `FLAG_*` (`0` for the default behaviour).
pub fn send_interactive_with(mime_type: &str, data: &[u8], flags: u32) -> Result<()> {
    let c = cstring(mime_type)?;
    check(unsafe {
        ffi::host_msg_send_interactive(c.as_ptr(), crate::slice_ptr(data), data.len(), flags)
    })
}

/// \brief Send a typed payload via the firmware peer picker + consent UI.
pub fn send_interactive(mime_type: &str, data: &[u8]) -> Result<()> {
    send_interactive_with(mime_type, data, 0)
}

/// \brief Convenience: send a UTF-8 string as `text/plain`.
/// \param flags Bitwise OR of `FLAG_*` (`0` for the default behaviour).
pub fn send_text_interactive_with(text: &str, flags: u32) -> Result<()> {
    send_interactive_with("text/plain", text.as_bytes(), flags)
}

/// \brief Convenience: send a UTF-8 string as `text/plain`.
pub fn send_text_interactive(text: &str) -> Result<()> {
    send_interactive_with("text/plain", text.as_bytes(), 0)
}

/// \brief Send directly to a known peer address (the peer still consents).
/// \param flags Bitwise OR of `FLAG_*` (`0` for the default behaviour).
pub fn send_with(
    addr: [u8; 6],
    addr_type: u8,
    mime_type: &str,
    data: &[u8],
    flags: u32,
) -> Result<()> {
    let c = cstring(mime_type)?;
    check(unsafe {
        ffi::host_msg_send(
            addr.as_ptr(),
            addr_type,
            c.as_ptr(),
            crate::slice_ptr(data),
            data.len(),
            flags,
        )
    })
}

/// \brief Send directly to a known peer address (the peer still consents).
pub fn send(addr: [u8; 6], addr_type: u8, mime_type: &str, data: &[u8]) -> Result<()> {
    send_with(addr, addr_type, mime_type, data, 0)
}

/// \brief Why a send ended without delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendFailure {
    /// The peer has no handler for the MIME type (plugin not installed).
    NoHandler,
    /// The peer's user declined.
    Declined,
    /// Consent or transfer timed out.
    Timeout,
    /// The peer runs another transfer.
    Busy,
    /// Out of range, or the link dropped.
    Disconnected,
    /// The numeric comparison failed or was rejected.
    PairFailed,
    /// The receiving handler refused the payload.
    Refused,
    /// The peer never confirmed the receiving plugin's permissions.
    Unconfirmed,
    /// The local user cancelled the send.
    Cancelled,
    /// The peer sent to this badge at the same time; retry.
    PeerSending,
    /// Any other transfer error (frame, CRC, size).
    Other(u8),
}

impl SendFailure {
    fn from_reason(reason: u8) -> Self {
        match core::ffi::c_int::from(reason) {
            ffi::HOST_MSG_REASON_NO_HANDLER => Self::NoHandler,
            ffi::HOST_MSG_REASON_DECLINED => Self::Declined,
            ffi::HOST_MSG_REASON_TIMEOUT => Self::Timeout,
            ffi::HOST_MSG_REASON_BUSY => Self::Busy,
            ffi::HOST_MSG_REASON_DISCONNECTED => Self::Disconnected,
            ffi::HOST_MSG_REASON_PAIR_FAILED => Self::PairFailed,
            ffi::HOST_MSG_REASON_REFUSED => Self::Refused,
            ffi::HOST_MSG_REASON_UNCONFIRMED => Self::Unconfirmed,
            ffi::HOST_MSG_REASON_CANCELLED => Self::Cancelled,
            ffi::HOST_MSG_REASON_PEER_SENDING => Self::PeerSending,
            _ => Self::Other(reason),
        }
    }
}

/// \brief State of this plugin's most recent send ([`send`],
///        [`send_interactive`] and their `_with` forms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendStatus {
    /// No send started, or a later send replaced its record.
    Idle,
    /// Picking the peer, connecting, waiting for consent or transferring.
    Pending,
    /// The payload reached the receiving plugin's handler action.
    Delivered,
    /// The send ended without delivery.
    Failed(SendFailure),
}

/// \brief Poll the state of this plugin's most recent send.
pub fn send_status() -> Result<SendStatus> {
    let mut reason = 0u8;
    let rc = unsafe { ffi::host_msg_send_status(&mut reason) };
    if rc < 0 {
        check(rc)?;
    }
    Ok(match rc {
        ffi::HOST_MSG_SEND_PENDING => SendStatus::Pending,
        ffi::HOST_MSG_SEND_DONE => SendStatus::Delivered,
        ffi::HOST_MSG_SEND_FAILED => SendStatus::Failed(SendFailure::from_reason(reason)),
        _ => SendStatus::Idle,
    })
}
