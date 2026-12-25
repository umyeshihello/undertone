use gpui::{Hsla, rgb};

/// Colours for one appearance. See [`PALETTES`].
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

/// Undertone's own palettes. Settings store an index into this list.
pub const PALETTES: [&str; 4] = ["Tide pool", "Paper", "Graphite", "Linen"];

impl Theme {
    pub fn get(palette: usize) -> Theme {
        // bg, panel, raised, line, text, dim, accent, on_accent, select, stripe, warm
        let v: [u32; 11] = match palette {
            1 => [0xf6f7f1, 0xe9ece2, 0xfdfdfa, 0xcdd3c4, 0x1d2a27, 0x5f6f69, 0x1f7a68, 0xffffff, 0xc5e0d6, 0xf0f2ea, 0xb4532a],
            2 => [0x1b1b1e, 0x242428, 0x313137, 0x3b3b42, 0xe4e3e6, 0x9b99a3, 0xf0906a, 0x24130b, 0x493a36, 0x1f1f23, 0xd3e56b],
            3 => [0xffffff, 0xf1efec, 0xffffff, 0xd8d4ce, 0x23211f, 0x6b6660, 0x8a3f5c, 0xffffff, 0xecd9e0, 0xfaf9f7, 0x9a5b13],
            _ => [0x0f1a1c, 0x142326, 0x1c3034, 0x27393d, 0xdce8e4, 0x85a09c, 0xd3e56b, 0x141c08, 0x25474a, 0x122023, 0xf0906a],
        };
        let [bg, panel, raised, line, text, dim, accent, on_accent, select, stripe, warm] = v.map(|v| Hsla::from(rgb(v)));
        Theme { bg, panel, raised, line, text, dim, accent, on_accent, select, stripe, warm }
    }
}
