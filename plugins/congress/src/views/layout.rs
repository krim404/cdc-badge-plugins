//! \file
//! \brief Pixel coordinates shared by the widgets and views.

use crate::gfx::text::Font;
use crate::gfx::{SCREEN_H, SCREEN_W};

// Header bar.
pub const HEADER_H: i16 = 11;
pub const HEADER_LEFT_X: i16 = 3;
pub const HEADER_TEXT_Y: i16 = 2;
/// Space between the title, the clock and the battery or right text.
pub const HEADER_GAP: i16 = 6;
pub const HEADER_RIGHT_X: i16 = 293;
pub const HEADER_RIGHT_MAX_W: i16 = 60;
pub const BATTERY_X: i16 = 262;
pub const BATTERY_Y: i16 = 2;
pub const BATTERY_W: i16 = 14;
pub const BATTERY_H: i16 = 6;
pub const BATTERY_NUB_X: i16 = 276;
pub const BATTERY_NUB_Y: i16 = 4;
pub const BATTERY_NUB_W: i16 = 2;
pub const BATTERY_NUB_H: i16 = 3;
pub const BATTERY_FILL_X: i16 = 264;
pub const BATTERY_FILL_Y: i16 = 4;
pub const BATTERY_FILL_H: i16 = 2;
pub const BATTERY_FILL_MAX_W: i16 = 11;
pub const BATTERY_DIGITS_X: i16 = 279;
pub const BATTERY_DIGITS_Y: i16 = 2;
pub const PERCENT_MAX: u8 = 100;

// Timeline bar.
pub const TL_LABEL_Y: i16 = 12;
pub const TL_LABEL_EVERY_H: i64 = 6;
pub const TL_BLOCK_Y: i16 = 18;
pub const TL_BLOCK_H: i16 = 6;
pub const TL_LANE_H: i16 = 3;
pub const TL_MIN_BLOCK_W: i16 = 2;
pub const TL_BASE_Y: i16 = 24;
pub const TL_TICK_Y: i16 = 25;
pub const TL_TICK_H: i16 = 1;
pub const TL_LABEL_TICK_H: i16 = 3;
pub const TL_MAX_X: i16 = 295;
pub const TL_NOW_Y: i16 = 17;
pub const TL_NOW_H: i16 = 11;
pub const TL_NOW_HALF_W: i16 = 3;
pub const TL_NOW_TRIANGLE_H: i16 = 4;

// Footer bar.
pub const FOOTER_Y: i16 = 115;
pub const FOOTER_H: i16 = 13;
pub const FOOTER_TEXT_X: i16 = 3;
pub const FOOTER_TEXT_Y: i16 = 117;
pub const FOOTER_TEXT_MAX_W: i16 = 290;
pub const FOOTER_RIGHT_X: i16 = SCREEN_W - FOOTER_TEXT_X;

// Scrollbar.
pub const SCROLLBAR_X: i16 = 294;
pub const SCROLLBAR_W: i16 = 2;
pub const SCROLLBAR_MIN_H: i16 = 6;

// Row symbols.
pub const SYMBOL_GAP: i16 = 1;
pub const SYMBOL_STAR_W: i16 = 6;
pub const SYMBOL_BELL_Y: i16 = 1;
pub const SYMBOL_BADGE_W: i16 = 7;
pub const SYMBOL_BADGE_H: i16 = 9;
pub const SYMBOL_BADGE_TEXT_DX: i16 = 1;
pub const SYMBOL_BADGE_TEXT_DY: i16 = 1;
pub const SYMBOL_BADGE_MAX_DIGIT: u8 = 9;

// Icons.
pub const BELL_SIZE: i16 = 7;

// Text metrics.
pub const SMALL_H: i16 = Font::Small.cell_height();
pub const SMALL_PITCH: i16 = SMALL_H + 1;
pub const BOLD9_H: i16 = Font::Bold9.cell_height();
/// Bold9 line pitch: a line's tallest glyph starts on the last descender row of the line above.
pub const BOLD9_PITCH: i16 = BOLD9_H - 1;
/// Cap height of FreeMonoBold 9 pt.
const BOLD9_CAP_H: i16 = 11;
/// Rows from the top of a Bold9 cell to the top of its capitals.
pub const BOLD9_CAP_DY: i16 = Font::Bold9.ascent() - BOLD9_CAP_H;

// Body zones and columns.
pub const BODY_Y: i16 = 29;
pub const BODY_H: i16 = SCREEN_H - BODY_Y;
pub const COL_X: i16 = 1;
pub const COL_GAP: i16 = 5;
pub const COL_W: i16 = MAIN_X - COL_X - COL_GAP;
pub const MAIN_X: i16 = 48;
/// Right edge of list text and symbols, left of the scrollbar.
pub const LIST_RIGHT: i16 = SCROLLBAR_X - 3;
/// Width of a filled selection; leaves the scrollbar column free.
pub const SEL_W: i16 = SCROLLBAR_X - 1;
pub const TEXT_GAP: i16 = 4;
pub const MARGIN_X: i16 = 4;
pub const TEXT_W: i16 = SCREEN_W - 2 * MARGIN_X;

// Event rows of the schedule and My plan: time and room left, two title lines from `MAIN_X`.
pub const ROW_TITLE_LINES: usize = 2;
pub const ROW_LINE1_DY: i16 = 2;
pub const ROW_LINE2_DY: i16 = ROW_LINE1_DY + SMALL_PITCH;
pub const ROW_H: i16 = ROW_LINE2_DY + SMALL_PITCH + 1;
pub const ROW_RULE_DY: i16 = ROW_H - 1;
/// Box behind the start time of a running event.
pub const ROW_TIME_BOX_DY: i16 = ROW_LINE1_DY - 1;
pub const ROW_TIME_BOX_W: i16 = COL_X + HHMM_CHARS * Font::Small.advance() + 1;
pub const ROW_TIME_BOX_H: i16 = SMALL_H + 2;
pub const DAY_ROWS: usize = ((FOOTER_Y - BODY_Y) / ROW_H) as usize;
pub const DAY_PAGE_ROWS: usize = DAY_ROWS;

// Start menu: one framed entry per row between header and footer.
pub const START_ENTRIES: i16 = 3;
pub const START_ROW_H: i16 = 26;
pub const START_ROW_GAP: i16 = 2;
pub const START_BOX_H: i16 = START_ROW_H - START_ROW_GAP;
pub const START_Y: i16 =
    HEADER_H + (FOOTER_Y - HEADER_H - START_ENTRIES * START_ROW_H + START_ROW_GAP) / 2;
pub const START_TEXT_X: i16 = MARGIN_X + 2 * TEXT_GAP;
/// Text top so that the Bold9 capitals sit in the middle of the box.
pub const START_TEXT_DY: i16 = (START_BOX_H - BOLD9_CAP_H) / 2 - BOLD9_CAP_DY;
pub const START_TEXT_W: i16 = TEXT_W - 4 * TEXT_GAP;

// Detail.
pub const DETAIL_TITLE_LINES: usize = 2;
pub const DETAIL_META_LINES: usize = 2;
pub const DETAIL_BOX_H: i16 = SMALL_H + 3;
pub const DETAIL_BOX_TEXT_DX: i16 = 3;
pub const DETAIL_BOX_TEXT_DY: i16 = 2;
pub const DETAIL_BLOCK_GAP: i16 = 2;
pub const DETAIL_META_GAP: i16 = 1;
pub const DETAIL_DESC_W: i16 = TEXT_W;
pub const DETAIL_DESC_BOTTOM: i16 = FOOTER_Y - 1;

// My plan: next item block, then event rows.
pub const MY_TIME_Y: i16 = BODY_Y - 1;
/// Characters of an `HH:MM` time.
const HHMM_CHARS: i16 = 5;
pub const MY_SIDE_X: i16 = MARGIN_X + HHMM_CHARS * Font::Bold18.advance() + 2 * TEXT_GAP;
pub const MY_SIDE_Y: i16 = BODY_Y + 2;
pub const MY_TITLE_Y: i16 = 55;
pub const MY_RULE_Y: i16 = MY_TITLE_Y + BOLD9_H + 1;
pub const MY_ROWS_Y: i16 = MY_RULE_Y + 2;
pub const MY_ROWS: usize = ((MY_MORE_Y - MY_ROWS_Y) / ROW_H) as usize;
pub const MY_MORE_Y: i16 = SCREEN_H - SMALL_PITCH;
/// Left edge of the frame around the title of a personal entry.
pub const MY_FRAME_X: i16 = MAIN_X - 3;

// Info.
pub const INFO_ICON_X: i16 = 6;
pub const INFO_ICON_Y: i16 = 15;
pub const INFO_TEMP_X: i16 = 26;
pub const INFO_TEMP_Y: i16 = 12;
pub const INFO_UNIT_DY: i16 = 2;
pub const INFO_WX_X: i16 = 6;
pub const INFO_WX_Y: i16 = 41;
pub const INFO_WX_W: i16 = INFO_VRULE_X - INFO_WX_X - 2;
pub const INFO_WX_PITCH: i16 = SMALL_PITCH + 1;
pub const INFO_VRULE_X: i16 = 104;
pub const INFO_VRULE_Y: i16 = 14;
pub const INFO_VRULE_H: i16 = 48;
pub const INFO_CD_X: i16 = 112;
pub const INFO_CD_LABEL_Y: i16 = 15;
pub const INFO_CD_VALUE_Y: i16 = 24;
pub const INFO_CD_SUB_Y: i16 = 51;
pub const INFO_CD_W: i16 = SCREEN_W - INFO_CD_X - MARGIN_X;
/// Lines of a hint in the countdown block: label line and sub line.
pub const INFO_CD_HINT_LINES: usize = 2;
pub const INFO_RULE_Y: i16 = 63;
pub const INFO_META_Y: i16 = 66;
pub const INFO_POST_Y: i16 = 76;
pub const INFO_POST_W: i16 = TEXT_W;
pub const INFO_POST_LINES: usize = 4;
pub const INFO_STATUS_Y: i16 = SCREEN_H - SMALL_PITCH;

// Empty states.
pub const EMPTY_HEAD_Y: i16 = 52;
pub const EMPTY_HINT_Y: i16 = 72;
pub const EMPTY_HINT_LINES: usize = 3;
