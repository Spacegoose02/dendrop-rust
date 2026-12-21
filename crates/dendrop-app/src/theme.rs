//! The Den theme, DenDrop's house style: lantern-amber on charcoal. Colors come from
//! `packages/theme/src/themes.ts` in the main repository.

use iced::theme::Palette;
use iced::{Color, Theme, color};

pub const BG_MAIN: Color = color!(0x20242a);
pub const BG_RAIL: Color = color!(0x121418);
pub const BG_SIDEBAR: Color = color!(0x1a1d22);
pub const BG_RAISED: Color = color!(0x2a2f37);
pub const BG_HOVER: Color = color!(0x323843);
pub const BORDER: Color = color!(0x343a44);
pub const TEXT: Color = color!(0xe9e6e1);
pub const TEXT_MUTED: Color = color!(0xa3a8b1);
pub const TEXT_FAINT: Color = color!(0x6e7480);
pub const ACCENT: Color = color!(0xf2a541);
pub const ACCENT_TEXT: Color = color!(0x1a1206);
pub const DANGER: Color = color!(0xe5484d);
pub const ONLINE: Color = color!(0x46a758);

pub fn den() -> Theme {
    Theme::custom(
        "Den".to_owned(),
        Palette {
            background: BG_MAIN,
            text: TEXT,
            primary: ACCENT,
            success: ONLINE,
            warning: ACCENT,
            danger: DANGER,
        },
    )
}

/// A person's chosen `#rrggbb` color, or `fallback` when unset or unreadable on the dark theme.
pub fn person_color(hex: Option<&str>, fallback: Color) -> Color {
    let Some(hex) = hex
        .and_then(|h| h.strip_prefix('#'))
        .filter(|h| h.len() == 6)
    else {
        return fallback;
    };
    let Ok(n) = u32::from_str_radix(hex, 16) else {
        return fallback;
    };
    let c = Color::from_rgb8((n >> 16) as u8, (n >> 8) as u8, n as u8);
    // Too dark to read on charcoal: use the theme's text instead.
    if 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b < 0.25 {
        fallback
    } else {
        c
    }
}
