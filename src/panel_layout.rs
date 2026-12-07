//! Where everything in the tray's click panel goes, in 96-DPI pixels inside the card (the window adds its shadow and
//! multiplies by its scale), and where the panel sits next to the tray icon. Pure, so it is tested without a screen.

use crate::tray_view::{Level, PanelGroup, Tone};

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
pub enum Font {
    /// "Headroom".
    Title,
    /// A tool's name.
    Heading,
    Body,
    Small,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// One line, cut with … when too long.
    Text {
        r: Rect,
        text: String,
        tone: Tone,
        font: Font,
        right: bool,
    },
    /// Up to two lines, small and muted.
    Wrapped { r: Rect, text: String },
    /// A rounded bar: `used` of 100 filled in the level's colour; `None` draws only the track.
    Bar { r: Rect, used: Option<f64>, level: Level },
    /// A pill-shaped button.
    Button { r: Rect, text: String, enabled: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub w: i32,
    pub h: i32,
    pub items: Vec<Item>,
    /// The refresh button, for hit-testing.
    pub button: Rect,
}

/// Card width.
pub const WIDTH: i32 = 340;
/// Corner radius of the card.
pub const RADIUS: i32 = 12;
const PAD: i32 = 20;
const INNER: i32 = WIDTH - 2 * PAD;
/// Bars start after the row label and stop before the percent.
const BAR_X: i32 = PAD + 44;
const PCT_W: i32 = 48;
const BAR_W: i32 = WIDTH - PAD - PCT_W - 4 - BAR_X;

pub fn layout(groups: &[PanelGroup], made_at: &str, reading: bool) -> Layout {
    let mut items = Vec::new();
    let mut y = 16;
    items.push(text(
        Rect::new(PAD, y, INNER - 80, 22),
        "Headroom",
        Tone::Normal,
        Font::Title,
        false,
    ));
    items.push(text(
        Rect::new(WIDTH - PAD - 80, y, 80, 22),
        made_at,
        Tone::Muted,
        Font::Small,
        true,
    ));
    y += 22 + 14;
    if groups.is_empty() {
        items.push(Item::Wrapped {
            r: Rect::new(PAD, y, INNER, 20),
            text: "아직 읽은 값이 없습니다".into(),
        });
        y += 20 + 8;
    }
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            y += 14;
        }
        items.push(text(
            Rect::new(PAD, y, INNER - 90, 20),
            &g.title,
            Tone::Normal,
            Font::Heading,
            false,
        ));
        items.push(text(
            Rect::new(WIDTH - PAD - 90, y, 90, 20),
            &g.age,
            Tone::Muted,
            Font::Small,
            true,
        ));
        y += 20 + 6;
        if g.rows.is_empty() {
            items.push(Item::Wrapped {
                r: Rect::new(PAD, y, INNER, 34),
                text: g.note.clone().unwrap_or_default(),
            });
            y += 34;
        }
        for (j, row) in g.rows.iter().enumerate() {
            if j > 0 {
                y += 8;
            }
            items.push(text(
                Rect::new(PAD, y, 44, 20),
                row.label,
                Tone::Muted,
                Font::Small,
                false,
            ));
            items.push(Item::Bar {
                r: Rect::new(BAR_X, y + 7, BAR_W, 6),
                used: row.used,
                level: row.level,
            });
            let pct = row.used.map_or_else(|| "–".to_owned(), |u| format!("{u:.0}%"));
            items.push(text(
                Rect::new(WIDTH - PAD - PCT_W, y, PCT_W, 20),
                &pct,
                Tone::Normal,
                Font::Body,
                true,
            ));
            y += 20;
            if !row.note.is_empty() {
                items.push(text(
                    Rect::new(BAR_X, y, INNER - 44, 16),
                    &row.note,
                    Tone::Muted,
                    Font::Small,
                    false,
                ));
                y += 16;
            }
        }
    }
    y += 18;
    let button = Rect::new((WIDTH - 140) / 2, y, 140, 30);
    items.push(Item::Button {
        r: button,
        text: if reading {
            "읽는 중…"
        } else {
            "지금 새로 읽기"
        }
        .into(),
        enabled: !reading,
    });
    y += button.h + 16;
    Layout {
        w: WIDTH,
        h: y,
        items,
        button,
    }
}

fn text(r: Rect, text: &str, tone: Tone, font: Font, right: bool) -> Item {
    Item::Text {
        r,
        text: text.into(),
        tone,
        font,
        right,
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
    (
        x.clamp(work.x + gap, (work.right() - w - gap).max(work.x + gap)),
        y.clamp(work.y + gap, (work.bottom() - h - gap).max(work.y + gap)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_view::PanelRow;

    fn group(title: &str, rows: usize) -> PanelGroup {
        PanelGroup {
            title: title.into(),
            age: "방금".into(),
            rows: (0..rows)
                .map(|_| PanelRow {
                    label: "5시간",
                    used: Some(44.0),
                    level: Level::Ok,
                    note: "17:48 초기화".into(),
                })
                .collect(),
            note: None,
        }
    }

    #[test]
    fn groups_stack_inside_the_card_and_the_button_is_last() {
        let one = layout(&[group("Claude", 2)], "15:54", false);
        let two = layout(&[group("Claude", 2), group("GPT", 2)], "15:54", true);
        // gap, heading, two rows of bar + reset line with a gap between them
        assert_eq!(two.h - one.h, 14 + 26 + 2 * 36 + 8);
        assert!(two.button.bottom() < two.h);
        for item in &two.items {
            let r = match item {
                Item::Text { r, .. } | Item::Wrapped { r, .. } | Item::Bar { r, .. } | Item::Button { r, .. } => r,
            };
            assert!(
                r.x >= PAD && r.right() <= WIDTH - PAD && r.y >= 0 && r.bottom() <= two.h,
                "{item:?}"
            );
        }
        assert!(
            two.items
                .iter()
                .any(|i| matches!(i, Item::Button { text, enabled: false, .. } if text == "읽는 중…"))
        );
        assert!(one.button.contains(one.button.x + 5, one.button.y + 5));
        let empty = layout(&[], "15:54", false);
        assert!(empty.items.iter().any(|i| matches!(i, Item::Wrapped { .. })));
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
    }
}
