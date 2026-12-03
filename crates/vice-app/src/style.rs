use gpui_kit::{
    component::{Theme, ThemeMode},
    *,
};
use std::sync::LazyLock;

/// Semantic colour roles shared by every view. Both palettes fill the same roles.
#[derive(Clone, Copy)]
pub(crate) struct Ink {
    /// Title bar and status bar.
    pub chrome: Hsla,
    /// Side panels: folder tree and Properties.
    pub panel: Hsla,
    /// The centre work area: asset list and editor.
    pub canvas: Hsla,
    /// Menus, header cells and other raised controls.
    pub raised: Hsla,
    pub hover: Hsla,
    /// The selected row while its list has focus.
    pub selected: Hsla,
    /// The selected row after focus moves elsewhere.
    pub selected_dim: Hsla,
    pub text: Hsla,
    pub quiet: Hsla,
    /// Static dividers.
    pub line: Hsla,
    /// Outlines that identify interactive controls.
    pub control: Hsla,
    /// Accent text, primary actions and the keyboard focus ring.
    pub focus: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub error: Hsla,
}

#[cfg(test)]
mod tests {
    use super::{meta_font, star_gold, ui_font};
    use gpui_kit::Hsla;

    #[test]
    fn the_star_glow_stays_opaque_and_differs_by_theme() {
        let dark = star_gold(true);
        let light = star_gold(false);
        assert_eq!(dark.a, 1.0);
        assert_eq!(light.a, 1.0);
        assert_ne!(dark, light);
        assert_ne!(dark, Hsla::default());
    }

    #[test]
    fn fonts_keep_their_families_and_fallbacks() {
        let ui = ui_font();
        assert_eq!(ui.family.as_ref(), "Segoe UI");
        assert!(ui.fallbacks.is_some());
        let meta = meta_font();
        assert_eq!(meta.family.as_ref(), "Cascadia Mono");
        assert!(meta.fallbacks.is_some());
    }
}

impl Ink {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                chrome: rgb(0x1b1d21).into(),
                panel: rgb(0x212429).into(),
                canvas: rgb(0x1a1c20).into(),
                raised: rgb(0x2b2f35).into(),
                hover: rgb(0x2a2e34).into(),
                selected: rgb(0x223753).into(),
                selected_dim: rgb(0x2c3138).into(),
                text: rgb(0xe3e6ea).into(),
                quiet: rgb(0xa3abb5).into(),
                line: rgb(0x31353c).into(),
                control: rgb(0x6e7783).into(),
                focus: rgb(0x66adff).into(),
                success: rgb(0x6cc38a).into(),
                warning: rgb(0xe2b862).into(),
                error: rgb(0xf28b82).into(),
            }
        } else {
            Self {
                chrome: rgb(0xe9ebee).into(),
                panel: rgb(0xf3f4f6).into(),
                canvas: rgb(0xffffff).into(),
                raised: rgb(0xe4e7eb).into(),
                hover: rgb(0xeaecef).into(),
                selected: rgb(0xdbe8fb).into(),
                selected_dim: rgb(0xe3e6ea).into(),
                text: rgb(0x1e2227).into(),
                quiet: rgb(0x56606b).into(),
                line: rgb(0xd9dde2).into(),
                control: rgb(0x7b8490).into(),
                focus: rgb(0x1f5fbf).into(),
                success: rgb(0x237a45).into(),
                warning: rgb(0x8a6400).into(),
                error: rgb(0xc4372f).into(),
            }
        }
    }
}

/// The warm gold of the project star glow, kept vivid in both themes.
pub(crate) fn star_gold(dark: bool) -> Hsla {
    if dark {
        rgb(0xffd25e).into()
    } else {
        rgb(0xd89a00).into()
    }
}

/// Workbench measurements in logical pixels. Spacing follows one 2/4/6/8/12/16/24 scale.
pub(crate) mod size {
    pub const TEXT: f32 = 13.;
    pub const TEXT_LINE: f32 = 20.;
    pub const META: f32 = 12.;
    pub const META_LINE: f32 = 18.;
    pub const TITLE: f32 = 15.;
    pub const TITLE_BAR: f32 = 36.;
    pub const TOOLBAR: f32 = 36.;
    pub const STATUS_BAR: f32 = 26.;
    pub const ROW: f32 = 28.;
    pub const ROW_COMPACT: f32 = 24.;
    pub const INDENT: f32 = 16.;
    pub const ICON: f32 = 16.;
    pub const ICON_SMALL: f32 = 14.;
    pub const ICON_BUTTON: f32 = 28.;
    pub const BUTTON: f32 = 24.;
    pub const PANE_X: f32 = 12.;
    pub const SECTION_GAP: f32 = 16.;
}

pub(crate) fn row_height(compact: bool) -> f32 {
    if compact {
        size::ROW_COMPACT
    } else {
        size::ROW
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
    let ink = Ink::new(dark);
    Theme::update(cx, |theme| {
        theme.font_family = ui_font().family;
        theme.mono_font_family = meta_font().family;
        theme.font_size = px(size::TEXT);
        theme.radius = px(4.);
        theme.radius_lg = px(8.);
        theme.background = ink.canvas;
        theme.foreground = ink.text;
        theme.muted = ink.raised;
        theme.muted_foreground = ink.quiet;
        theme.border = ink.line;
        theme.input = ink.control;
        theme.ring = ink.focus;
        theme.selection = ink.selected;
        theme.secondary = ink.raised;
        theme.secondary_hover = ink.hover;
        theme.secondary_foreground = ink.text;
        theme.button = ink.panel;
        theme.button_foreground = ink.text;
        theme.button_hover = ink.hover;
        theme.button_active = ink.raised;
        theme.primary = ink.focus;
        theme.button_primary = ink.focus;
        theme.button_primary_hover = if dark { rgb(0x85bdff) } else { rgb(0x1a52a6) }.into();
        theme.button_primary_active = if dark { rgb(0x4d97ec) } else { rgb(0x16468d) }.into();
        theme.button_primary_foreground = if dark { rgb(0x0f1a2a) } else { rgb(0xffffff) }.into();
        theme.primary_foreground = theme.button_primary_foreground;
        theme.primary_hover = theme.button_primary_hover;
        theme.primary_active = theme.button_primary_active;
        // Menus and kit lists read the legacy tokens for their hover fill; a color
        // close to the popover background makes hover invisible, so set it apart.
        let menu_hover: Hsla = if dark {
            rgb(0x39424d).into()
        } else {
            rgb(0xd3dae3).into()
        };
        theme.accent = menu_hover;
        theme.accent_foreground = ink.text;
        theme.tokens.accent = menu_hover.into();
        theme.tokens.accent_foreground = ink.text.into();
        theme.tokens.list_hover = ink.hover.into();
        theme.tokens.list_active = ink.selected.into();
        theme.link = ink.focus;
        theme.danger = ink.error;
        theme.warning = ink.warning;
        theme.success = ink.success;
        theme.popover = ink.raised;
        theme.popover_foreground = ink.text;
        theme.list_hover = ink.hover;
        theme.list_active = ink.selected;
        theme.list_active_border = ink.focus;
        theme.scrollbar = Hsla::transparent_black();
        theme.tab_bar = ink.panel;
        theme.tab = ink.panel;
        theme.tab_foreground = ink.quiet;
        theme.tab_active = ink.canvas;
        theme.tab_active_foreground = ink.text;
        theme.title_bar = ink.chrome;
        theme.title_bar_border = ink.line;
        theme.sidebar = ink.panel;
        theme.sidebar_border = ink.line;
    });
}
