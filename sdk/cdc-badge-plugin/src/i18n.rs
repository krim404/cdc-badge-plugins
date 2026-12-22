//! \file
//! \brief Translation lookup for plugin-declared and core i18n strings.
//!
//! Strings declared in the manifest's `i18n` block are registered
//! automatically by the host at plugin load and can be looked up here by
//! their key. The host writes the resolved string into a caller-provided
//! buffer; the returned `&'static str` is owned by the plugin runtime and
//! valid for the lifetime of the plugin instance. Each known (table, key)
//! pair is resolved once per plugin instance and cached, so a language change
//! while the plugin is loaded is not reflected until it is reloaded. Unknown
//! keys are not cached.

use crate::{ffi, PluginCell};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::ffi::CString;
use alloc::string::String;
use alloc::vec;
use core::ffi::{c_char, c_int};

/// \brief Languages the host can report back as the current selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    En,
    De,
    Other(u8),
}

/// \brief Read the currently active UI language.
/// \return The host's current language, wrapped as a [`Language`] variant.
pub fn current_language() -> Language {
    let lang = unsafe { ffi::host_i18n_current_language() };
    match c_int::from(lang) {
        ffi::HOST_LANG_EN => Language::En,
        ffi::HOST_LANG_DE => Language::De,
        _ => Language::Other(lang),
    }
}

/// First buffer size for a lookup; doubled while the host fills it.
const SCRATCH_CAP: usize = 128;
/// Largest buffer a lookup grows to; longer texts are cut there.
const TEXT_CAP: usize = 4096;

type HostFn = unsafe extern "C" fn(*const c_char, *mut c_char, u32) -> c_int;

/// The host string tables, each with its own cache.
#[derive(Clone, Copy)]
enum Table {
    Key,
    Meta,
    Core,
}

impl Table {
    fn host_fn(self) -> HostFn {
        match self {
            Table::Key => ffi::host_i18n_tr_key,
            Table::Meta => ffi::host_i18n_tr_meta,
            Table::Core => ffi::host_i18n_tr_core,
        }
    }
}

/// Resolved strings per table, indexed by `Table as usize`.
static CACHE: PluginCell<[BTreeMap<String, &'static str>; 3]> =
    PluginCell::new([BTreeMap::new(), BTreeMap::new(), BTreeMap::new()]);

fn lookup(table: Table, key: &str) -> &'static str {
    if let Some(&s) = CACHE.borrow()[table as usize].get(key) {
        return s;
    }
    let s = resolve(table.host_fn(), key);
    if !s.is_empty() {
        CACHE.borrow_mut()[table as usize].insert(String::from(key), s);
    }
    s
}

/// The host's text for `key`, `""` when the host has none.
fn resolve(host_fn: HostFn, key: &str) -> &'static str {
    let Ok(k) = CString::new(key) else {
        return "";
    };
    let mut cap = SCRATCH_CAP;
    loop {
        let mut buf = vec![0u8; cap];
        let n = unsafe { host_fn(k.as_ptr(), buf.as_mut_ptr().cast(), cap as u32) };
        if n <= 0 {
            return "";
        }
        let n = (n as usize).min(cap - 1);
        if n == cap - 1 && cap < TEXT_CAP {
            cap *= 2;
            continue;
        }
        buf.truncate(n);
        let owned = String::from_utf8_lossy(&buf).into_owned();
        return Box::leak(owned.into_boxed_str());
    }
}

/// \brief Look up a string from the plugin's i18n table.
/// \param key Manifest-declared key (e.g. `"save"`).
/// \return The localized string, or `""` if the key is unknown.
pub fn tr_key(key: &str) -> &'static str {
    lookup(Table::Key, key)
}

/// \brief Look up a manifest metadata field (e.g. `name`, `description`).
/// \param field Metadata field name from `i18n.meta.*`.
/// \return The localized string, or `""` if the field is unknown.
pub fn tr_meta(field: &str) -> &'static str {
    lookup(Table::Meta, field)
}

/// \brief Look up a core OS i18n string by its host key.
/// \param key Core string key.
/// \return The localized string, or `""` if the key is unknown.
pub fn tr_core(key: &str) -> &'static str {
    lookup(Table::Core, key)
}

/// \brief A translated template with each `{name}` replaced in one pass by
///        its value from `args`, e.g. `fill("Speed {n} of {max}", ..)`.
///        Substituted values are never expanded again; an unknown `{name}`
///        stays.
pub fn fill(tpl: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open + 1..];
        let hit = tail.find('}').and_then(|close| {
            args.iter()
                .find(|(name, _)| *name == &tail[..close])
                .map(|(_, value)| (close, *value))
        });
        match hit {
            Some((close, value)) => {
                out.push_str(value);
                rest = &tail[close + 1..];
            }
            None => {
                out.push('{');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}
