//! Sponsor QR codes. Each code holds only a receiving address.
//!
//! The SVGs draw the modules alone and the page supplies the white quiet zone.
//! GPUI tints every SVG with the text colour, so the modules are drawn in black
//! on a white card, which keeps the code scannable in both themes.

use crate::{
    i18n::{t, tf},
    shell::Shell,
    style::{Ink, size},
};
use gpui_kit::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, rgb, svg,
};

// build.rs strips the white background so the page can supply it and the tint keeps
// the modules dark. The originals in `assets/` stay untouched for the README.
const BTC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sponsor-btc.svg"));
const ETH: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sponsor-eth.svg"));
const SOL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sponsor-sol.svg"));
/// Every code is drawn at one size, so the three read as a set.
const SIDE: f32 = 148.;

fn code(
    id: &'static str,
    bytes: &'static [u8],
    label: String,
    network: Option<String>,
    ink: Ink,
) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui_kit::Role::Image)
        .aria_label(tf("sponsor.code", &[("currency", &label)]))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .size(px(SIDE))
                .rounded(px(4.))
                .bg(rgb(0xffffff))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .data(bytes)
                        .w(px(SIDE))
                        .h(px(SIDE))
                        .text_color(rgb(0x000000)),
                ),
        )
        .child(
            div()
                .text_size(px(size::META))
                .line_height(px(size::META_LINE))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ink.text)
                .child(label),
        )
        .children(network.map(|network| {
            div()
                .text_size(px(size::META))
                .line_height(px(size::META_LINE))
                .text_color(ink.quiet)
                .child(network)
        }))
}

/// The three codes, side by side where the dialog allows.
pub(crate) fn codes(ink: Ink) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(px(16.))
        .child(code("sponsor-btc", BTC, "BTC".to_owned(), None, ink))
        .child(code(
            "sponsor-eth",
            ETH,
            t("sponsor.eth_label"),
            Some(t("sponsor.eth_network")),
            ink,
        ))
        .child(code(
            "sponsor-sol",
            SOL,
            t("sponsor.sol_label"),
            Some(t("sponsor.sol_network")),
            ink,
        ))
}

/// The Settings row that opens the sponsor dialog.
pub(crate) fn row(ink: Ink, _cx: &Context<Shell>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(t("sponsor.title"))
        .child(
            div()
                .text_size(px(size::META))
                .line_height(px(size::META_LINE))
                .text_color(ink.quiet)
                .child(t("sponsor.intro")),
        )
}

/// The dialog body: the codes and the note that each holds only an address.
pub(crate) fn body(ink: Ink) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(codes(ink))
        .child(
            div()
                .text_size(px(size::META))
                .line_height(px(size::META_LINE))
                .text_color(ink.quiet)
                .child(t("sponsor.hint")),
        )
}
