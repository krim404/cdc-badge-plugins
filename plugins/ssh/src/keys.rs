//! \file
//! \brief Keypad layout of the terminal view and the byte sequences keys send.

use alloc::vec::Vec;

const ESC: &[u8] = b"\x1b";
const CTRL_MASK: u8 = 0x1F;

/// \brief One-shot modifier for the next character typed with Y.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    None,
    Ctrl,
    Alt,
    CtrlAlt,
}

impl Modifier {
    /// \brief The next modifier in the cycle None, Ctrl, Alt, Ctrl+Alt.
    pub fn next(self) -> Self {
        match self {
            Modifier::None => Modifier::Ctrl,
            Modifier::Ctrl => Modifier::Alt,
            Modifier::Alt => Modifier::CtrlAlt,
            Modifier::CtrlAlt => Modifier::None,
        }
    }

    fn ctrl(self) -> bool {
        matches!(self, Modifier::Ctrl | Modifier::CtrlAlt)
    }

    fn alt(self) -> bool {
        matches!(self, Modifier::Alt | Modifier::CtrlAlt)
    }

    /// \brief Footer label; empty for `None`.
    pub fn label(self) -> &'static str {
        match self {
            Modifier::None => "",
            Modifier::Ctrl => "CTRL",
            Modifier::Alt => "ALT",
            Modifier::CtrlAlt => "CTRL+ALT",
        }
    }
}

/// \brief Cursor key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    Up,
    Down,
    Left,
    Right,
}

/// \brief What a keypad press on the terminal view does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    LineInput,
    RepeatLine,
    Menu,
    CycleModifier,
    SpecialMenu,
    Send(&'static [u8]),
    Arrow(Arrow),
    ScrollPage(i8),
}

/// \brief A key of the special-key menu.
pub struct Special {
    pub label: &'static str,
    pub bytes: &'static [u8],
}

/// \brief Keys only reachable through the special-key menu.
pub const SPECIALS: &[Special] = &[
    Special {
        label: "Ctrl-D",
        bytes: b"\x04",
    },
    Special {
        label: "Ctrl-L",
        bytes: b"\x0c",
    },
    Special {
        label: "Ctrl-R",
        bytes: b"\x12",
    },
    Special {
        label: "Ctrl-Z",
        bytes: b"\x1a",
    },
    Special {
        label: "PgUp",
        bytes: b"\x1b[5~",
    },
    Special {
        label: "PgDn",
        bytes: b"\x1b[6~",
    },
    Special {
        label: "F1",
        bytes: b"\x1bOP",
    },
    Special {
        label: "F2",
        bytes: b"\x1bOQ",
    },
    Special {
        label: "F3",
        bytes: b"\x1bOR",
    },
    Special {
        label: "F4",
        bytes: b"\x1bOS",
    },
    Special {
        label: "F5",
        bytes: b"\x1b[15~",
    },
    Special {
        label: "F6",
        bytes: b"\x1b[17~",
    },
    Special {
        label: "F7",
        bytes: b"\x1b[18~",
    },
    Special {
        label: "F8",
        bytes: b"\x1b[19~",
    },
    Special {
        label: "F9",
        bytes: b"\x1b[20~",
    },
    Special {
        label: "F10",
        bytes: b"\x1b[21~",
    },
    Special {
        label: "F11",
        bytes: b"\x1b[23~",
    },
    Special {
        label: "F12",
        bytes: b"\x1b[24~",
    },
];

/// \brief Index range of `SPECIALS` on the terminal menu page that starts at
/// `start` with `reserved` other entries, in a menu of at most `max` entries.
/// \return The end of the range and whether a "more" entry follows it.
pub fn menu_page(start: usize, reserved: usize, max: usize) -> (usize, bool) {
    let start = start.min(SPECIALS.len());
    let room = max.saturating_sub(reserved);
    if SPECIALS.len() - start <= room {
        (SPECIALS.len(), false)
    } else {
        (start + room.saturating_sub(1).max(1), true)
    }
}

/// \brief A key the command line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedKey {
    Bytes(Vec<u8>),
    /// Cursor key; its bytes depend on the cursor mode.
    Arrow(Arrow),
}

/// \brief Key named `name`: `enter`, `tab`, `shift-tab`, `esc`, `backspace`,
/// `space`, `del`, `home`, `end`, `up`, `down`, `left`, `right`, a
/// special-key label (`pgup`, `f1`, `ctrl-d`, ...), or `ctrl-<char>` /
/// `alt-<char>`; case is ignored.
pub fn named(name: &str) -> Option<NamedKey> {
    let name = name.to_ascii_lowercase();
    let bytes: &[u8] = match name.as_str() {
        "up" => return Some(NamedKey::Arrow(Arrow::Up)),
        "down" => return Some(NamedKey::Arrow(Arrow::Down)),
        "left" => return Some(NamedKey::Arrow(Arrow::Left)),
        "right" => return Some(NamedKey::Arrow(Arrow::Right)),
        "enter" => b"\r",
        "tab" => b"\t",
        "shift-tab" => b"\x1b[Z",
        "esc" => ESC,
        "backspace" => b"\x7f",
        "space" => b" ",
        "del" => b"\x1b[3~",
        "home" => b"\x1b[H",
        "end" => b"\x1b[F",
        _ => {
            if let Some(s) = SPECIALS
                .iter()
                .find(|s| s.label.eq_ignore_ascii_case(&name))
            {
                return Some(NamedKey::Bytes(s.bytes.to_vec()));
            }
            let (m, rest) = if let Some(r) = name.strip_prefix("ctrl-") {
                (Modifier::Ctrl, r)
            } else {
                (Modifier::Alt, name.strip_prefix("alt-")?)
            };
            let mut chars = rest.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let mut out = Vec::new();
            with_modifier(m, ch, &mut out);
            return Some(NamedKey::Bytes(out));
        }
    };
    Some(NamedKey::Bytes(bytes.to_vec()))
}

/// \brief Action of keypad `key` (ASCII `0`-`9`, `Y`, `N`); `None` for keys
/// without one, such as the long N the system keeps.
pub fn keypad(key: u8, long: bool) -> Option<KeyAction> {
    use KeyAction::*;
    Some(match (key, long) {
        (b'Y', false) => LineInput,
        (b'Y', true) => RepeatLine,
        (b'N', false) => Menu,
        (b'1', false) => CycleModifier,
        (b'1', true) => SpecialMenu,
        (b'2', false) => Arrow(self::Arrow::Up),
        (b'2', true) => ScrollPage(1),
        (b'8', false) => Arrow(self::Arrow::Down),
        (b'8', true) => ScrollPage(-1),
        (b'4', false) => Arrow(self::Arrow::Left),
        (b'4', true) => Send(b"\x1b[H"),
        (b'6', false) => Arrow(self::Arrow::Right),
        (b'6', true) => Send(b"\x1b[F"),
        (b'5', false) => Send(b"\r"),
        (b'3', false) => Send(b"\t"),
        (b'3', true) => Send(b"\x1b[Z"),
        (b'7', false) => Send(ESC),
        (b'9', false) => Send(b"\x03"),
        (b'9', true) => Send(b"\x1a"),
        (b'0', false) => Send(b" "),
        (b'0', true) => Send(b"\x7f"),
        _ => return None,
    })
}

/// \brief Bytes of a cursor key in normal or application cursor mode.
pub fn arrow(a: Arrow, app_cursor: bool) -> &'static [u8] {
    match (a, app_cursor) {
        (Arrow::Up, false) => b"\x1b[A",
        (Arrow::Down, false) => b"\x1b[B",
        (Arrow::Right, false) => b"\x1b[C",
        (Arrow::Left, false) => b"\x1b[D",
        (Arrow::Up, true) => b"\x1bOA",
        (Arrow::Down, true) => b"\x1bOB",
        (Arrow::Right, true) => b"\x1bOC",
        (Arrow::Left, true) => b"\x1bOD",
    }
}

/// \brief Appends `ch` with modifier `m` applied to `out`.
pub fn with_modifier(m: Modifier, ch: char, out: &mut Vec<u8>) {
    if m.alt() {
        out.extend_from_slice(ESC);
    }
    let ctrl_byte = match ch {
        _ if !m.ctrl() => None,
        '?' => Some(0x7F),
        '@'..='_' | 'a'..='z' => Some(ch as u8 & CTRL_MASK),
        _ => None,
    };
    match ctrl_byte {
        Some(b) => out.push(b),
        None => {
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nine_is_ctrl_c() {
        assert_eq!(keypad(b'9', false), Some(KeyAction::Send(b"\x03")));
    }

    #[test]
    fn long_nine_is_ctrl_z() {
        assert_eq!(keypad(b'9', true), Some(KeyAction::Send(b"\x1a")));
    }

    #[test]
    fn layout_table() {
        use KeyAction::*;
        let table: &[(u8, bool, Option<KeyAction>)] = &[
            (b'Y', false, Some(LineInput)),
            (b'Y', true, Some(RepeatLine)),
            (b'N', false, Some(Menu)),
            (b'1', false, Some(CycleModifier)),
            (b'1', true, Some(SpecialMenu)),
            (b'2', false, Some(Arrow(super::Arrow::Up))),
            (b'2', true, Some(ScrollPage(1))),
            (b'8', false, Some(Arrow(super::Arrow::Down))),
            (b'8', true, Some(ScrollPage(-1))),
            (b'4', false, Some(Arrow(super::Arrow::Left))),
            (b'4', true, Some(Send(b"\x1b[H"))),
            (b'6', false, Some(Arrow(super::Arrow::Right))),
            (b'6', true, Some(Send(b"\x1b[F"))),
            (b'5', false, Some(Send(b"\r"))),
            (b'5', true, None),
            (b'3', false, Some(Send(b"\t"))),
            (b'3', true, Some(Send(b"\x1b[Z"))),
            (b'7', false, Some(Send(b"\x1b"))),
            (b'7', true, None),
            (b'0', false, Some(Send(b" "))),
            (b'0', true, Some(Send(b"\x7f"))),
        ];
        for (k, long, want) in table {
            assert_eq!(keypad(*k, *long), *want, "key {} long {}", *k as char, long);
        }
    }

    #[test]
    fn ctrl_d_not_on_keypad() {
        for k in b"0123456789YN" {
            for l in [false, true] {
                assert_ne!(keypad(*k, l), Some(KeyAction::Send(b"\x04")));
            }
        }
    }

    #[test]
    fn long_n_is_system() {
        assert_eq!(keypad(b'N', true), None);
    }

    #[test]
    fn modifier_cycle() {
        assert_eq!(Modifier::None.next(), Modifier::Ctrl);
        assert_eq!(Modifier::Ctrl.next(), Modifier::Alt);
        assert_eq!(Modifier::Alt.next(), Modifier::CtrlAlt);
        assert_eq!(Modifier::CtrlAlt.next(), Modifier::None);
        assert_eq!(Modifier::CtrlAlt.label(), "CTRL+ALT");
        assert_eq!(Modifier::None.label(), "");
    }

    #[test]
    fn ctrl_letter() {
        let mut o = Vec::new();
        with_modifier(Modifier::Ctrl, 'c', &mut o);
        assert_eq!(o, b"\x03");
    }

    #[test]
    fn ctrl_question_mark_is_del() {
        let mut o = Vec::new();
        with_modifier(Modifier::Ctrl, '?', &mut o);
        assert_eq!(o, b"\x7f");
    }

    #[test]
    fn ctrl_keeps_other_chars() {
        let mut o = Vec::new();
        with_modifier(Modifier::Ctrl, 'ä', &mut o);
        assert_eq!(o, "ä".as_bytes());
    }

    #[test]
    fn alt_prefix() {
        let mut o = Vec::new();
        with_modifier(Modifier::Alt, 'b', &mut o);
        assert_eq!(o, b"\x1bb");
    }

    #[test]
    fn ctrl_alt_both() {
        let mut o = Vec::new();
        with_modifier(Modifier::CtrlAlt, 'x', &mut o);
        assert_eq!(o, b"\x1b\x18");
    }

    #[test]
    fn app_cursor_arrow() {
        assert_eq!(arrow(Arrow::Up, true), b"\x1bOA");
        assert_eq!(arrow(Arrow::Up, false), b"\x1b[A");
        assert_eq!(arrow(Arrow::Left, false), b"\x1b[D");
    }

    #[test]
    fn menu_pages_fit_context_menu() {
        const MAX: usize = 8;
        let (mut start, mut reserved, mut seen) = (0, 2, 0);
        loop {
            let (end, more) = menu_page(start, reserved, MAX);
            assert!(end > start);
            assert!(reserved + (end - start) + usize::from(more) <= MAX);
            seen += end - start;
            if !more {
                break;
            }
            start = end;
            reserved = 0;
        }
        assert_eq!(seen, SPECIALS.len());
    }

    #[test]
    fn named_keys() {
        assert_eq!(named("Enter"), Some(NamedKey::Bytes(b"\r".to_vec())));
        assert_eq!(named("up"), Some(NamedKey::Arrow(Arrow::Up)));
        assert_eq!(named("ctrl-c"), Some(NamedKey::Bytes(b"\x03".to_vec())));
        assert_eq!(named("CTRL-D"), Some(NamedKey::Bytes(b"\x04".to_vec())));
        assert_eq!(named("alt-b"), Some(NamedKey::Bytes(b"\x1bb".to_vec())));
        assert_eq!(named("f12"), Some(NamedKey::Bytes(b"\x1b[24~".to_vec())));
        assert_eq!(named("pgdn"), Some(NamedKey::Bytes(b"\x1b[6~".to_vec())));
        assert_eq!(named("ctrl-"), None);
        assert_eq!(named("ctrl-ab"), None);
        assert_eq!(named("hyper-x"), None);
    }

    #[test]
    fn specials_cover_spec() {
        let labels: Vec<&str> = SPECIALS.iter().map(|s| s.label).collect();
        for want in [
            "Ctrl-D", "Ctrl-L", "Ctrl-R", "Ctrl-Z", "PgUp", "PgDn", "F1", "F12",
        ] {
            assert!(labels.contains(&want), "{want}");
        }
        let f12 = SPECIALS.iter().find(|s| s.label == "F12").unwrap();
        assert_eq!(f12.bytes, b"\x1b[24~");
    }
}
