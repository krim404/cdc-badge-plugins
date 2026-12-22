//! \file
//! \brief Mini Messenger: the simplest possible exercise of the badge-to-badge
//!        message API. Sends a short text to a nearby badge and shows received
//!        texts. The plugin need not run in the background: because its manifest
//!        declares `message_types: ["text/plain"]`, the firmware auto-starts it
//!        when the user accepts an incoming text/plain transfer, then delivers
//!        the payload to the `ACT_RECEIVED` handler below. When the handler
//!        cannot be registered, the inbox says that receiving is unavailable.
//!
//!        The inbox lives in the plugin's NVS namespace, so it survives the
//!        plugin's unload and a reboot. Each message keeps its sender as the
//!        firmware named it (`msg::sender`) and shows as "Name: text"; the
//!        reading view marks a known (paired) badge. It keeps the newest
//!        `INBOX_MAX` messages within `INBOX_BLOB_MAX` stored bytes and drops
//!        the oldest beyond either limit. A received message is unread until
//!        it is opened with Y; the inbox lists unread messages first, each
//!        group newest first, and the plugin's count bubble shows the unread
//!        messages. Key 3 in the inbox opens a menu that deletes the selected
//!        message, marks it read or unread, marks all read or clears the
//!        inbox; deleting and clearing ask first.
//!
//!        After a send the tick polls its outcome and shows it as a toast:
//!        delivered, declined, not installed there, out of range or no
//!        answer, or failed. A send the user cancels shows nothing.

#![no_std]
extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use cdc_badge_plugin::msg::{SendFailure, SendStatus};
use cdc_badge_plugin::{i18n, log, msg, nvs, plugin_main, ui, Error, PluginCell, Result};

plugin_main!();

const TAG: &str = "msgr";

// Action ids routed back through plugin_on_action.
const ACT_MENU: u32 = 1; // main menu select
const ACT_COMPOSE: u32 = 2; // T9 compose confirmed/cancelled
const ACT_RECEIVED: u32 = 3; // inbound text/plain delivered
const ACT_READ: u32 = 4; // inbox item selected
const ACT_CONTEXT: u32 = 5; // menu key on an inbox item
const ACT_DELETE: u32 = 6; // delete confirmation answered
const ACT_CLEAR: u32 = 7; // clear-inbox confirmation answered
const ACT_CONTEXT_PICK: u32 = 8; // inbox context menu entry selected

// Main-menu item ids (echoed back as user_data).
const ITEM_SEND: u32 = 0;
const ITEM_INBOX: u32 = 1;

// Inbox context menu item ids (echoed back as user_data).
const CTX_DELETE: u32 = 0;
const CTX_TOGGLE_READ: u32 = 1;
const CTX_ALL_READ: u32 = 2;
const CTX_CLEAR: u32 = 3;

const MAX_TEXT: u16 = 200;
/// Oldest messages are dropped beyond this many.
const INBOX_MAX: usize = 16;
/// Longest text `msg::consume_text` yields: every payload byte decoded as U+FFFD.
const MESSAGE_MAX: usize = 3 * msg::PAYLOAD_MAX;
/// Longest stored sender name in bytes.
const SENDER_MAX: usize = msg::SENDER_NAME_MAX - 1;
/// Bytes in front of each stored message: its flags, the sender name length,
/// then after the name the text length, little-endian.
const MESSAGE_HEADER: usize = 4;
/// Flag bit of a stored message: the sender is a known (paired) badge.
const FLAG_KNOWN: u8 = 0x01;
/// Flag bit of a stored message: the message was opened.
const FLAG_READ: u8 = 0x02;
/// Stored inbox size in bytes; oldest messages are dropped beyond it. Holds one
/// message of `MESSAGE_MAX` bytes from a sender with the longest name.
const INBOX_BLOB_MAX: usize = 1 + MESSAGE_HEADER + SENDER_MAX + MESSAGE_MAX;
/// NVS key of the stored inbox.
const NVS_INBOX: &str = "inbox";
/// First byte of the stored inbox: the layout of the messages that follow.
const INBOX_FORMAT: u8 = 2;
const TOAST_MS: u16 = 1500;

/// One received message.
#[derive(Clone, Debug, PartialEq)]
struct Message {
    /// Sender name as the firmware gave it, at most `SENDER_MAX` bytes; empty
    /// when the firmware named none.
    sender: String,
    /// The sender is a known (paired) badge.
    known: bool,
    /// The message was opened.
    read: bool,
    text: String,
}

impl Message {
    /// Sender as shown: its name, or "?" when it has none.
    fn sender_name(&self) -> &str {
        if self.sender.is_empty() {
            "?"
        } else {
            &self.sender
        }
    }

    /// Row of the message in the inbox list: "Name: text".
    fn label(&self) -> String {
        format!("{}: {}", self.sender_name(), self.text)
    }

    /// Title of the reading view: the sender, marked when it is a known badge.
    fn title(&self) -> String {
        if self.known {
            format!("{} ({})", self.sender_name(), i18n::tr_key("paired"))
        } else {
            String::from(self.sender_name())
        }
    }
}

/// \brief \p name cut to at most `SENDER_MAX` bytes on a character boundary.
fn bounded_sender(name: &str) -> String {
    let mut end = name.len().min(SENDER_MAX);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    String::from(&name[..end])
}

static INBOX: PluginCell<Vec<Message>> = PluginCell::new(Vec::new());
/// The stored inbox was read; until then nothing is written, so a failed read
/// never overwrites the stored messages.
static LOADED: PluginCell<bool> = PluginCell::new(false);
/// Message the inbox context menu and the delete confirmation act on.
static SELECTED: PluginCell<Option<Message>> = PluginCell::new(None);
/// The text/plain handler is registered, so received texts reach the inbox.
static RECEIVING: PluginCell<bool> = PluginCell::new(false);
/// A send was started and its outcome is not shown yet.
static SENDING: PluginCell<bool> = PluginCell::new(false);

/// \brief i18n key and icon of the toast for a finished send; `None` while
///        it runs, after a cancel by the user and when no send is recorded.
fn send_toast(status: SendStatus) -> Option<(&'static str, u8)> {
    let failed = |key| Some((key, ui::UI_ICON_ERROR));
    match status {
        SendStatus::Idle | SendStatus::Pending => None,
        SendStatus::Delivered => Some(("sent", ui::UI_ICON_SUCCESS)),
        SendStatus::Failed(f) => match f {
            SendFailure::Cancelled => None,
            SendFailure::Declined => failed("send_declined"),
            SendFailure::NoHandler => failed("send_not_installed"),
            SendFailure::Timeout | SendFailure::Disconnected => failed("send_unreachable"),
            _ => failed("send_failed"),
        },
    }
}

/// \brief Shows the outcome of the started send once it is known.
fn poll_send() -> Result<()> {
    if !SENDING.get() {
        return Ok(());
    }
    let status = msg::send_status();
    if status == Ok(SendStatus::Pending) {
        return Ok(());
    }
    SENDING.set(false);
    if let Some((key, icon)) = send_toast(status?) {
        ui::push_toast(i18n::tr_key(key), icon, TOAST_MS)?;
    }
    Ok(())
}

/// \brief Stored size of \p inbox in bytes.
fn encoded_len(inbox: &[Message]) -> usize {
    1 + inbox
        .iter()
        .map(|m| MESSAGE_HEADER + m.sender.len() + m.text.len())
        .sum::<usize>()
}

/// \brief Stored form of \p inbox, oldest first: `INBOX_FORMAT`, then per
///        message its flags (`FLAG_KNOWN`, `FLAG_READ`), the sender name
///        length (8 bit) and UTF-8 name, the text length (16 bit,
///        little-endian) and UTF-8 text.
fn encode(inbox: &[Message]) -> Vec<u8> {
    let mut out = Vec::with_capacity(encoded_len(inbox));
    out.push(INBOX_FORMAT);
    for m in inbox {
        let mut flags = 0;
        if m.known {
            flags |= FLAG_KNOWN;
        }
        if m.read {
            flags |= FLAG_READ;
        }
        out.push(flags);
        out.push(m.sender.len() as u8);
        out.extend_from_slice(m.sender.as_bytes());
        out.extend_from_slice(&(m.text.len() as u16).to_le_bytes());
        out.extend_from_slice(m.text.as_bytes());
    }
    out
}

/// \brief Messages of a stored inbox, or `None` for a blob of another format,
///        unknown flags, a sender name longer than `SENDER_MAX`, a cut message
///        or text that is not UTF-8.
fn decode(blob: &[u8]) -> Option<Vec<Message>> {
    let (&format, mut rest) = blob.split_first()?;
    if format != INBOX_FORMAT {
        return None;
    }
    let mut out = Vec::new();
    while !rest.is_empty() {
        let flags = *rest.first()?;
        let name_len = *rest.get(1)? as usize;
        if flags & !(FLAG_KNOWN | FLAG_READ) != 0 || name_len > SENDER_MAX {
            return None;
        }
        let name = rest.get(2..2 + name_len)?;
        let at = 2 + name_len;
        let len = u16::from_le_bytes([*rest.get(at)?, *rest.get(at + 1)?]) as usize;
        let text = rest.get(at + 2..at + 2 + len)?;
        out.push(Message {
            sender: String::from_utf8(name.to_vec()).ok()?,
            known: flags & FLAG_KNOWN != 0,
            read: flags & FLAG_READ != 0,
            text: String::from_utf8(text.to_vec()).ok()?,
        });
        rest = &rest[at + 2 + len..];
    }
    Some(out)
}

/// \brief Appends \p m and drops the oldest messages beyond `INBOX_MAX` or
///        `INBOX_BLOB_MAX`; \p m itself always stays.
fn push_bounded(inbox: &mut Vec<Message>, m: Message) {
    inbox.push(m);
    while inbox.len() > INBOX_MAX || encoded_len(inbox) > INBOX_BLOB_MAX {
        inbox.remove(0);
    }
}

/// \brief Reads the stored inbox once; messages received before the read
///        follow the stored ones.
/// \return `true` once the stored inbox is read.
fn ensure_loaded() -> bool {
    if LOADED.get() {
        return true;
    }
    let stored = match nvs::get_blob(NVS_INBOX, INBOX_BLOB_MAX) {
        Ok(Some(blob)) => match decode(&blob) {
            Some(stored) => stored,
            None => {
                log::warn(TAG, "stored inbox unreadable, kept until cleared");
                return false;
            }
        },
        Ok(None) => Vec::new(),
        Err(e) => {
            log::warn(TAG, &format!("inbox not read: {:?}", e));
            return false;
        }
    };
    let mut inbox = INBOX.borrow_mut();
    let unsaved = core::mem::replace(&mut *inbox, stored);
    for m in unsaved {
        push_bounded(&mut inbox, m);
    }
    LOADED.set(true);
    true
}

/// \brief Number of unread messages in \p inbox.
fn unread_count(inbox: &[Message]) -> u16 {
    inbox.iter().filter(|m| !m.read).count() as u16
}

/// \brief Shows the unread messages in the plugin's count bubble.
fn show_unread_count() {
    log::if_err(TAG, ui::set_count(unread_count(&INBOX.borrow())));
}

/// \brief Applies \p change to the inbox, stores the result and updates the
///        count bubble.
/// \return `true` when the changed inbox is stored.
fn update_inbox(change: impl FnOnce(&mut Vec<Message>)) -> bool {
    let loaded = ensure_loaded();
    change(&mut INBOX.borrow_mut());
    show_unread_count();
    if !loaded {
        return false;
    }
    match nvs::set_blob(NVS_INBOX, &encode(&INBOX.borrow())) {
        Ok(()) => true,
        Err(e) => {
            log::warn(TAG, &format!("inbox not stored: {:?}", e));
            false
        }
    }
}

/// \brief Changes the first message equal to \p m, found by content: a
///        message received meanwhile may have moved it.
/// \return `true` when the changed inbox is stored.
fn update_message(m: &Message, change: impl FnOnce(&mut Vec<Message>, usize)) -> bool {
    update_inbox(|inbox| {
        if let Some(pos) = inbox.iter().position(|x| x == m) {
            change(inbox, pos);
        }
    })
}

/// \brief Deletes every message, stored ones included.
fn clear_inbox() -> Result<()> {
    INBOX.borrow_mut().clear();
    show_unread_count();
    match nvs::erase(NVS_INBOX) {
        Ok(()) | Err(Error::NotFound) => {
            LOADED.set(true);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// \brief Inbox positions in list order: unread messages first, each group
///        newest first.
fn list_order(inbox: &[Message]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..inbox.len()).rev().collect();
    order.sort_by_key(|&i| inbox[i].read);
    order
}

fn show_menu() -> Result<()> {
    ui::ListBuilder::new(i18n::tr_meta("name"))
        .on_select(ACT_MENU)
        .item(i18n::tr_key("menu_send"), ITEM_SEND, ui::UI_ICON_PLAY)
        .item(i18n::tr_key("menu_inbox"), ITEM_INBOX, ui::UI_ICON_NOTES)
        .push()
}

/// \brief Shows the inbox list on top of the menu, or in place of the inbox
///        list on top when \p replace.
fn show_inbox(replace: bool) -> Result<()> {
    ensure_loaded();
    let mut b = ui::ListBuilder::new(i18n::tr_key("menu_inbox"))
        .on_select(ACT_READ)
        .on_menu(ACT_CONTEXT);
    {
        let inbox = INBOX.borrow();
        for i in list_order(&inbox) {
            let m = &inbox[i];
            // Filled box for unread, empty circle for read: tellable apart on e-paper.
            b = if m.read {
                b.item(m.label(), i as u32, ui::UI_ICON_CIRCLE)
            } else {
                b.item(m.label(), i as u32, ui::UI_ICON_INVERSE_BULLET)
                    .alt(i18n::tr_key("a11y_unread"))
            };
        }
    }
    if replace {
        b.replace()?;
    } else {
        b.push()?;
    }
    ui::set_footer(i18n::tr_key("hint_inbox"))?;
    ui::set_list_empty(if RECEIVING.get() {
        i18n::tr_key("empty_inbox")
    } else {
        i18n::tr_key("receive_off")
    })
}

/// \brief Message at inbox position \p index.
fn message_at(index: u32) -> Option<Message> {
    INBOX.borrow().get(index as usize).cloned()
}

/// \brief Shows the inbox context menu for \p m.
fn show_context_menu(m: &Message) -> Result<()> {
    let toggle = if m.read {
        "ctx_mark_unread"
    } else {
        "ctx_mark_read"
    };
    ui::ContextMenuBuilder::new(m.sender_name())
        .on_select(ACT_CONTEXT_PICK)
        .item(i18n::tr_key("ctx_delete"), CTX_DELETE, ui::UI_ICON_REMOVE)
        .item(i18n::tr_key(toggle), CTX_TOGGLE_READ, ui::UI_ICON_BULLET)
        .item(
            i18n::tr_key("ctx_all_read"),
            CTX_ALL_READ,
            ui::UI_ICON_SUCCESS,
        )
        .item(i18n::tr_key("menu_clear"), CTX_CLEAR, ui::UI_ICON_ALERT)
        .push()
}

/// \brief Shows the inbox again and reports a change that was not stored.
fn show_changed_inbox(stored: bool) -> Result<()> {
    show_inbox(true)?;
    if !stored {
        ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, TOAST_MS)?;
    }
    Ok(())
}

/// \brief Runs inbox context menu entry \p item on the selected message.
fn on_context_pick(item: u32) -> Result<()> {
    let Some(m) = SELECTED.borrow().clone() else {
        return Ok(());
    };
    match item {
        CTX_DELETE => {
            ui::push_confirm(
                i18n::tr_key("delete_confirm"),
                ui::UI_ICON_ALERT,
                ACT_DELETE,
            )?;
        }
        CTX_TOGGLE_READ => {
            let stored = update_message(&m, |inbox, pos| inbox[pos].read = !m.read);
            show_changed_inbox(stored)?;
        }
        CTX_ALL_READ => {
            let stored = update_inbox(|inbox| inbox.iter_mut().for_each(|x| x.read = true));
            show_changed_inbox(stored)?;
        }
        CTX_CLEAR => {
            ui::push_confirm(i18n::tr_key("clear_confirm"), ui::UI_ICON_ALERT, ACT_CLEAR)?;
        }
        _ => {}
    }
    Ok(())
}

fn on_action(action_id: u32, user_data: u32) -> Result<()> {
    match action_id {
        ACT_MENU => match user_data {
            ITEM_SEND => {
                ui::push_t9_input(i18n::tr_key("compose"), None, MAX_TEXT, ACT_COMPOSE)?;
            }
            ITEM_INBOX => show_inbox(false)?,
            _ => {}
        },
        ACT_COMPOSE
            // user_data == 1 on confirm, 0 on cancel (the view popped itself).
            if user_data == 1 => {
                if let Some(text) = ui::consume_input_text(MAX_TEXT as usize)? {
                    // Remember the pairing for this session so a back-and-forth
                    // chat with the same badge only confirms the code once.
                    match msg::send_text_interactive_with(&text, msg::FLAG_PERSIST) {
                        Ok(()) => SENDING.set(true),
                        Err(e) => {
                            log::warn(TAG, &format!("send failed: {:?}", e));
                            ui::push_toast(
                                i18n::tr_key("send_failed"),
                                ui::UI_ICON_ERROR,
                                TOAST_MS,
                            )?;
                        }
                    }
                }
            }
        ACT_RECEIVED => {
            let (_mime, text) = msg::consume_text(msg::PAYLOAD_MAX)?;
            let from = msg::sender().unwrap_or_else(|e| {
                log::warn(TAG, &format!("sender unknown: {:?}", e));
                msg::Sender {
                    name: String::new(),
                    addr: [0; 6],
                    addr_type: 0,
                    known: false,
                }
            });
            let m = Message {
                sender: bounded_sender(&from.name),
                known: from.known,
                read: false,
                text,
            };
            let shown = format!("{}\n\n{}", m.title(), m.text);
            let stored = update_inbox(|inbox| push_bounded(inbox, m));
            ui::push_info(i18n::tr_key("received"), &shown)?;
            if !stored {
                ui::push_toast(i18n::tr_key("save_failed"), ui::UI_ICON_ERROR, TOAST_MS)?;
            }
        }
        ACT_READ => {
            if let Some(m) = message_at(user_data) {
                if !m.read {
                    let stored = update_message(&m, |inbox, pos| inbox[pos].read = true);
                    show_changed_inbox(stored)?;
                }
                ui::push_info(m.title(), &m.text)?;
            }
        }
        ACT_CONTEXT => {
            let selected = message_at(user_data);
            if let Some(m) = &selected {
                show_context_menu(m)?;
            }
            *SELECTED.borrow_mut() = selected;
        }
        ACT_CONTEXT_PICK => on_context_pick(user_data)?,
        ACT_DELETE => {
            let selected = SELECTED.borrow_mut().take();
            if let (1, Some(m)) = (user_data, selected) {
                let stored = update_message(&m, |inbox, pos| {
                    inbox.remove(pos);
                });
                show_changed_inbox(stored)?;
            }
        }
        ACT_CLEAR if user_data == 1 => {
            clear_inbox()?;
            show_inbox(true)?;
            ui::push_toast(i18n::tr_key("cleared"), ui::UI_ICON_SUCCESS, TOAST_MS)?;
        }
        _ => {}
    }
    Ok(())
}

#[no_mangle]
pub extern "C" fn plugin_init() -> i32 {
    ensure_loaded();
    show_unread_count();
    // Register so incoming text/plain offers are not auto-declined.
    let registered = msg::register_handler("text/plain", ACT_RECEIVED);
    RECEIVING.set(registered.is_ok());
    log::if_err(TAG, registered);
    log::info(TAG, "init");
    0
}

#[no_mangle]
pub extern "C" fn plugin_deinit() -> i32 {
    log::if_err(TAG, msg::unregister_handler("text/plain"));
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_enter() -> i32 {
    log::if_err(TAG, show_menu());
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_exit() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_tick(_uptime_ms: u64) -> i32 {
    log::if_err(TAG, poll_send());
    0
}

#[no_mangle]
pub extern "C" fn plugin_on_action(action_id: u32, _idx: u32, user_data: u32) -> i32 {
    log::if_err(TAG, on_action(action_id, user_data));
    0
}

// Host tests of the stored inbox format and its limits (pure functions only).
#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn text(t: &str) -> Message {
        Message {
            sender: String::new(),
            known: false,
            read: false,
            text: t.into(),
        }
    }

    fn from(sender: &str, known: bool, t: &str) -> Message {
        Message {
            sender: sender.into(),
            known,
            read: false,
            text: t.into(),
        }
    }

    fn read(mut m: Message) -> Message {
        m.read = true;
        m
    }

    #[test]
    fn stored_inbox_reads_back() {
        let inbox = vec![
            from("QA-A", true, "Hallo B, Grüße von A! Äöü ß"),
            read(from("Jürgen", false, "")),
            read(from("Kim", true, "gelesen")),
            text("x"),
        ];
        let blob = encode(&inbox);
        assert_eq!(blob.len(), encoded_len(&inbox));
        assert_eq!(decode(&blob), Some(inbox));
        assert_eq!(decode(&encode(&[])), Some(Vec::new()));
    }

    #[test]
    fn damaged_inbox_is_refused() {
        let blob = encode(&[from("A", false, "abc")]);
        assert_eq!(decode(&[]), None);
        assert_eq!(decode(&blob[..blob.len() - 1]), None);
        assert_eq!(decode(&blob[..2]), None);
        let mut other = blob.clone();
        other[0] = INBOX_FORMAT + 1;
        assert_eq!(decode(&other), None);
        let mut flags = blob.clone();
        flags[1] = 0x04;
        assert_eq!(decode(&flags), None);
        let mut long_name = blob.clone();
        long_name[2] = (SENDER_MAX + 1) as u8;
        assert_eq!(decode(&long_name), None);
        let mut not_utf8 = blob;
        not_utf8[6] = 0xFF;
        assert_eq!(decode(&not_utf8), None);
    }

    #[test]
    fn read_flag_is_stored() {
        let blob = encode(&[read(text("a")), text("b")]);
        assert_eq!(blob[1], FLAG_READ);
        let back = decode(&blob).unwrap();
        assert!(back[0].read);
        assert!(!back[1].read);
    }

    #[test]
    fn unread_messages_list_first_then_newest_first() {
        let inbox = vec![
            text("0"),
            read(text("1")),
            text("2"),
            read(text("3")),
            text("4"),
        ];
        assert_eq!(list_order(&inbox), vec![4, 2, 0, 3, 1]);
        assert_eq!(list_order(&[]), Vec::<usize>::new());
    }

    #[test]
    fn unread_count_skips_read_messages() {
        assert_eq!(unread_count(&[]), 0);
        assert_eq!(unread_count(&[text("a"), read(text("b")), text("c")]), 2);
        assert_eq!(unread_count(&[read(text("a"))]), 0);
    }

    #[test]
    fn send_outcome_toasts() {
        assert_eq!(send_toast(SendStatus::Pending), None);
        assert_eq!(send_toast(SendStatus::Idle), None);
        assert_eq!(
            send_toast(SendStatus::Delivered),
            Some(("sent", ui::UI_ICON_SUCCESS))
        );
        let key = |f| send_toast(SendStatus::Failed(f)).map(|(k, _)| k);
        assert_eq!(key(SendFailure::Cancelled), None);
        assert_eq!(key(SendFailure::Declined), Some("send_declined"));
        assert_eq!(key(SendFailure::NoHandler), Some("send_not_installed"));
        assert_eq!(key(SendFailure::Timeout), Some("send_unreachable"));
        assert_eq!(key(SendFailure::Disconnected), Some("send_unreachable"));
        assert_eq!(key(SendFailure::Other(7)), Some("send_failed"));
    }

    #[test]
    fn row_names_the_sender() {
        assert_eq!(from("QA-A", false, "Hi").label(), "QA-A: Hi");
        assert_eq!(text("Hi").label(), "?: Hi");
    }

    #[test]
    fn sender_is_cut_on_a_character_boundary() {
        let name = "ä".repeat(SENDER_MAX);
        let cut = bounded_sender(&name);
        assert!(cut.len() <= SENDER_MAX);
        assert!(cut.chars().all(|c| c == 'ä'));
        assert_eq!(bounded_sender("QA-A"), "QA-A");
    }

    #[test]
    fn oldest_messages_drop_beyond_the_count() {
        let mut inbox = Vec::new();
        for i in 0..INBOX_MAX + 3 {
            push_bounded(&mut inbox, text(&format!("{}", i)));
        }
        assert_eq!(inbox.len(), INBOX_MAX);
        assert_eq!(inbox[0].text, "3");
        assert_eq!(inbox[INBOX_MAX - 1].text, format!("{}", INBOX_MAX + 2));
    }

    #[test]
    fn oldest_messages_drop_beyond_the_size() {
        let mut inbox = vec![text("old"), text("older")];
        let largest = "\u{FFFD}".repeat(msg::PAYLOAD_MAX);
        assert_eq!(largest.len(), MESSAGE_MAX);
        let longest_sender = "s".repeat(SENDER_MAX);
        push_bounded(&mut inbox, from(&longest_sender, true, &largest));
        assert_eq!(inbox, vec![from(&longest_sender, true, &largest)]);
        assert_eq!(encoded_len(&inbox), INBOX_BLOB_MAX);
        push_bounded(&mut inbox, text("new"));
        assert_eq!(inbox, vec![text("new")]);
    }
}
