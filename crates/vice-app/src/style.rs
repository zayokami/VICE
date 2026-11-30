use gpui_kit::{
    component::{ActiveTheme, Theme, ThemeMode},
    *,
};
use std::sync::LazyLock;

#[derive(Clone, Copy)]
pub(crate) struct Ink {
    pub canvas: Hsla,
    pub panel: Hsla,
    pub chrome: Hsla,
    pub raised: Hsla,
    pub text: Hsla,
    pub quiet: Hsla,
    pub line: Hsla,
    pub selected: Hsla,
    pub focus: Hsla,
}

impl Ink {
    pub fn new(dark: bool, cx: &App) -> Self {
        if dark {
            Self {
                canvas: rgb(0x17191d).into(),
                panel: rgb(0x1c1f24).into(),
                chrome: rgb(0x202329).into(),
                raised: rgb(0x262a30).into(),
                text: rgb(0xe7e9ed).into(),
                quiet: rgb(0xa8afb9).into(),
                line: rgb(0x343941).into(),
                selected: rgb(0x29394c).into(),
                focus: rgb(0x8db5e8).into(),
            }
        } else {
            Self {
                canvas: cx.theme().background,
                panel: rgb(0xf5f6f8).into(),
                chrome: rgb(0xedeff2).into(),
                raised: rgb(0xe6e9ed).into(),
                text: rgb(0x222831).into(),
                quiet: rgb(0x505b68).into(),
                line: rgb(0xcbd1d8).into(),
                selected: rgb(0xd7e6f6).into(),
                focus: rgb(0x285b90).into(),
            }
        }
    }
}

pub(crate) fn ui_font() -> Font {
    static FALLBACKS: LazyLock<FontFallbacks> =
        LazyLock::new(|| FontFallbacks::from_fonts(vec!["Microsoft YaHei UI".into()]));
    Font {
        fallbacks: Some(FALLBACKS.clone()),
        ..font("Segoe UI")
    }
}

pub(crate) fn meta_font() -> Font {
    static FALLBACKS: LazyLock<FontFallbacks> = LazyLock::new(|| {
        FontFallbacks::from_fonts(vec!["Consolas".into(), "Microsoft YaHei UI".into()])
    });
    Font {
        fallbacks: Some(FALLBACKS.clone()),
        ..font("Cascadia Mono")
    }
}

pub(crate) fn apply_theme(dark: bool, window: &mut Window, cx: &mut App) {
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, Some(window), cx);
    let ink = Ink::new(dark, cx);
    Theme::update(cx, |theme| {
        theme.font_family = ui_font().family;
        theme.mono_font_family = meta_font().family;
        theme.radius = px(4.);
        theme.background = ink.canvas;
        theme.foreground = ink.text;
        theme.muted_foreground = ink.quiet;
        theme.border = ink.line;
        theme.input = if dark { rgb(0x727d8a) } else { rgb(0x747f8c) }.into();
        theme.secondary = ink.panel;
        theme.button = ink.panel;
        theme.button_foreground = ink.text;
        theme.button_hover = ink.raised;
        theme.button_active = ink.selected;
        theme.primary = ink.focus;
        theme.button_primary = ink.focus;
        theme.button_primary_hover = if dark { rgb(0xa4c4ed) } else { rgb(0x214c79) }.into();
        theme.button_primary_active = if dark { rgb(0x79a1d3) } else { rgb(0x1c4065) }.into();
        theme.button_primary_foreground = if dark { rgb(0x152330) } else { rgb(0xffffff) }.into();
        theme.primary_foreground = theme.button_primary_foreground;
        theme.primary_hover = theme.button_primary_hover;
        theme.primary_active = theme.button_primary_active;
        theme.accent = ink.raised;
        theme.accent_foreground = ink.text;
        theme.ring = ink.focus;
        theme.popover = ink.raised;
        theme.popover_foreground = ink.text;
        theme.tab_bar = ink.panel;
        theme.tab = ink.panel;
        theme.tab_foreground = ink.quiet;
        theme.tab_active = ink.canvas;
        theme.tab_active_foreground = ink.text;
    });
}
