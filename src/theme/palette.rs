//! Color palette: the [`Palette`] struct, built-in `DARK`/`LIGHT`/`MIDNIGHT` palettes, the
//! globally-active palette, and every `c_*`/`badge_*` accessor derived from it.

use std::sync::RwLock;

use eframe::egui::Color32;

pub(crate) const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Semantic colors shared by the editor, minimap, and fenced Markdown code.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct SyntaxPalette {
    pub foreground: Color32,
    pub comment: Color32,
    pub keyword: Color32,
    pub function: Color32,
    pub type_name: Color32,
    pub string: Color32,
    pub number: Color32,
    pub constant: Color32,
    pub variable: Color32,
    pub operator: Color32,
    pub tag: Color32,
    pub attribute: Color32,
    pub regexp: Color32,
}

// ─── Palette ─────────────────────────────────────────────────────────────────
//
// Every surface / ink / accent color the UI draws with lives in [`Palette`], so the
// whole app can be re-skinned at runtime. These were historically `pub const C_*`
// values; they are now resolved through the globally-active palette (see
// [`active_palette`] and the `c_*` accessor fns) so switching theme is a single swap.

/// A complete color scheme. `Copy` and cheap, so accessors return it by value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// `true` for a dark scheme (selects egui's `Visuals::dark()` as the base).
    pub dark_base: bool,
    pub bg_main: Color32,
    pub bg_sidebar: Color32,
    pub bg_elevated: Color32,
    pub bg_elevated_2: Color32,
    pub bg_input: Color32,
    pub faint_bg: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub accent: Color32,
    pub text: Color32,
    pub text_strong: Color32,
    pub text_muted: Color32,
    pub text_faint: Color32,
    pub sidebar_section: Color32,
    pub user_bubble: Color32,
    pub success: Color32,
    pub danger: Color32,
    pub diff_add_fg: Color32,
    pub diff_add_bg: Color32,
    pub diff_del_fg: Color32,
    pub diff_del_bg: Color32,
    // Interactive widget states (consumed by `setup_style`).
    pub widget_inactive_bg: Color32,
    pub widget_hovered_bg: Color32,
    pub widget_active_bg: Color32,
    pub widget_open_bg: Color32,
    pub widget_active_border: Color32,
    pub selection_bg: Color32,
    pub selection_stroke: Color32,
    // Markdown rendering.
    pub md_code_bg: Color32,
    pub md_code_block_bg: Color32,
    pub md_code_block_header_bg: Color32,
    pub md_code_block_border: Color32,
    pub md_quote_accent: Color32,
    /// Inline / block code text color.
    pub md_code_fg: Color32,
    /// Complete semantic syntax-highlighting scheme.
    pub syntax: SyntaxPalette,
}

impl Palette {
    /// Default dark theme: neutral near-black surfaces, off-white ink, and a single warm
    /// rust/copper accent (oxi ⇒ oxide — the brand color).
    pub const DARK: Palette = Palette {
        dark_base: true,
        bg_main: rgb(0x0f, 0x10, 0x12),
        bg_sidebar: rgb(0x0b, 0x0c, 0x0d),
        bg_elevated: rgb(0x18, 0x19, 0x1c),
        bg_elevated_2: rgb(0x1c, 0x1d, 0x22),
        bg_input: rgb(0x14, 0x15, 0x17),
        faint_bg: rgb(0x16, 0x17, 0x1a),
        border: rgb(0x26, 0x28, 0x2c),
        border_subtle: rgb(0x1b, 0x1c, 0x1f),
        accent: rgb(0xe2, 0x8f, 0x5b),
        text: rgb(0xd8, 0xde, 0xe9),
        text_strong: rgb(0xee, 0xee, 0xf4),
        text_muted: rgb(0x8b, 0x8f, 0x99),
        text_faint: rgb(0x6b, 0x6d, 0x78),
        sidebar_section: rgb(0x6d, 0x71, 0x7b),
        user_bubble: rgb(0x22, 0x24, 0x2a),
        success: rgb(0x4a, 0xc8, 0x8c),
        danger: rgb(0xe0, 0x6c, 0x6c),
        diff_add_fg: rgb(0x99, 0xc7, 0x94),
        diff_add_bg: rgb(0x12, 0x24, 0x1b),
        diff_del_fg: rgb(0xec, 0x5f, 0x66),
        diff_del_bg: rgb(0x2c, 0x16, 0x18),
        widget_inactive_bg: rgb(0x20, 0x22, 0x26),
        widget_hovered_bg: rgb(0x2a, 0x2c, 0x31),
        widget_active_bg: rgb(0x30, 0x33, 0x39),
        widget_open_bg: rgb(0x24, 0x26, 0x2b),
        widget_active_border: rgb(0x33, 0x36, 0x3c),
        selection_bg: rgb(0x44, 0x2d, 0x1d),
        selection_stroke: rgb(0x96, 0x5f, 0x35),
        md_code_bg: rgb(0x24, 0x26, 0x2d),
        md_code_block_bg: rgb(0x13, 0x14, 0x18),
        md_code_block_header_bg: rgb(0x19, 0x1b, 0x21),
        md_code_block_border: rgb(0x2a, 0x2d, 0x34),
        md_quote_accent: rgb(0xc4, 0x82, 0x4f),
        md_code_fg: rgb(0xe1, 0xe4, 0xea),
        syntax: SyntaxPalette {
            foreground: rgb(0xd8, 0xde, 0xe9),
            comment: rgb(0x70, 0x78, 0x86),
            keyword: rgb(0xf0, 0x78, 0x78),
            function: rgb(0x82, 0xaa, 0xff),
            type_name: rgb(0xff, 0xcb, 0x6b),
            string: rgb(0xc3, 0xe8, 0x8d),
            number: rgb(0xf7, 0x8c, 0x6c),
            constant: rgb(0xc7, 0x92, 0xea),
            variable: rgb(0xd8, 0xde, 0xe9),
            operator: rgb(0x89, 0xdd, 0xff),
            tag: rgb(0xf0, 0x71, 0x78),
            attribute: rgb(0xff, 0xcb, 0x6b),
            regexp: rgb(0x89, 0xdd, 0xff),
        },
    };

    /// Light theme: warm near-white surfaces with dark ink, derived from [`Palette::DARK`]
    /// (accent and semantic colors darkened so they read on light backgrounds).
    pub const LIGHT: Palette = Palette {
        dark_base: false,
        bg_main: rgb(0xfb, 0xfb, 0xfa),
        bg_sidebar: rgb(0xf1, 0xf1, 0xef),
        bg_elevated: rgb(0xff, 0xff, 0xff),
        bg_elevated_2: rgb(0xf6, 0xf6, 0xf4),
        bg_input: rgb(0xff, 0xff, 0xff),
        faint_bg: rgb(0xf0, 0xf0, 0xee),
        border: rgb(0xd6, 0xd6, 0xd0),
        border_subtle: rgb(0xe6, 0xe6, 0xe1),
        accent: rgb(0xb4, 0x52, 0x19),
        text: rgb(0x1c, 0x1d, 0x20),
        text_strong: rgb(0x05, 0x06, 0x09),
        text_muted: rgb(0x5f, 0x63, 0x6b),
        text_faint: rgb(0x8b, 0x8f, 0x99),
        sidebar_section: rgb(0x80, 0x84, 0x8e),
        user_bubble: rgb(0xe8, 0xea, 0xef),
        success: rgb(0x2f, 0x9e, 0x6f),
        danger: rgb(0xc0, 0x39, 0x2b),
        diff_add_fg: rgb(0x1a, 0x7f, 0x37),
        diff_add_bg: rgb(0xe6, 0xff, 0xec),
        diff_del_fg: rgb(0xcf, 0x22, 0x2e),
        diff_del_bg: rgb(0xff, 0xeb, 0xe9),
        widget_inactive_bg: rgb(0xed, 0xed, 0xea),
        widget_hovered_bg: rgb(0xe3, 0xe3, 0xdf),
        widget_active_bg: rgb(0xd7, 0xd7, 0xd2),
        widget_open_bg: rgb(0xe8, 0xe8, 0xe4),
        widget_active_border: rgb(0xc4, 0xc4, 0xbe),
        selection_bg: rgb(0xf5, 0xe0, 0xcf),
        selection_stroke: rgb(0xd8, 0x9a, 0x62),
        md_code_bg: rgb(0xec, 0xec, 0xea),
        md_code_block_bg: rgb(0xf4, 0xf4, 0xf2),
        md_code_block_header_bg: rgb(0xeb, 0xeb, 0xe8),
        md_code_block_border: rgb(0xde, 0xde, 0xda),
        md_quote_accent: rgb(0xb4, 0x52, 0x19),
        md_code_fg: rgb(0x1f, 0x21, 0x26),
        syntax: SyntaxPalette {
            foreground: rgb(0x24, 0x29, 0x2f),
            comment: rgb(0x6a, 0x73, 0x7d),
            keyword: rgb(0xcf, 0x22, 0x2e),
            function: rgb(0x82, 0x50, 0xdf),
            type_name: rgb(0x95, 0x3f, 0x00),
            string: rgb(0x0a, 0x30, 0x69),
            number: rgb(0x05, 0x5d, 0xb8),
            constant: rgb(0x05, 0x5d, 0xb8),
            variable: rgb(0x24, 0x29, 0x2f),
            operator: rgb(0x05, 0x5d, 0xb8),
            tag: rgb(0x11, 0x6b, 0x2e),
            attribute: rgb(0x95, 0x3f, 0x00),
            regexp: rgb(0x11, 0x6b, 0x2e),
        },
    };

    /// Midnight: a pure-black OLED-friendly dark variant of [`Palette::DARK`].
    pub const MIDNIGHT: Palette = Palette {
        dark_base: true,
        bg_main: rgb(0x00, 0x00, 0x00),
        bg_sidebar: rgb(0x00, 0x00, 0x00),
        bg_elevated: rgb(0x0b, 0x0b, 0x0d),
        bg_elevated_2: rgb(0x10, 0x10, 0x13),
        bg_input: rgb(0x06, 0x06, 0x08),
        faint_bg: rgb(0x0a, 0x0a, 0x0c),
        border: rgb(0x1f, 0x20, 0x24),
        border_subtle: rgb(0x14, 0x15, 0x19),
        accent: rgb(0xe2, 0x8f, 0x5b),
        text: rgb(0xd8, 0xde, 0xe9),
        text_strong: rgb(0xee, 0xee, 0xf4),
        text_muted: rgb(0x8b, 0x8f, 0x99),
        text_faint: rgb(0x6b, 0x6d, 0x78),
        sidebar_section: rgb(0x6d, 0x71, 0x7b),
        user_bubble: rgb(0x14, 0x14, 0x18),
        success: rgb(0x4a, 0xc8, 0x8c),
        danger: rgb(0xe0, 0x6c, 0x6c),
        diff_add_fg: rgb(0x99, 0xc7, 0x94),
        diff_add_bg: rgb(0x0d, 0x1a, 0x13),
        diff_del_fg: rgb(0xec, 0x5f, 0x66),
        diff_del_bg: rgb(0x1f, 0x0f, 0x11),
        widget_inactive_bg: rgb(0x16, 0x16, 0x19),
        widget_hovered_bg: rgb(0x1f, 0x1f, 0x24),
        widget_active_bg: rgb(0x26, 0x26, 0x2c),
        widget_open_bg: rgb(0x1a, 0x1a, 0x1f),
        widget_active_border: rgb(0x2a, 0x2a, 0x30),
        selection_bg: rgb(0x38, 0x25, 0x18),
        selection_stroke: rgb(0x96, 0x5f, 0x35),
        md_code_bg: rgb(0x1a, 0x1c, 0x22),
        md_code_block_bg: rgb(0x0a, 0x0b, 0x0e),
        md_code_block_header_bg: rgb(0x10, 0x12, 0x18),
        md_code_block_border: rgb(0x20, 0x23, 0x29),
        md_quote_accent: rgb(0xc4, 0x82, 0x4f),
        md_code_fg: rgb(0xe1, 0xe4, 0xea),
        syntax: SyntaxPalette {
            foreground: rgb(0xd8, 0xde, 0xe9),
            comment: rgb(0x61, 0x68, 0x70),
            keyword: rgb(0xff, 0x7a, 0x90),
            function: rgb(0x82, 0xaa, 0xff),
            type_name: rgb(0xff, 0xcb, 0x6b),
            string: rgb(0xb5, 0xe8, 0x53),
            number: rgb(0xf7, 0x8c, 0x6c),
            constant: rgb(0xc7, 0x92, 0xea),
            variable: rgb(0xd8, 0xde, 0xe9),
            operator: rgb(0x89, 0xdd, 0xff),
            tag: rgb(0xff, 0x7a, 0x90),
            attribute: rgb(0xff, 0xcb, 0x6b),
            regexp: rgb(0x89, 0xdd, 0xff),
        },
    };

    /// Antigravity: deep obsidian canvas (`#0b0c0e`), subtly lifted dark charcoal chrome
    /// (`#111215`), crisp hairline borders, cool periwinkle inline-code pills, and high-contrast
    /// typography with real semibold weight.
    pub const ANTIGRAVITY: Palette = Palette {
        dark_base: true,
        bg_main: rgb(0x0b, 0x0c, 0x0e),
        bg_sidebar: rgb(0x11, 0x12, 0x15),
        bg_elevated: rgb(0x14, 0x15, 0x19),
        bg_elevated_2: rgb(0x1c, 0x1e, 0x24),
        bg_input: rgb(0x0f, 0x10, 0x13),
        faint_bg: rgb(0x13, 0x14, 0x18),
        border: rgb(0x26, 0x29, 0x32),
        border_subtle: rgb(0x1b, 0x1d, 0x24),
        accent: rgb(0x7d, 0xa4, 0xf8),
        text: rgb(0xe1, 0xe4, 0xeb),
        text_strong: rgb(0xf6, 0xf7, 0xfa),
        text_muted: rgb(0x8e, 0x93, 0xa0),
        text_faint: rgb(0x63, 0x68, 0x75),
        sidebar_section: rgb(0x7c, 0x81, 0x8e),
        user_bubble: rgb(0x17, 0x19, 0x1f),
        success: rgb(0x4a, 0xde, 0x80),
        danger: rgb(0xf0, 0x6a, 0x6a),
        diff_add_fg: rgb(0x5a, 0xd4, 0x88),
        diff_add_bg: rgb(0x10, 0x24, 0x1a),
        diff_del_fg: rgb(0xf0, 0x6a, 0x6a),
        diff_del_bg: rgb(0x29, 0x14, 0x17),
        widget_inactive_bg: rgb(0x1a, 0x1c, 0x22),
        widget_hovered_bg: rgb(0x22, 0x25, 0x2d),
        widget_active_bg: rgb(0x2a, 0x2e, 0x38),
        widget_open_bg: rgb(0x20, 0x23, 0x2b),
        widget_active_border: rgb(0x3b, 0x41, 0x52),
        selection_bg: rgb(0x24, 0x34, 0x52),
        selection_stroke: rgb(0x52, 0x78, 0xc6),
        md_code_bg: rgb(0x19, 0x1d, 0x28),
        md_code_block_bg: rgb(0x10, 0x11, 0x15),
        md_code_block_header_bg: rgb(0x15, 0x16, 0x1b),
        md_code_block_border: rgb(0x22, 0x25, 0x2e),
        md_quote_accent: rgb(0x7d, 0xa4, 0xf8),
        md_code_fg: rgb(0x9a, 0xba, 0xf8),
        syntax: SyntaxPalette {
            foreground: rgb(0xe1, 0xe4, 0xeb),
            comment: rgb(0x66, 0x6c, 0x7a),
            keyword: rgb(0xc4, 0x9b, 0xf8),
            function: rgb(0xe8, 0xc4, 0x6a),
            type_name: rgb(0x7d, 0xa4, 0xf8),
            string: rgb(0x7e, 0xd6, 0x9e),
            number: rgb(0xf0, 0xa8, 0x75),
            constant: rgb(0x9a, 0xba, 0xf8),
            variable: rgb(0xe1, 0xe4, 0xeb),
            operator: rgb(0x9b, 0xc2, 0xf0),
            tag: rgb(0xf0, 0x7a, 0x82),
            attribute: rgb(0xe8, 0xc4, 0x6a),
            regexp: rgb(0x7e, 0xd6, 0x9e),
        },
    };

    /// Zed: the dark chrome of Zed's Delta agent app — near-black graphite chat (`#1a1c1f`),
    /// a lifted sidebar (`#212327`), hairline borders, and Zed One Dark's blue accent and
    /// syntax colors. Pairs with the bundled IBM Plex Sans + Lilex fonts.
    pub const ZED: Palette = Palette {
        dark_base: true,
        bg_main: rgb(0x1a, 0x1c, 0x1f),
        bg_sidebar: rgb(0x21, 0x23, 0x27),
        bg_elevated: rgb(0x21, 0x23, 0x27),
        bg_elevated_2: rgb(0x2a, 0x2c, 0x32),
        bg_input: rgb(0x19, 0x1b, 0x1d),
        faint_bg: rgb(0x1e, 0x20, 0x23),
        border: rgb(0x2a, 0x2c, 0x32),
        border_subtle: rgb(0x23, 0x25, 0x29),
        accent: rgb(0x73, 0xad, 0xe8),
        text: rgb(0xdc, 0xe0, 0xe4),
        text_strong: rgb(0xf1, 0xf3, 0xf5),
        text_muted: rgb(0xa9, 0xaf, 0xbc),
        text_faint: rgb(0x87, 0x8a, 0x98),
        sidebar_section: rgb(0xa9, 0xaf, 0xbc),
        user_bubble: rgb(0x21, 0x23, 0x27),
        success: rgb(0xa1, 0xc1, 0x81),
        danger: rgb(0xd0, 0x72, 0x77),
        diff_add_fg: rgb(0x7b, 0xd9, 0x79),
        diff_add_bg: rgb(0x1c, 0x2a, 0x1f),
        diff_del_fg: rgb(0xff, 0x92, 0x8a),
        diff_del_bg: rgb(0x2e, 0x1d, 0x1f),
        widget_inactive_bg: rgb(0x26, 0x28, 0x2d),
        widget_hovered_bg: rgb(0x2c, 0x2e, 0x34),
        widget_active_bg: rgb(0x35, 0x37, 0x3d),
        widget_open_bg: rgb(0x2c, 0x2e, 0x34),
        widget_active_border: rgb(0x47, 0x67, 0x9e),
        selection_bg: rgb(0x2b, 0x39, 0x47),
        selection_stroke: rgb(0x47, 0x67, 0x9e),
        md_code_bg: rgb(0x26, 0x28, 0x2d),
        md_code_block_bg: rgb(0x19, 0x1b, 0x1d),
        md_code_block_header_bg: rgb(0x1e, 0x20, 0x23),
        md_code_block_border: rgb(0x2a, 0x2c, 0x32),
        md_quote_accent: rgb(0x73, 0xad, 0xe8),
        md_code_fg: rgb(0xdc, 0xe0, 0xe4),
        syntax: SyntaxPalette {
            foreground: rgb(0xac, 0xb2, 0xbe),
            comment: rgb(0x5d, 0x63, 0x6f),
            keyword: rgb(0xb4, 0x77, 0xcf),
            function: rgb(0x73, 0xad, 0xe9),
            type_name: rgb(0x6e, 0xb4, 0xbf),
            string: rgb(0xa1, 0xc1, 0x81),
            number: rgb(0xbf, 0x95, 0x6a),
            constant: rgb(0xdf, 0xc1, 0x84),
            variable: rgb(0xac, 0xb2, 0xbe),
            operator: rgb(0x6e, 0xb4, 0xbf),
            tag: rgb(0x74, 0xad, 0xe8),
            attribute: rgb(0x74, 0xad, 0xe8),
            regexp: rgb(0xa1, 0xc1, 0x81),
        },
    };

    /// Sublime: the classic Sublime Text "Monokai" scheme — warm charcoal surfaces
    /// (`#272822`), off-white ink, a vivid orange accent, and the signature pink/green
    /// signal colors.
    pub const SUBLIME: Palette = Palette {
        dark_base: true,
        bg_main: rgb(0x27, 0x28, 0x22),
        bg_sidebar: rgb(0x1e, 0x1f, 0x1c),
        bg_elevated: rgb(0x2f, 0x30, 0x2a),
        bg_elevated_2: rgb(0x38, 0x39, 0x30),
        bg_input: rgb(0x21, 0x22, 0x1c),
        faint_bg: rgb(0x2c, 0x2d, 0x26),
        border: rgb(0x3e, 0x3d, 0x32),
        border_subtle: rgb(0x33, 0x34, 0x2b),
        accent: rgb(0xfd, 0x97, 0x1f),
        text: rgb(0xf8, 0xf8, 0xf2),
        text_strong: rgb(0xfd, 0xff, 0xf1),
        text_muted: rgb(0xa5, 0x9f, 0x85),
        text_faint: rgb(0x75, 0x71, 0x5e),
        sidebar_section: rgb(0x8f, 0x8a, 0x75),
        user_bubble: rgb(0x38, 0x39, 0x30),
        success: rgb(0xa6, 0xe2, 0x2e),
        danger: rgb(0xf9, 0x26, 0x72),
        diff_add_fg: rgb(0xa6, 0xe2, 0x2e),
        diff_add_bg: rgb(0x26, 0x30, 0x1c),
        diff_del_fg: rgb(0xf9, 0x26, 0x72),
        diff_del_bg: rgb(0x35, 0x1a, 0x24),
        widget_inactive_bg: rgb(0x34, 0x35, 0x2c),
        widget_hovered_bg: rgb(0x3f, 0x40, 0x34),
        widget_active_bg: rgb(0x49, 0x4a, 0x3c),
        widget_open_bg: rgb(0x3a, 0x3b, 0x30),
        widget_active_border: rgb(0x57, 0x57, 0x45),
        selection_bg: rgb(0x49, 0x48, 0x3e),
        selection_stroke: rgb(0x75, 0x71, 0x5e),
        md_code_bg: rgb(0x38, 0x39, 0x30),
        md_code_block_bg: rgb(0x1e, 0x1f, 0x1c),
        md_code_block_header_bg: rgb(0x2a, 0x2b, 0x24),
        md_code_block_border: rgb(0x3e, 0x3d, 0x32),
        md_quote_accent: rgb(0xfd, 0x97, 0x1f),
        md_code_fg: rgb(0xe6, 0xdb, 0x74),
        syntax: SyntaxPalette {
            foreground: rgb(0xf8, 0xf8, 0xf2),
            comment: rgb(0x75, 0x71, 0x5e),
            keyword: rgb(0xf9, 0x26, 0x72),
            function: rgb(0xa6, 0xe2, 0x2e),
            type_name: rgb(0x66, 0xd9, 0xef),
            string: rgb(0xe6, 0xdb, 0x74),
            number: rgb(0xae, 0x81, 0xff),
            constant: rgb(0xae, 0x81, 0xff),
            variable: rgb(0xf8, 0xf8, 0xf2),
            operator: rgb(0xf9, 0x26, 0x72),
            tag: rgb(0xf9, 0x26, 0x72),
            attribute: rgb(0xa6, 0xe2, 0x2e),
            regexp: rgb(0xe6, 0xdb, 0x74),
        },
    };

    /// Sublime 4: the Sublime Text 4 default "Mariana" scheme — desaturated blue-grey
    /// surfaces (`#2b303b`), a soft blue accent, and Mariana's green/red/teal signals.
    pub const MARIANA: Palette = Palette {
        dark_base: true,
        bg_main: rgb(0x2b, 0x30, 0x3b),
        bg_sidebar: rgb(0x21, 0x25, 0x2b),
        bg_elevated: rgb(0x33, 0x3a, 0x45),
        bg_elevated_2: rgb(0x3b, 0x43, 0x51),
        bg_input: rgb(0x23, 0x27, 0x2e),
        faint_bg: rgb(0x2f, 0x35, 0x40),
        border: rgb(0x3f, 0x46, 0x50),
        border_subtle: rgb(0x2c, 0x31, 0x3b),
        accent: rgb(0x66, 0x99, 0xcc),
        text: rgb(0xd8, 0xde, 0xe9),
        text_strong: rgb(0xf2, 0xf4, 0xf8),
        text_muted: rgb(0x8b, 0x95, 0xa3),
        text_faint: rgb(0x65, 0x70, 0x7d),
        sidebar_section: rgb(0x7e, 0x8a, 0x99),
        user_bubble: rgb(0x33, 0x3a, 0x45),
        success: rgb(0x99, 0xc7, 0x94),
        danger: rgb(0xec, 0x5f, 0x67),
        diff_add_fg: rgb(0x99, 0xc7, 0x94),
        diff_add_bg: rgb(0x26, 0x31, 0x2a),
        diff_del_fg: rgb(0xec, 0x5f, 0x67),
        diff_del_bg: rgb(0x32, 0x23, 0x2a),
        widget_inactive_bg: rgb(0x33, 0x3a, 0x45),
        widget_hovered_bg: rgb(0x3d, 0x45, 0x52),
        widget_active_bg: rgb(0x47, 0x50, 0x5e),
        widget_open_bg: rgb(0x38, 0x40, 0x49),
        widget_active_border: rgb(0x56, 0x60, 0x6e),
        selection_bg: rgb(0x41, 0x50, 0x5f),
        selection_stroke: rgb(0x66, 0x99, 0xcc),
        md_code_bg: rgb(0x33, 0x3a, 0x45),
        md_code_block_bg: rgb(0x21, 0x25, 0x2b),
        md_code_block_header_bg: rgb(0x2c, 0x32, 0x3d),
        md_code_block_border: rgb(0x3f, 0x46, 0x50),
        md_quote_accent: rgb(0x66, 0x99, 0xcc),
        md_code_fg: rgb(0x5f, 0xb3, 0xb3),
        syntax: SyntaxPalette {
            foreground: rgb(0xd8, 0xde, 0xe9),
            comment: rgb(0x7f, 0x8c, 0x98),
            keyword: rgb(0xc6, 0x95, 0xc6),
            function: rgb(0x66, 0x99, 0xcc),
            type_name: rgb(0xfa, 0xc8, 0x63),
            string: rgb(0x99, 0xc7, 0x94),
            number: rgb(0xf9, 0xae, 0x58),
            constant: rgb(0xf9, 0xae, 0x58),
            variable: rgb(0xd8, 0xde, 0xe9),
            operator: rgb(0x5f, 0xb3, 0xb3),
            tag: rgb(0xec, 0x5f, 0x67),
            attribute: rgb(0xfa, 0xc8, 0x63),
            regexp: rgb(0x99, 0xc7, 0x94),
        },
    };
}

/// The globally-active palette. Read on every frame by the `c_*` accessors; written
/// only when the theme changes. egui renders on a single thread, so contention is nil.
static ACTIVE_PALETTE: RwLock<Palette> = RwLock::new(Palette::DARK);

/// Snapshot of the active palette.
pub fn active_palette() -> Palette {
    ACTIVE_PALETTE.read().map(|g| *g).unwrap_or(Palette::DARK)
}

static PALETTE_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Swap the active palette. Call [`super::setup_style`] afterwards to rebuild egui visuals.
pub fn set_active_palette(p: Palette) {
    if let Ok(mut guard) = ACTIVE_PALETTE.write() {
        *guard = p;
    }
    PALETTE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Bumped on every palette switch. Caches that bake theme colors into galleys key on it.
pub fn palette_generation() -> u64 {
    PALETTE_GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

macro_rules! palette_accessors {
    ($($name:ident => $field:ident),* $(,)?) => {
        $(
            #[inline]
            pub fn $name() -> Color32 {
                // Read the one field under the lock instead of copying the whole palette:
                // these accessors run thousands of times per frame.
                ACTIVE_PALETTE
                    .read()
                    .map(|p| p.$field)
                    .unwrap_or(Palette::DARK.$field)
            }
        )*
    };
}

// Accessors mirroring the former `C_*` constants. They resolve against the active palette.
palette_accessors! {
    c_bg_main => bg_main,
    c_bg_sidebar => bg_sidebar,
    c_bg_elevated => bg_elevated,
    c_bg_elevated_2 => bg_elevated_2,
    c_bg_input => bg_input,
    c_border => border,
    c_border_subtle => border_subtle,
    c_accent => accent,
    c_text => text,
    c_text_strong => text_strong,
    c_text_muted => text_muted,
    c_text_faint => text_faint,
    c_sidebar_section => sidebar_section,
    c_user_bubble => user_bubble,
    c_success => success,
    c_danger => danger,
    c_diff_add_fg => diff_add_fg,
    c_diff_add_bg => diff_add_bg,
    c_diff_del_fg => diff_del_fg,
    c_diff_del_bg => diff_del_bg,
    c_md_code_bg => md_code_bg,
    c_md_code_block_bg => md_code_block_bg,
    c_md_code_block_header_bg => md_code_block_header_bg,
    c_md_code_block_border => md_code_block_border,
    c_md_quote_accent => md_quote_accent,
    c_md_code_fg => md_code_fg,
}

// ─── Derived semantic colors ─────────────────────────────────────────────────
//
// Signals (error/warning/info/tool-state) used in the transcript, git panel, composer, etc.
// Historically dozens of `Color32::from_rgb(...)` literals were scattered through the UI and
// shadowed the active palette — they read fine on the dark theme but stayed identical on light,
// breaking consistency. These helpers build each tint from the *active* accent/danger/success so a
// theme swap re-skins them automatically. All take a base hue (an accent/danger/success color).

/// Composite `base` over the panel background at `alpha/255` opacity (gives a translucent panel
/// tint that works on both dark and light surfaces without a hard-coded RGB). Note the blend
/// starts from the panel background: alpha 30 means a faint wash of `base`, not 88% of it —
/// the earlier inverted blend is what made accent/danger "tints" render as near-solid color.
fn tint_on_panels(base: Color32, alpha: u8) -> Color32 {
    let bg = c_bg_main();
    Color32::from_rgba_unmultiplied(
        u8_blend(bg.r(), base.r(), alpha),
        u8_blend(bg.g(), base.g(), alpha),
        u8_blend(bg.b(), base.b(), alpha),
        255,
    )
}

/// Blend a surface channel toward a `tint` color by `alpha/255` — used to give elevated surfaces
/// (pills, borders) a faint accent/danger hue without darkening toward bg_main.
fn surface_tint(surface: Color32, tint: Color32, alpha: u8) -> Color32 {
    Color32::from_rgb(
        u8_blend(surface.r(), tint.r(), alpha),
        u8_blend(surface.g(), tint.g(), alpha),
        u8_blend(surface.b(), tint.b(), alpha),
    )
}

/// Linear blend of two u8 channels toward `b` by `t` (0..=255 → 0..=1).
fn u8_blend(a: u8, b: u8, t: u8) -> u8 {
    let f = t as f32 / 255.0;
    let af = a as f32;
    let bf = b as f32;
    (af + (bf - af) * f).round().clamp(0.0, 255.0) as u8
}

/// Solid stem (text/foreground) color for an error — danger, but nudged so it stays readable on
/// elevated backgrounds; on light themes `c_danger` is already dark enough.
pub fn c_error_fg() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        // brightened danger, red-ish
        Color32::from_rgb(0xff, 0xb0, 0xb0)
    } else {
        p.danger
    }
}

/// Solid stem color for a warning (agent stream errors).
pub fn c_warning_fg() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        Color32::from_rgb(0xff, 0xd0, 0xa0)
    } else {
        Color32::from_rgb(0x9a, 0x6a, 0x10)
    }
}

// Agent status glyphs on chat tabs and sidebar rows: one colour per status, the same everywhere.

/// A working agent: the amber spinner, and the activity icon of one still monitoring.
pub fn c_agent_working() -> Color32 {
    if active_palette().dark_base {
        Color32::from_rgb(0xe8, 0xb4, 0x4c)
    } else {
        Color32::from_rgb(0xb0, 0x76, 0x08)
    }
}

/// An agent waiting on the user: the orange "?".
pub fn c_agent_question() -> Color32 {
    if active_palette().dark_base {
        Color32::from_rgb(0xf5, 0x8a, 0x3c)
    } else {
        Color32::from_rgb(0xc9, 0x58, 0x10)
    }
}

/// An agent whose last turn failed: the red dot.
pub fn c_agent_failed() -> Color32 {
    c_danger()
}

/// An agent whose last turn the user stopped: the grey dot.
pub fn c_agent_stopped() -> Color32 {
    c_text_faint()
}

/// An agent whose last turn finished: the emerald dot.
pub fn c_agent_done() -> Color32 {
    if active_palette().dark_base {
        Color32::from_rgb(0x34, 0xd3, 0x99)
    } else {
        Color32::from_rgb(0x05, 0x96, 0x69)
    }
}

/// Error banner background (danger tint on the panel).
pub fn c_error_bg() -> Color32 {
    tint_on_panels(c_danger(), 40)
}
/// Error banner stroke.
pub fn c_error_stroke() -> Color32 {
    tint_on_panels(c_danger(), 110)
}
/// Warning banner background.
pub fn c_warning_bg() -> Color32 {
    tint_on_panels(Color32::from_rgb(0xb9, 0x8a, 0x2a), 36)
}
/// Warning banner stroke.
pub fn c_warning_stroke() -> Color32 {
    tint_on_panels(Color32::from_rgb(0xb9, 0x8a, 0x2a), 110)
}
/// Info / approval card background — a faint accent tint.
pub fn c_info_bg() -> Color32 {
    tint_on_panels(c_accent(), 30)
}

/// Dimmed backdrop behind modal dialogs. Lighter on light themes so the page still
/// reads through instead of going near-black.
pub fn c_modal_backdrop() -> Color32 {
    if active_palette().dark_base {
        Color32::from_black_alpha(140)
    } else {
        Color32::from_black_alpha(80)
    }
}

/// Left rail on thinking blocks — accent sunk toward the panel so it reads as a
/// quiet hairline, not a highlight.
pub fn c_thinking_rail() -> Color32 {
    tint_on_panels(c_accent(), 90)
}

/// Selected-row background, app-wide (sidebar rows, settings nav, git panel, …) —
/// a clean lifted surface so active items read crisp and calm rather than garishly tinted.
pub fn c_row_active() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        p.bg_elevated_2
    } else {
        tint_on_panels(p.accent, 28)
    }
}
/// Hover background, app-wide — a subtle surface lift on dark themes, soft wash on light.
pub fn c_row_hover() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        surface_tint(p.bg_elevated, p.text, 10)
    } else {
        tint_on_panels(p.accent, 14)
    }
}

/// Colors identifying projects in the sidebar (folder glyphs, tags on chats listed outside
/// their project): eight clearly different hues, lighter for dark themes and deeper for light.
/// [`project_tag_slot`] picks a project's preferred one.
pub fn project_tag_colors() -> [Color32; 8] {
    const DARK: [Color32; 8] = [
        rgb(0x6c, 0xa6, 0xe8), // blue
        rgb(0x6c, 0xc4, 0x8a), // green
        rgb(0xe0, 0xb2, 0x5c), // amber
        rgb(0xb4, 0x8c, 0xe6), // purple
        rgb(0x4f, 0xc1, 0xc0), // teal
        rgb(0xe5, 0x7f, 0x9a), // rose
        rgb(0xe2, 0x92, 0x5b), // orange
        rgb(0xa8, 0xc7, 0x66), // lime
    ];
    const LIGHT: [Color32; 8] = [
        rgb(0x2f, 0x6f, 0xb8),
        rgb(0x2e, 0x8a, 0x55),
        rgb(0xa8, 0x74, 0x0f),
        rgb(0x7a, 0x4f, 0xc2),
        rgb(0x1e, 0x87, 0x86),
        rgb(0xb8, 0x44, 0x66),
        rgb(0xb8, 0x5e, 0x1f),
        rgb(0x6b, 0x8a, 0x1f),
    ];
    if active_palette().dark_base {
        DARK
    } else {
        LIGHT
    }
}

/// The index in [`project_tag_colors`] a project root prefers: FNV-1a of the path, stable
/// across runs and platforms (unlike `DefaultHasher`).
pub fn project_tag_slot(root_path: &str) -> usize {
    let hash = root_path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    (hash % 8) as usize
}

/// High-contrast primary send/action circle fill (crisp near-white on dark themes, dark ink on
/// light themes), giving the composer's primary CTA Antigravity's unmistakable visual weight.
pub fn c_send_bg() -> Color32 {
    active_palette().text_strong
}

/// Icon/foreground color painted inside [`c_send_bg`].
pub fn c_send_fg() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        p.bg_main
    } else {
        Color32::WHITE
    }
}

/// Foreground for text/icons drawn on an accent-filled surface (primary buttons, send).
/// The dark themes use a light copper accent, so ink on it must be near-black; on light
/// themes the accent is dark enough for white.
pub fn c_on_accent() -> Color32 {
    if active_palette().dark_base {
        Color32::from_rgb(0x17, 0x0e, 0x07)
    } else {
        Color32::WHITE
    }
}

/// Background for a selected pill tab (provider row, compute target, sub-tabs) — a faint
/// accent tint over the elevated surface so the active choice reads as "on", not just lighter.
pub fn c_pill_selected_bg() -> Color32 {
    let p = active_palette();
    surface_tint(p.bg_elevated_2, p.accent, 46)
}

/// Border for a selected pill tab.
pub fn c_pill_selected_border() -> Color32 {
    let p = active_palette();
    surface_tint(p.border, p.accent, 120)
}

/// Composer card border while the input has keyboard focus — a calm, subtle border lift
/// so the card reads as active without drawing a loud colored box around the composer.
pub fn c_composer_focus_border() -> Color32 {
    let p = active_palette();
    surface_tint(p.border, p.text_muted, 55)
}

// ── Tool pill palettes (single source of truth for the transcript tool pills + edit blocks) ──

/// Background for a plain (done) tool pill. Uses the theme's input surface on dark themes so
/// the pill remains distinct without introducing a foreign near-black block (especially visible
/// on blue-grey themes such as Sublime Text 4 / Mariana).
pub fn c_tool_pill_bg() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        p.bg_input
    } else {
        p.bg_elevated_2
    }
}
/// Background for a running tool pill. Deliberately identical to the plain pill — the
/// running state is carried by the spinner and the "running" badge, so the pill surface
/// itself stays quiet instead of tinting the whole block with the accent.
pub fn c_tool_running_bg() -> Color32 {
    c_tool_pill_bg()
}
/// Background for an errored tool pill. Keep the normal tool surface and add only a quiet danger
/// wash, so failures remain recognizable without turning into high-contrast red/black blocks.
pub fn c_tool_error_bg() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        surface_tint(p.bg_input, p.danger, 14)
    } else {
        surface_tint(p.bg_elevated_2, p.danger, 18)
    }
}
/// Border for a plain tool pill.
pub fn c_tool_pill_border() -> Color32 {
    c_border_subtle()
}
/// Border for a running tool pill — quiet like [`c_tool_pill_border`], see [`c_tool_running_bg`].
pub fn c_tool_running_border() -> Color32 {
    c_tool_pill_border()
}
/// Border for an errored tool pill.
pub fn c_tool_error_border() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        surface_tint(p.border_subtle, p.danger, 55)
    } else {
        surface_tint(p.border, p.danger, 90)
    }
}
/// Foreground for an errored tool label. On dark themes, blend the danger hue into normal text
/// rather than using a bright fixed pink that can overpower muted palettes such as Mariana.
pub fn c_tool_error_fg() -> Color32 {
    let p = active_palette();
    if p.dark_base {
        surface_tint(p.text, p.danger, 100)
    } else {
        p.danger
    }
}
/// Background for expanded tool output and the diff body of edit tools. Follow the theme's
/// input surface on dark themes so edit views share the same quiet surface as tool-call pills.
pub fn c_tool_diff_bg() -> Color32 {
    let p = active_palette();
    if p.dark_base { p.bg_input } else { p.bg_main }
}

/// Serializes tests that switch or depend on the process-wide palette; the test harness runs
/// them in parallel, so a switch could otherwise land between two reads in another test.
#[cfg(test)]
pub(crate) static PALETTE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_and_read_active_palette() {
        let _guard = PALETTE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_active_palette(Palette::LIGHT);
        assert_eq!(active_palette(), Palette::LIGHT);
        assert_eq!(c_bg_main(), Palette::LIGHT.bg_main);
        // Restore default so other tests are not affected by global state.
        set_active_palette(Palette::DARK);
        assert_eq!(c_bg_main(), Palette::DARK.bg_main);
    }
}
