//! The tray panel's layout in 96-DPI pixels inside the card (the window adds its shadow and multiplies by its
//! scale): a header with buttons, tabs, and either the usage cards or the settings; plus where the panel sits next to
//! the taskbar. Pure, so it is tested without a screen.

use crate::model::Vendor;
use crate::tray_view::{Level, PanelGroup, PanelRow};
use crate::ui_config::{BarStyle, ThemeChoice, UiConfig, WidgetMode};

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
    Theme(ThemeChoice),
    Bars(BarStyle),
    /// Where the taskbar widget is.
    Widget(WidgetMode),
    /// The widget leaves out the time left.
    Compact(bool),
}

/// Text colour roles; the window maps them to the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Primary,
    Secondary,
    Tertiary,
    Accent,
    Level(Level),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    /// "Headroom".
    Title,
    /// A tool's name.
    Heading,
    Body,
    Small,
    /// The big percent in a tile.
    Hero,
    /// Taskbar widget numbers (fixed-width digits).
    Number,
    /// Taskbar widget time left.
    Tiny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
}

/// Surfaces stacked on the panel: a raised card, and a recessed tile inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Card,
    Tile,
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
    /// The tool's mark: a tinted rounded square with its letter.
    Mark {
        r: Rect,
        vendor: Vendor,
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
}

/// What the panel shows.
pub struct Input<'a> {
    pub groups: &'a [PanelGroup],
    pub made_at: &'a str,
    pub reading: bool,
    pub tab: Tab,
    pub ui: &'a UiConfig,
}

/// Card width.
pub const WIDTH: i32 = 360;
/// Corner radius of the panel.
pub const RADIUS: i32 = 12;
const PAD: i32 = 12;
const HEADER: i32 = 48;
const TABS: i32 = 34;
const TILE_H: i32 = 80;

// Segoe MDL2 Assets glyphs
const GLYPH_REFRESH: char = '\u{E72C}';
const GLYPH_PIN: char = '\u{E718}';
const GLYPH_PINNED: char = '\u{E840}';
const GLYPH_CLOSE: char = '\u{E8BB}';

pub fn layout(input: &Input) -> Layout {
    let mut l = Layout {
        w: WIDTH,
        h: 0,
        items: Vec::new(),
        hits: Vec::new(),
        drag: Rect::default(),
    };
    // header
    l.items.push(text(
        Rect::new(16, 14, 100, 20),
        "Headroom",
        Ink::Primary,
        Font::Title,
        Align::Left,
    ));
    let tools = input.groups.iter().filter(|g| !g.rows.is_empty()).count();
    if tools > 0 {
        l.items.push(Item::Pill {
            r: Rect::new(104, 15, 52, 18),
            text: format!("{tools}개 도구"),
            ink: Ink::Accent,
        });
    }
    let buttons = [
        (GLYPH_REFRESH, input.reading, Hit::Refresh),
        (
            if input.ui.pinned { GLYPH_PINNED } else { GLYPH_PIN },
            input.ui.pinned,
            Hit::Pin,
        ),
        (GLYPH_CLOSE, false, Hit::Close),
    ];
    let mut bx = WIDTH - PAD - 28 * buttons.len() as i32 - 4 * (buttons.len() as i32 - 1);
    l.drag = Rect::new(0, 0, bx - 4, HEADER);
    for (glyph, on, hit) in buttons {
        let r = Rect::new(bx, 10, 28, 28);
        l.items.push(Item::Button { r, glyph, on, hit });
        l.hits.push((r, hit));
        bx += 32;
    }
    // tabs
    let mut tx = 16;
    for (name, tab, w) in [("사용량", Tab::Usage, 52), ("설정", Tab::Settings, 40)] {
        let r = Rect::new(tx, HEADER, w, TABS);
        l.items.push(Item::Tab {
            r,
            text: name.into(),
            active: input.tab == tab,
            hit: Hit::Tab(tab),
        });
        l.hits.push((r, Hit::Tab(tab)));
        tx += w + 12;
    }
    let status = if input.reading {
        "읽는 중…".to_owned()
    } else {
        format!("{} 기준", input.made_at)
    };
    l.items.push(text(
        Rect::new(WIDTH - 16 - 120, HEADER, 120, TABS),
        &status,
        Ink::Tertiary,
        Font::Small,
        Align::Right,
    ));
    l.items.push(Item::Rule {
        r: Rect::new(0, HEADER + TABS, WIDTH, 1),
    });
    let mut y = HEADER + TABS + 1 + PAD;
    y = match input.tab {
        Tab::Usage => usage(&mut l, input.groups, y, input.ui.bars),
        Tab::Settings => settings(&mut l, input.ui, y),
    };
    l.h = y + PAD;
    l
}

fn usage(l: &mut Layout, groups: &[PanelGroup], mut y: i32, bars: BarStyle) -> i32 {
    let cw = WIDTH - 2 * PAD;
    if groups.is_empty() {
        l.items.push(Item::Wrapped {
            r: Rect::new(PAD + 4, y, cw - 8, 20),
            text: "아직 읽은 값이 없습니다".into(),
        });
        return y + 20;
    }
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            y += 10;
        }
        let body = if g.rows.is_empty() {
            36
        } else {
            g.rows.len().div_ceil(2) as i32 * (TILE_H + 8) - 8
        };
        let card = Rect::new(PAD, y, cw, 48 + body + 12);
        l.items.push(Item::Panel {
            r: card,
            surface: Surface::Card,
        });
        let (x0, y0) = (card.x + 12, card.y + 12);
        l.items.push(Item::Mark {
            r: Rect::new(x0, y0 + 1, 24, 24),
            vendor: g.vendor,
        });
        l.items.push(text(
            Rect::new(x0 + 34, y0 - 2, cw - 130, 17),
            &g.title,
            Ink::Primary,
            Font::Heading,
            Align::Left,
        ));
        let sub = if g.age.is_empty() {
            "값 없음".to_owned()
        } else {
            format!("{} 읽음", g.age)
        };
        l.items.push(text(
            Rect::new(x0 + 34, y0 + 15, cw - 130, 14),
            &sub,
            Ink::Tertiary,
            Font::Small,
            Align::Left,
        ));
        if !g.rows.is_empty() {
            let (pill, ink) = if g.live {
                ("실시간", Ink::Level(Level::Ok))
            } else {
                ("오래됨", Ink::Tertiary)
            };
            l.items.push(Item::Pill {
                r: Rect::new(card.right() - 12 - 48, y0 + 4, 48, 18),
                text: pill.into(),
                ink,
            });
        }
        let top = card.y + 48;
        if g.rows.is_empty() {
            l.items.push(Item::Wrapped {
                r: Rect::new(x0, top, cw - 24, 36),
                text: g.note.clone().unwrap_or_default(),
            });
        }
        let tw = (cw - 24 - 8) / 2;
        for (j, row) in g.rows.iter().enumerate() {
            let tile = Rect::new(
                x0 + (j as i32 % 2) * (tw + 8),
                top + (j as i32 / 2) * (TILE_H + 8),
                tw,
                TILE_H,
            );
            tile_items(l, tile, row, bars);
        }
        y = card.bottom();
    }
    y
}

fn tile_items(l: &mut Layout, t: Rect, row: &PanelRow, bars: BarStyle) {
    l.items.push(Item::Panel {
        r: t,
        surface: Surface::Tile,
    });
    let iw = t.w - 20;
    l.items.push(text(
        Rect::new(t.x + 10, t.y + 8, iw / 2, 14),
        row.label,
        Ink::Secondary,
        Font::Small,
        Align::Left,
    ));
    l.items.push(text(
        Rect::new(t.x + 10 + iw / 2, t.y + 8, iw - iw / 2, 14),
        &row.countdown,
        Ink::Tertiary,
        Font::Small,
        Align::Right,
    ));
    let pct = row.used.map_or_else(|| "–".to_owned(), |u| format!("{u:.0}%"));
    l.items.push(text(
        Rect::new(t.x + 10, t.y + 23, iw, 26),
        &pct,
        Ink::Level(row.level),
        Font::Hero,
        Align::Left,
    ));
    l.items.push(Item::Bar {
        r: Rect::new(t.x + 10, t.y + 53, iw, 5),
        used: row.used,
        level: row.level,
        style: bars,
    });
    l.items.push(text(
        Rect::new(t.x + 10, t.y + 62, iw, 13),
        &row.note,
        Ink::Tertiary,
        Font::Small,
        Align::Left,
    ));
}

fn settings(l: &mut Layout, ui: &UiConfig, mut y: i32) -> i32 {
    let cw = WIDTH - 2 * PAD;
    let rows = 5;
    let card = Rect::new(PAD, y, cw, rows * 52 + 8);
    l.items.push(Item::Panel {
        r: card,
        surface: Surface::Card,
    });
    let (x0, w) = (card.x + 14, cw - 28);
    y = card.y + 4;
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
    let sw = Rect::new(x0 + w - 38, y + 16, 38, 20);
    l.items.push(Item::Switch {
        r: sw,
        on: ui.pinned,
        hit: Hit::Pinned,
    });
    l.hits.push((Rect::new(card.x, y, cw, 52), Hit::Pinned));
    y += 52;
    l.items.push(Item::Rule {
        r: Rect::new(x0, y, w, 1),
    });
    let theme = [
        ("시스템", Hit::Theme(ThemeChoice::System)),
        ("다크", Hit::Theme(ThemeChoice::Dark)),
        ("라이트", Hit::Theme(ThemeChoice::Light)),
    ];
    let selected = theme.iter().position(|(_, h)| *h == Hit::Theme(ui.theme)).unwrap_or(0);
    choice_row(l, x0, y, w, "테마", &theme, selected);
    y += 52;
    l.items.push(Item::Rule {
        r: Rect::new(x0, y, w, 1),
    });
    let bars = [
        ("칸", Hit::Bars(BarStyle::Segments)),
        ("선", Hit::Bars(BarStyle::Solid)),
    ];
    let selected = bars.iter().position(|(_, h)| *h == Hit::Bars(ui.bars)).unwrap_or(0);
    choice_row(l, x0, y, w, "막대 모양", &bars, selected);
    y += 52;
    l.items.push(Item::Rule {
        r: Rect::new(x0, y, w, 1),
    });
    let place = [
        ("위", Hit::Widget(WidgetMode::Floating)),
        ("안", Hit::Widget(WidgetMode::Taskbar)),
        ("끔", Hit::Widget(WidgetMode::Off)),
    ];
    let selected = place
        .iter()
        .position(|(_, h)| *h == Hit::Widget(ui.widget))
        .unwrap_or(0);
    choice_row(l, x0, y, w, "위젯 위치", &place, selected);
    y += 52;
    l.items.push(Item::Rule {
        r: Rect::new(x0, y, w, 1),
    });
    let detail = [("자세히", Hit::Compact(false)), ("간단히", Hit::Compact(true))];
    choice_row(l, x0, y, w, "위젯 내용", &detail, usize::from(ui.compact));
    card.bottom()
}

/// Taskbar widget height in 96-DPI pixels for a taskbar `taskbar_h` tall (40 normal, 30 with small buttons).
pub fn widget_height(taskbar_h: i32) -> i32 {
    (taskbar_h - 4).clamp(24, 40)
}

/// The taskbar widget: per tool a mark, then the 5-hour row over the weekly row, each with percent, bar and (unless
/// `compact`) time left. agy's non-Gemini groups stay in the panel only, to keep the taskbar short.
pub fn widget_layout(groups: &[PanelGroup], h: i32, compact: bool, bars: BarStyle) -> Layout {
    let mut l = Layout {
        w: 0,
        h,
        items: Vec::new(),
        hits: Vec::new(),
        drag: Rect::default(),
    };
    let row_h = (h - 2) / 2;
    let mut x = 6;
    let cells: Vec<&PanelGroup> = groups
        .iter()
        .filter(|g| !g.rows.is_empty() && !g.title.starts_with("agy:"))
        .collect();
    for (i, g) in cells.iter().enumerate() {
        if i > 0 {
            l.items.push(Item::Rule {
                r: Rect::new(x + 6, (h - 20) / 2, 1, 20),
            });
            x += 13;
        }
        l.items.push(Item::Mark {
            r: Rect::new(x, (h - 16) / 2, 16, 16),
            vendor: g.vendor,
        });
        x += 22;
        for row in g.rows.iter().take(2) {
            // the 5-hour row on top, the weekly one below, even when only one of them was reported
            let slot = if row.label == "5시간" { 0 } else { 1 };
            let y = 1 + slot * row_h;
            let pct = row.used.map_or_else(|| "–".to_owned(), |u| format!("{u:.0}%"));
            l.items.push(text(
                Rect::new(x, y, 28, row_h),
                &pct,
                Ink::Level(row.level),
                Font::Number,
                Align::Right,
            ));
            l.items.push(Item::Bar {
                r: Rect::new(x + 32, y + (row_h - 6) / 2, 40, 6),
                used: row.used,
                level: row.level,
                style: bars,
            });
            if !compact {
                l.items.push(text(
                    Rect::new(x + 77, y, 42, row_h),
                    &row.countdown,
                    Ink::Secondary,
                    Font::Tiny,
                    Align::Left,
                ));
            }
        }
        x += if compact { 72 } else { 119 };
    }
    // nothing to show: no window at all, not an empty stub
    l.w = if cells.is_empty() { 0 } else { x + 4 };
    l.hits.push((Rect::new(0, 0, l.w, h), Hit::Pin));
    l
}

fn choice_row(l: &mut Layout, x0: i32, y: i32, w: i32, label: &str, options: &[(&str, Hit)], selected: usize) {
    l.items.push(text(
        Rect::new(x0, y + 17, 100, 18),
        label,
        Ink::Primary,
        Font::Body,
        Align::Left,
    ));
    let cw = 56 * options.len() as i32;
    let r = Rect::new(x0 + w - cw, y + 12, cw, 28);
    l.items.push(Item::Choice {
        r,
        options: options.iter().map(|(t, h)| ((*t).to_owned(), *h)).collect(),
        selected,
    });
    for (i, (_, hit)) in options.iter().enumerate() {
        l.hits.push((Rect::new(r.x + 56 * i as i32, r.y, 56, r.h), *hit));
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

    fn group(title: &str, rows: usize) -> PanelGroup {
        PanelGroup {
            vendor: Vendor::Claude,
            title: title.into(),
            live: true,
            age: "방금".into(),
            rows: (0..rows)
                .map(|i| PanelRow {
                    label: if i == 0 { "5시간" } else { "주간" },
                    used: Some(44.0),
                    level: Level::Ok,
                    note: "17:48 초기화".into(),
                    countdown: "2h 41m".into(),
                })
                .collect(),
            note: None,
        }
    }

    fn input<'a>(groups: &'a [PanelGroup], tab: Tab, ui: &'a UiConfig) -> Input<'a> {
        Input {
            groups,
            made_at: "16:10",
            reading: false,
            tab,
            ui,
        }
    }

    fn rect_of(item: &Item) -> Rect {
        match item {
            Item::Panel { r, .. }
            | Item::Text { r, .. }
            | Item::Wrapped { r, .. }
            | Item::Bar { r, .. }
            | Item::Mark { r, .. }
            | Item::Pill { r, .. }
            | Item::Button { r, .. }
            | Item::Tab { r, .. }
            | Item::Choice { r, .. }
            | Item::Switch { r, .. }
            | Item::Rule { r } => *r,
        }
    }

    #[test]
    fn cards_stack_inside_the_panel() {
        let ui = UiConfig::default();
        let one = [group("Claude", 2)];
        let two = [group("Claude", 2), group("GPT", 2)];
        let a = layout(&input(&one, Tab::Usage, &ui));
        let b = layout(&input(&two, Tab::Usage, &ui));
        assert_eq!(
            b.h - a.h,
            10 + 48 + TILE_H + 12,
            "a card is its header, a row of tiles and padding"
        );
        for item in &b.items {
            let r = rect_of(item);
            assert!(
                r.x >= 0 && r.right() <= WIDTH && r.y >= 0 && r.bottom() <= b.h,
                "{item:?}"
            );
        }
        assert_eq!(b.hit(WIDTH - PAD - 5, 20), Some(Hit::Close));
        assert_eq!(b.hit(20, HEADER + 10), Some(Hit::Tab(Tab::Usage)));
        assert_eq!(b.hit(5, 5), None);
        assert!(b.drag.contains(40, 20) && !b.drag.contains(WIDTH - PAD - 5, 20));
        // an odd tile count still fits: one weekly-only group
        let odd = [group("Gemini", 1)];
        let c = layout(&input(&odd, Tab::Usage, &ui));
        assert!(c.items.iter().all(|i| rect_of(i).bottom() <= c.h));
    }

    #[test]
    fn settings_show_the_current_choices_and_are_clickable() {
        let ui = UiConfig {
            pinned: false,
            theme: ThemeChoice::Light,
            ..UiConfig::default()
        };
        let l = layout(&input(&[], Tab::Settings, &ui));
        assert!(l.items.iter().any(|i| matches!(i, Item::Switch { on: false, .. })));
        assert!(
            l.items.iter().any(|i| matches!(i, Item::Choice { selected: 2, .. })),
            "라이트 is the third"
        );
        let (r, _) = l
            .hits
            .iter()
            .find(|(_, h)| *h == Hit::Theme(ThemeChoice::Dark))
            .unwrap();
        assert_eq!(l.hit(r.x + 3, r.y + 3), Some(Hit::Theme(ThemeChoice::Dark)));
        assert!(
            l.items
                .iter()
                .any(|i| matches!(i, Item::Button { glyph, on: false, .. } if *glyph == GLYPH_PIN))
        );
    }

    #[test]
    fn widget_has_a_cell_per_tool_and_compact_is_narrower() {
        let mut agy_other = group("agy:Claude", 2);
        agy_other.vendor = Vendor::Agy;
        let empty = PanelGroup {
            rows: Vec::new(),
            ..group("GPT", 0)
        };
        let groups = [group("Claude", 2), agy_other, empty, group("Gemini", 2)];
        let full = widget_layout(&groups, 36, false, BarStyle::Segments);
        let small = widget_layout(&groups, 36, true, BarStyle::Segments);
        let marks = full.items.iter().filter(|i| matches!(i, Item::Mark { .. })).count();
        assert_eq!(marks, 2, "agy's other groups and empty accounts are left out");
        assert!(small.w < full.w && full.w < 320, "{} {}", small.w, full.w);
        for item in &full.items {
            let r = rect_of(item);
            assert!(
                r.x >= 0 && r.right() <= full.w && r.y >= 0 && r.bottom() <= 36,
                "{item:?}"
            );
        }
        assert!(
            small
                .items
                .iter()
                .all(|i| !matches!(i, Item::Text { font: Font::Tiny, .. }))
        );
        // a weekly-only reading keeps the lower row
        let mut weekly = group("Claude", 2);
        weekly.rows.remove(0);
        let w = widget_layout(&[weekly], 36, false, BarStyle::Segments);
        let ys: Vec<i32> = w
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text {
                    r, font: Font::Number, ..
                } => Some(r.y),
                _ => None,
            })
            .collect();
        assert_eq!(ys, [1 + (36 - 2) / 2]);
        assert_eq!(widget_height(40), 36);
        assert_eq!(widget_height(30), 26);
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
