use gpui::{Hsla, rgb};

/// Undertone's two palettes: a deep tide-pool green, and a pale paper variant.
#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub line: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub select: Hsla,
    pub stripe: Hsla,
    pub warm: Hsla,
}

impl Theme {
    pub fn get(light: bool) -> Theme {
        let c = |v: u32| Hsla::from(rgb(v));
        if light {
            Theme {
                bg: c(0xf6f7f1),
                panel: c(0xe9ece2),
                raised: c(0xfdfdfa),
                line: c(0xcdd3c4),
                text: c(0x1d2a27),
                dim: c(0x5f6f69),
                accent: c(0x1f7a68),
                on_accent: c(0xffffff),
                select: c(0xc5e0d6),
                stripe: c(0xf0f2ea),
                warm: c(0xb4532a),
            }
        } else {
            Theme {
                bg: c(0x0f1a1c),
                panel: c(0x142326),
                raised: c(0x1c3034),
                line: c(0x27393d),
                text: c(0xdce8e4),
                dim: c(0x85a09c),
                accent: c(0xd3e56b),
                on_accent: c(0x141c08),
                select: c(0x25474a),
                stripe: c(0x122023),
                warm: c(0xf0906a),
            }
        }
    }
}
