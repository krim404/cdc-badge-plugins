//! \file
//! \brief Home screen model: the rows of the devices seen nearby, their
//! layout in the scrolling list, and the selection with its scroll position.
//!
//! The selection runs from the Find me tile through the rows of both
//! sections. Rows keep the order of first sighting, so the selection never
//! jumps; when its row goes, the row that moves up into its place is selected.

use crate::estimate::Code;
use crate::scan::{bars, Nearby};
use crate::strings::Tr;
use alloc::string::String;
use alloc::vec::Vec;

/// Height of a section caption.
pub const CAPTION_H: i16 = 12;
/// Height of a device row and of the searching placeholder.
pub const ROW_H: i16 = 15;
/// Height of the visible part of the list.
pub const VIEW_H: i16 = 92;

/// \brief Section of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    FindMe,
    Badges,
}

/// \brief What the selection rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    FindMe,
    Ap([u8; 6]),
    Badge([u8; 6]),
}

/// \brief One device row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeRow {
    pub pick: Pick,
    /// Find-me code; `None` for a badge seen over BLE.
    pub code: Option<Code>,
    pub name: String,
    /// Signal bars 0..=`scan::BARS`.
    pub bars: u8,
}

/// \brief One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Caption(Section),
    /// Index into `HomeList::rows`.
    Row(usize),
    Searching(Section),
}

impl Line {
    /// \brief Height of the line in pixels.
    pub const fn height(self) -> i16 {
        match self {
            Line::Caption(_) => CAPTION_H,
            Line::Row(_) | Line::Searching(_) => ROW_H,
        }
    }
}

/// \brief A line at its top in list coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub line: Line,
    pub y: i16,
}

/// \brief Rows of both sections: the find-me APs first, then the badges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HomeList {
    pub rows: Vec<HomeRow>,
    aps: usize,
}

impl HomeList {
    /// \brief Rows of the devices seen nearby, in order of first sighting.
    pub fn new(n: &Nearby, tr: &dyn Tr) -> Self {
        let aps = n.aps.iter().map(|a| HomeRow {
            pick: Pick::Ap(a.ap.bssid),
            code: Some(a.code),
            name: a.name.clone(),
            bars: bars(a.rssi),
        });
        let badges = n.badges.iter().map(|b| HomeRow {
            pick: Pick::Badge(b.peer.addr),
            code: None,
            name: Nearby::badge_name(b, tr),
            bars: bars(b.rssi),
        });
        Self {
            rows: aps.chain(badges).collect(),
            aps: n.aps.len(),
        }
    }

    /// \brief Row index range of a section.
    fn range(&self, s: Section) -> core::ops::Range<usize> {
        match s {
            Section::FindMe => 0..self.aps,
            Section::Badges => self.aps..self.rows.len(),
        }
    }

    /// \brief Rows in a section.
    pub fn count(&self, s: Section) -> usize {
        self.range(s).len()
    }

    /// \brief Every line from the top: per section its caption, then its
    /// rows or the searching placeholder.
    pub fn layout(&self) -> Vec<Placed> {
        let mut out = Vec::new();
        let mut y = 0;
        let mut put = |line: Line| {
            out.push(Placed { line, y });
            y += line.height();
        };
        for s in [Section::FindMe, Section::Badges] {
            put(Line::Caption(s));
            let r = self.range(s);
            if r.is_empty() {
                put(Line::Searching(s));
            }
            r.for_each(|i| put(Line::Row(i)));
        }
        out
    }

    /// \brief Height of all lines.
    pub fn content_h(&self) -> i16 {
        self.layout().last().map_or(0, |p| p.y + p.line.height())
    }

    /// \brief Selectable targets in selection order.
    fn picks(&self) -> Vec<Pick> {
        core::iter::once(Pick::FindMe)
            .chain(self.rows.iter().map(|r| r.pick))
            .collect()
    }
}

/// \brief Selection and scroll position of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomeNav {
    selected: Pick,
    /// Position of `selected` in the selection order.
    index: usize,
    /// List coordinate shown at the top of the view.
    top: i16,
}

impl Default for HomeNav {
    fn default() -> Self {
        Self {
            selected: Pick::FindMe,
            index: 0,
            top: 0,
        }
    }
}

impl HomeNav {
    /// \brief The selected target.
    pub fn selected(&self) -> Pick {
        self.selected
    }

    /// \brief List coordinate at the top of the view.
    pub fn top(&self) -> i16 {
        self.top
    }

    /// \brief Moves the selection one step down or up, stopping at the ends.
    pub fn step(&mut self, list: &HomeList, down: bool) {
        let picks = list.picks();
        self.index = if down {
            (self.index + 1).min(picks.len() - 1)
        } else {
            self.index.saturating_sub(1)
        };
        self.selected = picks[self.index];
        self.follow(list);
    }

    /// \brief Brings the selection in line with changed rows and scrolls it
    /// into view.
    pub fn sync(&mut self, list: &HomeList) {
        let picks = list.picks();
        match picks.iter().position(|&p| p == self.selected) {
            Some(i) => self.index = i,
            None => {
                self.index = self.index.min(picks.len() - 1);
                self.selected = picks[self.index];
            }
        }
        self.follow(list);
    }

    /// \brief Scrolls as little as shows the selected row in full, with the
    /// caption above the first row of a section.
    fn follow(&mut self, list: &HomeList) {
        let max_top = (list.content_h() - VIEW_H).max(0);
        if self.index == 0 {
            self.top = self.top.min(max_top);
            return;
        }
        let layout = list.layout();
        let row = Line::Row(self.index - 1);
        if let Some(at) = layout.iter().position(|p| p.line == row) {
            let y = layout[at].y;
            let upper = match at.checked_sub(1).map(|i| layout[i]) {
                Some(above) if matches!(above.line, Line::Caption(_)) => above.y,
                _ => y,
            };
            if upper < self.top {
                self.top = upper;
            } else if y + ROW_H > self.top + VIEW_H {
                self.top = y + ROW_H - VIEW_H;
            }
        }
        self.top = self.top.clamp(0, max_top);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ApSighting, BadgeSighting};
    use crate::seek::{Ap, Peer};
    use crate::strings::test_support::KeyTr;
    use alloc::format;

    fn nearby(aps: u8, badges: u8) -> Nearby {
        let mut n = Nearby::default();
        let ssids: Vec<String> = (0..aps).map(|i| format!("FM:AA{i:02}:ap{i}")).collect();
        let seen: Vec<ApSighting> = ssids
            .iter()
            .enumerate()
            .map(|(i, s)| ApSighting {
                ssid: s,
                ap: Ap {
                    bssid: [i as u8; 6],
                    channel: 1,
                },
                rssi: -60,
            })
            .collect();
        n.merge_aps(&seen);
        let seen: Vec<BadgeSighting> = (0..badges)
            .map(|i| BadgeSighting {
                peer: Peer {
                    addr: [100 + i; 6],
                    addr_type: 0,
                },
                name: "b",
                rssi: -70,
            })
            .collect();
        n.merge_badges(&seen);
        n
    }

    #[test]
    fn layout_has_captions_and_placeholders() {
        let empty = HomeList::new(&Nearby::default(), &KeyTr);
        let lines: Vec<Line> = empty.layout().iter().map(|p| p.line).collect();
        assert_eq!(
            lines,
            [
                Line::Caption(Section::FindMe),
                Line::Searching(Section::FindMe),
                Line::Caption(Section::Badges),
                Line::Searching(Section::Badges),
            ]
        );
        assert_eq!(empty.content_h(), 2 * CAPTION_H + 2 * ROW_H);
        let list = HomeList::new(&nearby(2, 1), &KeyTr);
        assert_eq!(list.count(Section::FindMe), 2);
        assert_eq!(list.count(Section::Badges), 1);
        assert_eq!(list.rows[0].code, Some(*b"AA00"));
        assert_eq!(list.rows[2].pick, Pick::Badge([100; 6]));
        let layout = list.layout();
        assert_eq!(layout[1].y, CAPTION_H);
        assert_eq!(layout[3].line, Line::Caption(Section::Badges));
    }

    #[test]
    fn step_stops_at_the_ends() {
        let list = HomeList::new(&nearby(1, 1), &KeyTr);
        let mut nav = HomeNav::default();
        nav.step(&list, false);
        assert_eq!(nav.selected(), Pick::FindMe);
        nav.step(&list, true);
        assert_eq!(nav.selected(), Pick::Ap([0; 6]));
        nav.step(&list, true);
        nav.step(&list, true);
        assert_eq!(nav.selected(), Pick::Badge([100; 6]));
    }

    #[test]
    fn selection_stays_on_its_row_and_takes_the_next_when_it_goes() {
        let mut n = nearby(3, 0);
        let mut nav = HomeNav::default();
        let list = HomeList::new(&n, &KeyTr);
        nav.step(&list, true);
        nav.step(&list, true);
        assert_eq!(nav.selected(), Pick::Ap([1; 6]));
        n.merge_badges(&[BadgeSighting {
            peer: Peer {
                addr: [9; 6],
                addr_type: 0,
            },
            name: "new",
            rssi: -50,
        }]);
        nav.sync(&HomeList::new(&n, &KeyTr));
        assert_eq!(nav.selected(), Pick::Ap([1; 6]));
        n.aps.remove(1);
        nav.sync(&HomeList::new(&n, &KeyTr));
        assert_eq!(nav.selected(), Pick::Ap([2; 6]));
        n.aps.clear();
        n.badges.clear();
        nav.sync(&HomeList::new(&n, &KeyTr));
        assert_eq!(nav.selected(), Pick::FindMe);
    }

    #[test]
    fn scrolls_the_selection_into_view() {
        let list = HomeList::new(&nearby(6, 6), &KeyTr);
        assert!(list.content_h() > VIEW_H);
        let mut nav = HomeNav::default();
        let layout = list.layout();
        for _ in 0..list.rows.len() {
            nav.step(&list, true);
            assert_ne!(nav.selected(), Pick::FindMe);
            let i = list
                .rows
                .iter()
                .position(|r| r.pick == nav.selected())
                .unwrap();
            let y = layout.iter().find(|p| p.line == Line::Row(i)).unwrap().y;
            assert!(y >= nav.top() && y + ROW_H <= nav.top() + VIEW_H);
        }
        assert_eq!(nav.top(), list.content_h() - VIEW_H);
        nav.step(&list, false);
        assert_eq!(nav.top(), list.content_h() - VIEW_H);
        for _ in 0..4 {
            nav.step(&list, false);
        }
        assert_eq!(nav.selected(), Pick::Badge([100; 6]));
        let caption = layout
            .iter()
            .find(|p| p.line == Line::Caption(Section::Badges))
            .unwrap();
        assert!(caption.y >= nav.top());
        for _ in 0..list.rows.len() {
            nav.step(&list, false);
        }
        assert_eq!((nav.selected(), nav.top()), (Pick::FindMe, 0));
    }
}
