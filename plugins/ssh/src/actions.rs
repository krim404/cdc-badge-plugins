//! \file
//! \brief Action ids and menu item ids for `plugin_on_action` dispatch.
//!
//! Lists and context menus deliver `user_data` = item id, T9 and password
//! views `user_data` = 1 on confirm and 0 on cancel, confirm dialogs 1 or 0,
//! canvases `user_data` = the ASCII key, view hide/show hooks
//! `user_data` = 0, a finished key signature `user_data` = its
//! `HOST_KEY_STATUS_*` status.

// Profile list (plugin root).
pub const ACT_LIST_SELECT: u32 = 10;
pub const ACT_LIST_MENU: u32 = 11;
pub const ACT_PROFILE_MENU_PICK: u32 = 12;
pub const ACT_DELETE_CONFIRM: u32 = 13;
pub const ACT_LIST_SHOWN: u32 = 14;

// Badge key list and the public key view.
pub const ACT_KEYS_SELECT: u32 = 15;
pub const ACT_KEYVIEW_KEY: u32 = 16;

// Profile list item ids of the "New profile" and "Badge keys" rows; profiles
// use their slot.
pub const ITEM_NEW: u32 = 100;
pub const ITEM_KEYS: u32 = 101;

// Profile context-menu item ids.
pub const PM_EDIT: u32 = 1;
pub const PM_DELETE: u32 = 2;
pub const PM_FORGET: u32 = 3;

// Profile editor: one T9 prompt per field, then the login list.
pub const ACT_EDIT_DONE: u32 = 20;
pub const ACT_LOGIN_PICK: u32 = 21;

// Login list item id of "Password"; badge key `i` of the list is `i + 1`.
pub const LOGIN_PASSWORD: u32 = 0;

/// \brief Login list item ids for `keys` badge keys in display order: the
/// profile's current login `current` first, then the others in id order.
pub fn login_items(keys: usize, current: u32) -> impl Iterator<Item = u32> {
    let last = LOGIN_PASSWORD + keys as u32;
    core::iter::once(current).chain((LOGIN_PASSWORD..=last).filter(move |&id| id != current))
}

// Connection.
pub const ACT_PASSWORD_DONE: u32 = 30;
pub const ACT_HOSTKEY_CONFIRM: u32 = 31;
pub const ACT_SIGN_DONE: u32 = 32;
pub const ACT_LOCKED: u32 = 33;

// Terminal canvas.
pub const ACT_TERM_KEY: u32 = 40;
pub const ACT_TERM_LONG: u32 = 41;
pub const ACT_LINE_DONE: u32 = 42;
pub const ACT_MODCHAR_DONE: u32 = 43;
pub const ACT_TERM_MENU_PICK: u32 = 44;
pub const ACT_DISCONNECT_CONFIRM: u32 = 45;
pub const ACT_LINE_RAW_DONE: u32 = 48;

// Terminal canvas hide and show hooks: each pushed terminal canvas takes the
// next of `TERM_HOOK_GENS` generations; its hide hook is `ACT_TERM_HOOK` +
// 2 * generation, its show hook the id above.
pub const ACT_TERM_HOOK: u32 = 1000;
pub const TERM_HOOK_GENS: u32 = 16;

/// \brief Generation after `gen`.
pub fn next_term_gen(gen: u32) -> u32 {
    (gen + 1) % TERM_HOOK_GENS
}

/// \brief Hide and show hook ids of terminal canvas generation `gen`.
pub fn term_hooks(gen: u32) -> (u32, u32) {
    let hide = ACT_TERM_HOOK + 2 * (gen % TERM_HOOK_GENS);
    (hide, hide + 1)
}

/// \brief Generation of a terminal hook action and whether it is the show
/// hook; `None` for any other action.
pub fn term_hook(action: u32) -> Option<(u32, bool)> {
    let off = action
        .checked_sub(ACT_TERM_HOOK)
        .filter(|&o| o < 2 * TERM_HOOK_GENS)?;
    Some((off / 2, off % 2 == 1))
}

// Terminal menu item ids of "Disconnect" and "Line without Enter"; special
// keys use their index, "More keys" `TM_PAGE` + the index its page starts at.
pub const TM_DISCONNECT: u32 = 200;
pub const TM_LINE_RAW: u32 = 201;
pub const TM_PAGE: u32 = 300;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_hooks_round_trip_per_generation() {
        let mut gen = 0;
        for _ in 0..2 * TERM_HOOK_GENS {
            let (hide, show) = term_hooks(gen);
            assert_eq!(term_hook(hide), Some((gen, false)));
            assert_eq!(term_hook(show), Some((gen, true)));
            let next = next_term_gen(gen);
            assert_ne!(term_hook(term_hooks(next).0), Some((gen, false)));
            gen = next;
        }
        assert_eq!(term_hook(ACT_TERM_HOOK - 1), None);
        assert_eq!(term_hook(ACT_TERM_HOOK + 2 * TERM_HOOK_GENS), None);
        assert_eq!(term_hook(ACT_LIST_SHOWN), None);
    }

    #[test]
    fn login_items_put_the_current_login_first() {
        let ids = |keys, current| login_items(keys, current).collect::<alloc::vec::Vec<_>>();
        assert_eq!(ids(0, LOGIN_PASSWORD), [LOGIN_PASSWORD]);
        assert_eq!(ids(3, LOGIN_PASSWORD), [0, 1, 2, 3]);
        assert_eq!(ids(3, 2), [2, 0, 1, 3]);
        assert_eq!(ids(3, 3), [3, 0, 1, 2]);
    }
}
