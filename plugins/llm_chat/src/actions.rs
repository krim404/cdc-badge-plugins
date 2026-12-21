//! \file
//! \brief Action ids and item ids for `plugin_on_action` dispatch.
//!
//! Lists and context menus deliver `user_data` = item id, T9, password,
//! slider and confirm views `user_data` = 1 on confirm and 0 on cancel, the
//! chat canvas `user_data` = the ASCII key.

// Chat list (plugin root).
pub const ACT_LIST_SELECT: u32 = 10;
pub const ACT_LIST_MENU: u32 = 11;
pub const ACT_LIST_MENU_PICK: u32 = 12;
pub const ACT_DELETE_CONFIRM: u32 = 13;

/// Chat list item id of the "New chat" row; chats use their id (from 1).
pub const ITEM_NEW: u32 = 0;

// Chat list context-menu item ids.
pub const LM_DELETE: u32 = 1;
pub const LM_SETTINGS: u32 = 2;

// Chat canvas.
pub const ACT_CHAT_KEY: u32 = 20;
pub const ACT_ASK_DONE: u32 = 21;
pub const ACT_EDIT_DONE: u32 = 22;
pub const ACT_CHAT_MENU_PICK: u32 = 23;
pub const ACT_CLEAR_CONFIRM: u32 = 24;

// Chat context-menu item ids.
pub const CM_SHOW: u32 = 1;
pub const CM_REGENERATE: u32 = 2;
pub const CM_EDIT: u32 = 3;
pub const CM_CLEAR: u32 = 4;

// Settings.
pub const ACT_SETTINGS_SELECT: u32 = 30;
pub const ACT_ENDPOINT_DONE: u32 = 31;
pub const ACT_KEY_DONE: u32 = 32;
pub const ACT_MODEL_PICK: u32 = 33;
pub const ACT_MODEL_DONE: u32 = 34;
pub const ACT_SYSTEM_DONE: u32 = 35;
pub const ACT_MAX_TOKENS_DONE: u32 = 36;
pub const ACT_TEMP_DONE: u32 = 37;
pub const ACT_RESET_CONFIRM: u32 = 38;

// Settings item ids.
pub const SET_ENDPOINT: u32 = 1;
pub const SET_KEY: u32 = 2;
pub const SET_MODEL: u32 = 3;
pub const SET_SYSTEM: u32 = 4;
pub const SET_MAX_TOKENS: u32 = 5;
pub const SET_TEMP: u32 = 6;
pub const SET_RESET: u32 = 7;

/// Model list item id of "Manual entry"; models use their list index.
pub const ITEM_MODEL_MANUAL: u32 = u32::MAX;
