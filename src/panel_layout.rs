//! The tray panel's layout in 96-DPI pixels inside the card (the window adds its shadow and multiplies by its
//! scale): a header with buttons, tabs, and either the usage view or the settings; the taskbar strip; and where the
//! panel sits next to the taskbar. One layout per style (slate, rings, dots, terminal). Pure, so it is tested without
//! a screen.

use crate::model::Vendor;
use crate::setup::Statusline;
use crate::tray_view::{AccountRow, FolderRow, Level, PanelGroup, PanelRow};
use crate::ui_config::{BarStyle, PanelStyle, ThemeChoice, UiConfig, WidgetMode};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Usage,
    Accounts,
    Settings,
}

/// Something the user can click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Close,
    Pin,
    Refresh,
    Tab(Tab),
    Pinned,
    Style(PanelStyle),
    Theme(ThemeChoice),
    Bars(BarStyle),
    /// Where the taskbar widget is.
    Widget(WidgetMode),
    /// The widget leaves out the time left.
    Compact(bool),
    /// Rename the account at this index of `Input::accounts`.
    Rename(usize),
    /// Hide or show the account at this index of `Input::accounts`.
    ToggleHidden(usize),
    /// Open the analysis window.
    Analysis,
    /// Analysis window: the card of the account at this index (shows or hides its lines).
    Card(usize),
    /// Analysis window: scroll the cards by one (-1 back, 1 on).
    CardPage(i8),
    /// Analysis window: which windows the chart draws.
    Windows(crate::analysis_layout::Windows),
    /// Analysis window: how far back the chart reaches.
    Span(crate::chart::Span),
    /// Start the tray at log-in.
    Autostart,
    /// Add a config folder for this tool.
    AddFolder(Vendor),
    /// Copy the login command of the folder at this index of `Input::folders`.
    CopyLogin(usize),
    /// Connect (or disconnect) the Claude status line of the folder at this index of `Input::folders`.
    Statusline(usize),
}

/// Text colour roles; the window maps them to the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Primary,
    Secondary,
    Tertiary,
    Accent,
    Level(Level),
    /// A chart line's colour (analysis window).
    Series(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    /// "Headroom".
    Title,
    /// A tool's name.
    Heading,
    Body,
    Small,
    /// The big percent.
    Hero,
    /// Taskbar strip numbers.
    Number,
    /// Taskbar strip time left.
    Tiny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
}

/// Surfaces on the panel: a raised card, a recessed tile, and the track behind segmented tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Card,
    Tile,
    Track,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Panel {
        r: Rect,
        surface: Surface,
    },
    /// One line, cut with … when too long.
    Text {
        r: Rect,
        text: String,
        ink: Ink,
        font: Font,
        align: Align,
    },
    /// Up to two lines, small and secondary.
    Wrapped {
        r: Rect,
        text: String,
    },
    /// `used` of 100 in the level's colour; `None` draws only the track.
    Bar {
        r: Rect,
        used: Option<f64>,
        level: Level,
        style: BarStyle,
    },
    /// The tool's logo; `mono` draws it in the text colour.
    Logo {
        r: Rect,
        vendor: Vendor,
        mono: bool,
    },
    /// A ring filled from 12 o'clock to `used` of 100 in the level's colour, `stroke` wide; `None` draws only the track.
    Ring {
        r: Rect,
        stroke: i32,
        used: Option<f64>,
        level: Level,
    },
    /// `count` dots as tall as `r`, spread over its width, one lit per 10 %.
    DotBar {
        r: Rect,
        used: Option<f64>,
        level: Level,
        count: u8,
    },
    /// Digits, `%` and capitals in a 5×7 dot matrix as tall as `r`.
    DotText {
        r: Rect,
        text: String,
        ink: Ink,
        align: Align,
    },
    /// Ten square cells, one lit per 10 %.
    BlockBar {
        r: Rect,
        used: Option<f64>,
        level: Level,
    },
    /// A hairline frame with a gap in its top edge for a label (`gap_x` .. `gap_x + gap_w`).
    OutlineBox {
        r: Rect,
        gap_x: i32,
        gap_w: i32,
    },
    /// A filled circle.
    Dot {
        r: Rect,
        ink: Ink,
    },
    /// A small rounded label.
    Pill {
        r: Rect,
        text: String,
        ink: Ink,
    },
    /// An icon button: a Segoe MDL2 Assets glyph; `on` draws it in the accent colour.
    Button {
        r: Rect,
        glyph: char,
        on: bool,
        hit: Hit,
    },
    Tab {
        r: Rect,
        text: String,
        active: bool,
        hit: Hit,
    },
    /// A few options side by side, one selected.
    Choice {
        r: Rect,
        options: Vec<(String, Hit)>,
        selected: usize,
    },
    Switch {
        r: Rect,
        on: bool,
        hit: Hit,
    },
    /// A hairline.
    Rule {
        r: Rect,
    },
    /// A small text button.
    Action {
        r: Rect,
        text: String,
        hit: Hit,
    },
    /// A short line in a chart line's style: solid, or dashed for longer windows.
    Swatch {
        r: Rect,
        ink: Ink,
        dashed: bool,
    },
    /// A rounded track filled to `used` of 100 in a light tint of `ink` (text goes on top).
    Meter {
        r: Rect,
        used: Option<f64>,
        ink: Ink,
    },
    /// A small thin ring in the accent colour: how much of a limit window has passed (0–1), as on a clock.
    Clock {
        r: Rect,
        elapsed: f64,
    },
}

impl Item {
    pub fn rect(&self) -> Rect {
        match self {
            Item::Panel { r, .. }
            | Item::Text { r, .. }
            | Item::Wrapped { r, .. }
            | Item::Bar { r, .. }
            | Item::Logo { r, .. }
            | Item::Ring { r, .. }
            | Item::DotBar { r, .. }
            | Item::DotText { r, .. }
            | Item::BlockBar { r, .. }
            | Item::OutlineBox { r, .. }
            | Item::Dot { r, .. }
            | Item::Pill { r, .. }
            | Item::Button { r, .. }
            | Item::Tab { r, .. }
            | Item::Choice { r, .. }
            | Item::Switch { r, .. }
            | Item::Action { r, .. }
            | Item::Swatch { r, .. }
            | Item::Meter { r, .. }
            | Item::Clock { r, .. }
            | Item::Rule { r } => *r,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub w: i32,
    pub h: i32,
    pub items: Vec<Item>,
    /// Click targets, topmost last.
    pub hits: Vec<(Rect, Hit)>,
    /// Where dragging moves the window (the header without its buttons).
    pub drag: Rect,
}

impl Layout {
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }

    pub fn new(w: i32, h: i32) -> Layout {
        Layout {
            w,
            h,
            items: Vec::new(),
            hits: Vec::new(),
            drag: Rect::default(),
        }
    }
}

/// What the panel shows.
pub struct Input<'a> {
    pub groups: &'a [PanelGroup],
    /// Every account, for the 계정 tab.
    pub accounts: &'a [AccountRow],
    pub made_at: &'a str,
    pub reading: bool,
    pub tab: Tab,
    pub ui: &'a UiConfig,
    /// The tray starts at log-in.
    pub autostart: bool,
    /// The config folders, for the 계정 tab.
    pub folders: &'a [FolderRow],
    /// A short message in place of the time line (what a button just did).
    pub notice: Option<&'a str>,
}

/// Card width.
pub const WIDTH: i32 = 360;

// Segoe MDL2 Assets glyphs
const GLYPH_REFRESH: char = '\u{E72C}';
const GLYPH_PIN: char = '\u{E718}';
const GLYPH_PINNED: char = '\u{E840}';
const GLYPH_CLOSE: char = '\u{E8BB}';
const GLYPH_CHART: char = '\u{E9D2}';

/// Corner radius of the panel card in each style.
pub fn radius(style: PanelStyle) -> i32 {
    match style {
        PanelStyle::Slate => 14,
        PanelStyle::Rings => 22,
        PanelStyle::Dots => 20,
        PanelStyle::Terminal => 8,
    }
}

/// Space between the panel's edge and its content.
fn side(style: PanelStyle) -> i32 {
    match style {
        PanelStyle::Slate | PanelStyle::Rings => 12,
        PanelStyle::Dots => 18,
        PanelStyle::Terminal => 14,
    }
}

/// The percent as the user reads it: `78%`, `0%` for a new window, empty with nothing read.
fn pct(row: &PanelRow) -> String {
    row.used.map(|u| format!("{u:.0}%")).unwrap_or_default()
}

/// Time left, or why there is none (`초기화됨`).
fn left_or_note(row: &PanelRow) -> &str {
    if row.countdown.is_empty() {
        &row.note
    } else {
        &row.countdown
    }
}

fn find<'a>(g: &'a PanelGroup, label: &str) -> Option<&'a PanelRow> {
    g.rows.iter().find(|r| r.label == label)
}

/// Width of `s` in a 12-pixel fixed-width face (Consolas): Latin narrow, Hangul wide.
fn mono_w(s: &str) -> i32 {
    s.chars().map(|c| if c.is_ascii() { 7 } else { 12 }).sum()
}

/// Width of `text` drawn by `DotText` `h` pixels tall.
pub fn dot_text_w(text: &str, h: i32) -> i32 {
    let cell = f64::from(h) / 7.0;
    let n = text.chars().count() as f64;
    if n == 0.0 {
        0
    } else {
        (cell * (6.0 * n - 1.0)).ceil() as i32
    }
}

pub fn layout(input: &Input) -> Layout {
    let st = input.ui.style;
    let mut l = Layout::new(WIDTH, 0);
    let mut y = chrome(&mut l, input);
    y = match input.tab {
        Tab::Usage => match st {
            PanelStyle::Slate => slate(&mut l, input.groups, y, input.ui.bars),
            PanelStyle::Rings => rings(&mut l, input.groups, y),
            PanelStyle::Dots => dots(&mut l, input.groups, y),
            PanelStyle::Terminal => terminal(&mut l, input.groups, y),
        },
        Tab::Accounts => accounts(&mut l, input.accounts, input.folders, y, st),
        Tab::Settings => settings(&mut l, input.ui, input.autostart, y),
    };
    let status = match input.notice {
        Some(n) => n.to_owned(),
        None if input.reading => "읽는 중…".to_owned(),
        None => format!("{} 기준", input.made_at),
    };
    l.items.push(text(
        Rect::new(0, y + 6, WIDTH, 18),
        &status,
        Ink::Tertiary,
        Font::Small,
        Align::Center,
    ));
    l.h = y + 6 + 18 + 8;
    l
}

/// The header (title and buttons) and the tabs; returns where the content starts.
fn chrome(l: &mut Layout, input: &Input) -> i32 {
    let st = input.ui.style;
    let pad = side(st);
    let header = match st {
        PanelStyle::Slate => 48,
        PanelStyle::Rings => 50,
        PanelStyle::Dots => 54,
        PanelStyle::Terminal => 44,
    };
    match st {
        PanelStyle::Dots => l.items.push(Item::DotText {
            r: Rect::new(pad, (header - 16) / 2, dot_text_w("HEADROOM", 16), 16),
            text: "HEADROOM".into(),
            ink: Ink::Primary,
            align: Align::Left,
        }),
        PanelStyle::Terminal => {
            l.items.push(text(
                Rect::new(pad, 0, 12, header),
                "$",
                Ink::Level(Level::Ok),
                Font::Title,
                Align::Left,
            ));
            l.items.push(text(
                Rect::new(pad + 14, 0, 120, header),
                "headroom",
                Ink::Primary,
                Font::Title,
                Align::Left,
            ));
        }
        PanelStyle::Slate | PanelStyle::Rings => l.items.push(text(
            Rect::new(16, 0, 150, header),
            "Headroom",
            Ink::Primary,
            Font::Title,
            Align::Left,
        )),
    }
    let (bw, bh, gap) = match st {
        PanelStyle::Slate => (28, 28, 2),
        PanelStyle::Rings => (28, 28, 6),
        PanelStyle::Dots => (30, 30, 6),
        PanelStyle::Terminal => (28, 22, 6),
    };
    let pin = if input.ui.pinned { GLYPH_PINNED } else { GLYPH_PIN };
    let buttons = [
        (GLYPH_CHART, false, Hit::Analysis),
        (pin, input.ui.pinned, Hit::Pin),
        (GLYPH_REFRESH, input.reading, Hit::Refresh),
        (GLYPH_CLOSE, false, Hit::Close),
    ];
    let right = WIDTH - if st == PanelStyle::Slate { 10 } else { pad };
    let mut bx = right - buttons.len() as i32 * (bw + gap) + gap;
    l.drag = Rect::new(0, 0, bx - 4, header);
    for (glyph, on, hit) in buttons {
        let r = Rect::new(bx, (header - bh) / 2, bw, bh);
        l.items.push(Item::Button { r, glyph, on, hit });
        l.hits.push((r, hit));
        bx += bw + gap;
    }
    let tabs = [("사용량", Tab::Usage), ("계정", Tab::Accounts), ("설정", Tab::Settings)];
    match st {
        PanelStyle::Slate | PanelStyle::Rings => {
            let track = Rect::new(12, header, WIDTH - 24, if st == PanelStyle::Slate { 32 } else { 30 });
            l.items.push(Item::Panel {
                r: track,
                surface: Surface::Track,
            });
            let tw = (track.w - 6) / tabs.len() as i32;
            for (i, (name, tab)) in tabs.into_iter().enumerate() {
                let r = Rect::new(track.x + 3 + i as i32 * tw, track.y + 3, tw, track.h - 6);
                push_tab(l, r, name, input.tab == tab, tab);
            }
            track.bottom() + 12
        }
        PanelStyle::Dots => {
            let mut x = pad;
            for (name, tab) in tabs {
                let active = input.tab == tab;
                let w = 12 + mono_w(name);
                if active {
                    l.items.push(Item::Dot {
                        r: Rect::new(x, header + 9, 6, 6),
                        ink: Ink::Accent,
                    });
                }
                let r = Rect::new(x + 12, header, w - 12, 24);
                l.items.push(Item::Tab {
                    r,
                    text: name.into(),
                    active,
                    hit: Hit::Tab(tab),
                });
                l.hits.push((Rect::new(x, header, w, 24), Hit::Tab(tab)));
                x += w + 18;
            }
            header + 24 + 6
        }
        PanelStyle::Terminal => {
            let mut x = pad;
            for (name, tab) in tabs {
                let active = input.tab == tab;
                let label = if active { format!("[{name}]") } else { name.to_owned() };
                let r = Rect::new(x, header, mono_w(&label) + 2, 26);
                push_tab(l, r, &label, active, tab);
                x += r.w + 14;
            }
            header + 26 + 10
        }
    }
}

fn push_tab(l: &mut Layout, r: Rect, name: &str, active: bool, tab: Tab) {
    l.items.push(Item::Tab {
        r,
        text: name.into(),
        active,
        hit: Hit::Tab(tab),
    });
    l.hits.push((r, Hit::Tab(tab)));
}

fn nothing_yet(l: &mut Layout, pad: i32, y: i32) -> i32 {
    l.items.push(Item::Wrapped {
        r: Rect::new(pad + 4, y, WIDTH - 2 * pad - 8, 20),
        text: "아직 읽은 값이 없습니다".into(),
    });
    y + 20
}

/// The heading over a tool's cards in the slate style.
fn vendor_heading(vendor: Vendor) -> &'static str {
    match vendor {
        Vendor::Claude => "Claude",
        Vendor::Codex => "GPT",
        Vendor::Agy => "Antigravity",
        Vendor::OpenCode => "OpenCode",
    }
}

/// The name on an account's card: the account's own (the heading above already names the tool). agy's cards with
/// readings are its model groups, so they keep their titles.
fn card_name(g: &PanelGroup) -> &str {
    if (g.vendor == Vendor::Agy && !g.rows.is_empty()) || g.account.is_empty() {
        &g.title
    } else {
        &g.account
    }
}

/// Slate: each tool's logo and name, then a card per account on one line: its name and the age of the reading on
/// the left, then its windows side by side (5 hours and the week; OpenCode's three narrower, still on one line), each
/// with its label, the percent in the level's colour, a straight bar, and a small ring of how much of the window has
/// passed with the time left.
fn slate(l: &mut Layout, groups: &[PanelGroup], mut y: i32, bars: BarStyle) -> i32 {
    // inside a card: 12 at the sides, 10 above and below
    const SIDE: i32 = 12;
    const PAD: i32 = 10;
    const CELL_H: i32 = 46;
    const HEADING_H: i32 = 20;
    if groups.is_empty() {
        return nothing_yet(l, 12, y);
    }
    let card_x = 12;
    let card_w = WIDTH - 24;
    let x0 = card_x + SIDE;
    let mut heading = None;
    let mut bottom = y;
    for g in groups {
        if heading != Some(g.vendor) {
            if heading.is_some() {
                y += 4;
            }
            heading = Some(g.vendor);
            l.items.push(Item::Logo {
                r: Rect::new(16, y + 1, 18, 18),
                vendor: g.vendor,
                mono: false,
            });
            l.items.push(text(
                Rect::new(42, y, WIDTH - 42 - 16, HEADING_H),
                vendor_heading(g.vendor),
                Ink::Primary,
                Font::Heading,
                Align::Left,
            ));
            y += HEADING_H + 4;
        }
        // two windows to a line; three (OpenCode) also fit one, with a narrower name and narrower windows
        let three = g.rows.len() == 3;
        let (per, name_w, gap, label_w) = if three { (3, 64, 8, 32) } else { (2, 88, 12, 44) };
        let wx = x0 + name_w + if three { 10 } else { 12 };
        let ww = card_x + card_w - SIDE - wx;
        let cw = (ww - (per - 1) * gap) / per;
        let lines = g.rows.len().div_ceil(per as usize) as i32;
        // with nothing to show, why goes under the name, the card's full width (a setup hint is long)
        let note_y = if g.age.is_empty() { 20 } else { 38 };
        let body = if g.rows.is_empty() {
            note_y + 34
        } else {
            lines * CELL_H + (lines - 1) * 8
        };
        let card = Rect::new(card_x, y, card_w, body.max(36) + 2 * PAD);
        l.items.push(Item::Panel {
            r: card,
            surface: Surface::Card,
        });
        let top = card.y + PAD;
        l.items.push(text(
            Rect::new(x0, top, name_w, 20),
            card_name(g),
            Ink::Primary,
            Font::Body,
            Align::Left,
        ));
        l.items.push(text(
            Rect::new(x0, top + 20, name_w, 16),
            &g.age,
            Ink::Tertiary,
            Font::Small,
            Align::Left,
        ));
        if g.rows.is_empty() {
            l.items.push(Item::Wrapped {
                r: Rect::new(x0, top + note_y, card_w - 2 * SIDE, 34),
                text: g.note.clone().unwrap_or_default(),
            });
        }
        for (j, row) in g.rows.iter().enumerate() {
            let j = j as i32;
            let cx = wx + (j % per) * (cw + gap);
            let cy = top + (j / per) * (CELL_H + 8);
            l.items.push(text(
                Rect::new(cx, cy, label_w, 20),
                row.label,
                Ink::Secondary,
                Font::Small,
                Align::Left,
            ));
            l.items.push(text(
                Rect::new(cx + label_w, cy, cw - label_w, 20),
                &pct(row),
                Ink::Level(row.level),
                Font::Heading,
                Align::Right,
            ));
            l.items.push(Item::Bar {
                r: Rect::new(cx, cy + 22, cw, 6),
                used: row.used,
                level: row.level,
                style: bars,
            });
            let tx = if let Some(elapsed) = row.elapsed {
                l.items.push(Item::Clock {
                    r: Rect::new(cx, cy + 32, 12, 12),
                    elapsed,
                });
                cx + 16
            } else {
                cx
            };
            l.items.push(text(
                Rect::new(tx, cy + 30, cx + cw - tx, 16),
                left_or_note(row),
                Ink::Tertiary,
                Font::Small,
                Align::Left,
            ));
        }
        bottom = card.bottom();
        y = bottom + 6;
    }
    bottom
}

/// Rings: a tile per tool, two to a line, with its logo, name and age, then one ring per window side by side (the
/// first two: 5 hours and the week) with the percent inside and the window's name and time left under it. Any further
/// window (OpenCode's month) is a line of text below.
fn rings(l: &mut Layout, groups: &[PanelGroup], mut y: i32) -> i32 {
    const BASE_H: i32 = 154;
    if groups.is_empty() {
        return nothing_yet(l, 12, y);
    }
    let tw = (WIDTH - 24 - 8) / 2;
    let height = |g: &PanelGroup| BASE_H + g.rows.len().saturating_sub(RINGS) as i32 * EXTRA_H;
    for line in groups.chunks(2) {
        // tiles side by side share one height
        let th = line.iter().map(height).max().unwrap_or(BASE_H);
        for (col, g) in line.iter().enumerate() {
            ring_tile(l, g, Rect::new(12 + col as i32 * (tw + 8), y, tw, th));
        }
        y += th + 8;
    }
    y - 8
}

/// Rings drawn per tile; the rest of a tool's windows are text lines.
const RINGS: usize = 2;
/// Height of one of those text lines.
const EXTRA_H: i32 = 18;

fn ring_tile(l: &mut Layout, g: &PanelGroup, t: Rect) {
    const RING: i32 = 54;
    // the 5-hour ring is smaller than the weekly one, so the two read apart at a glance
    const SMALL: i32 = 44;
    const COL: i32 = 70;
    l.items.push(Item::Panel {
        r: t,
        surface: Surface::Tile,
    });
    l.items.push(Item::Logo {
        r: Rect::new(t.x + 12, t.y + 13, 16, 16),
        vendor: g.vendor,
        mono: false,
    });
    // the name gets the whole width (two accounts differ at its end); the age goes on the line under it
    l.items.push(text(
        Rect::new(t.x + 34, t.y + 11, t.w - 34 - 12, 20),
        &g.title,
        Ink::Primary,
        Font::Heading,
        Align::Left,
    ));
    l.items.push(text(
        Rect::new(t.x + 34, t.y + 30, t.w - 34 - 12, 14),
        &g.age,
        Ink::Tertiary,
        Font::Small,
        Align::Left,
    ));
    let top = t.y + 54;
    if g.rows.is_empty() {
        // a setup hint can take several lines: the rest of the tile is its
        l.items.push(Item::Wrapped {
            r: Rect::new(t.x + 12, top, t.w - 24, t.bottom() - 12 - top),
            text: g.note.clone().unwrap_or_else(|| "값 없음".into()),
        });
        return;
    }
    let ringed = &g.rows[..g.rows.len().min(RINGS)];
    let x0 = t.x + (t.w - ringed.len() as i32 * COL) / 2;
    for (k, row) in ringed.iter().enumerate() {
        let cx = x0 + k as i32 * COL;
        let (size, stroke) = if row.label == "5시간" { (SMALL, 6) } else { (RING, 8) };
        // centred on the big rings' line, so the labels under them stay level
        let ring = Rect::new(cx + (COL - size) / 2, top + (RING - size) / 2, size, size);
        l.items.push(Item::Ring {
            r: ring,
            stroke,
            used: row.used,
            level: row.level,
        });
        let p = pct(row);
        // "100%" in the heading face is wider than the small ring's hole
        let font = if size < RING && p.chars().count() > 3 {
            Font::Body
        } else {
            Font::Heading
        };
        l.items.push(text(ring, &p, Ink::Primary, font, Align::Center));
        l.items.push(text(
            Rect::new(cx, top + RING + 4, COL, 16),
            row.label,
            Ink::Secondary,
            Font::Small,
            Align::Center,
        ));
        l.items.push(text(
            Rect::new(cx, top + RING + 19, COL, 15),
            left_or_note(row),
            Ink::Tertiary,
            Font::Small,
            Align::Center,
        ));
    }
    for (k, row) in g.rows[ringed.len()..].iter().enumerate() {
        l.items.push(text(
            Rect::new(t.x + 12, top + RING + 40 + k as i32 * EXTRA_H, t.w - 24, 16),
            &format!("{} {} · {}", row.label, pct(row), left_or_note(row)),
            Ink::Secondary,
            Font::Small,
            Align::Center,
        ));
    }
}

/// Dots: sections split by hairlines; per window a dot-matrix number, a row of ten dots, and the time left.
fn dots(l: &mut Layout, groups: &[PanelGroup], mut y: i32) -> i32 {
    const PAD: i32 = 18;
    const NUM_H: i32 = 28;
    const LINE: i32 = 64;
    if groups.is_empty() {
        return nothing_yet(l, PAD, y);
    }
    let iw = WIDTH - 2 * PAD;
    for g in groups {
        y += 6;
        l.items.push(Item::Rule {
            r: Rect::new(PAD, y, iw, 1),
        });
        y += 14;
        l.items.push(Item::Logo {
            r: Rect::new(PAD, y + 2, 15, 15),
            vendor: g.vendor,
            mono: true,
        });
        l.items.push(text(
            Rect::new(PAD + 23, y, iw - 23 - 90, 19),
            &g.title.to_uppercase(),
            Ink::Primary,
            Font::Body,
            Align::Left,
        ));
        l.items.push(text(
            Rect::new(PAD + iw - 90, y, 90, 19),
            &g.age,
            Ink::Tertiary,
            Font::Small,
            Align::Right,
        ));
        y += 19 + 10;
        if g.rows.is_empty() {
            l.items.push(Item::Wrapped {
                r: Rect::new(PAD, y, iw, 30),
                text: g.note.clone().unwrap_or_default(),
            });
            y += 30;
            continue;
        }
        let cw = (iw - 16) / 2;
        for (j, row) in g.rows.iter().enumerate() {
            let cx = PAD + (j as i32 % 2) * (cw + 16);
            let cy = y + (j as i32 / 2) * (LINE + 10);
            let num = row.used.map(|u| format!("{u:.0}")).unwrap_or_default();
            let nw = dot_text_w(&num, NUM_H);
            l.items.push(Item::DotText {
                r: Rect::new(cx, cy, nw, NUM_H),
                text: num,
                ink: Ink::Level(row.level),
                align: Align::Left,
            });
            if row.used.is_some() {
                l.items.push(Item::DotText {
                    r: Rect::new(cx + nw + 5, cy + NUM_H - 14, dot_text_w("%", 14), 14),
                    text: "%".into(),
                    ink: Ink::Level(row.level),
                    align: Align::Left,
                });
            }
            l.items.push(Item::DotBar {
                r: Rect::new(cx, cy + 36, 106, 7),
                used: row.used,
                level: row.level,
                count: 10,
            });
            l.items.push(text(
                Rect::new(cx, cy + 48, cw, 16),
                &format!("{}  {}", row.label, left_or_note(row)),
                Ink::Tertiary,
                Font::Small,
                Align::Left,
            ));
        }
        let lines = g.rows.len().div_ceil(2) as i32;
        y += lines * LINE + (lines - 1) * 10;
    }
    y + 4
}

/// Terminal: a frame per tool with its name in the top edge; per window a line of label, block bar, percent and the
/// reset time with the time left.
fn terminal(l: &mut Layout, groups: &[PanelGroup], mut y: i32) -> i32 {
    const PAD: i32 = 14;
    const ROW: i32 = 22;
    if groups.is_empty() {
        return nothing_yet(l, PAD, y);
    }
    for (i, g) in groups.iter().enumerate() {
        y += if i == 0 { 9 } else { 18 };
        let n = g.rows.len().max(1) as i32;
        let frame = Rect::new(PAD, y, WIDTH - 2 * PAD, 12 + n * ROW + 8);
        // a long name is cut so the age and the frame's edge still fit
        let aw = mono_w(&g.age);
        let tw = mono_w(&g.title).min((frame.w - 20 - 31 - if aw > 0 { 8 + aw } else { 0 }).max(0));
        let legend = 6 + 13 + 6 + tw + if aw > 0 { 8 + aw } else { 0 } + 6;
        l.items.push(Item::OutlineBox {
            r: frame,
            gap_x: frame.x + 10,
            gap_w: legend.min(frame.w - 20),
        });
        let lx = frame.x + 16;
        l.items.push(Item::Logo {
            r: Rect::new(lx, y - 6, 13, 13),
            vendor: g.vendor,
            mono: false,
        });
        l.items.push(text(
            Rect::new(lx + 19, y - 9, tw, 18),
            &g.title,
            Ink::Primary,
            Font::Body,
            Align::Left,
        ));
        if aw > 0 {
            l.items.push(text(
                Rect::new(lx + 19 + tw + 8, y - 9, aw, 18),
                &g.age,
                Ink::Tertiary,
                Font::Body,
                Align::Left,
            ));
        }
        if g.rows.is_empty() {
            l.items.push(text(
                Rect::new(frame.x + 12, y + 12, frame.w - 24, ROW),
                g.note.as_deref().unwrap_or("값 없음"),
                Ink::Tertiary,
                Font::Body,
                Align::Left,
            ));
        }
        for (k, row) in g.rows.iter().enumerate() {
            let ry = y + 12 + k as i32 * ROW;
            let x = frame.x + 12;
            l.items.push(text(
                Rect::new(x, ry, 44, ROW),
                row.label,
                Ink::Tertiary,
                Font::Body,
                Align::Left,
            ));
            l.items.push(Item::BlockBar {
                r: Rect::new(x + 46, ry + 5, 79, 12),
                used: row.used,
                level: row.level,
            });
            l.items.push(text(
                Rect::new(x + 129, ry, 40, ROW),
                &pct(row),
                Ink::Level(row.level),
                Font::Body,
                Align::Right,
            ));
            // "20:50 · 2h 41m"; a date-and-time reset keeps only the date: "12/13 · 4d 13h"
            let reset = match (row.note.strip_suffix(" 초기화"), row.countdown.is_empty()) {
                (Some(at), false) => {
                    let at = if at.contains('/') {
                        at.split(' ').next().unwrap_or(at)
                    } else {
                        at
                    };
                    format!("{at} · {}", row.countdown)
                }
                _ => left_or_note(row).to_owned(),
            };
            l.items.push(text(
                Rect::new(x + 175, ry, frame.right() - 12 - (x + 175), ROW),
                &reset,
                Ink::Primary,
                Font::Body,
                Align::Right,
            ));
        }
        y = frame.bottom();
    }
    y + 2
}

/// The 계정 tab: a card per tool, a line per account with its name and state, and buttons to rename or hide it.
fn accounts(l: &mut Layout, rows: &[AccountRow], folders: &[FolderRow], mut y: i32, style: PanelStyle) -> i32 {
    const HEAD: i32 = 38;
    const ROW: i32 = 50;
    const NAME_W: i32 = 52;
    const HIDE_W: i32 = 60;
    /// The folder rows: their heading, then one each.
    const SUB: i32 = 26;
    const FROW: i32 = 46;
    const COPY_W: i32 = 64;
    const LINE_W: i32 = 72;
    let pad = side(style);
    if rows.is_empty() && folders.is_empty() {
        return nothing_yet(l, pad, y);
    }
    let cw = WIDTH - 2 * pad;
    let (x0, w) = (pad + 14, cw - 28);
    let mut first = true;
    for vendor in [Vendor::Claude, Vendor::Codex, Vendor::Agy, Vendor::OpenCode] {
        let mine: Vec<(usize, &AccountRow)> = rows.iter().enumerate().filter(|(_, r)| r.vendor == vendor).collect();
        let dirs: Vec<(usize, &FolderRow)> = folders.iter().enumerate().filter(|(_, f)| f.vendor == vendor).collect();
        if mine.is_empty() && dirs.is_empty() {
            continue;
        }
        let has_dirs = matches!(vendor, Vendor::Claude | Vendor::Codex);
        if !first {
            y += 8;
        }
        first = false;
        let dir_h = if has_dirs { SUB + dirs.len() as i32 * FROW } else { 0 };
        let card = Rect::new(pad, y, cw, HEAD + mine.len() as i32 * ROW + dir_h);
        l.items.push(Item::Panel {
            r: card,
            surface: Surface::Card,
        });
        l.items.push(Item::Logo {
            r: Rect::new(x0, card.y + 11, 16, 16),
            vendor,
            mono: style == PanelStyle::Dots,
        });
        l.items.push(text(
            Rect::new(x0 + 24, card.y + 8, w - 24, 22),
            &crate::line::tool_label(vendor, ""),
            Ink::Primary,
            Font::Heading,
            Align::Left,
        ));
        if has_dirs {
            let r = Rect::new(x0 + w - 64, card.y + 7, 64, 24);
            let hit = Hit::AddFolder(vendor);
            l.items.push(Item::Action {
                r,
                text: "+ 폴더".into(),
                hit,
            });
            l.hits.push((r, hit));
        }
        for (k, (i, row)) in mine.iter().enumerate() {
            let ry = card.y + HEAD + k as i32 * ROW;
            l.items.push(Item::Rule {
                r: Rect::new(x0, ry, w, 1),
            });
            let hide_x = x0 + w - HIDE_W;
            let name_x = hide_x - 6 - NAME_W;
            let tw = name_x - 8 - x0;
            l.items.push(text(
                Rect::new(x0, ry + 8, tw, 18),
                &row.name,
                if row.hidden { Ink::Tertiary } else { Ink::Primary },
                Font::Body,
                Align::Left,
            ));
            l.items.push(text(
                Rect::new(x0, ry + 27, tw, 15),
                &row.status,
                if row.logged_in && !row.hidden {
                    Ink::Accent
                } else {
                    Ink::Tertiary
                },
                Font::Small,
                Align::Left,
            ));
            let buttons = [
                (name_x, NAME_W, "이름", Hit::Rename(*i)),
                (
                    hide_x,
                    HIDE_W,
                    if row.hidden { "보이기" } else { "숨기기" },
                    Hit::ToggleHidden(*i),
                ),
            ];
            for (bx, bw, label, hit) in buttons {
                let r = Rect::new(bx, ry + 12, bw, 26);
                l.items.push(Item::Action {
                    r,
                    text: label.into(),
                    hit,
                });
                l.hits.push((r, hit));
            }
        }
        if has_dirs {
            let sy = card.y + HEAD + mine.len() as i32 * ROW;
            l.items.push(Item::Rule {
                r: Rect::new(x0, sy, w, 1),
            });
            l.items.push(text(
                Rect::new(x0, sy + 6, w, 16),
                "폴더",
                Ink::Tertiary,
                Font::Small,
                Align::Left,
            ));
            for (k, (i, f)) in dirs.iter().enumerate() {
                let ry = sy + SUB + k as i32 * FROW;
                let mut bx = x0 + w;
                let mut buttons = Vec::new();
                if let Some(state) = f.statusline {
                    bx -= LINE_W;
                    let label = if state == Statusline::Ours {
                        "연결 해제"
                    } else {
                        "상태줄 연결"
                    };
                    buttons.push((bx, LINE_W, label, Hit::Statusline(*i)));
                    bx -= 6;
                }
                bx -= COPY_W;
                buttons.push((bx, COPY_W, "명령 복사", Hit::CopyLogin(*i)));
                let tw = bx - 8 - x0;
                l.items.push(text(
                    Rect::new(x0, ry + 4, tw, 18),
                    &f.name,
                    Ink::Primary,
                    Font::Body,
                    Align::Left,
                ));
                let sub = match f.statusline {
                    Some(Statusline::Ours) => format!("{} · 상태줄 연결됨", f.path),
                    _ => f.path.clone(),
                };
                l.items.push(text(
                    Rect::new(x0, ry + 23, tw, 15),
                    &sub,
                    Ink::Tertiary,
                    Font::Small,
                    Align::Left,
                ));
                for (bx, bw, label, hit) in buttons {
                    let r = Rect::new(bx, ry + 8, bw, 26);
                    l.items.push(Item::Action {
                        r,
                        text: label.into(),
                        hit,
                    });
                    l.hits.push((r, hit));
                }
            }
        }
        y = card.bottom();
    }
    y
}

fn settings(l: &mut Layout, ui: &UiConfig, autostart: bool, y: i32) -> i32 {
    const ROW: i32 = 52;
    let pad = side(ui.style);
    let cw = WIDTH - 2 * pad;
    let slate = ui.style == PanelStyle::Slate;
    let rows = if slate { 7 } else { 6 };
    let card = Rect::new(pad, y, cw, rows * ROW + 8);
    l.items.push(Item::Panel {
        r: card,
        surface: Surface::Card,
    });
    let (x0, w) = (card.x + 14, cw - 28);
    let mut y = card.y + 4;
    // 창 고정
    l.items.push(text(
        Rect::new(x0, y + 9, w - 60, 17),
        "창 고정",
        Ink::Primary,
        Font::Body,
        Align::Left,
    ));
    l.items.push(text(
        Rect::new(x0, y + 27, w - 60, 14),
        "다른 곳을 눌러도 닫히지 않습니다",
        Ink::Tertiary,
        Font::Small,
        Align::Left,
    ));
    l.items.push(Item::Switch {
        r: Rect::new(x0 + w - 38, y + 16, 38, 20),
        on: ui.pinned,
        hit: Hit::Pinned,
    });
    l.hits.push((Rect::new(card.x, y, cw, ROW), Hit::Pinned));
    y += ROW;
    l.items.push(Item::Rule {
        r: Rect::new(x0, y, w, 1),
    });
    l.items.push(text(
        Rect::new(x0, y + 9, w - 60, 17),
        "자동 시작",
        Ink::Primary,
        Font::Body,
        Align::Left,
    ));
    l.items.push(text(
        Rect::new(x0, y + 27, w - 60, 14),
        "Windows에 로그인하면 켜집니다",
        Ink::Tertiary,
        Font::Small,
        Align::Left,
    ));
    l.items.push(Item::Switch {
        r: Rect::new(x0 + w - 38, y + 16, 38, 20),
        on: autostart,
        hit: Hit::Autostart,
    });
    l.hits.push((Rect::new(card.x, y, cw, ROW), Hit::Autostart));
    y += ROW;
    let mut row = |l: &mut Layout, label: &str, options: &[(&str, Hit)], now: Hit| {
        l.items.push(Item::Rule {
            r: Rect::new(x0, y, w, 1),
        });
        let selected = options.iter().position(|(_, h)| *h == now).unwrap_or(0);
        choice_row(l, x0, y, w, label, options, selected);
        y += ROW;
    };
    row(
        l,
        "스타일",
        &[
            ("슬레이트", Hit::Style(PanelStyle::Slate)),
            ("링", Hit::Style(PanelStyle::Rings)),
            ("도트", Hit::Style(PanelStyle::Dots)),
            ("터미널", Hit::Style(PanelStyle::Terminal)),
        ],
        Hit::Style(ui.style),
    );
    row(
        l,
        "모드",
        &[
            ("시스템", Hit::Theme(ThemeChoice::System)),
            ("다크", Hit::Theme(ThemeChoice::Dark)),
            ("라이트", Hit::Theme(ThemeChoice::Light)),
        ],
        Hit::Theme(ui.theme),
    );
    // only slate draws bars; the other styles have their own rings, dots and blocks
    if slate {
        row(
            l,
            "막대 모양",
            &[
                ("칸", Hit::Bars(BarStyle::Segments)),
                ("선", Hit::Bars(BarStyle::Solid)),
            ],
            Hit::Bars(ui.bars),
        );
    }
    row(
        l,
        "위젯 위치",
        &[
            ("위", Hit::Widget(WidgetMode::Floating)),
            ("안", Hit::Widget(WidgetMode::Taskbar)),
            ("끔", Hit::Widget(WidgetMode::Off)),
        ],
        Hit::Widget(ui.widget),
    );
    row(
        l,
        "위젯 내용",
        &[("자세히", Hit::Compact(false)), ("간단히", Hit::Compact(true))],
        Hit::Compact(ui.compact),
    );
    card.bottom()
}

fn choice_row(l: &mut Layout, x0: i32, y: i32, w: i32, label: &str, options: &[(&str, Hit)], selected: usize) {
    let ow = if options.len() > 3 { 52 } else { 56 };
    let cw = ow * options.len() as i32;
    l.items.push(text(
        Rect::new(x0, y + 17, w - cw - 4, 18),
        label,
        Ink::Primary,
        Font::Body,
        Align::Left,
    ));
    let r = Rect::new(x0 + w - cw, y + 12, cw, 28);
    l.items.push(Item::Choice {
        r,
        options: options.iter().map(|(t, h)| ((*t).to_owned(), *h)).collect(),
        selected,
    });
    for (i, (_, hit)) in options.iter().enumerate() {
        l.hits.push((Rect::new(r.x + ow * i as i32, r.y, ow, r.h), *hit));
    }
}

/// Taskbar widget height in 96-DPI pixels for a taskbar `taskbar_h` tall (40 normal, 30 with small buttons).
pub fn widget_height(taskbar_h: i32) -> i32 {
    (taskbar_h - 4).clamp(24, 40)
}

/// The taskbar strip, `h` tall: per tool its logo and the 5-hour and weekly windows in the style's own way, plus
/// (unless `compact`) the 5-hour time left. agy's non-Gemini groups stay in the panel only, to keep the strip short.
pub fn widget_layout(groups: &[PanelGroup], h: i32, compact: bool, bars: BarStyle, style: PanelStyle) -> Layout {
    let mut l = Layout::new(0, h);
    // only the account logged in now: the other login of a tool cannot be used without switching
    let cells: Vec<&PanelGroup> = groups
        .iter()
        .filter(|g| g.active && !g.rows.is_empty() && !g.title.starts_with("agy:"))
        .collect();
    let gap = if cells.len() > 3 { 8 } else { 14 };
    let mut x = 10;
    for g in &cells {
        let (five, week) = (find(g, "5시간"), find(g, "주간"));
        let left = five.map(|r| r.countdown.clone()).unwrap_or_default();
        let mid = h / 2;
        match style {
            PanelStyle::Slate => {
                l.items.push(Item::Logo {
                    r: Rect::new(x, (h - 16) / 2, 16, 16),
                    vendor: g.vendor,
                    mono: false,
                });
                x += 22;
                l.items.push(text(
                    Rect::new(x, 0, 36, h),
                    &five.map(pct).unwrap_or_default(),
                    Ink::Primary,
                    Font::Number,
                    Align::Right,
                ));
                x += 42;
                let bh = if h <= 28 { 2 } else { 3 };
                for (row, by) in [(five, mid - bh - 1), (week, mid + 1)] {
                    l.items.push(Item::Bar {
                        r: Rect::new(x, by, 40, bh),
                        used: row.and_then(|r| r.used),
                        level: row.map_or(Level::Unknown, |r| r.level),
                        style: bars,
                    });
                }
                x += 40;
                if !compact {
                    l.items.push(text(
                        Rect::new(x + 7, 0, 40, h),
                        &left,
                        Ink::Secondary,
                        Font::Tiny,
                        Align::Left,
                    ));
                    x += 47;
                }
            }
            PanelStyle::Rings => {
                // the logo, then the 5-hour and the weekly ring side by side with the number inside
                l.items.push(Item::Logo {
                    r: Rect::new(x, (h - 14) / 2, 14, 14),
                    vendor: g.vendor,
                    mono: false,
                });
                x += 19;
                let big = (h - 6).clamp(20, 32);
                for (k, row) in [five, week].into_iter().enumerate() {
                    if k > 0 {
                        x += 4;
                    }
                    // the 5-hour ring a little smaller than the weekly one, as in the panel
                    let d = if k == 0 { (big - 4).max(18) } else { big };
                    let stroke = if d <= 22 { 2 } else { 3 };
                    let r = Rect::new(x, (h - d) / 2, d, d);
                    l.items.push(Item::Ring {
                        r,
                        stroke,
                        used: row.and_then(|r| r.used),
                        level: row.map_or(Level::Unknown, |r| r.level),
                    });
                    let n = row.and_then(|r| r.used).map(|u| format!("{u:.0}")).unwrap_or_default();
                    let (font, n) = ring_number(n, d - 1 - 2 * stroke);
                    l.items.push(text(r, &n, Ink::Primary, font, Align::Center));
                    x += d;
                }
                if !compact {
                    l.items.push(text(
                        Rect::new(x + 7, 0, 40, h),
                        &left,
                        Ink::Secondary,
                        Font::Tiny,
                        Align::Left,
                    ));
                    x += 47;
                }
            }
            PanelStyle::Dots => {
                l.items.push(Item::Logo {
                    r: Rect::new(x, (h - 14) / 2, 14, 14),
                    vendor: g.vendor,
                    mono: true,
                });
                x += 20;
                let nh = (h - 18).clamp(12, 20) / 7 * 7;
                let box_w = dot_text_w("100", nh);
                l.items.push(Item::DotText {
                    r: Rect::new(x, (h - nh) / 2, box_w, nh),
                    text: five.and_then(|r| r.used).map(|u| format!("{u:.0}")).unwrap_or_default(),
                    ink: Ink::Level(five.map_or(Level::Unknown, |r| r.level)),
                    align: Align::Right,
                });
                x += box_w + 7;
                let ds = if h <= 26 { 2 } else { 3 };
                for (row, by) in [(five, mid - ds - 1), (week, mid + 1)] {
                    l.items.push(Item::DotBar {
                        r: Rect::new(x, by, 10 * ds + 9 * 2, ds),
                        used: row.and_then(|r| r.used),
                        level: row.map_or(Level::Unknown, |r| r.level),
                        count: 10,
                    });
                }
                x += 10 * ds + 18;
                if !compact {
                    l.items.push(text(
                        Rect::new(x + 7, 0, 40, h),
                        &left,
                        Ink::Secondary,
                        Font::Tiny,
                        Align::Left,
                    ));
                    x += 47;
                }
            }
            PanelStyle::Terminal => {
                l.items.push(Item::Logo {
                    r: Rect::new(x, (h - 14) / 2, 14, 14),
                    vendor: g.vendor,
                    mono: false,
                });
                x += 20;
                let rh = (h - 2) / 2;
                for (slot, row) in [five, week].into_iter().enumerate() {
                    let Some(row) = row else { continue };
                    let y = 1 + slot as i32 * rh;
                    l.items.push(text(
                        Rect::new(x, y, 28, rh),
                        &pct(row),
                        Ink::Level(row.level),
                        Font::Number,
                        Align::Right,
                    ));
                    l.items.push(Item::BlockBar {
                        r: Rect::new(x + 32, y + (rh - 7) / 2, 49, 7),
                        used: row.used,
                        level: row.level,
                    });
                    if !compact {
                        l.items.push(text(
                            Rect::new(x + 86, y, 40, rh),
                            &row.countdown,
                            Ink::Secondary,
                            Font::Tiny,
                            Align::Left,
                        ));
                    }
                }
                x += if compact { 81 } else { 126 };
            }
        }
        x += gap;
    }
    // nothing to show: no window at all, not an empty stub
    l.w = if cells.is_empty() { 0 } else { x - gap + 10 };
    l.hits.push((Rect::new(0, 0, l.w, h), Hit::Pin));
    l
}

/// The strip's number for a ring whose hole is `hole` pixels wide: in the number face if it fits, else the tiny one,
/// else none — a full red ring says it alone. Digit widths measured with GDI at 96 DPI: Segoe UI semibold 13 px
/// "100" = 24 px (8 a digit), regular 11 px "100" = 18 px (6 a digit); both grow with the scale like the hole.
fn ring_number(n: String, hole: i32) -> (Font, String) {
    let digits = n.chars().count() as i32;
    if digits * 8 <= hole {
        (Font::Number, n)
    } else if digits * 6 <= hole {
        (Font::Tiny, n)
    } else {
        (Font::Tiny, String::new())
    }
}

fn text(r: Rect, text: &str, ink: Ink, font: Font, align: Align) -> Item {
    Item::Text {
        r,
        text: text.into(),
        ink,
        font,
        align,
    }
}

/// Top-left corner for a window of `size` next to the tray `icon`, all in screen pixels: on the side away from the
/// taskbar, kept `gap` inside the monitor's work area (the screen minus the taskbar).
pub fn place(icon: Rect, size: (i32, i32), monitor: Rect, work: Rect, gap: i32) -> (i32, i32) {
    let (w, h) = size;
    let (icx, icy) = (icon.x + icon.w / 2, icon.y + icon.h / 2);
    let taskbar_side = (work.x > monitor.x || work.right() < monitor.right()) && !work.contains(icx, icy);
    let (x, y) = if taskbar_side {
        // taskbar on the left or right edge
        let x = if icx < work.x {
            work.x + gap
        } else {
            work.right() - w - gap
        };
        (x, icy - h / 2)
    } else {
        // taskbar at the bottom or top, or the icon in the overflow flyout: above it, or below it near the top
        let y = if icy < monitor.y + monitor.h / 2 {
            icon.bottom() + gap
        } else {
            icon.y - h - gap
        };
        (icx - w / 2, y)
    };
    clamp_into((x, y), size, work, gap)
}

/// Keeps a window of `size` at `pos` inside `work`, `gap` from its edges (a saved position on a monitor that has
/// changed since).
pub fn clamp_into(pos: (i32, i32), size: (i32, i32), work: Rect, gap: i32) -> (i32, i32) {
    let (w, h) = size;
    (
        pos.0.clamp(work.x + gap, (work.right() - w - gap).max(work.x + gap)),
        pos.1.clamp(work.y + gap, (work.bottom() - h - gap).max(work.y + gap)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLES: [PanelStyle; 4] = [
        PanelStyle::Slate,
        PanelStyle::Rings,
        PanelStyle::Dots,
        PanelStyle::Terminal,
    ];

    fn row(label: &'static str, used: f64, note: &str, countdown: &str) -> PanelRow {
        PanelRow {
            label,
            used: Some(used),
            level: if used >= 85.0 {
                Level::Danger
            } else if used >= 60.0 {
                Level::Warn
            } else {
                Level::Ok
            },
            note: note.into(),
            elapsed: (!countdown.is_empty()).then_some(0.5),
            countdown: countdown.into(),
        }
    }

    fn group(title: &str, rows: usize) -> PanelGroup {
        let all = [
            row("5시간", 78.0, "20:50 초기화", "55m"),
            row("주간", 49.0, "12/13 04:00 초기화", "5d 8h"),
            row("월간", 3.0, "01/05 19:04 초기화", "28d 23h"),
        ];
        PanelGroup {
            vendor: Vendor::Claude,
            title: title.into(),
            account: title.rsplit(" · ").next().unwrap_or(title).into(),
            live: true,
            age: "방금".into(),
            rows: all.into_iter().take(rows).collect(),
            note: None,
            active: true,
        }
    }

    fn input<'a>(groups: &'a [PanelGroup], tab: Tab, ui: &'a UiConfig) -> Input<'a> {
        Input {
            groups,
            accounts: &[],
            made_at: "16:10",
            reading: false,
            tab,
            ui,
            autostart: false,
            folders: &[],
            notice: None,
        }
    }

    fn inside(l: &Layout, w: i32) {
        for item in &l.items {
            let r = item.rect();
            // the terminal frame's label sits across its top edge, still inside the panel
            assert!(
                r.x >= 0 && r.right() <= w && r.y >= 0 && r.bottom() <= l.h,
                "{item:?} outside {w}×{}",
                l.h
            );
        }
    }

    fn mixed(n: usize) -> Vec<PanelGroup> {
        let mut gs: Vec<PanelGroup> = (0..n).map(|i| group(&format!("Tool {i}"), 1 + i % 3)).collect();
        if n > 1 {
            // an account with nothing read yet, and a window that just reset
            gs[1].rows.clear();
            gs[1].note = Some("아직 조회 안 함".into());
        }
        if let Some(r) = gs.get_mut(0).and_then(|g| g.rows.get_mut(0)) {
            *r = PanelRow {
                label: "5시간",
                used: Some(0.0),
                level: Level::Ok,
                note: "초기화됨".into(),
                countdown: String::new(),
                elapsed: None,
            };
        }
        gs
    }

    #[test]
    fn every_style_fits_one_to_six_tools() {
        for style in STYLES {
            let ui = UiConfig {
                style,
                ..UiConfig::default()
            };
            for n in 0..=6 {
                let gs = mixed(n);
                let l = layout(&input(&gs, Tab::Usage, &ui));
                inside(&l, WIDTH);
                assert!(l.h < 1400, "{style:?} {n}: {}", l.h);
                assert_eq!(l.hit(WIDTH - side(style) - 6, 24), Some(Hit::Close), "{style:?}");
                assert!(l.drag.contains(40, 20), "{style:?}");
                let logos = l.items.iter().filter(|i| matches!(i, Item::Logo { .. })).count();
                // slate names each tool once, over its accounts' cards (these are all Claude)
                let want = if style == PanelStyle::Slate {
                    usize::from(n > 0)
                } else {
                    n
                };
                assert_eq!(logos, want, "{style:?} {n}");
                // nothing shows a dash for a reset window
                for item in &l.items {
                    if let Item::Text { text, .. } | Item::DotText { text, .. } = item {
                        assert!(!text.contains('–') && !text.contains("바닥"), "{style:?}: {text}");
                    }
                }
            }
        }
    }

    #[test]
    fn slate_puts_an_account_on_one_line_under_its_tool() {
        let ui = UiConfig::default();
        let mut gs = vec![group("Claude · default", 2), group("Claude · work", 2), group("GPT", 2)];
        gs[2].vendor = Vendor::Codex;
        gs[2].account = "업무".into();
        gs[1].live = false;
        let l = layout(&input(&gs, Tab::Usage, &ui));
        inside(&l, WIDTH);
        let texts: Vec<(&str, Rect, Ink)> = l
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, r, ink, .. } => Some((text.as_str(), *r, *ink)),
                _ => None,
            })
            .collect();
        let find = |s: &str| {
            texts
                .iter()
                .find(|(t, ..)| *t == s)
                .unwrap_or_else(|| panic!("no {s}: {texts:?}"))
        };
        // one heading per tool, the account's own name on its card
        assert_eq!(texts.iter().filter(|(t, ..)| *t == "Claude").count(), 1);
        assert_eq!(texts.iter().filter(|(t, ..)| *t == "GPT").count(), 1);
        find("업무");
        let (_, name, _) = find("default");
        assert!(find("work").1.y > name.y);
        // 5 hours and the week side by side, right of the name, the percent in the level's colour
        let pcts: Vec<&(&str, Rect, Ink)> = texts.iter().filter(|(t, ..)| *t == "78%" || *t == "49%").collect();
        assert_eq!(pcts.len(), 6);
        assert_eq!(pcts[0].1.y, pcts[1].1.y, "same line");
        assert!(pcts[0].1.x > name.right() && pcts[1].1.x > pcts[0].1.x);
        assert_eq!(pcts[0].2, Ink::Level(Level::Warn));
        assert_eq!(pcts[1].2, Ink::Level(Level::Ok));
        // a straight bar and a time ring per window; only the old reading is marked
        let solid = UiConfig {
            bars: BarStyle::Solid,
            ..UiConfig::default()
        };
        let l2 = layout(&input(&gs, Tab::Usage, &solid));
        let bars = l2
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Bar {
                        style: BarStyle::Solid,
                        ..
                    }
                )
            })
            .count();
        let clocks = l2.items.iter().filter(|i| matches!(i, Item::Clock { .. })).count();
        assert_eq!((bars, clocks), (6, 6));
        let stale = l
            .items
            .iter()
            .filter(|i| matches!(i, Item::Pill { text, .. } if text == "오래됨"))
            .count();
        assert_eq!(stale, 0, "the age says it; no badge");
    }

    #[test]
    fn slate_puts_three_windows_on_one_line_too() {
        let ui = UiConfig::default();
        let mut g = group("OpenCode", 3);
        g.vendor = Vendor::OpenCode;
        let l = layout(&input(std::slice::from_ref(&g), Tab::Usage, &ui));
        inside(&l, WIDTH);
        let pcts: Vec<Rect> = l
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, r, .. } if text.ends_with('%') => Some(*r),
                _ => None,
            })
            .collect();
        assert_eq!(pcts.len(), 3);
        assert!(pcts.iter().all(|r| r.y == pcts[0].y), "{pcts:?}");
        assert!(pcts[0].right() <= pcts[1].x && pcts[1].right() <= pcts[2].x);
        // "100%" in the heading face is 36 px wide
        assert!(pcts.iter().all(|r| r.w >= 36), "{pcts:?}");
        let cards = l
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i,
                    Item::Panel {
                        surface: Surface::Card,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(cards, 1);
    }

    #[test]
    fn slate_names_an_empty_card_by_its_account_and_gives_the_note_the_full_width() {
        let mut empty = group("Gemini", 0);
        empty.vendor = Vendor::Agy;
        empty.account = "work".into();
        empty.age = String::new();
        empty.note = Some("아직 조회 안 함".into());
        let mut models = group("Gemini", 2);
        models.vendor = Vendor::Agy;
        models.account = "work".into();
        let ui = UiConfig::default();
        let l = layout(&input(std::slice::from_ref(&empty), Tab::Usage, &ui));
        inside(&l, WIDTH);
        let has = |l: &Layout, s: &str| {
            l.items
                .iter()
                .any(|i| matches!(i, Item::Text { text, .. } if text == s))
        };
        assert!(has(&l, "work"), "the account, not the tool's fallback title");
        let note = l.items.iter().find_map(|i| match i {
            Item::Wrapped { r, .. } => Some(*r),
            _ => None,
        });
        assert_eq!(note.map(|r| r.w), Some(WIDTH - 48));
        let l = layout(&input(std::slice::from_ref(&models), Tab::Usage, &ui));
        assert!(
            has(&l, "Gemini") && !has(&l, "work"),
            "agy cards with readings are model groups"
        );
    }

    #[test]
    fn a_reset_window_reads_zero_percent() {
        let gs = mixed(1);
        for style in STYLES {
            let ui = UiConfig {
                style,
                ..UiConfig::default()
            };
            let l = layout(&input(&gs, Tab::Usage, &ui));
            let zero = l.items.iter().any(|i| match i {
                Item::Text { text, .. } => text == "0%" || text.starts_with("0% ") || text.contains(" 0%"),
                Item::DotText { text, .. } => text == "0",
                _ => false,
            });
            assert!(zero, "{style:?}");
        }
    }

    #[test]
    fn tiles_and_cards_do_not_overlap() {
        for style in STYLES {
            let ui = UiConfig {
                style,
                ..UiConfig::default()
            };
            let gs = mixed(5);
            let l = layout(&input(&gs, Tab::Usage, &ui));
            let boxes: Vec<Rect> = l
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Panel {
                        r,
                        surface: Surface::Card | Surface::Tile,
                    }
                    | Item::OutlineBox { r, .. } => Some(*r),
                    _ => None,
                })
                .collect();
            for (i, a) in boxes.iter().enumerate() {
                for b in &boxes[i + 1..] {
                    let apart = a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y;
                    assert!(apart, "{style:?}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn settings_show_the_current_choices_and_are_clickable() {
        for style in STYLES {
            let ui = UiConfig {
                pinned: false,
                style,
                theme: ThemeChoice::Light,
                ..UiConfig::default()
            };
            let l = layout(&input(&[], Tab::Settings, &ui));
            inside(&l, WIDTH);
            assert!(l.items.iter().any(|i| matches!(i, Item::Switch { on: false, .. })));
            let choices: Vec<usize> = l
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Choice { selected, .. } => Some(*selected),
                    _ => None,
                })
                .collect();
            let bars_row = style == PanelStyle::Slate;
            assert_eq!(choices.len(), if bars_row { 5 } else { 4 }, "막대 모양 only for slate");
            assert_eq!(choices[0], STYLES.iter().position(|s| *s == style).unwrap());
            assert_eq!(choices[1], 2, "라이트 is the third");
            for target in [
                Hit::Style(PanelStyle::Rings),
                Hit::Theme(ThemeChoice::Dark),
                Hit::Compact(true),
            ] {
                let (r, _) = l.hits.iter().find(|(_, h)| *h == target).unwrap();
                assert_eq!(l.hit(r.x + 3, r.y + 3), Some(target));
            }
            assert!(
                l.items
                    .iter()
                    .any(|i| matches!(i, Item::Button { glyph, on: false, .. } if *glyph == GLYPH_PIN))
            );
        }
    }

    #[test]
    fn strips_have_a_cell_per_tool_and_fit_every_taskbar_height() {
        let mut agy_other = group("agy:Claude", 2);
        agy_other.vendor = Vendor::Agy;
        let empty = PanelGroup {
            rows: Vec::new(),
            ..group("GPT", 0)
        };
        let groups = [
            group("Claude", 2),
            agy_other,
            empty,
            group("Gemini", 2),
            group("OpenCode", 3),
        ];
        for style in STYLES {
            for h in [24, 30, 36, 40] {
                let full = widget_layout(&groups, h, false, BarStyle::Segments, style);
                let small = widget_layout(&groups, h, true, BarStyle::Segments, style);
                assert!(
                    small.w < full.w && full.w < 560,
                    "{style:?} {h}: {} {}",
                    small.w,
                    full.w
                );
                for l in [&full, &small] {
                    for item in &l.items {
                        let r = item.rect();
                        assert!(
                            r.x >= 0 && r.right() <= l.w && r.y >= 0 && r.bottom() <= h,
                            "{style:?} {h}: {item:?}"
                        );
                    }
                }
                let cells = full.items.iter().filter(|i| matches!(i, Item::Logo { .. })).count();
                assert_eq!(
                    cells, 3,
                    "{style:?}: agy's other groups and empty accounts are left out"
                );
                let times: Vec<&str> = groups
                    .iter()
                    .flat_map(|g| &g.rows)
                    .map(|r| r.countdown.as_str())
                    .collect();
                assert!(
                    small
                        .items
                        .iter()
                        .all(|i| !matches!(i, Item::Text { text, .. } if times.contains(&text.as_str()))),
                    "{style:?}: compact drops the time left"
                );
            }
        }
        assert_eq!(widget_layout(&[], 36, false, BarStyle::Solid, PanelStyle::Slate).w, 0);
        assert_eq!(widget_height(40), 36);
        assert_eq!(widget_height(30), 26);
    }

    #[test]
    fn long_names_stay_inside_every_style() {
        let mut g = group("Claude · my-very-long-account-name-for-work", 2);
        g.age = "12시간 전".into();
        let gs = [g];
        for style in STYLES {
            let ui = UiConfig {
                style,
                ..UiConfig::default()
            };
            let l = layout(&input(&gs, Tab::Usage, &ui));
            inside(&l, WIDTH);
            if let Some(Item::OutlineBox { r, gap_x, gap_w }) =
                l.items.iter().find(|i| matches!(i, Item::OutlineBox { .. }))
            {
                assert!(gap_x + gap_w <= r.right() - 10, "the label gap stays inside the frame");
            }
        }
    }

    #[test]
    fn rings_stand_side_by_side_with_their_percent_and_name() {
        let ui = UiConfig {
            style: PanelStyle::Rings,
            ..UiConfig::default()
        };
        // Claude (5 hours, week), OpenCode (5 hours, week, month), one with a single window, one with none
        let mut none = group("Empty", 0);
        none.note = Some("아직 조회 안 함".into());
        let mut claude = group("Claude", 2);
        claude.rows[0].used = Some(100.0);
        let gs = [claude, group("OpenCode Go", 3), group("One", 1), none];
        let l = layout(&input(&gs, Tab::Usage, &ui));
        inside(&l, WIDTH);
        let strokes: Vec<(Rect, i32)> = l
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Ring { r, stroke, .. } => Some((*r, *stroke)),
                _ => None,
            })
            .collect();
        let rings: Vec<Rect> = strokes.iter().map(|(r, _)| *r).collect();
        // the 5-hour ring is the smaller one, on the same line as the weekly one
        let (five, week) = (rings[0], rings[1]);
        assert!(
            five.w < week.w && five.y + five.h / 2 == week.y + week.h / 2,
            "{five:?} {week:?}"
        );
        assert_eq!(rings.len(), 2 + 2 + 1, "two rings at most per tool");
        let tiles: Vec<Rect> = l
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Panel {
                    r,
                    surface: Surface::Tile,
                } => Some(*r),
                _ => None,
            })
            .collect();
        assert_eq!(tiles.len(), 4);
        for (i, a) in rings.iter().enumerate() {
            assert!(
                tiles
                    .iter()
                    .any(|t| a.x >= t.x + 4 && a.right() <= t.right() - 4 && a.bottom() < t.bottom()),
                "{a:?} inside a tile"
            );
            for b in &rings[i + 1..] {
                assert!(a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y, "{a:?} {b:?}");
            }
            // the percent sits inside its ring and fits its hole; widths measured with GDI at 96 DPI: heading
            // (Segoe UI semibold 13) "100%" = 36 px, "68%" = 28; body (regular 12) "100%" = 28
            let hole = a.w - 1 - 2 * strokes[i].1;
            let (text, font) = l
                .items
                .iter()
                .find_map(|t| match t {
                    Item::Text { r, text, font, .. } if r == a => Some((text, *font)),
                    _ => None,
                })
                .expect("a percent in every ring");
            let (digit, sign) = if font == Font::Heading { (8.5, 11.0) } else { (7.0, 8.0) };
            let w = text.chars().map(|c| if c == '%' { sign } else { digit }).sum::<f64>();
            assert!(w <= f64::from(hole), "{text} ({w}) in {hole}");
        }
        let texts: Vec<&str> = l
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        for want in [
            "100%",
            "78%",
            "49%",
            "5시간",
            "주간",
            "55m",
            "5d 8h",
            "월간 3% · 28d 23h",
        ] {
            assert!(texts.contains(&want), "{want} in {texts:?}");
        }
        assert!(!texts.iter().any(|t| t.contains("바깥")), "no legend needed");
        // the hint of a tool with nothing read gets the room left in its tile, not two lines
        assert!(
            l.items
                .iter()
                .any(|i| matches!(i, Item::Wrapped { r, text } if text == "아직 조회 안 함" && r.h >= 80))
        );
        // a name is not shortened to make room for the age
        for i in &l.items {
            if let Item::Text {
                r,
                font: Font::Heading,
                text,
                ..
            } = i
                && !text.ends_with('%')
                && !text.is_empty()
            {
                assert!(r.w >= 110, "{text}: {r:?}");
            }
        }
    }

    #[test]
    fn strip_numbers_fit_their_ring() {
        let mut g = group("Claude", 2);
        g.rows[0].used = Some(100.0);
        g.rows[0].level = Level::Danger;
        for h in [24, 26, 30, 32, 36, 40] {
            let l = widget_layout(std::slice::from_ref(&g), h, false, BarStyle::Solid, PanelStyle::Rings);
            for i in &l.items {
                let Item::Ring { r, stroke, .. } = i else { continue };
                let hole = r.w - 1 - 2 * stroke;
                for t in &l.items {
                    if let Item::Text { r: tr, text, font, .. } = t
                        && tr == r
                    {
                        let per = if *font == Font::Number { 8 } else { 6 };
                        assert!(text.chars().count() as i32 * per <= hole, "{h}: {text} in {hole}");
                    }
                }
            }
        }
        assert_eq!(ring_number("100".into(), 15), (Font::Tiny, String::new()));
        assert_eq!(ring_number("100".into(), 21), (Font::Tiny, "100".into()));
        assert_eq!(ring_number("100".into(), 25), (Font::Number, "100".into()));
        assert_eq!(ring_number("68".into(), 15), (Font::Tiny, "68".into()));
        assert_eq!(ring_number("68".into(), 16), (Font::Number, "68".into()));
    }

    #[test]
    fn the_accounts_tab_lists_every_account_with_its_buttons() {
        let row = |vendor, id: &str, name: &str, logged_in, hidden| AccountRow {
            vendor,
            id: id.into(),
            name: name.into(),
            status: if logged_in {
                "지금 로그인됨 · 방금"
            } else {
                "3시간 전"
            }
            .into(),
            logged_in,
            hidden,
        };
        let rows = [
            row(Vendor::Claude, "id:a", "개인", true, false),
            row(Vendor::Claude, "id:b", "회사-아주-긴-이름-그대로-넣어-봄", false, true),
            row(Vendor::Codex, "c:\\x", "default", false, false),
            row(Vendor::Agy, "id:c", "ab…1@gmail.com", true, false),
            row(Vendor::Agy, "id:d", "cd…2@gmail.com", false, false),
            row(Vendor::OpenCode, "opencode", "default", false, false),
        ];
        for style in STYLES {
            let ui = UiConfig {
                style,
                ..UiConfig::default()
            };
            let l = layout(&Input {
                accounts: &rows,
                ..input(&[], Tab::Accounts, &ui)
            });
            inside(&l, WIDTH);
            assert!(l.h < 900, "{style:?}: {}", l.h);
            for (i, r) in rows.iter().enumerate() {
                for hit in [Hit::Rename(i), Hit::ToggleHidden(i)] {
                    let (at, _) = l.hits.iter().find(|(_, h)| *h == hit).expect("a button per account");
                    assert_eq!(l.hit(at.x + 2, at.y + 2), Some(hit), "{style:?}");
                }
                let hide = if r.hidden { "보이기" } else { "숨기기" };
                assert!(l.items.iter().any(
                    |it| matches!(it, Item::Action { text, hit, .. } if text == hide && *hit == Hit::ToggleHidden(i))
                ));
            }
            // a card per tool, logos once each
            let logos = l.items.iter().filter(|i| matches!(i, Item::Logo { .. })).count();
            assert_eq!(logos, 4, "{style:?}");
            // the three tabs are all there
            for tab in [Tab::Usage, Tab::Accounts, Tab::Settings] {
                assert!(l.hits.iter().any(|(_, h)| *h == Hit::Tab(tab)), "{style:?}");
            }
        }
    }

    #[test]
    fn dot_text_width_follows_its_height() {
        assert_eq!(dot_text_w("", 28), 0);
        assert_eq!(dot_text_w("7", 28), 20);
        assert_eq!(dot_text_w("78", 28), 44);
        assert_eq!(dot_text_w("HEADROOM", 14), 94);
    }

    #[test]
    fn panel_sits_beside_the_taskbar_inside_the_work_area() {
        let monitor = Rect::new(0, 0, 1920, 1080);
        let size = (400, 300);
        // bottom taskbar, icon near the clock
        let bottom = Rect::new(0, 0, 1920, 1040);
        assert_eq!(
            place(Rect::new(1800, 1050, 24, 24), size, monitor, bottom, 8),
            (1512, 732)
        );
        // top taskbar
        let top = Rect::new(0, 40, 1920, 1040);
        assert_eq!(place(Rect::new(1800, 6, 24, 24), size, monitor, top, 8).1, 48);
        // left taskbar
        let left = Rect::new(60, 0, 1860, 1080);
        assert_eq!(place(Rect::new(18, 1000, 24, 24), size, monitor, left, 8), (68, 772));
        // right taskbar
        let right = Rect::new(0, 0, 1860, 1080);
        assert_eq!(
            place(Rect::new(1878, 500, 24, 24), size, monitor, right, 8),
            (1452, 362)
        );
        // overflow flyout above a bottom taskbar: above the icon itself
        assert_eq!(
            place(Rect::new(1700, 980, 24, 24), size, monitor, bottom, 8),
            (1512, 672)
        );
        // a second monitor to the left, with negative coordinates
        let m2 = Rect::new(-1280, 0, 1280, 1024);
        let w2 = Rect::new(-1280, 0, 1280, 984);
        let (x, y) = place(Rect::new(-100, 990, 24, 24), size, m2, w2, 8);
        assert!(x >= -1280 + 8 && x + 400 <= -8 && y + 300 <= 984 - 8, "({x}, {y})");
        // a saved position off the screen comes back inside
        assert_eq!(clamp_into((5000, -50), size, bottom, 0), (1520, 0));
    }
}
