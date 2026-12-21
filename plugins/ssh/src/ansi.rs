//! \file
//! \brief Streaming filter that removes terminal escape sequences from server
//! output and keeps the text and the few control bytes the screen handles.

use alloc::vec::Vec;

const ESC: u8 = 0x1B;
const BEL: u8 = 0x07;
const KEPT_CONTROLS: [u8; 4] = [b'\r', b'\n', 0x08, b'\t'];
/// Longest CSI parameter string kept for the DECCKM check; longer ones are
/// still skipped, only not inspected.
const MAX_PARAMS: usize = 8;
const DECCKM_PARAMS: &[u8] = b"?1";

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    /// One argument byte follows (charset designation, DEC line attributes).
    EscArg,
    Csi,
    Osc,
    OscEsc,
}

/// \brief Removes CSI, OSC and other escape sequences; keeps printable bytes
/// (UTF-8 included), `\r`, `\n`, `\b` and `\t`. Tracks DECCKM.
pub struct AnsiFilter {
    state: State,
    params: [u8; MAX_PARAMS],
    params_len: usize,
    app_cursor: bool,
}

impl AnsiFilter {
    /// \brief Filter in its ground state, DECCKM off.
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            params: [0; MAX_PARAMS],
            params_len: 0,
            app_cursor: false,
        }
    }

    /// \brief Filters `input` into `out`; a sequence split across calls is
    /// completed on the next call.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for &b in input {
            self.state = match self.state {
                State::Ground => self.ground(b, out),
                State::Esc => match b {
                    b'[' => {
                        self.params_len = 0;
                        State::Csi
                    }
                    b']' => State::Osc,
                    ESC => State::Esc,
                    b'(' | b')' | b'*' | b'+' | b'#' | b'%' => State::EscArg,
                    _ => State::Ground,
                },
                State::EscArg => State::Ground,
                State::Csi => self.csi(b),
                State::Osc => match b {
                    BEL => State::Ground,
                    ESC => State::OscEsc,
                    _ => State::Osc,
                },
                State::OscEsc => match b {
                    b'\\' => State::Ground,
                    _ => State::Osc,
                },
            };
        }
    }

    fn ground(&mut self, b: u8, out: &mut Vec<u8>) -> State {
        if b == ESC {
            return State::Esc;
        }
        if (b >= 0x20 && b != 0x7F) || KEPT_CONTROLS.contains(&b) {
            out.push(b);
        }
        State::Ground
    }

    fn csi(&mut self, b: u8) -> State {
        if !(0x40..=0x7E).contains(&b) {
            if self.params_len < MAX_PARAMS {
                self.params[self.params_len] = b;
                self.params_len += 1;
            }
            return State::Csi;
        }
        if &self.params[..self.params_len] == DECCKM_PARAMS {
            match b {
                b'h' => self.app_cursor = true,
                b'l' => self.app_cursor = false,
                _ => {}
            }
        }
        State::Ground
    }

    /// \brief Whether the server selected application cursor keys (DECCKM).
    pub fn app_cursor(&self) -> bool {
        self.app_cursor
    }
}

impl Default for AnsiFilter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&[u8]]) -> Vec<u8> {
        let mut f = AnsiFilter::new();
        let mut out = Vec::new();
        for c in chunks {
            f.feed(c, &mut out);
        }
        out
    }

    #[test]
    fn plain_text_passes() {
        assert_eq!(run(&[b"ab\r\ncd"]), b"ab\r\ncd");
    }

    #[test]
    fn csi_color_dropped() {
        assert_eq!(run(&[b"\x1b[1;31mred\x1b[0m"]), b"red");
    }

    #[test]
    fn osc_title_dropped() {
        assert_eq!(run(&[b"\x1b]0;title\x07$ "]), b"$ ");
    }

    #[test]
    fn osc_with_st_terminator_dropped() {
        assert_eq!(run(&[b"\x1b]0;t\x1b\\ok"]), b"ok");
    }

    #[test]
    fn split_sequence_across_feeds() {
        assert_eq!(run(&[b"\x1b[3", b"1mX"]), b"X");
    }

    #[test]
    fn utf8_kept() {
        assert_eq!(run(&["ä€".as_bytes()]), "ä€".as_bytes());
    }

    #[test]
    fn backspace_and_tab_kept_bell_dropped() {
        assert_eq!(run(&[b"a\x08\tb\x07"]), b"a\x08\tb");
    }

    #[test]
    fn two_byte_escape_dropped() {
        assert_eq!(run(&[b"\x1b=x\x1b>"]), b"x");
    }

    #[test]
    fn charset_designation_dropped() {
        assert_eq!(run(&[b"\x1b(B\x1b[m$ "]), b"$ ");
    }

    #[test]
    fn double_escape_keeps_second_sequence() {
        assert_eq!(run(&[b"\x1b\x1b[31mX"]), b"X");
    }

    #[test]
    fn decckm_tracked() {
        let mut f = AnsiFilter::new();
        let mut o = Vec::new();
        f.feed(b"\x1b[?1h", &mut o);
        assert!(f.app_cursor());
        f.feed(b"\x1b[?1l", &mut o);
        assert!(!f.app_cursor());
        assert!(o.is_empty());
    }
}
