//! \file
//! \brief Speech output: amend what the badge says about the plugin's own
//!        view, and announce events.
//!
//! With speech output on, the badge describes every plugin view without any
//! call: a standard view by its own description (list entries, input values,
//! info text), a canvas and [`crate::display`] drawing by the text drawn on
//! it, in reading order. Use this module only where that default is not
//! enough:
//!   - a secret or code that must be read character by character
//!     ([`Edit::spell`], [`Edit::spell_shown`]),
//!   - a graphic that carries meaning without text ([`Edit::alt`]),
//!   - a layout the drawn text does not explain ([`Edit::replace`]),
//!   - a list icon that shows a state the firmware does not name
//!     ([`crate::ui::ListBuilder::alt`], [`item_alt`]).
//!
//! [`amend`] starts from the default description of the plugin's top view
//! or modal, which [`Edit::get`] reads, and commits the amendments. They
//! apply each time the view is described, to what it shows then, until the
//! next commit for that view or until it leaves the view stack. A body line
//! is addressed by its index, so a redraw that keeps the layout keeps the
//! amendments. [`set_alt`] sets an alt text alone; [`Committed`] amends a
//! view that is redrawn often only when its amendments change. Pass text
//! already translated ([`crate::i18n::tr_key`]); the firmware words around
//! it follow the UI language.
//!
//! Every call needs the plugin in the foreground of the unlocked badge with
//! one of its own views or modals on top, or the image or Markdown viewer it
//! opened ([`crate::ui::view_image`], [`crate::ui::view_markdown`]);
//! otherwise it returns `Err(Error::NotFound)`. A system view (PIN entry,
//! confirmation, firmware prompt) is never read or amended. Host API level
//! 0.9.3: a plugin that uses this module declares
//! `"host_api_level_min": "0.9.3"`.
//!
//! ```ignore
//! describe::amend(|edit| {
//!     edit.spell_shown(&fingerprint, i18n::tr_key("fingerprint"), 4, describe::Spell::Text)?;
//!     edit.alt(i18n::tr_key("qr_alt"))
//! })?;
//! ```

use crate::{check, cstring, ffi, host_read_str, optional, Error, Result};
use alloc::ffi::CString;
use alloc::string::String;
use alloc::vec::Vec;

/// Longest text [`announce`] takes, in bytes.
pub const ANNOUNCE_MAX: usize = ffi::HOST_UI_ANNOUNCE_MAX as usize;
/// Shortest time between two [`announce`] calls, in milliseconds.
pub const ANNOUNCE_INTERVAL_MS: u32 = ffi::HOST_UI_ANNOUNCE_INTERVAL_MS as u32;

/// Bytes [`Edit::get`] reads at most, with the terminator.
const GET_CAP: usize = ffi::HOST_UI_DESC_TEXT_MAX as usize + 1;
/// Longest text or label one amendment takes, in bytes.
pub const AMEND_TEXT_MAX: usize = ffi::HOST_UI_DESC_AMEND_BYTES as usize - 1;
/// Longest text [`item_alt`] takes, in bytes.
pub const ITEM_ALT_MAX: usize = ffi::HOST_UI_LIST_ALT_MAX as usize;

/// Separator of the words [`words`] joins.
const WORD_SEPARATOR: &str = ", ";

/// \brief A part of a view description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The title.
    Title,
    /// The value: entered text, a slider value.
    Value,
    /// The whole body text.
    Text,
    /// One body line, counted from 0.
    Line(u16),
    /// Alt text of a graphic, read after the body. Amend only.
    Alt,
    /// The footer keys. Read only.
    Keys,
}

impl Part {
    fn raw(self) -> (u8, u16) {
        match self {
            Part::Title => (ffi::UI_DESC_TITLE, 0),
            Part::Value => (ffi::UI_DESC_VALUE, 0),
            Part::Text => (ffi::UI_DESC_TEXT, 0),
            Part::Line(i) => (ffi::UI_DESC_LINE, i),
            Part::Alt => (ffi::UI_DESC_ALT, 0),
            Part::Keys => (ffi::UI_DESC_KEYS, 0),
        }
    }
}

/// \brief How spelled characters are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spell {
    /// Letters with their case: a password, a code, base64.
    Text,
    /// Hex digits without a case word: a fingerprint in hex.
    Hex,
}

/// \brief An open description edit of the plugin's top view or modal,
///        lent to the closure of [`amend`].
#[derive(Debug)]
pub struct Edit {
    lines: u16,
}

/// \brief Start a description edit of the plugin's top view or modal from
///        its default description, dropping an edit not committed.
/// \return The edit; `Err(Error::NotFound)` when the top layer is not the
///         plugin's own, `Err(Error::Busy)` when the screen stays busy.
pub(crate) fn begin() -> Result<Edit> {
    let rc = unsafe { ffi::host_ui_desc_begin() };
    if rc < 0 {
        return Err(Error::from_code(rc));
    }
    Ok(Edit {
        lines: u16::try_from(rc).unwrap_or(u16::MAX),
    })
}

/// \brief Amend the description of the plugin's top view or modal: start
///        from its default description, apply `f` and commit.
/// \return `Err(Error::NotFound)` when the top layer is not the plugin's
///         own, `Err(Error::Busy)` when the screen stays busy, else the
///         first error of `f` or the commit; nothing is committed after an
///         error.
pub fn amend(f: impl FnOnce(&mut Edit) -> Result<()>) -> Result<()> {
    let mut edit = begin()?;
    f(&mut edit)?;
    edit.commit()
}

/// \brief Set the alt text of the plugin's top view or modal, the only
///        amendment of its description.
/// \param text The alt text; `None` restores the default description.
pub fn set_alt(text: Option<&str>) -> Result<()> {
    amend(|edit| edit.alt(text))
}

/// \brief `parts` as one text for speech output, e.g. "favorite, on".
pub fn words<S: AsRef<str>>(parts: &[S]) -> String {
    let mut out = String::new();
    for part in parts {
        if !out.is_empty() {
            out.push_str(WORD_SEPARATOR);
        }
        out.push_str(part.as_ref());
    }
    out
}

/// \brief The amendments last committed for one plugin view, so a view
///        that is redrawn often is amended only when they change.
///
/// Keep one per view, created with the view: a view pushed again starts
/// from its default description.
#[derive(Debug)]
pub struct Committed<K>(Option<K>);

impl<K> Committed<K> {
    /// \brief Nothing committed yet.
    pub const fn new() -> Self {
        Self(None)
    }
}

impl<K> Default for Committed<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: PartialEq> Committed<K> {
    /// \brief Run `commit` for `key` unless `key` was committed last.
    /// \param key Everything the amendments depend on.
    /// \param commit Amends the description for `key`, e.g. with [`amend`].
    /// \return The error of `commit`; `key` counts as committed only after
    ///         it succeeded.
    pub fn commit(&mut self, key: K, commit: impl FnOnce(&K) -> Result<()>) -> Result<()> {
        if self.0.as_ref() == Some(&key) {
            return Ok(());
        }
        commit(&key)?;
        self.0 = Some(key);
        Ok(())
    }
}

impl Committed<Option<String>> {
    /// \brief [`set_alt`] unless `text` was committed last.
    pub fn set_alt(&mut self, text: Option<String>) -> Result<()> {
        self.commit(text, |text| set_alt(text.as_deref()))
    }
}

/// \brief Announce an event without a screen change, e.g. "Game over".
///
/// A no-op while speech output is off.
/// \param text At most [`ANNOUNCE_MAX`] bytes; `'\n'` separates lines.
/// \return `Err(Error::Busy)` within [`ANNOUNCE_INTERVAL_MS`] of the previous
///         announcement, `Err(Error::InvalidArg)` for an empty or too long
///         text, `Err(Error::NotFound)` when the top layer is not the
///         plugin's own.
pub fn announce(text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(Error::InvalidArg);
    }
    let c = cstring_max(text, ANNOUNCE_MAX)?;
    check(unsafe { ffi::host_ui_announce(c.as_ptr()) })
}

/// \brief `text` for the host, refused with `Err(Error::InvalidArg)` when it
///        is longer than `max` bytes.
fn cstring_max(text: &str, max: usize) -> Result<CString> {
    if text.len() > max {
        return Err(Error::InvalidArg);
    }
    cstring(text)
}

/// \brief Set what speech output says for the icon of row `index` of the
///        plugin's current top list, e.g. "unread", in place of the
///        firmware's text for that icon; `""` says nothing for it.
///
/// [`crate::ui::update_list_item`] and [`crate::ui::insert_list_item`] start a
/// row with the firmware's text, so call this after them; a whole list takes
/// its texts from [`crate::ui::ListBuilder::alt`]. Pass text already
/// translated ([`crate::i18n::tr_key`]).
/// \param text At most [`ITEM_ALT_MAX`] bytes.
/// \return `Err(Error::NotFound)` when the plugin's list is not the top view,
///         `Err(Error::InvalidArg)` for a bad index or a too long text.
pub fn item_alt(index: u16, text: &str) -> Result<()> {
    let c = cstring_max(text, ITEM_ALT_MAX)?;
    check(unsafe { ffi::host_ui_set_list_item_alt(index, c.as_ptr()) })
}

impl Edit {
    /// \brief Number of body lines of the default description. The lines of
    ///        drawn text are only known while speech output is on; with it
    ///        off they read as none.
    pub fn lines(&self) -> u16 {
        self.lines
    }

    /// \brief Read a part of the default description.
    /// \param part [`Part::Text`] reads every body line, each ending in `'\n'`.
    /// \return `Ok(None)` when the view has no such part.
    pub fn get(&self, part: Part) -> Result<Option<String>> {
        let (part, index) = part.raw();
        optional(host_read_str(GET_CAP, |buf, cap| unsafe {
            ffi::host_ui_desc_get(part, index, buf, cap as u32)
        }))
    }

    /// \brief Replace a part with `text`.
    pub fn replace(&mut self, part: Part, text: &str) -> Result<()> {
        amend_part(part, ffi::UI_DESC_REPLACE, text, "", 0)
    }

    /// \brief Leave a part out, e.g. a decorative or repeated line.
    pub fn remove(&mut self, part: Part) -> Result<()> {
        amend_part(part, ffi::UI_DESC_DROP, "", "", 0)
    }

    /// \brief Read a part character by character.
    /// \param chars The characters to read, `None` for the part as shown.
    /// \param label Name read before the characters, `""` for none.
    /// \param group Characters per group, each group on its own line; 0 for
    ///        one group.
    pub fn spell(
        &mut self,
        part: Part,
        chars: Option<&str>,
        label: &str,
        group: u8,
        mode: Spell,
    ) -> Result<()> {
        let op = match mode {
            Spell::Text => ffi::UI_DESC_SPELL,
            Spell::Hex => ffi::UI_DESC_SPELL_HEX,
        };
        amend_part(part, op, chars.unwrap_or(""), label, group)
    }

    /// \brief Set the alt text of a graphic the view shows; `None` sets
    ///        none.
    pub fn alt<'a>(&mut self, text: impl Into<Option<&'a str>>) -> Result<()> {
        text.into()
            .map_or(Ok(()), |text| self.replace(Part::Alt, text))
    }

    /// \brief Read `value` character by character where the view shows it,
    ///        also when the view wrapped it over several lines: the first of
    ///        those lines is spelled as `value`, the others are left out.
    /// \return `Ok(false)` when no body line shows the start of `value`,
    ///         e.g. while speech output is off.
    pub fn spell_shown(
        &mut self,
        value: &str,
        label: &str,
        group: u8,
        mode: Spell,
    ) -> Result<bool> {
        let text = self.get(Part::Text)?.unwrap_or_default();
        let lines: Vec<&str> = text.split_terminator('\n').collect();
        let Some((first, rest)) = shown_lines(&lines, value) else {
            return Ok(false);
        };
        self.spell(Part::Line(first), Some(value), label, group, mode)?;
        for line in rest {
            self.remove(Part::Line(line))?;
        }
        Ok(true)
    }

    /// \brief Bind the amendments to the view and end the edit. A commit
    ///        without amendments restores the default description.
    /// \return `Err(Error::NotFound)` when the view left the view stack.
    pub(crate) fn commit(self) -> Result<()> {
        check(unsafe { ffi::host_ui_desc_commit() })
    }
}

/// \brief Sends one amendment; a text or label over [`AMEND_TEXT_MAX`] bytes
///        is refused with `Err(Error::InvalidArg)`.
fn amend_part(part: Part, op: u8, text: &str, label: &str, group: u8) -> Result<()> {
    let (part, index) = part.raw();
    let text = cstring_max(text, AMEND_TEXT_MAX)?;
    let label = cstring_max(label, AMEND_TEXT_MAX)?;
    check(unsafe { ffi::host_ui_desc_amend(part, index, op, text.as_ptr(), label.as_ptr(), group) })
}

/// \brief Lines that show `value`, wrapped or not: the line with its start
///        and the following lines that hold the rest.
/// \return `None` when no line holds the start of `value`.
pub(crate) fn shown_lines(lines: &[&str], value: &str) -> Option<(u16, Vec<u16>)> {
    if value.is_empty() {
        return None;
    }
    for (first, line) in lines.iter().enumerate() {
        let Some(shown) = value_start(line, value) else {
            continue;
        };
        let mut rest = &value[shown..];
        let mut more = Vec::new();
        for (j, next) in lines.iter().enumerate().skip(first + 1) {
            // A wrapped line is shown without the spaces at its ends.
            let next = next.trim();
            let wanted = rest.trim_start();
            if wanted.is_empty() || next.is_empty() || !wanted.starts_with(next) {
                break;
            }
            rest = &wanted[next.len()..];
            more.push(j as u16);
        }
        return Some((first as u16, more));
    }
    None
}

/// Fewest characters of a value a line must show to count as its start.
const MIN_SHOWN: usize = 4;

/// \brief Bytes of `value` that `line` shows from its start to the line's
///        end, if the line shows the start of `value`: all of it, or at
///        least [`MIN_SHOWN`] bytes that the next line continues.
fn value_start(line: &str, value: &str) -> Option<usize> {
    let line = line.trim_end();
    let min = value.len().min(MIN_SHOWN);
    (0..line.len())
        .filter(|&at| line.is_char_boundary(at))
        .map(|at| &line[at..])
        .take_while(|tail| tail.len() >= min)
        .find(|tail| value.starts_with(tail) || tail.starts_with(value))
        .map(|tail| tail.len().min(value.len()))
}
