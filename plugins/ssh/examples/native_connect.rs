//! Connects the session driver to a real sshd over std TCP.
//!
//! Env: `SSH_TEST_HOST` (default 127.0.0.1), `SSH_TEST_PORT` (22),
//! `SSH_TEST_USER`, `SSH_TEST_PASS`, `SSH_TEST_CMD` (the shell line, default
//! `echo hello-ssh; exit`). With `SSH_TEST_KEY` (64 hex digits, an Ed25519
//! seed) the login uses that key through the external signing path instead
//! of the password: `SSH_TEST_KEY_ALGO` `ed25519` (default) or `sk-ed25519`
//! (a software stand-in for a FIDO2 key, application `ssh:test`). The
//! `authorized_keys` line of the key is printed first.
//!
//! Exit 0 when the remote shell exits with status 0 after printing the
//! marker, 1 on any other outcome, 2 on timeout. The last line reports the
//! bytes received and the time the session code spent on them.

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use ssh::ansi::AnsiFilter;
use ssh::authkeys;
use ssh::known_hosts::fingerprint_text;
use ssh::session::{Auth, CloseReason, Session, SessionEvent};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const MARKER: &str = "hello-ssh";
const TIMEOUT: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_millis(20);
const SK_APPLICATION: &str = "ssh:test";
/// FIDO2 flags of the stand-in: user present.
const SK_FLAGS: u8 = 0x01;
const SK_COUNTER: u32 = 1;

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn put_string(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

/// \brief Software key that answers `SignRequest` like the badge does.
struct SoftKey {
    key: SigningKey,
    sk: bool,
}

impl SoftKey {
    fn algo(&self) -> &'static str {
        if self.sk {
            "sk-ssh-ed25519@openssh.com"
        } else {
            "ssh-ed25519"
        }
    }

    fn public_blob(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_string(&mut out, self.algo().as_bytes());
        put_string(&mut out, self.key.verifying_key().as_bytes());
        if self.sk {
            put_string(&mut out, SK_APPLICATION.as_bytes());
        }
        out
    }

    /// \brief Signature blob over `msg`; for `sk` over the FIDO2 assertion
    /// data (OpenSSH PROTOCOL.u2f).
    fn sign(&self, msg: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        put_string(&mut out, self.algo().as_bytes());
        if self.sk {
            let mut data = Sha256::digest(SK_APPLICATION.as_bytes()).to_vec();
            data.push(SK_FLAGS);
            data.extend_from_slice(&SK_COUNTER.to_be_bytes());
            data.extend_from_slice(&Sha256::digest(msg));
            put_string(&mut out, &self.key.sign(&data).to_bytes());
            out.push(SK_FLAGS);
            out.extend_from_slice(&SK_COUNTER.to_be_bytes());
        } else {
            put_string(&mut out, &self.key.sign(msg).to_bytes());
        }
        out
    }
}

fn soft_key() -> Option<SoftKey> {
    let hex = std::env::var("SSH_TEST_KEY").ok()?;
    let seed: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("SSH_TEST_KEY hex"))
        .collect();
    let seed: [u8; 32] = seed.try_into().expect("SSH_TEST_KEY: 32 bytes");
    Some(SoftKey {
        key: SigningKey::from_bytes(&seed),
        sk: env("SSH_TEST_KEY_ALGO", "ed25519") == "sk-ed25519",
    })
}

fn main() {
    let host = env("SSH_TEST_HOST", "127.0.0.1");
    let port: u16 = env("SSH_TEST_PORT", "22").parse().expect("SSH_TEST_PORT");
    let user = env("SSH_TEST_USER", "");
    let cmd = env("SSH_TEST_CMD", &format!("echo {MARKER}; exit"));
    let key = soft_key();
    let auth = match &key {
        Some(k) => {
            let blob = k.public_blob();
            println!("key: {}", authkeys::line(&blob, "native_connect").unwrap());
            Auth::Key(blob)
        }
        None => Auth::Password(Some(Zeroizing::new(env("SSH_TEST_PASS", "")))),
    };
    let code = run(&host, port, &user, auth, key.as_ref(), &cmd);
    println!("exit {code}");
    std::process::exit(code);
}

fn run(host: &str, port: u16, user: &str, auth: Auth, key: Option<&SoftKey>, cmd: &str) -> i32 {
    let mut tcp = match TcpStream::connect((host, port)) {
        Ok(t) => t,
        Err(e) => {
            println!("connect error: {e}");
            return 1;
        }
    };
    tcp.set_nonblocking(true).expect("nonblocking");
    let mut session = Session::new(user, auth, "dumb", 80, 24);
    let mut filter = AnsiFilter::new();
    let mut seen = String::new();
    let mut hostkey_wait_rounds: Option<u32> = None;
    let mut sent_cmd = false;
    let start = Instant::now();
    let mut busy = Duration::ZERO;
    let mut received = 0usize;
    let mut buf = [0u8; 2048];
    let report = |received: usize, busy: Duration| {
        println!(
            "received {received} bytes, session code {} ms",
            busy.as_millis()
        );
    };

    while start.elapsed() < TIMEOUT {
        if session.rx_room() > 0 {
            let want = session.rx_room().min(buf.len());
            match tcp.read(&mut buf[..want]) {
                Ok(0) => {
                    println!("tcp closed by peer");
                    return 1;
                }
                Ok(n) => {
                    received += n;
                    let t = Instant::now();
                    session.input(&buf[..n]);
                    busy += t.elapsed();
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => {
                    println!("tcp error: {e}");
                    return 1;
                }
            }
        }
        let mut term = Vec::new();
        loop {
            let t = Instant::now();
            let ev = session.poll(&mut term);
            busy += t.elapsed();
            let Some(ev) = ev else { break };
            match ev {
                SessionEvent::HostKey { algo, fp } => {
                    println!("host key {algo} {}", fingerprint_text(&fp));
                    hostkey_wait_rounds = Some(0);
                }
                SessionEvent::SignRequest(msg) => {
                    println!("sign request, {} bytes", msg.len());
                    match key {
                        Some(k) => session.answer_sign(k.sign(&msg)),
                        None => {
                            println!("no key to sign with");
                            return 1;
                        }
                    }
                }
                SessionEvent::Authenticated => println!("authenticated"),
                SessionEvent::AuthFailed => {
                    println!("AuthFailed");
                    return 1;
                }
                SessionEvent::Closed(reason) => {
                    let mut out = Vec::new();
                    filter.feed(&term, &mut out);
                    seen.push_str(&String::from_utf8_lossy(&out));
                    print!("{}", String::from_utf8_lossy(&out));
                    println!("\nclosed: {reason:?}");
                    report(received, busy);
                    let ok = matches!(reason, CloseReason::Exited(0)) && seen.contains(MARKER);
                    return if ok { 0 } else { 1 };
                }
            }
        }
        if let Some(rounds) = hostkey_wait_rounds {
            if rounds >= 1 {
                session.answer_hostkey(true);
                hostkey_wait_rounds = None;
            } else {
                hostkey_wait_rounds = Some(rounds + 1);
            }
        }
        if !term.is_empty() {
            let mut out = Vec::new();
            filter.feed(&term, &mut out);
            let text = String::from_utf8_lossy(&out);
            print!("{text}");
            seen.push_str(&text);
        }
        if session.shell_open() && !sent_cmd {
            session.send(format!("{cmd}\r").as_bytes()).expect("send");
            sent_cmd = true;
        }
        loop {
            let n = session.output(&mut buf);
            if n == 0 {
                break;
            }
            if let Err(e) = tcp.write_all(&buf[..n]) {
                println!("tcp write error: {e}");
                return 1;
            }
        }
        std::thread::sleep(TICK);
    }
    println!("timeout");
    2
}
