//! Runtime-configurable semantic theme for Jcode Desktop.

mod palettes;

use gpui::{Hsla, Rgba, rgb, rgba};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering},
};

#[derive(Clone)]
#[allow(non_snake_case)]
pub struct Theme {
    pub BG: Rgba,
    pub CANVAS_DOT: Rgba,
    pub PANEL_BG: Rgba,
    pub PANEL_BORDER: Rgba,
    pub PANEL_BORDER_FOCUS: Rgba,
    pub PANEL_BORDER_IDLE: Rgba,
    pub HEADER_BG: Rgba,
    pub TEXT: Rgba,
    pub TEXT_DIM: Rgba,
    pub TEXT_USER: Rgba,
    pub ACCENT: Rgba,
    pub ACCENT_DIM: Rgba,
    pub USER_ACCENT: Rgba,
    pub AI_ACCENT: Rgba,
    pub USER_BG: Rgba,
    /// Maximum age-rainbow wash. Neutral palettes can keep prompt paper untinted.
    pub PROMPT_TINT_STRENGTH: f32,
    pub TOOL_BG: Rgba,
    pub TOOL_TEXT: Rgba,
    pub REASONING: Rgba,
    pub REASONING_BG: Rgba,
    pub TEXT_FAINT: Rgba,
    pub TOOL_BORDER: Rgba,
    pub ERROR_BG: Rgba,
    pub CODE_BG: Rgba,
    pub CODE_TEXT: Rgba,
    pub INLINE_CODE_BG: Rgba,
    pub CODE_BORDER: Rgba,
    pub CODE_HEADER_BG: Rgba,
    pub CODE_GUTTER: Rgba,
    pub CODE_KEYWORD: Rgba,
    pub CODE_STRING: Rgba,
    pub CODE_COMMENT: Rgba,
    pub CODE_NUMBER: Rgba,
    pub CODE_TYPE: Rgba,
    pub CODE_PUNCT: Rgba,
    pub CODE_FUNCTION: Rgba,
    pub CODE_VARIABLE: Rgba,
    pub CODE_CONTROL: Rgba,
    pub CODE_CONSTANT: Rgba,
    pub CODE_TAG: Rgba,
    pub CODE_ATTRIBUTE: Rgba,
    pub ACCENT_MUTED: Rgba,
    pub QUOTE_BG: Rgba,
    pub TABLE_STRIPE: Rgba,
    pub INPUT_BG: Rgba,
    pub INPUT_BORDER: Rgba,
    pub CURSOR: Rgba,
    pub SELECTION: Rgba,
    pub ERROR: Rgba,
    pub OK: Rgba,
    pub WARN: Rgba,
    pub HEADING: Rgba,
    pub LINK: Rgba,
    pub MINIMAP_TRACK: Rgba,
    pub MINIMAP_TRACK_ACTIVE: Rgba,
    pub MINIMAP_VIEWPORT: Rgba,
    pub MINIMAP_PANEL: Rgba,
    pub MINIMAP_PANEL_BUSY: Rgba,
    pub MINIMAP_BG: Rgba,
    pub FONT_UI: &'static str,
    pub FONT_AI: &'static str,
    pub FONT_MONO: &'static str,
}

impl Theme {
    /// Popovers cover application content, not the desktop. Window vibrancy and
    /// translucent palettes must never let underlying transcript ink show through.
    pub fn popover_background(&self) -> Rgba {
        let mut paper = self.PANEL_BG;
        paper.a = 1.0;
        paper
    }

    /// Large glass overlays (settings, dialogs) keep more of the glass tint
    /// than a floating popover so ink underneath stays quiet while the surface
    /// remains translucent. Opaque palettes are unchanged.
    pub fn overlay_background(&self) -> Rgba {
        let mut color = self.PANEL_BG;
        if color.a < 1.0 {
            color.a = color.a.max(0.86);
        }
        color
    }

    /// Composite a translucent surface tint over an opaque base so the result
    /// paints as one solid layer. Windows accumulates destination alpha across
    /// painted layers (`dst_a = src_a + dst_a`), so a surface drawn on top of
    /// another translucent region must be opaque instead of translucent.
    pub fn solid_over(top: Rgba, base: Rgba) -> Rgba {
        let base = Self::opaque(base);
        let a = top.a;
        Rgba {
            r: top.r * a + base.r * (1.0 - a),
            g: top.g * a + base.g * (1.0 - a),
            b: top.b * a + base.b * (1.0 - a),
            a: 1.0,
        }
    }

    /// Base glass surface for a translucent palette. The sidebar, the canvas
    /// column and the focused pane each paint this one translucent layer over
    /// the blurred desktop, so the whole window shares one tint and one alpha.
    pub fn glass_base(&self) -> Rgba {
        self.HEADER_BG
    }

    /// Pane background for a translucent palette: each pane paints exactly one
    /// translucent tint over the desktop, so the focused and the unfocused pane
    /// stay equally see-through and differ only by tint. Nothing may be painted
    /// underneath a pane: Windows accumulates destination alpha across painted
    /// layers, so a second translucent layer turns the pane opaque.
    pub fn glass_panel(&self, focused: bool) -> Rgba {
        if focused {
            self.glass_base()
        } else {
            self.PANEL_BG
        }
    }

    /// A light wash of the CLI prompt-number rainbow in reverse hue order.
    /// Newest prompts start violet and older prompts move toward red, retaining
    /// the exponential fade back into the palette's card paper rather than gray.
    /// Backgrounds need much less color than the CLI's small foreground labels.
    pub fn prompt_background(&self, distance: usize) -> Rgba {
        const RAINBOW: [u32; 7] = [
            0xff5050, 0xffa050, 0xffe650, 0x50dc64, 0x50c8dc, 0x648cff, 0xb464ff,
        ];
        let tint = rgb(RAINBOW[RAINBOW.len() - 1 - distance.min(RAINBOW.len() - 1)]);
        let strength = self.PROMPT_TINT_STRENGTH * (-0.4 * distance as f32).exp();
        // Prompt cards cover transcript text, including with custom RGBA themes.
        // Blend a light tint into opaque paper, never into a translucent layer.
        let mut paper = self.USER_BG;
        paper.a = 1.0;
        paper.blend(tint.opacity(strength))
    }

    /// Workspace numbers and selection use the theme's neutral ink, not
    /// per-workspace colors. Numbers provide the stable workspace identity.
    pub fn workspace_accent(&self, _row: usize) -> Rgba {
        self.TEXT_DIM
    }

    /// Recessed backing for the active pane, raised paper for its neighbors.
    /// Use palette roles rather than dimming the entire pane so transcript text,
    /// code, images, and controls retain their original contrast and opacity.
    pub fn panel_background(&self, focused: bool) -> Rgba {
        if focused {
            self.HEADER_BG
        } else {
            self.PANEL_BG
        }
    }

    /// Fill for a text input. Inputs sit over transcript rows that keep
    /// scrolling behind the floating composer, so the fill must stay opaque:
    /// a translucent or clear field lets the rows show through its background.
    /// The surrounding glass pane still supplies the single translucent layer.
    pub fn input_background(&self) -> Rgba {
        Self::opaque(self.INPUT_BG)
    }

    pub fn global() -> &'static Self {
        let palettes = themes();
        let active = ACTIVE_THEME.load(Ordering::Acquire);
        if active & TRANSITIONING == 0 {
            return &palettes[active];
        }
        let mut transition = transition_state().lock().unwrap();
        // Reload under the selection lock, never pairing an old target with a
        // concurrently selected source palette.
        let target = ACTIVE_THEME.load(Ordering::Relaxed) & !TRANSITIONING;
        if let Some((from, started)) = *transition {
            let progress = started.elapsed().as_secs_f32() / 0.18;
            if progress < 1.0 {
                let step = (progress * 16.0).round().clamp(0.0, 16.0) as usize;
                return &transition_frames(from, target)[step];
            }
            *transition = None;
        }
        ACTIVE_THEME.store(target, Ordering::Release);
        &palettes[target]
    }

    /// Final palette for expensive cached artwork. Transition frames should not
    /// trigger repeated diagram layout and path tessellation while fading UI.
    pub fn selected() -> &'static Self {
        let _ = themes();
        &themes()[ACTIVE_THEME.load(Ordering::Acquire) & !TRANSITIONING]
    }

    pub fn active_preset() -> ThemePreset {
        let _ = themes();
        ThemePreset::ALL[ACTIVE_THEME.load(Ordering::Acquire) & !TRANSITIONING]
    }

    pub fn select(preset: ThemePreset) {
        // The fade runs on wall-clock time, which GPUI's test executor cannot
        // advance, so each switch kept redrawing for its full 180 ms. The
        // palette is also process-global, so a fade started by one test leaked
        // in-between colours into tests running in parallel. Switch instantly.
        let animate = !(cfg!(any(test, feature = "test-support"))
            || crate::config::get().appearance.reduce_motion);
        select_theme(preset.index(), animate);
    }

    /// Settled palette for a preset, for swatch previews that should not
    /// depend on the active theme.
    pub fn preview(preset: ThemePreset) -> &'static Self {
        &themes()[preset.index()]
    }

    /// A translucent canvas lets the desktop wallpaper through. Such palettes
    /// ask the compositor to blur behind the window so text stays legible.
    pub fn is_translucent(&self) -> bool {
        self.BG.a < 1.0
    }

    /// Restore a palette color to full alpha for ink drawn on top of it.
    pub fn opaque(color: Rgba) -> Rgba {
        let mut color = color;
        color.a = 1.0;
        color
    }

    /// Canvas ink that stays opaque while the window background turns
    /// translucent.
    pub fn canvas_ink(&self) -> Rgba {
        Self::opaque(self.BG)
    }

    /// Panel ink for labels drawn on accent fills.
    pub fn panel_ink(&self) -> Rgba {
        Self::opaque(self.PANEL_BG)
    }

    /// Live whole-app background opacity.
    pub fn background_opacity() -> f32 {
        let _ = themes();
        f32::from_bits(BACKGROUND_OPACITY.load(Ordering::Acquire))
    }

    /// Change the whole-app background opacity, rebuilding every palette so
    /// existing windows and windows opened later share the same surfaces.
    pub fn set_background_opacity(opacity: f32) {
        let opacity = crate::config::normalize_background_opacity(opacity);
        let _ = themes();
        let previous = f32::from_bits(BACKGROUND_OPACITY.load(Ordering::Acquire));
        if (previous - opacity).abs() < 0.001 {
            return;
        }
        BACKGROUND_OPACITY.store(opacity.to_bits(), Ordering::Release);
        let table = theme_table(opacity);
        let pointer: *mut [Theme; ThemePreset::ALL.len()] = table as *const _ as *mut _;
        THEMES_PTR.store(pointer, Ordering::Release);
        THEME_GENERATION.fetch_add(1, Ordering::AcqRel);
        settle_theme_transition();
    }

    /// Window background the settled palette needs.
    pub fn window_background() -> gpui::WindowBackgroundAppearance {
        if !Self::selected().is_translucent() {
            return gpui::WindowBackgroundAppearance::Opaque;
        }
        // Translucent palettes only exist below full opacity; the palette's
        // own alpha composites over the desktop directly, without the tinted
        // acrylic backdrop.
        gpui::WindowBackgroundAppearance::Transparent
    }

    /// Apply the palette's window background when it changes. `applied`
    /// remembers the last value per window so frames do not re-commit the
    /// compositor blur region.
    pub fn sync_window_background(
        window: &gpui::Window,
        applied: &mut Option<gpui::WindowBackgroundAppearance>,
    ) {
        let wanted = Self::window_background();
        if *applied != Some(wanted) {
            window.set_background_appearance(wanted);
            *applied = Some(wanted);
        }
    }

    pub fn is_transitioning() -> bool {
        ACTIVE_THEME.load(Ordering::Acquire) & TRANSITIONING != 0
    }

    fn configured(mut theme: Self, background_opacity: f32) -> Self {
        let config = crate::config::get();
        theme.apply_fonts(&config.appearance);
        for (role, value) in &config.appearance.colors {
            match parse_color(value) {
                Some(color) => theme.set_color(role, color),
                None => eprintln!("ignoring invalid desktop color {role}={value:?}"),
            }
        }
        theme.apply_background_opacity(background_opacity);
        theme
    }

    /// Set the three region surfaces from the whole-app opacity, so 100% is
    /// fully opaque for every palette including the glass themes. Text,
    /// borders, accent fills, prompt cards and popovers keep their palette
    /// alpha so content stays legible over the desktop.
    ///
    /// Windows' DirectX renderer accumulates destination alpha across painted
    /// layers (`dst_a = src_a + dst_a`), so a pixel can carry only one
    /// translucent layer before it saturates. Regions (canvas, panels, sidebar,
    /// header) therefore carry the slider's alpha once each, the window root
    /// paints nothing while translucent, and content surfaces (code blocks,
    /// inputs, tool cards) stay opaque so text never sits on a desktop blend.
    fn apply_background_opacity(&mut self, opacity: f32) {
        let opacity = crate::config::normalize_background_opacity(opacity);
        let floors = [
            self.legibility_floor(self.BG),
            self.legibility_floor(self.PANEL_BG),
            self.legibility_floor(self.HEADER_BG),
        ];
        for (color, floor) in [&mut self.BG, &mut self.PANEL_BG, &mut self.HEADER_BG]
            .into_iter()
            .zip(floors)
        {
            color.a = opacity.max(floor);
        }
        if opacity >= 1.0 {
            // The glass themes ship translucent content surfaces; at 100%
            // the whole window is opaque, so make them solid paper too.
            for color in [
                &mut self.TOOL_BG,
                &mut self.CODE_BG,
                &mut self.CODE_HEADER_BG,
                &mut self.INLINE_CODE_BG,
                &mut self.INPUT_BG,
                &mut self.MINIMAP_BG,
            ] {
                color.a = 1.0;
            }
        }
    }

    /// Smallest alpha at which `role` still keeps both primary and dim text at
    /// WCAG 4.5:1 over the worst-case wallpaper (white behind a dark palette,
    /// black behind a light one). The opacity slider stops there: below it the
    /// desktop washes the surface out and the ink can no longer be read.
    fn legibility_floor(&self, role: Rgba) -> f32 {
        let wallpaper = if srgb_luminance(self.TEXT) > 0.5 {
            rgb(0xffffff)
        } else {
            rgb(0x000000)
        };
        let passes = |alpha: f32| {
            let surface = over_opaque(Rgba { a: alpha, ..role }, wallpaper);
            contrast_ratio(self.TEXT, surface) >= 4.5
                && contrast_ratio(self.TEXT_DIM, surface) >= 4.5
        };
        if !passes(1.0) {
            return 1.0;
        }
        if passes(0.0) {
            return 0.0;
        }
        let (mut low, mut high) = (0.0f32, 1.0f32);
        for _ in 0..24 {
            let mid = (low + high) * 0.5;
            if passes(mid) {
                high = mid;
            } else {
                low = mid;
            }
        }
        high
    }

    /// Background for a window's root canvas. Below full opacity the regions
    /// inside the window already carry the slider's alpha, so the root stays
    /// clear instead of stacking a second translucent layer over them.
    pub fn window_root_background(&self, lone_panel: bool) -> Rgba {
        if self.is_translucent() {
            gpui::transparent_black().into()
        } else {
            self.panel_background(lone_panel)
        }
    }

    fn apply_fonts(&mut self, appearance: &crate::config::AppearanceConfig) {
        if let Some(font) = appearance.ui_font.as_deref() {
            self.FONT_UI = Box::leak(font.to_owned().into_boxed_str());
        }
        self.FONT_AI = appearance.ai_font.as_deref().map_or(self.FONT_UI, |font| {
            Box::leak(font.to_owned().into_boxed_str())
        });
        if let Some(font) = appearance.mono_font.as_deref() {
            self.FONT_MONO = Box::leak(font.to_owned().into_boxed_str());
        }
    }

    // Warm neutral: charcoal and stone surfaces, ivory type, restrained sandstone focus.
    fn defaults() -> Self {
        Self {
            BG: rgb_c(0x1c1a18),
            CANVAS_DOT: rgba_c(0xe4ddd30a),
            PANEL_BG: rgb_c(0x272420),
            PANEL_BORDER: rgb_c(0x403a34),
            PANEL_BORDER_FOCUS: rgb_c(0x87796b),
            PANEL_BORDER_IDLE: rgba_c(0x00000000),
            HEADER_BG: rgb_c(0x1c1a18),
            TEXT: rgb_c(0xe4ddd3),
            TEXT_DIM: rgb_c(0xa79d91),
            TEXT_USER: rgb_c(0xeee7de),
            ACCENT: rgb_c(0xb6a08a),
            ACCENT_DIM: rgba_c(0xb6a08a20),
            USER_ACCENT: rgb_c(0xc2b09d),
            AI_ACCENT: rgb_c(0xa9b09b),
            USER_BG: rgb_c(0x302b27),
            PROMPT_TINT_STRENGTH: 0.05,
            TOOL_BG: rgb_c(0x292521),
            TOOL_TEXT: rgb_c(0xa79d91),
            REASONING: rgb_c(0xa79d91),
            REASONING_BG: rgba_c(0xe4ddd306),
            TEXT_FAINT: rgb_c(0x9b9084),
            TOOL_BORDER: rgb_c(0x3b3530),
            ERROR_BG: rgba_c(0xff646414),
            CODE_BG: rgb_c(0x1c1a18),
            CODE_TEXT: rgb_c(0xd4d4d4),
            INLINE_CODE_BG: rgb_c(0x36302b),
            CODE_BORDER: rgb_c(0x3b3530),
            CODE_HEADER_BG: rgb_c(0x292521),
            CODE_GUTTER: rgb_c(0x92877c),
            CODE_KEYWORD: rgb_c(0x569cd6),
            CODE_STRING: rgb_c(0xce9178),
            CODE_COMMENT: rgb_c(0x6a9955),
            CODE_NUMBER: rgb_c(0xb5cea8),
            CODE_TYPE: rgb_c(0x4ec9b0),
            CODE_PUNCT: rgb_c(0xd4d4d4),
            CODE_FUNCTION: rgb_c(0xdcdcaa),
            CODE_VARIABLE: rgb_c(0x9cdcfe),
            CODE_CONTROL: rgb_c(0xc586c0),
            CODE_CONSTANT: rgb_c(0x4fc1ff),
            CODE_TAG: rgb_c(0x569cd6),
            CODE_ATTRIBUTE: rgb_c(0x9cdcfe),
            ACCENT_MUTED: rgb_c(0xa99a89),
            QUOTE_BG: rgba_c(0xe4ddd307),
            TABLE_STRIPE: rgba_c(0xe4ddd306),
            INPUT_BG: rgb_c(0x211e1b),
            INPUT_BORDER: rgb_c(0x51483f),
            CURSOR: rgb_c(0xeee7de),
            SELECTION: rgba_c(0x75665780),
            ERROR: rgb_c(0xe18c85),
            OK: rgb_c(0xa6b68e),
            WARN: rgb_c(0xd0b17d),
            HEADING: rgb_c(0xe4ddd3),
            LINK: rgb_c(0xc6b5a2),
            MINIMAP_TRACK: rgba_c(0xe4ddd306),
            MINIMAP_TRACK_ACTIVE: rgba_c(0xe4ddd30d),
            MINIMAP_VIEWPORT: rgba_c(0xb6a08a66),
            MINIMAP_PANEL: rgb_c(0x554c43),
            MINIMAP_PANEL_BUSY: rgb_c(0x786a5d),
            MINIMAP_BG: rgba_c(0x302b27e6),
            FONT_UI: platform_font(),
            FONT_AI: platform_font(),
            FONT_MONO: platform_font(),
        }
    }

    fn set_color(&mut self, role: &str, color: Rgba) {
        match role.to_ascii_lowercase().replace('-', "_").as_str() {
            "bg" => self.BG = color,
            "canvas_dot" => self.CANVAS_DOT = color,
            "panel_bg" => self.PANEL_BG = color,
            "panel_border" => self.PANEL_BORDER = color,
            "panel_border_focus" => self.PANEL_BORDER_FOCUS = color,
            "panel_border_idle" => self.PANEL_BORDER_IDLE = color,
            "header_bg" => self.HEADER_BG = color,
            "text" => self.TEXT = color,
            "text_dim" => self.TEXT_DIM = color,
            "text_user" => self.TEXT_USER = color,
            "accent" => self.ACCENT = color,
            "accent_dim" => self.ACCENT_DIM = color,
            "user_accent" => self.USER_ACCENT = color,
            "ai_accent" => self.AI_ACCENT = color,
            "user_bg" => self.USER_BG = color,
            "tool_bg" => self.TOOL_BG = color,
            "tool_text" => self.TOOL_TEXT = color,
            "reasoning" => self.REASONING = color,
            "reasoning_bg" => self.REASONING_BG = color,
            "text_faint" => self.TEXT_FAINT = color,
            "tool_border" => self.TOOL_BORDER = color,
            "error_bg" => self.ERROR_BG = color,
            "code_bg" => self.CODE_BG = color,
            "code_text" => self.CODE_TEXT = color,
            "inline_code_bg" => self.INLINE_CODE_BG = color,
            "code_border" => self.CODE_BORDER = color,
            "code_header_bg" => self.CODE_HEADER_BG = color,
            "code_gutter" => self.CODE_GUTTER = color,
            "code_keyword" => self.CODE_KEYWORD = color,
            "code_string" => self.CODE_STRING = color,
            "code_comment" => self.CODE_COMMENT = color,
            "code_number" => self.CODE_NUMBER = color,
            "code_type" => self.CODE_TYPE = color,
            "code_punct" => self.CODE_PUNCT = color,
            "code_function" => self.CODE_FUNCTION = color,
            "code_variable" => self.CODE_VARIABLE = color,
            "code_control" => self.CODE_CONTROL = color,
            "code_constant" => self.CODE_CONSTANT = color,
            "code_tag" => self.CODE_TAG = color,
            "code_attribute" => self.CODE_ATTRIBUTE = color,
            "accent_muted" => self.ACCENT_MUTED = color,
            "quote_bg" => self.QUOTE_BG = color,
            "table_stripe" => self.TABLE_STRIPE = color,
            "input_bg" => self.INPUT_BG = color,
            "input_border" => self.INPUT_BORDER = color,
            "cursor" => self.CURSOR = color,
            "selection" => self.SELECTION = color,
            "error" => self.ERROR = color,
            "ok" => self.OK = color,
            "warn" => self.WARN = color,
            "heading" => self.HEADING = color,
            "link" => self.LINK = color,
            "minimap_track" => self.MINIMAP_TRACK = color,
            "minimap_track_active" => self.MINIMAP_TRACK_ACTIVE = color,
            "minimap_viewport" => self.MINIMAP_VIEWPORT = color,
            "minimap_panel" => self.MINIMAP_PANEL = color,
            "minimap_panel_busy" => self.MINIMAP_PANEL_BUSY = color,
            "minimap_bg" => self.MINIMAP_BG = color,
            _ => eprintln!("ignoring unknown desktop color role {role:?}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePreset {
    WarmNeutral,
    WarmStudio,
    #[default]
    NeutralDark,
    NeutralLight,
    Midnight,
    Ocean,
    Forest,
    Plum,
    RoseDawn,
    Parchment,
    Graphite,
    Slate,
    Paper,
    Silver,
    LightNeutral,
    DarkNeutral,
    PureBlack,
    Glass,
    LiquidGlass,
    LightGlass,
}

impl ThemePreset {
    pub const ALL: [Self; 20] = [
        Self::WarmNeutral,
        Self::WarmStudio,
        Self::NeutralDark,
        Self::NeutralLight,
        Self::Midnight,
        Self::Ocean,
        Self::Forest,
        Self::Plum,
        Self::RoseDawn,
        Self::Parchment,
        Self::Graphite,
        Self::Slate,
        Self::Paper,
        Self::Silver,
        Self::LightNeutral,
        Self::DarkNeutral,
        Self::PureBlack,
        Self::Glass,
        Self::LiquidGlass,
        Self::LightGlass,
    ];
    pub const fn id(self) -> &'static str {
        match self {
            Self::WarmNeutral => "warm-neutral",
            Self::WarmStudio => "warm-studio",
            Self::NeutralDark => "neutral-dark",
            Self::NeutralLight => "neutral-light",
            Self::Midnight => "midnight",
            Self::Ocean => "ocean",
            Self::Forest => "forest",
            Self::Plum => "plum",
            Self::RoseDawn => "rose-dawn",
            Self::Parchment => "parchment",
            Self::Graphite => "graphite",
            Self::Slate => "slate",
            Self::Paper => "paper",
            Self::Silver => "silver",
            Self::LightNeutral => "light-neutral",
            Self::DarkNeutral => "dark-neutral",
            Self::PureBlack => "pure-black",
            Self::Glass => "glass",
            Self::LiquidGlass => "liquid-glass",
            Self::LightGlass => "light-glass",
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::WarmNeutral => "Warm neutral",
            Self::WarmStudio => "Warm studio",
            Self::NeutralDark => "Neutral dark",
            Self::NeutralLight => "Neutral light",
            Self::Midnight => "Midnight",
            Self::Ocean => "Ocean",
            Self::Forest => "Forest",
            Self::Plum => "Plum",
            Self::RoseDawn => "Rose dawn",
            Self::Parchment => "Parchment",
            Self::Graphite => "Graphite",
            Self::Slate => "Slate",
            Self::Paper => "Paper",
            Self::Silver => "Silver",
            Self::LightNeutral => "Light Neutral",
            Self::DarkNeutral => "Dark Neutral",
            Self::PureBlack => "Pure Black",
            Self::Glass => "Glass",
            Self::LiquidGlass => "Liquid Glass",
            Self::LightGlass => "Light Glass",
        }
    }
    const fn index(self) -> usize {
        match self {
            Self::WarmNeutral => 0,
            Self::WarmStudio => 1,
            Self::NeutralDark => 2,
            Self::NeutralLight => 3,
            Self::Midnight => 4,
            Self::Ocean => 5,
            Self::Forest => 6,
            Self::Plum => 7,
            Self::RoseDawn => 8,
            Self::Parchment => 9,
            Self::Graphite => 10,
            Self::Slate => 11,
            Self::Paper => 12,
            Self::Silver => 13,
            Self::LightNeutral => 14,
            Self::DarkNeutral => 15,
            Self::PureBlack => 16,
            Self::Glass => 17,
            Self::LiquidGlass => 18,
            Self::LightGlass => 19,
        }
    }
    pub fn from_id(value: &str) -> Self {
        // Keep existing selections when upgrading from the original theme name.
        let value = if value == "chatgpt-light" {
            "light-neutral"
        } else {
            value
        };
        Self::ALL
            .into_iter()
            .find(|preset| preset.id() == value)
            .unwrap_or_default()
    }
    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }
}

// Publish palette and transition status together, so stable readers cannot
// observe a new target before its fade is installed. No extra cache is needed.
const TRANSITIONING: usize = 1 << (usize::BITS - 1);
static ACTIVE_THEME: AtomicUsize = AtomicUsize::new(ThemePreset::NeutralDark.index());
/// Current configured palette table. Replaced atomically when the whole-app
/// background opacity changes; old tables stay leaked so concurrent readers
/// never observe freed themes.
static THEMES_PTR: AtomicPtr<[Theme; ThemePreset::ALL.len()]> =
    AtomicPtr::new(std::ptr::null_mut());
static BACKGROUND_OPACITY: AtomicU32 = AtomicU32::new(f32::to_bits(1.0));
/// Bumped on every opacity rebuild so interpolated transition frames never
/// mix surfaces from two different opacities.
static THEME_GENERATION: AtomicUsize = AtomicUsize::new(0);

fn select_theme(target: usize, animate: bool) {
    let _ = themes();
    let mut transition = transition_state().lock().unwrap();
    let from = ACTIVE_THEME.load(Ordering::Relaxed) & !TRANSITIONING;
    *transition = animate.then(|| (from, std::time::Instant::now()));
    ACTIVE_THEME.store(
        target | if animate { TRANSITIONING } else { 0 },
        Ordering::Release,
    );
}

/// Drop any in-flight fade and settle on the target palette, so a palette
/// rebuild never leaves the transition flag set without a fade to finish.
fn settle_theme_transition() {
    let mut transition = transition_state()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let active = ACTIVE_THEME.load(Ordering::Acquire);
    ACTIVE_THEME.store(active & !TRANSITIONING, Ordering::Release);
    *transition = None;
}

/// The active theme is process-global. Every unit test that selects a theme
/// must hold this for its whole body, or parallel tests observe its palette.
#[cfg(any(test, feature = "test-support"))]
pub fn test_theme_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn transition_state() -> &'static Mutex<Option<(usize, std::time::Instant)>> {
    static STATE: OnceLock<Mutex<Option<(usize, std::time::Instant)>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

/// The 17 interpolated palettes for one theme change, computed on first use.
/// A session visits only a few of the 18 x 18 preset pairs, so building all
/// 5,508 palettes on the first switch was wasted work.
fn transition_frames(from: usize, to: usize) -> &'static [Theme] {
    type Frames = std::collections::HashMap<(usize, usize, usize), &'static [Theme]>;
    static FRAMES: OnceLock<Mutex<Frames>> = OnceLock::new();
    let generation = THEME_GENERATION.load(Ordering::Acquire);
    let frames = FRAMES.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let mut frames = frames.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(&built) = frames.get(&(generation, from, to)) {
        return built;
    }
    let palettes = themes();
    let built: &'static [Theme] = Box::leak(
        (0..=16)
            .map(|step| interpolate(&palettes[from], &palettes[to], step as f32 / 16.0))
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    frames.retain(|(frame_generation, _, _), _| *frame_generation == generation);
    frames.insert((generation, from, to), built);
    built
}

fn interpolate(from: &Theme, to: &Theme, amount: f32) -> Theme {
    if amount <= 0.0 {
        return from.clone();
    }
    if amount >= 1.0 {
        return to.clone();
    }
    let mut result = from.clone();
    result.PROMPT_TINT_STRENGTH =
        from.PROMPT_TINT_STRENGTH + (to.PROMPT_TINT_STRENGTH - from.PROMPT_TINT_STRENGTH) * amount;
    let mix = |a: Rgba, b: Rgba| Rgba {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: a.a + (b.a - a.a) * amount,
    };
    macro_rules! colors { ($($field:ident),+ $(,)?) => { $(result.$field = mix(from.$field, to.$field);)+ }; }
    colors!(
        BG,
        CANVAS_DOT,
        PANEL_BG,
        PANEL_BORDER,
        PANEL_BORDER_FOCUS,
        PANEL_BORDER_IDLE,
        HEADER_BG,
        TEXT,
        TEXT_DIM,
        TEXT_USER,
        ACCENT,
        ACCENT_DIM,
        USER_ACCENT,
        AI_ACCENT,
        USER_BG,
        TOOL_BG,
        TOOL_TEXT,
        REASONING,
        REASONING_BG,
        TEXT_FAINT,
        TOOL_BORDER,
        ERROR_BG,
        CODE_BG,
        CODE_TEXT,
        INLINE_CODE_BG,
        CODE_BORDER,
        CODE_HEADER_BG,
        CODE_GUTTER,
        CODE_KEYWORD,
        CODE_STRING,
        CODE_COMMENT,
        CODE_NUMBER,
        CODE_TYPE,
        CODE_PUNCT,
        CODE_FUNCTION,
        CODE_VARIABLE,
        CODE_CONTROL,
        CODE_CONSTANT,
        CODE_TAG,
        CODE_ATTRIBUTE,
        ACCENT_MUTED,
        QUOTE_BG,
        TABLE_STRIPE,
        INPUT_BG,
        INPUT_BORDER,
        CURSOR,
        SELECTION,
        ERROR,
        OK,
        WARN,
        HEADING,
        LINK,
        MINIMAP_TRACK,
        MINIMAP_TRACK_ACTIVE,
        MINIMAP_VIEWPORT,
        MINIMAP_PANEL,
        MINIMAP_PANEL_BUSY,
        MINIMAP_BG
    );
    result
}

/// Built-in palettes before user configuration.
fn raw_themes() -> [Theme; ThemePreset::ALL.len()] {
    let warm = Theme::defaults();
    let mut studio = warm.clone();
    studio.BG = rgb_c(0x211914);
    studio.PANEL_BG = rgb_c(0x2d231d);
    studio.HEADER_BG = rgb_c(0x211914);
    studio.ACCENT = rgb_c(0xd29a6a);
    studio.ACCENT_DIM = rgba_c(0xd29a6a24);
    studio.USER_ACCENT = rgb_c(0xe0ad7f);
    studio.PANEL_BORDER_FOCUS = rgb_c(0xa87550);
    studio.LINK = rgb_c(0xe0ad7f);
    studio.SELECTION = rgba_c(0xb66f4380);
    let mut dark = warm.clone();
    dark.BG = rgb_c(0x151719);
    dark.PANEL_BG = rgb_c(0x202428);
    dark.HEADER_BG = rgb_c(0x151719);
    dark.PANEL_BORDER = rgb_c(0x353a40);
    dark.PANEL_BORDER_FOCUS = rgb_c(0x76818c);
    dark.TEXT = rgb_c(0xe2e5e9);
    dark.TEXT_DIM = rgb_c(0x9ba3ac);
    dark.REASONING = dark.TEXT_DIM;
    dark.ACCENT = rgb_c(0x9aa8b6);
    dark.ACCENT_DIM = rgba_c(0x9aa8b620);
    dark.INPUT_BG = rgb_c(0x191c1f);
    dark.CODE_BG = rgb_c(0x151719);
    dark.USER_BG = rgb_c(0x262a2e);
    let mut light = warm.clone();
    light.BG = rgb_c(0xebe9e5);
    light.CANVAS_DOT = rgba_c(0x27252212);
    light.PANEL_BG = rgb_c(0xf8f7f4);
    light.PANEL_BORDER = rgb_c(0xd2cec7);
    light.PANEL_BORDER_FOCUS = rgb_c(0x7b746a);
    light.HEADER_BG = rgb_c(0xe2dfda);
    light.TEXT = rgb_c(0x292724);
    light.TEXT_USER = rgb_c(0x201e1b);
    // Small workspace labels also sit on the tinted, recessed header.
    // Keep their contrast above 4.5:1 there, not just on the panel paper.
    light.TEXT_DIM = rgb_c(0x625d56);
    light.REASONING = light.TEXT_DIM;
    light.TEXT_FAINT = rgb_c(0x777169);
    light.ACCENT = rgb_c(0x665f57);
    light.ACCENT_DIM = rgba_c(0x665f5718);
    light.USER_ACCENT = rgb_c(0x725d4c);
    light.AI_ACCENT = rgb_c(0x53675b);
    light.USER_BG = rgb_c(0xe8e4de);
    light.TOOL_BG = rgb_c(0xefede8);
    light.TOOL_BORDER = rgb_c(0xd2cec7);
    light.TOOL_TEXT = rgb_c(0x67625b);
    light.CODE_BG = rgb_c(0xf0efec);
    light.CODE_TEXT = rgb_c(0x292724);
    light.INLINE_CODE_BG = rgb_c(0xe4e1dc);
    light.CODE_BORDER = rgb_c(0xd2cec7);
    light.CODE_HEADER_BG = rgb_c(0xe8e5df);
    light.CODE_GUTTER = rgb_c(0x746e66);
    light.CODE_KEYWORD = rgb_c(0x6f3f62);
    light.CODE_STRING = rgb_c(0x3f6848);
    light.CODE_COMMENT = rgb_c(0x68635c);
    light.CODE_NUMBER = rgb_c(0x7a542b);
    light.CODE_TYPE = rgb_c(0x4d587b);
    light.CODE_PUNCT = rgb_c(0x4e4a45);
    // Status colors are also small foreground text in tool token badges.
    // The inherited dark-theme pastels wash out against this light panel.
    light.OK = rgb_c(0x3f6848);
    light.WARN = rgb_c(0x7a542b);
    light.ERROR = rgb_c(0xa33b3b);
    light.INPUT_BG = rgb_c(0xffffff);
    light.INPUT_BORDER = rgb_c(0xbdb7ae);
    light.CURSOR = rgb_c(0x292724);
    light.HEADING = rgb_c(0x292724);
    light.LINK = rgb_c(0x655346);
    light.MINIMAP_BG = rgba_c(0xf8f7f4e6);
    light.MINIMAP_PANEL = rgb_c(0xaaa39a);
    [
        warm,
        studio,
        dark,
        light,
        palettes::MIDNIGHT.theme(),
        palettes::OCEAN.theme(),
        palettes::FOREST.theme(),
        palettes::PLUM.theme(),
        palettes::ROSE_DAWN.theme(),
        palettes::PARCHMENT.theme(),
        palettes::GRAPHITE.theme(),
        palettes::SLATE.theme(),
        palettes::PAPER.theme(),
        palettes::SILVER.theme(),
        palettes::light_neutral(),
        palettes::dark_neutral(),
        palettes::pure_black(),
        palettes::glass(),
        palettes::liquid_glass(),
        palettes::light_glass(),
    ]
    .map(|mut theme| {
        palettes::apply_code_colors(&mut theme);
        theme
    })
}

fn build_themes(background_opacity: f32) -> [Theme; ThemePreset::ALL.len()] {
    raw_themes().map(|theme| Theme::configured(theme, background_opacity))
}

/// WCAG relative luminance of an sRGB color.
fn srgb_luminance(color: Rgba) -> f32 {
    let channel = |value: f32| {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

/// WCAG contrast ratio between two opaque colors.
fn contrast_ratio(a: Rgba, b: Rgba) -> f32 {
    let (bright, dark) = if srgb_luminance(a) > srgb_luminance(b) {
        (srgb_luminance(a), srgb_luminance(b))
    } else {
        (srgb_luminance(b), srgb_luminance(a))
    };
    (bright + 0.05) / (dark + 0.05)
}

/// `top` composited over an opaque `bottom`.
fn over_opaque(top: Rgba, bottom: Rgba) -> Rgba {
    Rgba {
        r: top.r * top.a + bottom.r * (1.0 - top.a),
        g: top.g * top.a + bottom.g * (1.0 - top.a),
        b: top.b * top.a + bottom.b * (1.0 - top.a),
        a: 1.0,
    }
}

/// One table per opacity step. Dragging the slider revisits the same handful
/// of steps, so cache the built palettes instead of leaking a fresh table for
/// every move.
fn theme_table(background_opacity: f32) -> &'static [Theme; ThemePreset::ALL.len()] {
    type Tables = std::collections::HashMap<u32, &'static [Theme; ThemePreset::ALL.len()]>;
    static TABLES: OnceLock<Mutex<Tables>> = OnceLock::new();
    let key = background_opacity.to_bits();
    let tables = TABLES.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let mut tables = tables.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(&table) = tables.get(&key) {
        return table;
    }
    let table: &'static [Theme; ThemePreset::ALL.len()] =
        Box::leak(Box::new(build_themes(background_opacity)));
    tables.insert(key, table);
    table
}

#[allow(unsafe_code)]
fn themes() -> &'static [Theme; ThemePreset::ALL.len()] {
    let pointer = THEMES_PTR.load(Ordering::Acquire);
    if !pointer.is_null() {
        return unsafe { &*pointer };
    }
    static INIT: Mutex<()> = Mutex::new(());
    let _guard = INIT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let pointer = THEMES_PTR.load(Ordering::Acquire);
    if !pointer.is_null() {
        return unsafe { &*pointer };
    }
    let config = crate::config::get();
    let opacity = crate::config::normalize_background_opacity(config.appearance.background_opacity);
    BACKGROUND_OPACITY.store(opacity.to_bits(), Ordering::Release);
    let table = theme_table(opacity);
    let pointer: *mut [Theme; ThemePreset::ALL.len()] = table as *const _ as *mut _;
    THEMES_PTR.store(pointer, Ordering::Release);
    ACTIVE_THEME.store(
        ThemePreset::from_id(&config.appearance.theme).index(),
        Ordering::Relaxed,
    );
    unsafe { &*pointer }
}

#[cfg(target_os = "macos")]
const fn platform_font() -> &'static str {
    "Menlo"
}
#[cfg(not(target_os = "macos"))]
const fn platform_font() -> &'static str {
    "JetBrainsMono Nerd Font"
}

fn parse_color(value: &str) -> Option<Rgba> {
    let hex = value.strip_prefix('#').unwrap_or(value);
    let raw = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(rgb_c(raw)),
        8 => Some(rgba_c(raw)),
        _ => None,
    }
}

pub fn to_hsla(color: Rgba) -> Hsla {
    color.into()
}

const fn rgb_c(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

const fn rgba_c(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 24) & 0xff) as f32 / 255.0,
        g: ((hex >> 16) & 0xff) as f32 / 255.0,
        b: ((hex >> 8) & 0xff) as f32 / 255.0,
        a: (hex & 0xff) as f32 / 255.0,
    }
}

#[allow(dead_code)]
pub fn _unused() {
    let _ = rgb(0);
    let _ = rgba(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Same-process microbenchmark, not a render/frame-time measurement.
    /// Run with `justrust test -p copie-desktop-ui-core --lib
    /// stable_lookup_benchmark -- --ignored --nocapture`.
    #[test]
    #[ignore = "manual timing comparison, not a performance assertion"]
    fn stable_lookup_benchmark() {
        use std::hint::black_box;
        use std::time::Instant;

        // Keep the original implementation here, including its transition
        // branch, so both paths are measured with the same compiler/profile.
        #[inline(never)]
        fn original_global() -> &'static Theme {
            let target = ACTIVE_THEME.load(Ordering::Relaxed);
            let mut transition = transition_state().lock().unwrap();
            if let Some((from, started)) = *transition {
                let progress = started.elapsed().as_secs_f32() / 0.18;
                if progress < 1.0 {
                    let step = (progress * 16.0).round().clamp(0.0, 16.0) as usize;
                    return &transition_frames(from, target)[step];
                }
                *transition = None;
            }
            &themes()[target]
        }

        #[inline(never)]
        fn stable_global() -> &'static Theme {
            Theme::global()
        }

        fn measure(lookup: fn() -> &'static Theme, count: usize) -> f64 {
            let started = Instant::now();
            for _ in 0..count {
                black_box(black_box(lookup)());
            }
            started.elapsed().as_nanos() as f64 / count as f64
        }

        let _guard = test_theme_lock();
        let original = Theme::active_preset();
        Theme::select(ThemePreset::ALL[0]);
        assert!(std::ptr::eq(original_global(), stable_global()));
        const COUNT: usize = 1_000_000;
        const ROUNDS: usize = 9;
        measure(original_global, 10_000);
        measure(stable_global, 10_000);
        let mut old = [0.0; ROUNDS];
        let mut new = [0.0; ROUNDS];
        for round in 0..ROUNDS {
            // Alternate order to reduce warmup/thermal/order bias.
            if round % 2 == 0 {
                old[round] = measure(original_global, COUNT);
                new[round] = measure(stable_global, COUNT);
            } else {
                new[round] = measure(stable_global, COUNT);
                old[round] = measure(original_global, COUNT);
            }
        }
        eprintln!("theme lookup ns/call original={old:?} stable={new:?}");
        old.sort_by(f64::total_cmp);
        new.sort_by(f64::total_cmp);
        let before = old[ROUNDS / 2];
        let after = new[ROUNDS / 2];
        eprintln!(
            "theme lookup median: original={before:.2} ns/call stable={after:.2} ns/call speedup={:.2}x reduction={:.1}% ({ROUNDS} alternating rounds x {COUNT} lookups)",
            before / after,
            (1.0 - after / before) * 100.0,
        );
        Theme::select(original);
    }

    #[test]
    fn stable_lookup_does_not_take_transition_lock() {
        let _guard = test_theme_lock();
        let original = Theme::active_preset();
        Theme::select(ThemePreset::ALL[0]);
        {
            let _transition = transition_state().lock().unwrap();
            assert!(std::ptr::eq(
                Theme::global(),
                Theme::preview(ThemePreset::ALL[0])
            ));
            assert!(!Theme::is_transitioning());
        }
        Theme::select(original);
    }

    #[test]
    fn clearing_a_fade_leaves_the_target_palette_settled() {
        let _guard = test_theme_lock();
        let original = Theme::active_preset();
        select_theme(0, false);
        select_theme(1, true);
        assert!(Theme::is_transitioning());
        settle_theme_transition();
        assert!(!Theme::is_transitioning());
        assert!(std::ptr::eq(Theme::global(), &themes()[1]));
        assert!(std::ptr::eq(Theme::selected(), &themes()[1]));
        assert!(transition_state().lock().unwrap().is_none());
        Theme::select(original);
    }

    #[test]
    fn animated_selection_preserves_frames_and_returns_to_fast_path() {
        let _guard = test_theme_lock();
        let original = Theme::active_preset();
        select_theme(0, false);
        select_theme(1, true);
        assert!(Theme::is_transitioning());
        assert_eq!(Theme::active_preset(), ThemePreset::ALL[1]);
        assert!(std::ptr::eq(Theme::selected(), &themes()[1]));
        let frames = transition_frames(0, 1);
        {
            let mut transition = transition_state().lock().unwrap();
            assert_eq!(transition.as_ref().unwrap().0, 0);
            // Place the fade safely in its interior without sleeping.
            transition.as_mut().unwrap().1 =
                std::time::Instant::now() - std::time::Duration::from_millis(90);
        }
        let frame = Theme::global();
        assert!(
            frames
                .iter()
                .any(|candidate| std::ptr::eq(candidate, frame))
        );
        {
            let mut transition = transition_state().lock().unwrap();
            transition.as_mut().unwrap().1 =
                std::time::Instant::now() - std::time::Duration::from_secs(1);
        }
        assert!(std::ptr::eq(Theme::global(), &themes()[1]));
        assert!(!Theme::is_transitioning());
        assert!(transition_state().lock().unwrap().is_none());
        Theme::select(original);
    }

    #[test]
    fn concurrent_selection_publishes_matching_target_and_transition() {
        let _guard = test_theme_lock();
        let original = Theme::active_preset();
        std::thread::scope(|scope| {
            for target in 0..4 {
                scope.spawn(move || {
                    for iteration in 0..100 {
                        select_theme(target, iteration % 2 == 0);
                        let transition = transition_state().lock().unwrap();
                        let active = ACTIVE_THEME.load(Ordering::Acquire);
                        assert_eq!(active & TRANSITIONING != 0, transition.is_some());
                        assert!((active & !TRANSITIONING) < ThemePreset::ALL.len());
                        drop(transition);
                        let _ = Theme::global();
                    }
                });
            }
        });
        Theme::select(original);
    }

    fn syntax_colors(theme: &Theme) -> [Rgba; 13] {
        [
            theme.CODE_TEXT,
            theme.CODE_KEYWORD,
            theme.CODE_STRING,
            theme.CODE_COMMENT,
            theme.CODE_NUMBER,
            theme.CODE_TYPE,
            theme.CODE_PUNCT,
            theme.CODE_FUNCTION,
            theme.CODE_VARIABLE,
            theme.CODE_CONTROL,
            theme.CODE_CONSTANT,
            theme.CODE_TAG,
            theme.CODE_ATTRIBUTE,
        ]
    }

    #[test]
    fn vscode_syntax_colors_match_every_raw_preset_and_remain_readable() {
        for (preset, theme) in ThemePreset::ALL.into_iter().zip(raw_themes()) {
            let light = luminance(theme.CODE_BG) > 0.179;
            let expected = if light {
                [
                    0x000000, 0x0000ff, 0xa31515, 0x008000, 0x098658, 0x267f99, 0x000000, 0x795e26,
                    0x001080, 0xaf00db, 0x0070c1, 0x800000, 0xe50000,
                ]
            } else {
                [
                    0xd4d4d4, 0x569cd6, 0xce9178, 0x6a9955, 0xb5cea8, 0x4ec9b0, 0xd4d4d4, 0xdcdcaa,
                    0x9cdcfe, 0xc586c0, 0x4fc1ff, 0x569cd6, 0x9cdcfe,
                ]
            };
            for (color, original) in syntax_colors(&theme).into_iter().zip(expected.map(rgb_c)) {
                if contrast(original, theme.CODE_BG) >= 4.5 {
                    assert_eq!(
                        color, original,
                        "{preset:?}: unnecessary palette adjustment"
                    );
                } else {
                    let direction = if light { -1.0 } else { 1.0 };
                    assert!((color.r - original.r) * direction >= 0.0);
                    assert!((color.g - original.g) * direction >= 0.0);
                    assert!((color.b - original.b) * direction >= 0.0);
                }
                assert!(
                    contrast(color, theme.CODE_BG) >= 4.5,
                    "{preset:?}: syntax contrast {}",
                    contrast(color, theme.CODE_BG)
                );
            }
            assert!(contrast(theme.CODE_TEXT, theme.CODE_BG) >= 4.5);
        }
    }

    #[test]
    fn syntax_selection_uses_code_background_and_preserves_surfaces() {
        let original = Theme::defaults();
        let mut theme = original.clone();
        theme.CODE_BG = rgb_c(0xffffff);
        palettes::apply_code_colors(&mut theme);
        assert_eq!(theme.CODE_FUNCTION, rgb_c(0x795e26));
        assert_eq!(theme.BG, original.BG);
        assert_eq!(theme.PANEL_BG, original.PANEL_BG);
        assert_eq!(theme.TEXT, original.TEXT);
        assert_eq!(theme.ACCENT, original.ACCENT);
        assert_eq!(theme.CODE_BG, rgb_c(0xffffff));
        assert_eq!(theme.CODE_BORDER, original.CODE_BORDER);
        assert_eq!(theme.CODE_HEADER_BG, original.CODE_HEADER_BG);
        assert_eq!(theme.CODE_GUTTER, original.CODE_GUTTER);
        assert_eq!(theme.INLINE_CODE_BG, original.INLINE_CODE_BG);
        theme.BG = rgb_c(0xffffff);
        theme.CODE_BG = rgb_c(0x000000);
        palettes::apply_code_colors(&mut theme);
        assert_eq!(theme.CODE_FUNCTION, rgb_c(0xdcdcaa));
    }

    #[test]
    fn new_code_roles_accept_overrides_and_interpolate() {
        let mut from = Theme::defaults();
        palettes::apply_code_colors(&mut from);
        let mut to = from.clone();
        let custom = rgba_c(0x12345678);
        for role in [
            "CODE_FUNCTION",
            "code-variable",
            "code_control",
            "CODE_CONSTANT",
            "code-tag",
            "code_attribute",
        ] {
            to.set_color(role, custom);
        }
        let mixed = interpolate(&from, &to, 0.5);
        for ((start, end), mid) in syntax_colors(&from)[7..]
            .iter()
            .zip(&syntax_colors(&to)[7..])
            .zip(&syntax_colors(&mixed)[7..])
        {
            assert_eq!(*end, custom);
            assert!((mid.r - (start.r + end.r) / 2.0).abs() < 0.00001);
            assert!((mid.g - (start.g + end.g) / 2.0).abs() < 0.00001);
            assert!((mid.b - (start.b + end.b) / 2.0).abs() < 0.00001);
            assert!((mid.a - (start.a + end.a) / 2.0).abs() < 0.00001);
        }
        assert_eq!(
            syntax_colors(&interpolate(&from, &to, 0.0)),
            syntax_colors(&from)
        );
        assert_eq!(
            syntax_colors(&interpolate(&from, &to, 1.0)),
            syntax_colors(&to)
        );
    }

    #[test]
    fn ai_font_is_independent_and_defaults_to_ui_font() {
        let mut theme = Theme::defaults();
        let original_ui = theme.FONT_UI;
        let original_mono = theme.FONT_MONO;
        let appearance = crate::config::AppearanceConfig {
            ai_font: Some("Urbanist".into()),
            ..Default::default()
        };
        theme.apply_fonts(&appearance);
        assert_eq!(theme.FONT_AI, "Urbanist");
        assert_eq!(theme.FONT_UI, original_ui);
        assert_eq!(theme.FONT_MONO, original_mono);
        let mut fallback = Theme::defaults();
        fallback.apply_fonts(&crate::config::AppearanceConfig {
            ui_font: Some("Inter".into()),
            mono_font: Some("Test Mono".into()),
            ..Default::default()
        });
        assert_eq!(fallback.FONT_AI, "Inter");
        assert_eq!(fallback.FONT_UI, "Inter");
        assert_eq!(fallback.FONT_MONO, "Test Mono");
        assert_eq!(interpolate(&theme, &theme, 0.5).FONT_AI, "Urbanist");
    }

    #[test]
    fn colors_accept_rgb_and_rgba_hex() {
        assert_eq!(parse_color("#ff0080").unwrap().a, 1.0);
        assert!((parse_color("10203040").unwrap().a - 64.0 / 255.0).abs() < 0.001);
        assert!(parse_color("purple").is_none());
    }

    fn luminance(color: Rgba) -> f32 {
        let channel = |value: f32| {
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
    }

    fn over(top: Rgba, bottom: Rgba) -> Rgba {
        Rgba {
            r: top.r * top.a + bottom.r * (1.0 - top.a),
            g: top.g * top.a + bottom.g * (1.0 - top.a),
            b: top.b * top.a + bottom.b * (1.0 - top.a),
            a: 1.0,
        }
    }

    /// Opaque color a surface role paints on screen. Translucent palettes
    /// stack roles over the canvas, and the canvas over the blurred wallpaper.
    /// Measure against a white wallpaper, the worst case for light text.
    fn painted(theme: &Theme, role: Rgba) -> Rgba {
        painted_over(theme, role, rgb_c(0xffffff))
    }

    fn painted_over(theme: &Theme, role: Rgba, wallpaper: Rgba) -> Rgba {
        if theme.is_translucent() {
            // Translucent palettes paint one alpha layer per region over the
            // compositor-blurred desktop; nothing stacks a canvas layer under
            // it. Measure that single layer over the wallpaper, the worst case.
            return over(role, wallpaper);
        }
        let canvas = over(theme.BG, wallpaper);
        if role == theme.BG {
            canvas
        } else if role == theme.PANEL_BG || role == theme.HEADER_BG {
            over(role, canvas)
        } else {
            over(role, over(theme.PANEL_BG, canvas))
        }
    }

    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let (bright, dark) = if luminance(a) > luminance(b) {
            (luminance(a), luminance(b))
        } else {
            (luminance(b), luminance(a))
        };
        (bright + 0.05) / (dark + 0.05)
    }

    #[test]
    fn workspace_identities_are_neutral_and_readable_in_every_palette() {
        for (preset, theme) in ThemePreset::ALL.iter().zip(themes()) {
            for row in 0..4 {
                let accent = theme.workspace_accent(row);
                assert_eq!(accent, theme.TEXT_DIM);
                for other in 0..row {
                    assert_eq!(accent, theme.workspace_accent(other));
                }
                for background in [
                    theme.PANEL_BG,
                    theme.MINIMAP_BG,
                    theme.HEADER_BG.blend(accent.opacity(0.05)),
                ] {
                    assert!(
                        contrast(accent, background) >= 4.5,
                        "{preset:?} workspace {row}: contrast {} against {background:?}",
                        contrast(accent, background)
                    );
                }
            }
        }
    }

    #[test]
    fn light_neutral_matches_sampled_reference_surfaces() {
        let theme = &raw_themes()[ThemePreset::LightNeutral.index()];
        assert_eq!(theme.PANEL_BG, rgb_c(0xffffff));
        assert_eq!(theme.BG, rgb_c(0xf6f6f6));
        assert_eq!(theme.HEADER_BG, rgb_c(0xf4f4f4));
        assert_eq!(theme.USER_BG, rgb_c(0xf4f4f4));
        assert_eq!(theme.INPUT_BG, rgb_c(0xffffff));
        assert_eq!(theme.TEXT, rgb_c(0x3b3d3f));
        assert_eq!(theme.PANEL_BORDER_FOCUS, rgb_c(0x858585));
        assert_eq!(theme.ACCENT_DIM, rgb_c(0xe9eaea));
        assert_eq!(theme.HEADING, rgb_c(0x1a1c1f));
        assert!(contrast(theme.LINK, theme.PANEL_BG) >= 4.5);
        assert!(contrast(theme.TEXT_DIM, theme.HEADER_BG) >= 4.5);
    }

    #[test]
    fn light_neutral_preserves_old_ids_and_untinted_prompt_paper() {
        let preset = ThemePreset::LightNeutral;
        assert_eq!(ThemePreset::from_id("chatgpt-light"), preset);
        assert_eq!(ThemePreset::from_id("light-neutral"), preset);
        assert_eq!(preset.id(), "light-neutral");
        assert_eq!(preset.label(), "Light Neutral");
        let theme = &raw_themes()[preset.index()];
        for age in [0, 1, 6, 40, usize::MAX] {
            assert_eq!(theme.prompt_background(age), theme.USER_BG);
        }
        for color in [
            theme.ACCENT,
            theme.ACCENT_DIM,
            theme.PANEL_BORDER_FOCUS,
            theme.USER_BG,
            theme.TOOL_BG,
            theme.CODE_BG,
        ] {
            assert!((color.r - color.b).abs() <= 4.0 / 255.0 + f32::EPSILON);
        }
        assert!(contrast(theme.PANEL_BORDER_FOCUS, theme.INPUT_BG) >= 3.0);
        assert!(contrast(theme.LINK, theme.PANEL_BG) >= 4.5);
        let warm = Theme::defaults();
        assert_eq!(warm.PROMPT_TINT_STRENGTH, 0.05);
        let mixed = interpolate(&warm, theme, 0.5);
        assert!((mixed.PROMPT_TINT_STRENGTH - 0.025).abs() < f32::EPSILON);
        assert_eq!(interpolate(&warm, theme, 1.0).PROMPT_TINT_STRENGTH, 0.0);
    }

    #[test]
    fn dark_neutral_is_untinted_gray_with_blue_only_for_links() {
        let preset = ThemePreset::DarkNeutral;
        assert_eq!(ThemePreset::from_id("dark-neutral"), preset);
        assert_eq!(preset.label(), "Dark Neutral");
        let theme = &raw_themes()[preset.index()];
        assert_eq!(theme.PANEL_BG, rgb_c(0x212121));
        assert_eq!(theme.USER_BG, rgb_c(0x303030));
        assert!(luminance(theme.PANEL_BG) < 0.05);
        for age in [0, 1, 6, 40, usize::MAX] {
            assert_eq!(theme.prompt_background(age), theme.USER_BG);
        }
        for color in [
            theme.BG,
            theme.PANEL_BG,
            theme.HEADER_BG,
            theme.ACCENT,
            theme.ACCENT_DIM,
            theme.PANEL_BORDER_FOCUS,
            theme.USER_BG,
            theme.TOOL_BG,
            theme.CODE_BG,
            theme.INPUT_BG,
        ] {
            assert!((color.r - color.b).abs() <= 4.0 / 255.0 + f32::EPSILON);
        }
        assert!(contrast(theme.PANEL_BORDER_FOCUS, theme.INPUT_BG) >= 3.0);
        assert!(contrast(theme.LINK, theme.PANEL_BG) >= 4.5);
        assert!(contrast(theme.TEXT_DIM, theme.HEADER_BG) >= 4.5);
        assert!(contrast(theme.HEADING, theme.USER_BG) >= 7.0);
    }

    #[test]
    fn pure_black_uses_true_black_canvas_and_focused_panes() {
        let preset = ThemePreset::PureBlack;
        assert_eq!(ThemePreset::from_id("pure-black"), preset);
        assert_eq!(preset.label(), "Pure Black");
        let theme = &raw_themes()[preset.index()];
        assert_eq!(theme.BG, rgb_c(0x000000));
        assert_eq!(theme.PANEL_BG, rgb_c(0x000000));
        assert_eq!(theme.INPUT_BG, rgb_c(0x000000));
        for age in [0, 1, 6, 40, usize::MAX] {
            assert_eq!(theme.prompt_background(age), theme.USER_BG);
        }
        assert!(contrast(theme.PANEL_BORDER_FOCUS, theme.INPUT_BG) >= 3.0);
        assert!(contrast(theme.LINK, theme.PANEL_BG) >= 4.5);
        assert!(contrast(theme.TEXT_DIM, theme.HEADER_BG) >= 4.5);
        assert!(contrast(theme.HEADING, theme.USER_BG) >= 7.0);
    }

    #[test]
    fn background_opacity_scales_surfaces_and_keeps_ink_opaque() {
        let raw = raw_themes();
        let neutral = &raw[ThemePreset::NeutralDark.index()];
        let opaque = Theme::configured(neutral.clone(), 1.0);
        let translucent = Theme::configured(neutral.clone(), 0.5);
        assert!(!opaque.is_translucent());
        assert!(translucent.is_translucent());
        for (before, after) in [
            (opaque.BG, translucent.BG),
            (opaque.PANEL_BG, translucent.PANEL_BG),
            (opaque.HEADER_BG, translucent.HEADER_BG),
        ] {
            // The slider scales the surface down, but stops at the contrast
            // floor so text never washes out over the desktop.
            assert!(
                after.a <= before.a && after.a >= before.a * 0.5 - 0.001,
                "{before:?} -> {after:?}"
            );
            let surface = over(after, rgb_c(0xffffff));
            assert!(contrast(translucent.TEXT, surface) >= 4.5);
            assert!(contrast(translucent.TEXT_DIM, surface) >= 4.5);
        }
        // Content surfaces stay opaque: Windows accumulates destination alpha
        // across layers, so a nested translucent card would blend the desktop
        // into its own text.
        for (before, after) in [
            (opaque.TOOL_BG, translucent.TOOL_BG),
            (opaque.INPUT_BG, translucent.INPUT_BG),
            (opaque.CODE_BG, translucent.CODE_BG),
            (opaque.CODE_HEADER_BG, translucent.CODE_HEADER_BG),
        ] {
            assert_eq!(before.a, 1.0);
            assert_eq!(after.a, 1.0, "{before:?} -> {after:?}");
        }
        // The window root only paints an opaque canvas at full opacity; below
        // it the regions inside carry the slider's alpha once each.
        assert_eq!(opaque.window_root_background(false).a, 1.0);
        assert_eq!(opaque.window_root_background(true).a, 1.0);
        assert_eq!(translucent.window_root_background(false).a, 0.0);
        assert_eq!(translucent.window_root_background(true).a, 0.0);
        assert_eq!(translucent.TEXT.a, opaque.TEXT.a);
        assert_eq!(translucent.TEXT_DIM.a, opaque.TEXT_DIM.a);
        assert_eq!(translucent.ACCENT.a, opaque.ACCENT.a);
        assert_eq!(translucent.CODE_TEXT.a, opaque.CODE_TEXT.a);
        assert_eq!(translucent.canvas_ink().a, 1.0);
        assert_eq!(translucent.panel_ink().a, 1.0);
        assert_eq!(translucent.popover_background().a, 1.0);
        assert_eq!(translucent.prompt_background(0).a, 1.0);

        // Glass themes follow the slider too: 100% is fully opaque, lower
        // values turn translucent instead of only stacking on built-in alpha.
        let glass = &raw[ThemePreset::Glass.index()];
        let glass_opaque = Theme::configured(glass.clone(), 1.0);
        assert!(!glass_opaque.is_translucent());
        assert_eq!(glass_opaque.BG.a, 1.0);
        assert_eq!(glass_opaque.PANEL_BG.a, 1.0);
        assert_eq!(glass_opaque.HEADER_BG.a, 1.0);
        assert_eq!(glass_opaque.TOOL_BG.a, 1.0);
        assert_eq!(glass_opaque.CODE_BG.a, 1.0);
        assert_eq!(glass_opaque.INPUT_BG.a, 1.0);
        let glass_dimmed = Theme::configured(glass.clone(), 0.5);
        assert!(glass_dimmed.is_translucent());
        assert!(glass_dimmed.BG.a >= 0.5 && glass_dimmed.BG.a < 1.0);
        let surface = over(glass_dimmed.BG, rgb_c(0xffffff));
        assert!(contrast(glass_dimmed.TEXT, surface) >= 4.5);
        assert!(contrast(glass_dimmed.TEXT_DIM, surface) >= 4.5);
    }

    #[test]
    fn input_fields_stay_opaque_over_scrolling_content() {
        for (preset, raw) in ThemePreset::ALL.into_iter().zip(raw_themes()) {
            for opacity in [0.5, 1.0] {
                let theme = Theme::configured(raw.clone(), opacity);
                let fill = theme.input_background();
                assert_eq!(fill.a, 1.0, "{} at {opacity}", preset.id());
                assert_eq!(fill, Theme::opaque(theme.INPUT_BG));
            }
        }
    }

    #[test]
    fn glass_is_the_only_dark_translucent_palette_and_keeps_text_readable() {
        let preset = ThemePreset::Glass;
        assert_eq!(ThemePreset::from_id("glass"), preset);
        assert_eq!(preset.label(), "Glass");
        for (other, theme) in ThemePreset::ALL.into_iter().zip(raw_themes()) {
            assert_eq!(
                theme.is_translucent(),
                matches!(
                    other,
                    ThemePreset::Glass | ThemePreset::LiquidGlass | ThemePreset::LightGlass
                ),
                "{other:?}"
            );
        }
        let theme = &raw_themes()[preset.index()];
        // Still translucent, but opaque enough to carry text over a white
        // desktop without a second layer underneath.
        assert!(theme.BG.a < 0.8 && theme.PANEL_BG.a < 1.0);
        for role in [theme.BG, theme.PANEL_BG, theme.HEADER_BG, theme.TOOL_BG, theme.CODE_BG, theme.INPUT_BG] {
            assert!(
                contrast(theme.TEXT, painted(theme, role)) >= 4.5,
                "single-layer contrast on {role:?}"
            );
            assert!(
                contrast(theme.TEXT_DIM, painted(theme, role)) >= 4.5,
                "single-layer dim contrast on {role:?}"
            );
        }
        for age in [0, 1, 6, 40, usize::MAX] {
            assert_eq!(theme.prompt_background(age), theme.USER_BG);
            assert_eq!(theme.prompt_background(age).a, 1.0);
        }
        // Worst case for light text: a bright wallpaper blurred behind every
        // translucent layer.
        for role in [
            theme.PANEL_BG,
            theme.HEADER_BG,
            theme.INPUT_BG,
            theme.CODE_BG,
        ] {
            let painted = painted(theme, role);
            assert!(
                contrast(theme.TEXT, painted) >= 4.5,
                "{}",
                contrast(theme.TEXT, painted)
            );
        }
        assert!(contrast(theme.HEADING, theme.USER_BG) >= 7.0);
    }

    #[test]
    fn translucent_glass_panes_each_paint_one_layer() {
        for preset in [
            ThemePreset::Glass,
            ThemePreset::LiquidGlass,
            ThemePreset::LightGlass,
        ] {
            let theme = &raw_themes()[preset.index()];
            assert_eq!(theme.glass_base(), theme.HEADER_BG);
            // The focused pane paints the shared base tint and the unfocused
            // pane paints its own palette tint. Both keep the palette alpha, so
            // an unfocused pane stays as see-through as the focused one instead
            // of being composited into an opaque block. Nothing frames either
            // pane with a second layer, because Windows accumulates destination
            // alpha across painted layers.
            let focused = theme.glass_panel(true);
            let unfocused = theme.glass_panel(false);
            assert_eq!(focused, theme.glass_base());
            assert_eq!(unfocused, theme.PANEL_BG);
            assert!(focused.a < 1.0, "{}: focused pane is opaque", preset.id());
            assert!(
                unfocused.a < 1.0,
                "{}: unfocused pane is opaque",
                preset.id()
            );
            // Focus still reads: the two panes keep visibly different tints.
            let difference = (focused.r - unfocused.r)
                .abs()
                .max((focused.g - unfocused.g).abs())
                .max((focused.b - unfocused.b).abs());
            assert!(
                difference >= 6.0 / 255.0,
                "{} lacks pane focus contrast",
                preset.id()
            );
        }
    }

    #[test]
    fn liquid_glass_uses_one_translucent_light_glass_base_for_every_surface() {
        let preset = ThemePreset::LiquidGlass;
        assert_eq!(ThemePreset::from_id("liquid-glass"), preset);
        assert_eq!(preset.label(), "Liquid Glass");
        let theme = &raw_themes()[preset.index()];
        assert!(theme.is_translucent());
        assert!(luminance(theme.PANEL_BG) > 0.5, "light glass base");
        // Every surface role is a translucent tint, never an opaque white or
        // black hard block. Prompt cards are the exception: they cover
        // transcript text, so they stay solid like the dark Glass palette.
        assert_eq!(theme.USER_BG.a, 1.0);
        for role in [
            theme.BG,
            theme.PANEL_BG,
            theme.HEADER_BG,
            theme.TOOL_BG,
            theme.CODE_BG,
            theme.CODE_HEADER_BG,
            theme.INLINE_CODE_BG,
            theme.INPUT_BG,
            theme.QUOTE_BG,
            theme.SELECTION,
        ] {
            assert!(role.a < 1.0, "opaque surface {role:?}");
        }
        for role in [
            theme.PANEL_BG,
            theme.HEADER_BG,
            theme.USER_BG,
            theme.CODE_BG,
            theme.CODE_HEADER_BG,
            theme.INLINE_CODE_BG,
            theme.INPUT_BG,
        ] {
            assert!(
                !(role.r > 0.999 && role.g > 0.999 && role.b > 0.999),
                "pure white surface {role:?}"
            );
            assert!(
                !(role.r < 0.001 && role.g < 0.001 && role.b < 0.001),
                "pure black surface {role:?}"
            );
        }
        for age in [0, 1, 6, 40, usize::MAX] {
            assert_eq!(theme.prompt_background(age).a, 1.0);
        }
        // Light glass keeps dark ink readable over both a bright wallpaper and
        // a dark one, since the compositor blur can show either.
        for wallpaper in [rgb_c(0xffffff), rgb_c(0x000000)] {
            for role in [
                theme.PANEL_BG,
                theme.HEADER_BG,
                theme.INPUT_BG,
                theme.CODE_BG,
                theme.INLINE_CODE_BG,
                theme.TOOL_BG,
            ] {
                let painted = painted_over(theme, role, wallpaper);
                assert!(
                    contrast(theme.TEXT, painted) >= 4.5,
                    "{role:?} contrast {}",
                    contrast(theme.TEXT, painted)
                );
                assert!(
                    contrast(theme.TEXT_DIM, painted) >= 4.5,
                    "{role:?} dim contrast {}",
                    contrast(theme.TEXT_DIM, painted)
                );
            }
        }
        assert!(contrast(theme.HEADING, theme.USER_BG) >= 7.0);
        assert!(contrast(theme.CODE_TEXT, theme.CODE_BG) >= 4.5);
        let overlay = theme.overlay_background();
        assert!(overlay.a > theme.PANEL_BG.a && overlay.a < 1.0);
        assert_eq!(
            (overlay.r, overlay.g, overlay.b),
            (theme.PANEL_BG.r, theme.PANEL_BG.g, theme.PANEL_BG.b)
        );
    }

    #[test]
    fn glass_opacity_setting_reaches_opaque_and_uses_plain_transparency() {
        let _guard = test_theme_lock();
        let original_preset = Theme::active_preset();
        let original_opacity = Theme::background_opacity();
        Theme::select(ThemePreset::LightGlass);
        Theme::set_background_opacity(1.0);
        assert!(!Theme::global().is_translucent());
        assert_eq!(
            Theme::window_background(),
            gpui::WindowBackgroundAppearance::Opaque
        );
        Theme::set_background_opacity(0.5);
        assert!(Theme::global().is_translucent());
        assert_eq!(
            Theme::window_background(),
            gpui::WindowBackgroundAppearance::Transparent
        );
        Theme::set_background_opacity(original_opacity);
        Theme::select(original_preset);
    }

    #[test]
    fn light_glass_is_a_neutral_a4_paper_glass_with_readable_ink() {
        let preset = ThemePreset::LightGlass;
        assert_eq!(ThemePreset::from_id("light-glass"), preset);
        assert_eq!(preset.label(), "Light Glass");
        let theme = &raw_themes()[preset.index()];
        assert!(theme.is_translucent());
        assert!(luminance(theme.PANEL_BG) > 0.5, "light glass base");
        // Bright white paper: no warm yellow cast, and not the cool blue Liquid Glass.
        assert!((theme.BG.r - theme.BG.b).abs() < 0.001);
        assert!((theme.PANEL_BG.r - theme.PANEL_BG.b).abs() < 0.001);
        assert!((theme.INPUT_BG.r - theme.INPUT_BG.b).abs() < 0.001);
        assert!(theme.BG.r > 0.97, "bright white canvas");
        assert!(theme.HEADER_BG.r > 0.99, "bright white focused pane");
        assert!(theme.PANEL_BG.r > 0.95, "bright white panel");
        assert!(theme.INPUT_BG.r > 0.99, "bright white input");
        let liquid = &raw_themes()[ThemePreset::LiquidGlass.index()];
        assert!(liquid.PANEL_BG.b > liquid.PANEL_BG.r);
        // Dark ink, not light ink, on every light surface.
        assert!(luminance(theme.TEXT) < 0.2);
        assert!(luminance(theme.TEXT_DIM) < 0.3);
        assert_eq!(theme.USER_BG.a, 1.0);
        for wallpaper in [rgb_c(0xffffff), rgb_c(0x000000)] {
            for role in [
                theme.PANEL_BG,
                theme.HEADER_BG,
                theme.INPUT_BG,
                theme.CODE_BG,
                theme.INLINE_CODE_BG,
                theme.TOOL_BG,
            ] {
                let painted = painted_over(theme, role, wallpaper);
                assert!(
                    contrast(theme.TEXT, painted) >= 4.5,
                    "{role:?} contrast {}",
                    contrast(theme.TEXT, painted)
                );
                assert!(
                    contrast(theme.TEXT_DIM, painted) >= 4.5,
                    "{role:?} dim contrast {}",
                    contrast(theme.TEXT_DIM, painted)
                );
            }
        }
        assert!(contrast(theme.HEADING, theme.USER_BG) >= 7.0);
        assert!(contrast(theme.CODE_TEXT, theme.CODE_BG) >= 4.5);
    }

    #[test]
    fn preset_ids_indices_and_cycle_cover_every_palette() {
        let mut visited = std::collections::HashSet::new();
        let mut current = ThemePreset::ALL[0];
        for (index, preset) in ThemePreset::ALL.into_iter().enumerate() {
            assert_eq!(preset.index(), index);
            assert_eq!(ThemePreset::from_id(preset.id()), preset);
            assert_eq!(current, preset);
            assert!(visited.insert(preset.id()));
            current = current.next();
        }
        assert_eq!(current, ThemePreset::WarmNeutral);
        assert_eq!(ThemePreset::default(), ThemePreset::NeutralDark);
        assert_eq!(ThemePreset::from_id("unknown"), ThemePreset::NeutralDark);
        assert_eq!(ThemePreset::from_id(""), ThemePreset::NeutralDark);
    }

    #[test]
    fn new_palettes_keep_status_colors_legible() {
        for preset in &ThemePreset::ALL[4..] {
            let theme = &themes()[preset.index()];
            for (background, foregrounds) in [
                (
                    theme.PANEL_BG,
                    vec![
                        theme.TEXT_FAINT,
                        theme.LINK,
                        theme.ACCENT,
                        theme.AI_ACCENT,
                        theme.ERROR,
                        theme.OK,
                        theme.WARN,
                    ],
                ),
                (theme.TOOL_BG, vec![theme.TOOL_TEXT]),
                (theme.HEADER_BG, vec![theme.TEXT_DIM]),
                (theme.INLINE_CODE_BG, vec![theme.CODE_TEXT]),
            ] {
                let background = painted(theme, background);
                for foreground in foregrounds {
                    assert!(
                        contrast(foreground, background) >= 4.5,
                        "{} contrast was {} for {foreground:?}",
                        preset.id(),
                        contrast(foreground, background)
                    );
                }
            }
        }
    }

    #[test]
    fn every_preset_keeps_semantic_text_legible() {
        let themes = themes();
        for (preset, theme) in ThemePreset::ALL.into_iter().zip(themes) {
            for (foreground, background, role) in [
                (theme.TEXT, theme.PANEL_BG, "panel text"),
                (theme.TEXT_DIM, theme.PANEL_BG, "secondary text"),
                (theme.REASONING, theme.PANEL_BG, "thinking text"),
                (theme.OK, theme.PANEL_BG, "normal token badge"),
                (theme.WARN, theme.PANEL_BG, "warning token badge"),
                (theme.ERROR, theme.PANEL_BG, "large token badge"),
                (theme.CODE_TEXT, theme.CODE_BG, "code text"),
                (theme.TEXT_USER, theme.USER_BG, "user text"),
            ] {
                assert!(
                    contrast(foreground, background) >= 4.5,
                    "{} {role} contrast was {}",
                    preset.id(),
                    contrast(foreground, background)
                );
            }
        }
    }

    #[test]
    fn prompt_age_tints_reverse_cli_hues_and_fade_back_to_card_paper() {
        let mut theme = Theme::defaults();
        theme.USER_BG = rgb(0x808080);
        let colors: Vec<_> = (0..7).map(|age| theme.prompt_background(age)).collect();
        assert!(colors[0].b > colors[0].r && colors[0].r > colors[0].g);
        assert!(colors[1].b > colors[1].g && colors[1].g > colors[1].r);
        assert!(colors[2].b > colors[2].g && colors[2].g > colors[2].r);
        assert!(colors[3].g > colors[3].b && colors[3].b > colors[3].r);
        assert!(colors[4].r > colors[4].g && colors[4].g > colors[4].b);
        assert!(colors[5].r > colors[5].g && colors[5].g > colors[5].b);
        assert!(colors[6].r > colors[6].g && colors[6].g == colors[6].b);
        let old = theme.prompt_background(32);
        assert!((old.r - theme.USER_BG.r).abs() < 0.00001);
        assert!((old.g - theme.USER_BG.g).abs() < 0.00001);
        assert!((old.b - theme.USER_BG.b).abs() < 0.00001);
        assert_eq!(theme.prompt_background(usize::MAX), theme.USER_BG);
    }

    #[test]
    fn popover_paper_is_opaque_and_preserves_palette_rgb() {
        for mut theme in themes().iter().cloned() {
            for alpha in [0.0, 0.25, 0.6, 0.78, 1.0] {
                theme.PANEL_BG.a = alpha;
                let paper = theme.popover_background();
                assert_eq!(paper.a, 1.0);
                assert_eq!(
                    (paper.r, paper.g, paper.b),
                    (theme.PANEL_BG.r, theme.PANEL_BG.g, theme.PANEL_BG.b)
                );
                assert_eq!(theme.PANEL_BG.a, alpha, "window paper stays translucent");
            }
        }
    }

    #[test]
    fn prompt_cards_are_opaque_even_with_translucent_custom_paper() {
        let mut theme = themes()[0].clone();
        for alpha in [0.0, 0.25, 0.78, 1.0] {
            theme.USER_BG.a = alpha;
            for distance in [0, 1, 12, usize::MAX] {
                assert_eq!(theme.prompt_background(distance).a, 1.0);
            }
        }
    }

    #[test]
    fn prompt_age_tints_stay_subtle_and_readable_in_every_palette() {
        for (preset, theme) in ThemePreset::ALL.into_iter().zip(themes()) {
            for age in 0..40 {
                let background = theme.prompt_background(age);
                assert_eq!(background.a, 1.0);
                let difference = (background.r - theme.USER_BG.r)
                    .abs()
                    .max((background.g - theme.USER_BG.g).abs())
                    .max((background.b - theme.USER_BG.b).abs());
                assert!(
                    difference <= 0.05 + f32::EPSILON,
                    "{} age {age}: excessive tint",
                    preset.id()
                );
                assert!(
                    contrast(theme.TEXT_DIM, background) >= 4.5,
                    "{} age {age}: prompt number contrast {}",
                    preset.id(),
                    contrast(theme.TEXT_DIM, background)
                );
                assert!(
                    contrast(theme.TEXT_USER, background) >= 4.5,
                    "{} age {age}: prompt contrast {}",
                    preset.id(),
                    contrast(theme.TEXT_USER, background)
                );
            }
        }
    }

    #[test]
    fn every_preset_distinguishes_pane_focus_without_dimming_text() {
        for (preset, theme) in ThemePreset::ALL.into_iter().zip(themes()) {
            assert_eq!(theme.panel_background(true), theme.HEADER_BG);
            assert_eq!(theme.panel_background(false), theme.PANEL_BG);
            assert_eq!(
                theme.panel_background(true).a == 1.0,
                !theme.is_translucent()
            );
            let active = painted(theme, theme.panel_background(true));
            let inactive = painted(theme, theme.panel_background(false));
            let difference = (active.r - inactive.r)
                .abs()
                .max((active.g - inactive.g).abs())
                .max((active.b - inactive.b).abs());
            assert!(
                difference >= 10.0 / 255.0,
                "{} lacks pane contrast",
                preset.id()
            );
            for foreground in [theme.TEXT, theme.TEXT_DIM, theme.REASONING] {
                assert!(
                    contrast(foreground, active) >= 4.5,
                    "{} active text contrast was {}",
                    preset.id(),
                    contrast(foreground, active)
                );
            }
        }
    }

    #[test]
    fn transition_frames_begin_and_end_at_the_selected_palettes() {
        for from in 0..ThemePreset::ALL.len() {
            for to in 0..ThemePreset::ALL.len() {
                let frames = transition_frames(from, to);
                assert_eq!(frames[0].BG, themes()[from].BG);
                assert_eq!(frames[16].BG, themes()[to].BG);
                assert_eq!(frames.len(), 17);
                assert!(std::ptr::eq(frames, transition_frames(from, to)));
            }
        }
    }
}
