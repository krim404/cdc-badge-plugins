//! \file
//! \brief Sans-IO SSH client session around the sunset runner: password or
//! external key login, host key decision by the application, one interactive
//! shell.
//!
//! The application moves bytes between the socket and `input`/`output`, calls
//! `poll` regularly, answers `HostKey` with `answer_hostkey` and `SignRequest`
//! with `answer_sign`, possibly on a later call: the runner emits the pending
//! request again until it is answered.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use sha2::{Digest, Sha256};
use sunset::sshwire::{read_ssh, write_ssh};
use sunset::{
    ChanData, ChanHandle, CliEvent, CliSessionExit, Client, Error, Event, OwnedSig, Pty, PubKey,
    Runner, SignKey, Signature,
};
use zeroize::Zeroizing;

/// Bytes buffered from the socket before the runner takes them.
pub const RX_CAP: usize = 4096;
/// Bytes buffered for the shell before the channel window takes them.
pub const TX_CAP: usize = 4096;
/// Runner steps per `poll` call, so one call never spins.
const MAX_STEPS: usize = 64;
/// Encoded host key blob; an Ed25519 key needs 51 bytes.
const HOSTKEY_BUF: usize = 512;
const CHANNEL_CHUNK: usize = 512;
/// Data a key signs for a login; the badge takes at most 512 bytes.
const SIGN_MSG_MAX: usize = 512;

/// \brief How the session logs in.
pub enum Auth {
    /// Given out once, for the first password request; wiped when dropped.
    Password(Option<Zeroizing<String>>),
    /// SSH public key blob of a key whose signatures come from `answer_sign`.
    Key(Vec<u8>),
}

/// \brief A failure the user is told about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The server offers no password login.
    PasswordNotOffered,
    /// The server offers no public key login.
    KeyNotOffered,
    /// The key's public blob is no key sunset can offer.
    KeyUnusable,
    /// No algorithm of this kind is shared with the server.
    NoCommonAlgorithm(&'static str),
    /// A rekey presented another host key than the accepted one.
    HostKeyChanged,
    HostKeyRejected,
    /// Any other protocol or local error, as sunset describes it.
    Protocol(String),
}

/// \brief Why the session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// The remote shell exited with this status.
    Exited(u32),
    /// The server ended the session or the connection.
    Remote,
    Error(Failure),
}

/// \brief Something the application must react to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// Server host key; answer with `answer_hostkey`. `fp` is the SHA-256 of
    /// the key blob.
    HostKey {
        algo: String,
        fp: [u8; 32],
    },
    /// The key login needs a signature over this data; answer with
    /// `answer_sign`.
    SignRequest(Vec<u8>),
    Authenticated,
    /// The server refused the password or the key.
    AuthFailed,
    Closed(CloseReason),
}

/// \brief A request the session cannot take now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionError(pub String);

fn pty(term: &str, cols: u32, rows: u32) -> Result<Pty, Error> {
    Ok(Pty {
        term: term
            .try_into()
            .map_err(|_| Error::msg("term name too long"))?,
        cols,
        rows,
        width: 0,
        height: 0,
        modes: Default::default(),
    })
}

/// \brief Agent signing key of an SSH public key blob; `None` for a blob
/// sunset cannot offer.
fn agent_key(blob: &[u8]) -> Option<SignKey> {
    let (pk, len) = read_ssh::<PubKey>(blob, None).ok()?;
    if len != blob.len() {
        return None;
    }
    SignKey::from_agent_pubkey(&pk).ok()
}

/// \brief What to do with a `Hostkey` request.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HostkeyStep {
    /// Ask the application (first key of the connection).
    Ask,
    /// The application has not answered yet.
    Wait,
    Accept,
    /// Refuse the key for this reason.
    Reject(Failure),
}

/// \brief Host key decisions of one connection, rekeys included.
#[derive(Default)]
struct HostkeyState {
    asked: bool,
    answer: Option<bool>,
    accepted: Option<[u8; 32]>,
}

impl HostkeyState {
    /// \brief Decision for a `Hostkey` request with fingerprint `fp`.
    fn step(&mut self, fp: &[u8; 32]) -> HostkeyStep {
        if let Some(accepted) = &self.accepted {
            return if accepted == fp {
                HostkeyStep::Accept
            } else {
                HostkeyStep::Reject(Failure::HostKeyChanged)
            };
        }
        match self.answer.take() {
            Some(true) => {
                self.accepted = Some(*fp);
                HostkeyStep::Accept
            }
            Some(false) => HostkeyStep::Reject(Failure::HostKeyRejected),
            None if self.asked => HostkeyStep::Wait,
            None => {
                self.asked = true;
                HostkeyStep::Ask
            }
        }
    }
}

enum Step {
    Event(SessionEvent),
    Again,
    Idle,
}

/// \brief One SSH connection with one shell channel.
pub struct Session {
    runner: Runner<'static, Client>,
    user: String,
    auth: Auth,
    key_offered: bool,
    sign_asked: bool,
    signature: Option<Vec<u8>>,
    term: String,
    cols: u32,
    rows: u32,
    hostkey: HostkeyState,
    chan: Option<ChanHandle>,
    shell_open: bool,
    authenticated: bool,
    closed: bool,
    rx: VecDeque<u8>,
    tx: VecDeque<u8>,
}

impl Session {
    /// \brief Session that logs in as `user` with `auth` and opens a shell
    /// on a PTY of type `term` and `cols` x `rows`.
    pub fn new(user: &str, auth: Auth, term: &str, cols: u32, rows: u32) -> Self {
        Self {
            runner: Runner::new_client_owned(),
            user: user.to_string(),
            auth,
            key_offered: false,
            sign_asked: false,
            signature: None,
            term: term.to_string(),
            cols,
            rows,
            hostkey: HostkeyState::default(),
            chan: None,
            shell_open: false,
            authenticated: false,
            closed: false,
            rx: VecDeque::new(),
            tx: VecDeque::new(),
        }
    }

    /// \brief Free room for socket bytes; read at most this many.
    pub fn rx_room(&self) -> usize {
        RX_CAP - self.rx.len()
    }

    /// \brief Takes bytes read from the socket, at most `rx_room()`.
    pub fn input(&mut self, wire: &[u8]) {
        let n = wire.len().min(self.rx_room());
        self.rx.extend(&wire[..n]);
    }

    /// \brief Copies bytes to send to the socket into `buf`; 0 when none.
    pub fn output(&mut self, buf: &mut [u8]) -> usize {
        let out = self.runner.output_buf();
        let n = out.len().min(buf.len());
        buf[..n].copy_from_slice(&out[..n]);
        self.runner.consume_output(n);
        n
    }

    /// \brief Whether the server accepted the login.
    pub fn is_authenticated(&self) -> bool {
        self.authenticated
    }

    /// \brief Whether the shell is open and `send` reaches it.
    pub fn shell_open(&self) -> bool {
        self.shell_open && !self.closed
    }

    /// \brief Queues `data` for the shell.
    pub fn send(&mut self, data: &[u8]) -> Result<(), SessionError> {
        if !self.shell_open() {
            return Err(SessionError("shell not open".to_string()));
        }
        if data.len() > TX_CAP - self.tx.len() {
            return Err(SessionError("send buffer full".to_string()));
        }
        self.tx.extend(data);
        Ok(())
    }

    /// \brief Accepts or rejects the host key of the last `HostKey` event.
    pub fn answer_hostkey(&mut self, accept: bool) {
        self.hostkey.answer = Some(accept);
    }

    /// \brief Answers the last `SignRequest` with an SSH signature blob
    /// (string algorithm, then the algorithm's fields).
    pub fn answer_sign(&mut self, blob: Vec<u8>) {
        self.signature = Some(blob);
    }

    /// \brief Drives the connection; appends shell output to `term`.
    /// \return The next event, `None` when there is nothing to do right now.
    pub fn poll(&mut self, term: &mut Vec<u8>) -> Option<SessionEvent> {
        if self.closed {
            return None;
        }
        for _ in 0..MAX_STEPS {
            let step = match self.feed_runner().and_then(|()| self.step(term)) {
                Ok(step) => step,
                Err(e) => Step::Event(self.error_event(&e)),
            };
            match step {
                Step::Event(e) => return Some(self.finish(e)),
                Step::Again => {}
                Step::Idle => match self.exchange_channel(term) {
                    Ok(true) => {}
                    Ok(false) => return None,
                    Err(e) => return Some(self.finish(e)),
                },
            }
        }
        None
    }

    fn feed_runner(&mut self) -> Result<(), Error> {
        while !self.rx.is_empty() && self.runner.is_input_ready() {
            let (head, _) = self.rx.as_slices();
            let n = self.runner.input(head)?;
            if n == 0 {
                break;
            }
            self.rx.drain(..n);
        }
        Ok(())
    }

    fn finish(&mut self, e: SessionEvent) -> SessionEvent {
        if matches!(e, SessionEvent::Closed(_) | SessionEvent::AuthFailed) {
            self.closed = true;
        }
        e
    }

    fn error_event(&self, e: &Error) -> SessionEvent {
        match e {
            Error::NoAuthMethods => SessionEvent::Closed(CloseReason::Error(match self.auth {
                Auth::Password(_) => Failure::PasswordNotOffered,
                Auth::Key(_) => Failure::KeyNotOffered,
            })),
            Error::AlgoNoMatch { algo } => {
                SessionEvent::Closed(CloseReason::Error(Failure::NoCommonAlgorithm(algo)))
            }
            other => {
                SessionEvent::Closed(CloseReason::Error(Failure::Protocol(format!("{other}"))))
            }
        }
    }

    fn step(&mut self, term: &mut Vec<u8>) -> Result<Step, Error> {
        let cli = match self.runner.progress()? {
            Event::Cli(cli) => cli,
            Event::None => return Ok(Step::Idle),
            Event::Progressed | Event::Serv(_) => return Ok(Step::Again),
        };
        match cli {
            CliEvent::Hostkey(h) => {
                let key = h.hostkey()?;
                let algo = key.algorithm_name().unwrap_or("unknown").to_string();
                let mut blob = [0u8; HOSTKEY_BUF];
                let len = sunset::sshwire::write_ssh(&mut blob, &key)?;
                let fp: [u8; 32] = Sha256::digest(&blob[..len]).into();
                match self.hostkey.step(&fp) {
                    HostkeyStep::Ask => Ok(Step::Event(SessionEvent::HostKey { algo, fp })),
                    HostkeyStep::Wait => Ok(Step::Idle),
                    HostkeyStep::Accept => {
                        h.accept()?;
                        Ok(Step::Again)
                    }
                    HostkeyStep::Reject(why) => {
                        // sunset answers a rejection with an error; the reason
                        // reported is ours.
                        let _ = h.reject();
                        Ok(Step::Event(SessionEvent::Closed(CloseReason::Error(why))))
                    }
                }
            }
            CliEvent::Username(r) => {
                r.username(&self.user)?;
                Ok(Step::Again)
            }
            CliEvent::Password(r) => match &mut self.auth {
                Auth::Password(pw) => match pw.take() {
                    Some(pw) => {
                        r.password(pw.as_str())?;
                        Ok(Step::Again)
                    }
                    None => Ok(Step::Event(SessionEvent::AuthFailed)),
                },
                Auth::Key(_) => Ok(Step::Event(SessionEvent::Closed(CloseReason::Error(
                    Failure::KeyNotOffered,
                )))),
            },
            CliEvent::Pubkey(r) => match &self.auth {
                Auth::Password(_) => {
                    r.skip()?;
                    Ok(Step::Again)
                }
                // The server asks for a key again only after it refused ours.
                Auth::Key(_) if self.key_offered => Ok(Step::Event(SessionEvent::AuthFailed)),
                Auth::Key(blob) => {
                    let Some(key) = agent_key(blob) else {
                        return Ok(Step::Event(SessionEvent::Closed(CloseReason::Error(
                            Failure::KeyUnusable,
                        ))));
                    };
                    self.key_offered = true;
                    r.pubkey(key)?;
                    Ok(Step::Again)
                }
            },
            CliEvent::AgentSign(r) => {
                if let Some(blob) = self.signature.take() {
                    let (sig, _) = read_ssh::<Signature>(&blob, None)?;
                    r.signed(&OwnedSig::try_from(sig)?)?;
                    return Ok(Step::Again);
                }
                if self.sign_asked {
                    return Ok(Step::Idle);
                }
                self.sign_asked = true;
                let mut msg = alloc::vec![0u8; SIGN_MSG_MAX];
                let len = write_ssh(&mut msg, &r.message()?)?;
                msg.truncate(len);
                Ok(Step::Event(SessionEvent::SignRequest(msg)))
            }
            CliEvent::Banner(b) => {
                if let Ok(text) = b.banner() {
                    term.extend_from_slice(text.as_bytes());
                }
                Ok(Step::Again)
            }
            CliEvent::Authenticated => {
                self.authenticated = true;
                self.chan = Some(self.runner.open_client_session()?);
                Ok(Step::Event(SessionEvent::Authenticated))
            }
            CliEvent::SessionOpened(mut opener) => {
                opener.pty(pty(&self.term, self.cols, self.rows)?)?;
                opener.shell()?;
                self.shell_open = true;
                Ok(Step::Again)
            }
            CliEvent::SessionExit(CliSessionExit::Status(code)) => {
                Ok(Step::Event(SessionEvent::Closed(CloseReason::Exited(code))))
            }
            CliEvent::SessionExit(_) | CliEvent::Defunct => {
                Ok(Step::Event(SessionEvent::Closed(CloseReason::Remote)))
            }
            CliEvent::PollAgain => Ok(Step::Again),
        }
    }

    /// \brief Moves queued shell input out and shell output into `term`.
    /// \return Whether any byte moved.
    fn exchange_channel(&mut self, term: &mut Vec<u8>) -> Result<bool, SessionEvent> {
        let Some(chan) = &self.chan else {
            return Ok(false);
        };
        let mut moved = false;
        if self.shell_open && !self.tx.is_empty() {
            let (head, _) = self.tx.as_slices();
            match self.runner.write_channel(chan, ChanData::Normal, head) {
                Ok(n) if n > 0 => {
                    self.tx.drain(..n);
                    moved = true;
                }
                Ok(_) => {}
                Err(Error::ChannelEOF) => return Err(SessionEvent::Closed(CloseReason::Remote)),
                Err(e) => return Err(self.error_event(&e)),
            }
        }
        let mut buf = [0u8; CHANNEL_CHUNK];
        match self.runner.read_channel_either(chan, &mut buf) {
            Ok((0, _)) => {}
            Ok((n, _)) => {
                term.extend_from_slice(&buf[..n]);
                moved = true;
            }
            Err(Error::ChannelEOF) => return Err(SessionEvent::Closed(CloseReason::Remote)),
            Err(e) => return Err(self.error_event(&e)),
        }
        Ok(moved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP_A: [u8; 32] = [1; 32];
    const FP_B: [u8; 32] = [2; 32];

    fn session() -> Session {
        Session::new(
            "u",
            Auth::Password(Some(Zeroizing::new("p".to_string()))),
            "dumb",
            80,
            24,
        )
    }

    fn put_string(out: &mut Vec<u8>, data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
    }

    fn blob(fields: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for f in fields {
            put_string(&mut out, f);
        }
        out
    }

    #[test]
    fn no_auth_methods_means_method_not_offered() {
        let s = session();
        assert_eq!(
            s.error_event(&Error::NoAuthMethods),
            SessionEvent::Closed(CloseReason::Error(Failure::PasswordNotOffered))
        );
        let k = Session::new("u", Auth::Key(Vec::new()), "dumb", 80, 24);
        assert_eq!(
            k.error_event(&Error::NoAuthMethods),
            SessionEvent::Closed(CloseReason::Error(Failure::KeyNotOffered))
        );
    }

    #[test]
    fn agent_keys_of_badge_blobs() {
        // Compressed Ed25519 base point: a valid public key.
        let mut base = [0x66u8; 32];
        base[0] = 0x58;
        let ed = blob(&[b"ssh-ed25519", &base]);
        let sk_ed = blob(&[b"sk-ssh-ed25519@openssh.com", &[7; 32], b"ssh:qa"]);
        let mut point = [9u8; 65];
        point[0] = 4;
        let sk_p256 = blob(&[
            b"sk-ecdsa-sha2-nistp256@openssh.com",
            b"nistp256",
            &point,
            b"ssh:qa",
        ]);
        for b in [&ed, &sk_ed, &sk_p256] {
            let key = agent_key(b).expect("usable key");
            let mut out = [0u8; 256];
            let n = write_ssh(&mut out, &key.pubkey()).unwrap();
            assert_eq!(&out[..n], &b[..]);
        }
        assert!(agent_key(&blob(&[b"sk-ssh-ed25519@openssh.com", &[7; 31], b"a"])).is_none());
        assert!(agent_key(&blob(&[b"ssh-dss", b"x"])).is_none());
        let mut trailing = ed.clone();
        trailing.push(0);
        assert!(agent_key(&trailing).is_none());
    }

    #[test]
    fn signature_blobs_survive_sunset() {
        let mut rs = Vec::new();
        put_string(&mut rs, &[0x01; 32]);
        put_string(&mut rs, &[0x00, 0x80, 2]);
        let mut sk_p256 = blob(&[b"sk-ecdsa-sha2-nistp256@openssh.com", &rs]);
        sk_p256.extend_from_slice(&[0x05, 0, 0, 1, 2]);
        let mut sk_ed = blob(&[b"sk-ssh-ed25519@openssh.com", &[3; 64]]);
        sk_ed.extend_from_slice(&[0x01, 0, 0, 0, 9]);
        let ed = blob(&[b"ssh-ed25519", &[3; 64]]);
        for b in [&ed, &sk_ed, &sk_p256] {
            let (sig, _) = read_ssh::<Signature>(b, None).unwrap();
            let owned = OwnedSig::try_from(sig).unwrap();
            let mut out = [0u8; 256];
            let n = write_ssh(&mut out, &Signature::from(&owned)).unwrap();
            assert_eq!(&out[..n], &b[..]);
        }
    }

    #[test]
    fn algo_mismatch_names_algorithm() {
        let s = session();
        assert_eq!(
            s.error_event(&Error::AlgoNoMatch { algo: "hostkey" }),
            SessionEvent::Closed(CloseReason::Error(Failure::NoCommonAlgorithm("hostkey")))
        );
    }

    #[test]
    fn password_given_out_once() {
        let mut s = session();
        let Auth::Password(pw) = &mut s.auth else {
            panic!("password session");
        };
        assert_eq!(pw.take().as_deref().map(String::as_str), Some("p"));
        assert!(pw.take().is_none());
    }

    #[test]
    fn hostkey_asked_once_then_waits() {
        let mut s = session();
        assert_eq!(s.hostkey.step(&FP_A), HostkeyStep::Ask);
        assert_eq!(s.hostkey.step(&FP_A), HostkeyStep::Wait);
    }

    #[test]
    fn hostkey_accept_then_rekey_same_key_accepted() {
        let mut s = session();
        s.hostkey.step(&FP_A);
        s.answer_hostkey(true);
        assert_eq!(s.hostkey.step(&FP_A), HostkeyStep::Accept);
        assert_eq!(s.hostkey.step(&FP_A), HostkeyStep::Accept);
    }

    #[test]
    fn rekey_with_other_key_rejected() {
        let mut s = session();
        s.hostkey.step(&FP_A);
        s.answer_hostkey(true);
        s.hostkey.step(&FP_A);
        assert_eq!(
            s.hostkey.step(&FP_B),
            HostkeyStep::Reject(Failure::HostKeyChanged)
        );
    }

    #[test]
    fn hostkey_reject_answer() {
        let mut s = session();
        s.hostkey.step(&FP_A);
        s.answer_hostkey(false);
        assert_eq!(
            s.hostkey.step(&FP_A),
            HostkeyStep::Reject(Failure::HostKeyRejected)
        );
    }

    #[test]
    fn garbage_input_closes() {
        let mut s = session();
        let mut term = Vec::new();
        let mut ev = None;
        for _ in 0..64 {
            s.input(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            ev = s.poll(&mut term);
            if ev.is_some() {
                break;
            }
        }
        assert!(
            matches!(
                ev,
                Some(SessionEvent::Closed(CloseReason::Error(Failure::Protocol(
                    _
                ))))
            ),
            "{ev:?}"
        );
    }
}
