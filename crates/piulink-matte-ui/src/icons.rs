//! Pure-Rust SVG icon definitions for the PiuLink Matte Glass UI.
//!
//! Usable directly by WebView / HTML shells (Windows Host, Android WebView) and
//! wrapped as Dioxus components in Windows Desktop Client.

/// Standard Lucide-style icons used across PiuLink Matte Glass surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconKind {
    Link2,
    Link,
    Monitor,
    MonitorOff,
    Minus,
    Square,
    X,
    Plus,
    Settings2,
    ChevronDown,
    ChevronRight,
    ArrowUpRight,
    ArrowDownToLine,
    ArrowRight,
    LoaderCircle,
    RotateCw,
    CircleAlert,
    CircleCheck,
    Ellipsis,
    Radar,
    LayoutGrid,
    Terminal,
    Send,
    Power,
    Trash2,
    Volume2,
    SlidersHorizontal,
    MousePointer2,
    Gamepad2,
    Files,
    File,
    Copy,
    KeyRound,
    Shield,
    Folder,
    QrCode,
    ImagePlus,
    ClipboardPaste,
    History,
    Star,
    Upload,
    Search,
    Pencil,
    RefreshCw,
    Github,
    MessageCircle,
    Globe,
    Sparkles,
    Eye,
    EyeOff,
}

/// Exhaustive list of all supported [`IconKind`] variants.
pub const ALL_ICONS: &[IconKind] = &[
    IconKind::Link2,
    IconKind::Link,
    IconKind::Monitor,
    IconKind::MonitorOff,
    IconKind::Minus,
    IconKind::Square,
    IconKind::X,
    IconKind::Plus,
    IconKind::Settings2,
    IconKind::ChevronDown,
    IconKind::ChevronRight,
    IconKind::ArrowUpRight,
    IconKind::ArrowDownToLine,
    IconKind::ArrowRight,
    IconKind::LoaderCircle,
    IconKind::RotateCw,
    IconKind::CircleAlert,
    IconKind::CircleCheck,
    IconKind::Ellipsis,
    IconKind::Radar,
    IconKind::LayoutGrid,
    IconKind::Terminal,
    IconKind::Send,
    IconKind::Power,
    IconKind::Trash2,
    IconKind::Volume2,
    IconKind::SlidersHorizontal,
    IconKind::MousePointer2,
    IconKind::Gamepad2,
    IconKind::Files,
    IconKind::File,
    IconKind::Copy,
    IconKind::KeyRound,
    IconKind::Shield,
    IconKind::Folder,
    IconKind::QrCode,
    IconKind::ImagePlus,
    IconKind::ClipboardPaste,
    IconKind::History,
    IconKind::Star,
    IconKind::Upload,
    IconKind::Search,
    IconKind::Pencil,
    IconKind::RefreshCw,
    IconKind::Github,
    IconKind::MessageCircle,
    IconKind::Globe,
    IconKind::Sparkles,
    IconKind::Eye,
    IconKind::EyeOff,
];

/// ViewBox for the official PiuLink portal mark (`assets/brand/piulink-mark.svg`).
pub const PIULINK_MARK_VIEWBOX: &str = "0 0 1024 1024";

/// Inner SVG markup for the official PiuLink portal mark.
pub const PIULINK_MARK_INNER_SVG: &str = concat!(
    r#"<g fill="none" stroke="currentColor" stroke-width="88" stroke-linecap="round" stroke-linejoin="round">"#,
    r#"<path d="M 448 350 L 304 266 C 244 231 186 274 186 342 V 682 C 186 750 244 793 304 758 L 448 674 Z"/>"#,
    r#"<path d="M 576 350 L 720 266 C 780 231 838 274 838 342 V 682 C 838 750 780 793 720 758 L 576 674 Z"/>"#,
    r#"</g>"#,
    r#"<path fill="currentColor" stroke="none" d="M 448 486 H 576 V 538 H 448 Z"/>"#,
);

/// Renders the official PiuLink portal mark as a complete `<svg>` string.
pub fn piulink_mark_svg(size: u32, class: &str) -> String {
    let class_attr = escape_attr(class);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="{PIULINK_MARK_VIEWBOX}" role="img" aria-label="PiuLink" class="{class_attr}">{PIULINK_MARK_INNER_SVG}</svg>"#
    )
}

/// Returns the inner SVG elements for an [`IconKind`] inside a `0 0 24 24` viewBox.
pub const fn icon_inner_svg(kind: IconKind, filled: bool) -> &'static str {
    match kind {
        IconKind::Link2 => {
            r#"<path d="M9 17H7A5 5 0 0 1 7 7h2"/><path d="M15 7h2a5 5 0 1 1 0 10h-2"/><line x1="8" x2="16" y1="12" y2="12"/>"#
        }
        IconKind::Link => {
            r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#
        }
        IconKind::Monitor => {
            r#"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"#
        }
        IconKind::MonitorOff => {
            r#"<path d="M12 17v4"/><path d="M17 17H4a2 2 0 0 1-2-2V5a2 2 0 0 1 1.184-1.826"/><path d="m2 2 20 20"/><path d="M8 21h8"/><path d="M8.656 3H20a2 2 0 0 1 2 2v10a2 2 0 0 1-.293 1.042"/>"#
        }
        IconKind::Minus => r#"<path d="M5 12h14"/>"#,
        IconKind::Square => r#"<rect width="18" height="18" x="3" y="3" rx="2"/>"#,
        IconKind::X => r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#,
        IconKind::Plus => r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#,
        IconKind::Settings2 => {
            r#"<path d="M14 17H5"/><path d="M19 7h-9"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/>"#
        }
        IconKind::ChevronDown => r#"<path d="m6 9 6 6 6-6"/>"#,
        IconKind::ChevronRight => r#"<path d="m9 18 6-6-6-6"/>"#,
        IconKind::ArrowUpRight => r#"<path d="M7 7h10v10"/><path d="M7 17 17 7"/>"#,
        IconKind::ArrowDownToLine => {
            r#"<path d="M12 17V3"/><path d="m6 11 6 6 6-6"/><path d="M19 21H5"/>"#
        }
        IconKind::ArrowRight => r#"<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>"#,
        IconKind::LoaderCircle => r#"<path d="M21 12a9 9 0 1 1-6.219-8.56"/>"#,
        IconKind::RotateCw => {
            r#"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"#
        }
        IconKind::CircleAlert => {
            r#"<circle cx="12" cy="12" r="10"/><line x1="12" x2="12" y1="8" y2="12"/><line x1="12" x2="12.01" y1="16" y2="16"/>"#
        }
        IconKind::CircleCheck => {
            r#"<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>"#
        }
        IconKind::Ellipsis => {
            r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#
        }
        IconKind::Radar => {
            r#"<path d="M19.07 4.93A10 10 0 0 0 6.99 3.34"/><path d="M4 6h.01"/><path d="M2.29 9.62A10 10 0 1 0 21.31 8.35"/><path d="M16.24 7.76A6 6 0 1 0 8.23 16.67"/><path d="M12 18h.01"/><path d="M17.99 11.66A6 6 0 0 1 15.77 16.67"/><circle cx="12" cy="12" r="2"/><path d="m13.41 10.59 5.66-5.66"/>"#
        }
        IconKind::LayoutGrid => {
            r#"<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>"#
        }
        IconKind::Terminal => r#"<path d="M12 19h8"/><path d="m4 17 6-6-6-6"/>"#,
        IconKind::Send => {
            r#"<path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/>"#
        }
        IconKind::Power => {
            r#"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"#
        }
        IconKind::Trash2 => {
            r#"<path d="M10 11v6"/><path d="M14 11v6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>"#
        }
        IconKind::Volume2 => {
            r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>"#
        }
        IconKind::SlidersHorizontal => {
            r#"<path d="M10 5H3"/><path d="M12 19H3"/><path d="M14 3v4"/><path d="M16 17v4"/><path d="M21 12h-9"/><path d="M21 19h-5"/><path d="M21 5h-7"/><path d="M8 10v4"/><path d="M8 12H3"/>"#
        }
        IconKind::MousePointer2 => {
            r#"<path d="M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435l-1.579 6.126a.5.5 0 0 1-.947.063z"/>"#
        }
        IconKind::Gamepad2 => {
            r#"<line x1="6" x2="10" y1="11" y2="11"/><line x1="8" x2="8" y1="9" y2="13"/><line x1="15" x2="15.01" y1="12" y2="12"/><line x1="18" x2="18.01" y1="10" y2="10"/><path d="M17.32 5H6.68a4 4 0 0 0-3.978 3.59c-.006.052-.01.101-.017.152C2.604 9.416 2 14.456 2 16a3 3 0 0 0 3 3c1 0 1.5-.5 2-1l1.414-1.414A2 2 0 0 1 9.828 16h4.344a2 2 0 0 1 1.414.586L17 18c.5.5 1 1 2 1a3 3 0 0 0 3-3c0-1.545-.604-6.584-.685-7.258-.007-.05-.011-.1-.017-.151A4 4 0 0 0 17.32 5z"/>"#
        }
        IconKind::Files => {
            r#"<path d="M15 2h-4a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V8"/><path d="M16.706 2.706A2.4 2.4 0 0 0 15 2v5a1 1 0 0 0 1 1h5a2.4 2.4 0 0 0-.706-1.706z"/><path d="M5 7a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h8a2 2 0 0 0 1.732-1"/>"#
        }
        IconKind::File => {
            r#"<path d="M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z"/><path d="M14 2v5a1 1 0 0 0 1 1h5"/>"#
        }
        IconKind::Copy => {
            r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#
        }
        IconKind::KeyRound => {
            r#"<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>"#
        }
        IconKind::Shield => {
            r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#
        }
        IconKind::Folder => {
            r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
        }
        IconKind::QrCode => {
            r#"<rect width="5" height="5" x="3" y="3" rx="1"/><rect width="5" height="5" x="16" y="3" rx="1"/><rect width="5" height="5" x="3" y="16" rx="1"/><path d="M21 16h-3a2 2 0 0 0-2 2v3"/><path d="M21 21v.01"/><path d="M12 7v3a2 2 0 0 1-2 2H7"/><path d="M3 12h.01"/><path d="M12 3h.01"/><path d="M12 16v.01"/><path d="M16 12h1"/><path d="M21 12v.01"/><path d="M12 21v-1"/>"#
        }
        IconKind::ImagePlus => {
            r#"<path d="M16 5h6"/><path d="M19 2v6"/><path d="M21 11.5V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7.5"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/><circle cx="9" cy="9" r="2"/>"#
        }
        IconKind::ClipboardPaste => {
            r#"<path d="M11 14h10"/><path d="m17 18 4-4-4-4"/><path d="M16 4h2a2 2 0 0 1 2 2v1"/><path d="M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 1.793-1.113"/><rect x="8" y="2" width="8" height="4" rx="1"/>"#
        }
        IconKind::History => {
            r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>"#
        }
        IconKind::Star => {
            if filled {
                r#"<path fill="currentColor" d="M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z"/>"#
            } else {
                r#"<path fill="none" d="M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z"/>"#
            }
        }
        IconKind::Upload => {
            r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" x2="12" y1="3" y2="15"/>"#
        }
        IconKind::Search => {
            r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#
        }
        IconKind::Pencil => {
            r#"<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/>"#
        }
        IconKind::RefreshCw => {
            r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#
        }
        IconKind::Github => {
            r#"<path d="M15 22v-4a4.8 4.8 0 0 0-1-3.5c3 0 6-2 6-5.5.08-1.25-.27-2.48-1-3.5.28-1.15.28-2.35 0-3.5 0 0-1 0-3 1.5-2.64-.5-5.36-.5-8 0C6 2 5 2 5 2c-.3 1.15-.3 2.35 0 3.5A5.403 5.403 0 0 0 4 9c0 3.5 3 5.5 6 5.5-.39.49-.68 1.05-.85 1.65-.17.6-.22 1.23-.15 1.85v4"/><path d="M9 18c-4.51 2-5-2-7-2"/>"#
        }
        IconKind::MessageCircle => r#"<path d="M7.9 20A9 9 0 1 0 4 16.1L2 22Z"/>"#,
        IconKind::Globe => {
            r#"<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>"#
        }
        IconKind::Sparkles => {
            r#"<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/><path d="M20 3v4"/><path d="M22 5h-4"/><path d="M4 17v2"/><path d="M5 18H3"/>"#
        }
        IconKind::Eye => {
            r#"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"#
        }
        IconKind::EyeOff => {
            r#"<path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"/><path d="M14.084 14.158a3 3 0 0 1-4.242-4.242"/><path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"/><path d="m2 2 20 20"/>"#
        }
    }
}

/// Renders an [`IconKind`] as a complete standalone `<svg>` string.
pub fn icon_svg(kind: IconKind, size: u32, class: &str, filled: bool) -> String {
    let class_attr = escape_attr(class);
    let inner = icon_inner_svg(kind, filled);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" class="{class_attr}">{inner}</svg>"#
    )
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_icons_render_valid_svg() {
        assert_eq!(ALL_ICONS.len(), 50);
        for &kind in ALL_ICONS {
            let inner = icon_inner_svg(kind, false);
            assert!(!inner.is_empty(), "empty inner SVG for {kind:?}");
            assert!(
                inner.starts_with('<') && inner.ends_with("/>"),
                "malformed inner SVG for {kind:?}: {inner}"
            );

            let full = icon_svg(kind, 18, "p-icon", false);
            assert!(full.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg""#));
            assert!(full.contains(r#"viewBox="0 0 24 24""#));
            assert!(full.contains(r#"class="p-icon""#));
            assert!(full.ends_with("</svg>"));
        }
    }

    #[test]
    fn star_icon_respects_filled_flag() {
        let outline = icon_inner_svg(IconKind::Star, false);
        let solid = icon_inner_svg(IconKind::Star, true);
        assert!(outline.contains(r#"fill="none""#));
        assert!(solid.contains(r#"fill="currentColor""#));
    }

    #[test]
    fn piulink_mark_renders_portal_svg() {
        let svg = piulink_mark_svg(22, "p-mark");
        assert!(svg.contains(r#"viewBox="0 0 1024 1024""#));
        assert!(svg.contains(r#"width="22""#));
        assert!(svg.contains(r#"aria-label="PiuLink""#));
        assert!(svg.contains(r#"class="p-mark""#));
        assert!(svg.contains("M 448 486 H 576 V 538 H 448 Z"));
    }

    #[test]
    fn class_attribute_is_escaped() {
        let svg = icon_svg(IconKind::Plus, 16, r#"a"b<c>"#, false);
        assert!(svg.contains(r#"class="a&quot;b&lt;c&gt;""#));
    }
}
