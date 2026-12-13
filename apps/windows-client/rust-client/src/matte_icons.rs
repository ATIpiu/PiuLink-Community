use dioxus::prelude::*;
pub use piulink_matte_ui::icons::IconKind;

/// Official PiuLink portal mark from `assets/brand/piulink-mark.svg`,
/// backed by the shared `piulink-matte-ui` crate.
#[component]
pub fn PiuLinkMark(
    #[props(default = 18)] size: u32,
    #[props(default = "".to_string())] class: String,
) -> Element {
    rsx! {
        svg {
            xmlns: "http://www.w3.org/2000/svg",
            width: "{size}",
            height: "{size}",
            view_box: piulink_matte_ui::icons::PIULINK_MARK_VIEWBOX,
            role: "img",
            "aria-label": "PiuLink",
            class: "{class}",
            dangerous_inner_html: piulink_matte_ui::icons::PIULINK_MARK_INNER_SVG,
        }
    }
}

#[component]
pub fn Icon(
    kind: IconKind,
    #[props(default = 18)] size: u32,
    #[props(default = "".to_string())] class: String,
    #[props(default = false)] filled: bool,
) -> Element {
    let inner = piulink_matte_ui::icons::icon_inner_svg(kind, filled);
    rsx! {
        svg {
            xmlns: "http://www.w3.org/2000/svg",
            width: "{size}",
            height: "{size}",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.7",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            class: "{class}",
            dangerous_inner_html: "{inner}",
        }
    }
}
