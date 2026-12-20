//! Appearance / Customization engine.
//!
//! The `Theme` model is the single source of truth for the browser UI, the
//! built-in start page and the security interstitial. Presets live here (not
//! only in the chrome JS) so the UI gets them from Rust and the start page can
//! use the same colour helpers. All values coming from the UI or disk are
//! clamped/validated by `sanitize_theme`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// User appearance settings (Menu → Customize appearance). The default is the
/// "Premium Violet" preset. Sent to the chrome UI as part of the state JSON and
/// applied there via CSS variables; persisted in settings.json.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub(crate) struct Theme {
    /// "dark" | "light"
    #[serde(default = "theme_scheme_dark")]
    pub(crate) scheme: String,
    /// Primary accent colour, "#rrggbb".
    #[serde(default = "theme_accent")]
    pub(crate) accent: String,
    /// Secondary (gradient) accent colour, "#rrggbb".
    #[serde(default = "theme_accent2")]
    pub(crate) accent2: String,
    /// Base background surface colour, "#rrggbb".
    #[serde(default = "theme_surface")]
    pub(crate) surface: String,
    /// Glass panel opacity, 5..=100 (%).
    #[serde(default = "theme_glass_alpha")]
    pub(crate) glass_alpha: u32,
    /// Glass backdrop blur radius, 0..=40 (px).
    #[serde(default = "theme_glass_blur")]
    pub(crate) glass_blur: u32,
    /// Backdrop saturation, 100..=250 (%).
    #[serde(default = "theme_glass_saturation")]
    pub(crate) glass_saturation: u32,
    /// Border / highlight strength, 0..=100 (%).
    #[serde(default = "theme_border_strength")]
    pub(crate) border_strength: u32,
    /// Drop-shadow strength, 0..=100 (%).
    #[serde(default = "theme_shadow_strength")]
    pub(crate) shadow_strength: u32,
    /// Window/panel corner radius, 0..=40 (px).
    #[serde(default = "theme_radius")]
    pub(crate) radius: u32,
    /// Tab corner radius, 0..=24 (px).
    #[serde(default = "theme_tab_radius")]
    pub(crate) tab_radius: u32,
    /// "compact" | "normal" | "spacious"
    #[serde(default = "theme_density")]
    pub(crate) density: String,
    /// "rounded" | "pill" | "flat"
    #[serde(default = "theme_tab_style")]
    pub(crate) tab_style: String,
    /// UI font family (whitelist in sanitize).
    #[serde(default = "theme_font_family")]
    pub(crate) font_family: String,
    /// UI font size, 11..=18 (px).
    #[serde(default = "theme_font_size")]
    pub(crate) font_size: u32,
    /// "full" | "reduced" | "off"
    #[serde(default = "theme_anim")]
    pub(crate) anim: String,
    /// "mesh" | "aurora" | "minimal"
    #[serde(default = "theme_background")]
    pub(crate) background: String,
    /// Background glow intensity, 0..=100 (%).
    #[serde(default = "theme_glow_strength")]
    pub(crate) glow_strength: u32,
    #[serde(default = "theme_true")]
    pub(crate) show_home: bool,
    #[serde(default = "theme_true")]
    pub(crate) show_bookmarks: bool,
    /// User CSS injected into the chrome UI (advanced), capped in sanitize.
    #[serde(default)]
    pub(crate) custom_css: String,
}

/// A named preset shipped with the browser (serialized into the chrome state).
#[derive(Clone, Serialize, Debug)]
pub(crate) struct ThemePreset {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) theme: Theme,
}

fn theme_scheme_dark() -> String { "dark".to_string() }
fn theme_accent() -> String { "#b8a6ff".to_string() }
fn theme_accent2() -> String { "#7c5cff".to_string() }
fn theme_surface() -> String { "#131219".to_string() }
fn theme_glass_alpha() -> u32 { 80 }
fn theme_glass_blur() -> u32 { 18 }
fn theme_glass_saturation() -> u32 { 145 }
fn theme_border_strength() -> u32 { 48 }
fn theme_shadow_strength() -> u32 { 55 }
fn theme_radius() -> u32 { 18 }
fn theme_tab_radius() -> u32 { 10 }
fn theme_density() -> String { "normal".to_string() }

impl Theme {
    /// Effective height of the top chrome (tab strip + toolbar), matching the
    /// `--chrome-top` CSS values in chrome.html. Must stay in sync with the
    /// WebView bounds computed in Rust.
    pub(crate) fn chrome_height(&self) -> u32 {
        match self.density.as_str() {
            "compact" => 84,
            "spacious" => 112,
            _ => 96,
        }
    }
}
fn theme_tab_style() -> String { "rounded".to_string() }
fn theme_font_family() -> String {
    #[cfg(windows)]
    {
        "Segoe UI".to_string()
    }
    #[cfg(target_os = "linux")]
    {
        "Cantarell".to_string()
    }
    #[cfg(target_os = "macos")]
    {
        "SF Pro Text".to_string()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        "system-ui".to_string()
    }
}
fn theme_font_size() -> u32 { 14 }
fn theme_anim() -> String { "full".to_string() }
fn theme_background() -> String { "mesh".to_string() }
fn theme_glow_strength() -> u32 { 100 }
fn theme_true() -> bool { true }

impl Default for Theme {
    fn default() -> Self {
        Theme {
            scheme: theme_scheme_dark(),
            accent: theme_accent(),
            accent2: theme_accent2(),
            surface: theme_surface(),
            glass_alpha: theme_glass_alpha(),
            glass_blur: theme_glass_blur(),
            glass_saturation: theme_glass_saturation(),
            border_strength: theme_border_strength(),
            shadow_strength: theme_shadow_strength(),
            radius: theme_radius(),
            tab_radius: theme_tab_radius(),
            density: theme_density(),
            tab_style: theme_tab_style(),
            font_family: theme_font_family(),
            font_size: theme_font_size(),
            anim: theme_anim(),
            background: theme_background(),
            glow_strength: theme_glow_strength(),
            show_home: true,
            show_bookmarks: true,
            custom_css: String::new(),
        }
    }
}

impl Theme {
    /// Clamp numbers, whitelist enums/fonts, validate hex colours (falling
    /// back to the Premium Violet value), cap the custom CSS size. Runs on every
    /// value coming from the UI or disk so a corrupt settings.json can never
    /// produce broken styles.
    pub(crate) fn sanitize_theme(&mut self) {
        fn hex_ok(s: &str) -> bool {
            s.len() == 7
                && s.starts_with('#')
                && s[1..].chars().all(|c| c.is_ascii_hexdigit())
        }
        fn clean_hex(v: &mut String, fallback: String) {
            let lower = v.trim().to_ascii_lowercase();
            if hex_ok(&lower) {
                *v = lower;
            } else {
                *v = fallback;
            }
        }
        if !matches!(self.scheme.as_str(), "dark" | "light") {
            self.scheme = theme_scheme_dark();
        }
        clean_hex(&mut self.accent, theme_accent());
        clean_hex(&mut self.accent2, theme_accent2());
        clean_hex(&mut self.surface, theme_surface());
        self.glass_alpha = self.glass_alpha.clamp(5, 100);
        self.glass_blur = self.glass_blur.min(40);
        self.glass_saturation = self.glass_saturation.clamp(100, 250);
        self.border_strength = self.border_strength.min(100);
        self.shadow_strength = self.shadow_strength.min(100);
        self.radius = self.radius.min(40);
        self.tab_radius = self.tab_radius.min(24);
        if !matches!(self.density.as_str(), "compact" | "normal" | "spacious") {
            self.density = theme_density();
        }
        if !matches!(self.tab_style.as_str(), "rounded" | "pill" | "flat") {
            self.tab_style = theme_tab_style();
        }
        if !matches!(
            self.font_family.as_str(),
            "Segoe UI" | "Arial" | "Verdana" | "Georgia" | "Tahoma" | "Consolas" | "Cantarell"
                | "Ubuntu" | "Noto Sans" | "DejaVu Sans" | "SF Pro Text" | "system-ui"
        ) {
            self.font_family = theme_font_family();
        }
        self.font_size = self.font_size.clamp(11, 18);
        if !matches!(self.anim.as_str(), "full" | "reduced" | "off") {
            self.anim = theme_anim();
        }
        if !matches!(self.background.as_str(), "mesh" | "aurora" | "minimal") {
            self.background = theme_background();
        }
        self.glow_strength = self.glow_strength.min(100);
        if self.custom_css.len() > 20_000 {
            let mut end = 20_000;
            while end > 0 && !self.custom_css.is_char_boundary(end) {
                end -= 1;
            }
            self.custom_css.truncate(end);
        }
    }

    /// Applies one incremental edit coming from the Customize UI. Keeps the
    /// scheme and surface colour in sync (switching dark/light picks a matching
    /// surface; editing the surface derives the scheme from its luminance) and
    /// runs the full sanitizer afterwards. Returns true when anything changed.
    pub(crate) fn apply_patch(&mut self, key: &str, value: &Value) -> bool {
        let before = self.clone();
        let num = || -> Option<i64> {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|v| v as i64))
                .or_else(|| value.as_f64().map(|v| v.round() as i64))
        };
        match key {
            "scheme" => {
                if let Some(s) = value.as_str()
                    && (s == "dark" || s == "light") {
                        let dark = is_dark_surface(&self.surface);
                        if (s == "light" && dark) || (s == "dark" && !dark) {
                            self.surface = if s == "light" {
                                "#f7f5fc".into()
                            } else {
                                theme_surface()
                            };
                        }
                        self.scheme = s.into();
                    }
            }
            "surface" => {
                if let Some(s) = value.as_str() {
                    let v = s.trim().to_ascii_lowercase();
                    if parse_hex(&v).is_some() {
                        self.surface = v;
                        self.scheme = if is_dark_surface(&self.surface) {
                            "dark".into()
                        } else {
                            "light".into()
                        };
                    }
                }
            }
            "accent" | "accent2" => {
                if let Some(s) = value.as_str() {
                    let v = s.trim().to_ascii_lowercase();
                    if parse_hex(&v).is_some() {
                        if key == "accent" {
                            self.accent = v;
                        } else {
                            self.accent2 = v;
                        }
                    }
                }
            }
            "glass_alpha" => {
                if let Some(n) = num() { self.glass_alpha = n.clamp(0, 1000) as u32; }
            }
            "glass_blur" => {
                if let Some(n) = num() { self.glass_blur = n.clamp(0, 1000) as u32; }
            }
            "glass_saturation" => {
                if let Some(n) = num() { self.glass_saturation = n.clamp(0, 1000) as u32; }
            }
            "border_strength" => {
                if let Some(n) = num() { self.border_strength = n.clamp(0, 1000) as u32; }
            }
            "shadow_strength" => {
                if let Some(n) = num() { self.shadow_strength = n.clamp(0, 1000) as u32; }
            }
            "glow_strength" => {
                if let Some(n) = num() { self.glow_strength = n.clamp(0, 1000) as u32; }
            }
            "radius" => {
                if let Some(n) = num() { self.radius = n.clamp(0, 1000) as u32; }
            }
            "tab_radius" => {
                if let Some(n) = num() { self.tab_radius = n.clamp(0, 1000) as u32; }
            }
            "font_size" => {
                if let Some(n) = num() { self.font_size = n.clamp(0, 1000) as u32; }
            }
            "density" => {
                if let Some(s) = value.as_str() { self.density = s.into(); }
            }
            "tab_style" => {
                if let Some(s) = value.as_str() { self.tab_style = s.into(); }
            }
            "font_family" => {
                if let Some(s) = value.as_str() { self.font_family = s.into(); }
            }
            "anim" => {
                if let Some(s) = value.as_str() { self.anim = s.into(); }
            }
            "background" => {
                if let Some(s) = value.as_str() { self.background = s.into(); }
            }
            "show_home" => {
                if let Some(b) = value.as_bool() { self.show_home = b; }
            }
            "show_bookmarks" => {
                if let Some(b) = value.as_bool() { self.show_bookmarks = b; }
            }
            "custom_css" => {
                if let Some(s) = value.as_str() { self.custom_css = s.to_string(); }
            }
            _ => {}
        }
        self.sanitize_theme();
        *self != before
    }
}

/// All built-in presets. Kept in Rust so the Customize UI is data-driven and
/// new presets don't require duplicating the theme model in JavaScript.
pub(crate) fn presets() -> Vec<ThemePreset> {
    let mut list = vec![
        ThemePreset {
            id: "violet",
            name: "Premium Violet",
            description: "Deep graphite with muted purple and soft lavender accents",
            theme: Theme::default(),
        },
        ThemePreset {
            id: "midnight",
            name: "Midnight",
            description: "Deep navy glass with a cool blue accent",
            theme: Theme {
                accent: "#a8c7fa".into(),
                accent2: "#4285f4".into(),
                surface: "#131314".into(),
                glass_alpha: 78,
                glass_blur: 18,
                glass_saturation: 170,
                border_strength: 55,
                shadow_strength: 60,
                radius: 22,
                tab_radius: 16,
                glow_strength: 100,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "ocean",
            name: "Ocean",
            description: "Deep teal surface with bright cyan highlights",
            theme: Theme {
                accent: "#7dd3fc".into(),
                accent2: "#0ea5e9".into(),
                surface: "#0b1622".into(),
                glass_alpha: 74,
                glass_blur: 20,
                glass_saturation: 190,
                radius: 24,
                background: "aurora".into(),
                glow_strength: 90,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "sunset",
            name: "Sunset",
            description: "Warm dusk tones with a coral-orange accent",
            theme: Theme {
                accent: "#ffb59d".into(),
                accent2: "#f97316".into(),
                surface: "#231417".into(),
                glass_alpha: 76,
                tab_radius: 18,
                glass_saturation: 160,
                glow_strength: 115,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "forest",
            name: "Forest",
            description: "Calm green night theme with a serif UI font",
            theme: Theme {
                accent: "#a7d7a0".into(),
                accent2: "#4ade80".into(),
                surface: "#0e1a12".into(),
                glass_blur: 16,
                glass_saturation: 150,
                radius: 20,
                tab_radius: 14,
                font_family: "Georgia".into(),
                background: "aurora".into(),
                glow_strength: 80,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "mono",
            name: "Mono",
            description: "Compact, high-contrast monochrome with less motion",
            theme: Theme {
                accent: "#e8eaed".into(),
                accent2: "#9aa0a6".into(),
                surface: "#111111".into(),
                glass_alpha: 85,
                glass_blur: 10,
                glass_saturation: 110,
                border_strength: 65,
                shadow_strength: 40,
                radius: 12,
                tab_radius: 8,
                density: "compact".into(),
                tab_style: "flat".into(),
                font_family: "Consolas".into(),
                font_size: 13,
                anim: "reduced".into(),
                background: "minimal".into(),
                glow_strength: 0,
                show_home: false,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "daylight",
            name: "Daylight",
            description: "Clean light theme with a classic blue accent",
            theme: Theme {
                scheme: "light".into(),
                accent: "#0b57d0".into(),
                accent2: "#4285f4".into(),
                surface: "#f8fafd".into(),
                glass_alpha: 88,
                glass_blur: 14,
                glass_saturation: 130,
                border_strength: 45,
                shadow_strength: 35,
                radius: 18,
                tab_radius: 12,
                glow_strength: 60,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "sakura",
            name: "Sakura",
            description: "Soft pink light theme with rounded cards",
            theme: Theme {
                scheme: "light".into(),
                accent: "#c2185b".into(),
                accent2: "#f48fb1".into(),
                surface: "#fdf2f5".into(),
                glass_alpha: 82,
                glass_blur: 16,
                glass_saturation: 140,
                border_strength: 50,
                shadow_strength: 40,
                radius: 26,
                tab_radius: 18,
                glow_strength: 75,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "lavender",
            name: "Lavender",
            description: "Soft violet light theme with an aurora background",
            theme: Theme {
                scheme: "light".into(),
                accent: "#6d4aff".into(),
                accent2: "#a78bfa".into(),
                surface: "#f5f3ff".into(),
                glass_alpha: 84,
                glass_blur: 18,
                glass_saturation: 140,
                border_strength: 50,
                shadow_strength: 40,
                radius: 24,
                background: "aurora".into(),
                glow_strength: 70,
                ..Theme::default()
            },
        },
        ThemePreset {
            id: "paper",
            name: "Paper",
            description: "Warm paper light theme with a serif font and no glow",
            theme: Theme {
                scheme: "light".into(),
                accent: "#b45309".into(),
                accent2: "#f59e0b".into(),
                surface: "#f7f3ea".into(),
                glass_alpha: 90,
                glass_blur: 12,
                glass_saturation: 115,
                border_strength: 45,
                shadow_strength: 35,
                radius: 14,
                tab_radius: 10,
                font_family: "Georgia".into(),
                background: "minimal".into(),
                glow_strength: 0,
                ..Theme::default()
            },
        },
    ];
    for p in &mut list {
        p.theme.sanitize_theme();
    }
    list
}

pub(crate) fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((r, g, b))
}

pub(crate) fn rel_lum(rgb: (u8, u8, u8)) -> f32 {
    fn ch(c: u8) -> f32 {
        let c = c as f32 / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * ch(rgb.0) + 0.7152 * ch(rgb.1) + 0.0722 * ch(rgb.2)
}

/// True when a surface colour needs light-on-dark ink (derived from actual
/// luminance, not just the scheme label, so hand-picked colours stay readable).
pub(crate) fn is_dark_surface(surface: &str) -> bool {
    rel_lum(parse_hex(surface).unwrap_or((19, 18, 25))) < 0.35
}

pub(crate) fn mix_rgb(a: (u8, u8, u8), b: (u8, u8, u8), f: f32) -> (u8, u8, u8) {
    let f = f.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (x as f32 + (y as f32 - x as f32) * f).round().clamp(0.0, 255.0) as u8
    };
    (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

fn rgb_css(c: (u8, u8, u8)) -> String {
    format!("rgb({},{},{})", c.0, c.1, c.2)
}

fn rgba_str(c: (u8, u8, u8), a: f32) -> String {
    let a = a.clamp(0.0, 1.0);
    format!("rgba({},{},{},{a:.3})", c.0, c.1, c.2)
}

fn glow_decl(css: &mut String, name: &str, rgb: (u8, u8, u8), base: f32, gs: f32) {
    use std::fmt::Write as _;
    let _ = write!(css, "{name}:{};", rgba_str(rgb, base * gs));
}

/// Derives the complete stylesheet used by the chrome UI from the theme.
/// This used to live in ~100 lines of JavaScript (`applyTheme`); computing it
/// in Rust keeps the UI script a thin renderer and makes colours testable.
/// The output is injected into `<style id="themeCss">`, so the JS bridge only
/// swaps textContent and never calculates a single colour.
pub(crate) fn theme_css(t: &Theme) -> String {
    use std::fmt::Write as _;
    let surf = parse_hex(&t.surface).unwrap_or((19, 18, 25));
    let accent = parse_hex(&t.accent).unwrap_or((184, 166, 255));
    let accent2 = parse_hex(&t.accent2).unwrap_or((124, 92, 255));
    let dark = rel_lum(surf) < 0.35;
    let white = (255u8, 255u8, 255u8);
    let black = (0u8, 0u8, 0u8);
    let ink = if dark { white } else { (18, 20, 24) };
    let step = if dark { white } else { black };
    let ga = t.glass_alpha as f32 / 100.0;
    let gs = t.glow_strength as f32 / 100.0;
    let bs = t.border_strength as f32 / 100.0;
    let ss = t.shadow_strength as f32 / 100.0;
    let mut css = String::with_capacity(2800);
    css.push_str(":root{");
    macro_rules! set {
        ($name:expr, $val:expr) => {{
            css.push_str($name);
            css.push(':');
            css.push_str($val);
            css.push(';');
        }};
    }
    set!("color-scheme", if dark { "dark" } else { "light" });
    set!("--md-primary", &t.accent);
    set!("--md-secondary", &t.accent2);
    set!("--accent-2", &t.accent2);
    set!(
        "--md-primary-container",
        &rgb_css(mix_rgb(accent2, surf, if dark { 0.55 } else { 0.72 }))
    );
    set!(
        "--md-on-primary",
        if rel_lum(accent) > 0.42 { "#15111f" } else { "#ffffff" }
    );
    set!("--md-surface", &t.surface);
    set!(
        "--md-surface-dim",
        &rgb_css(mix_rgb(surf, black, if dark { 0.18 } else { 0.03 }))
    );
    set!(
        "--md-on-surface",
        &rgb_css(mix_rgb(surf, ink, if dark { 0.90 } else { 0.88 }))
    );
    set!(
        "--md-on-variant",
        &rgb_css(mix_rgb(surf, ink, if dark { 0.70 } else { 0.62 }))
    );
    set!(
        "--md-container-low",
        &rgb_css(mix_rgb(surf, step, if dark { 0.07 } else { 0.03 }))
    );
    let cont = mix_rgb(surf, step, if dark { 0.10 } else { 0.05 });
    let cont_high = mix_rgb(surf, step, if dark { 0.16 } else { 0.09 });
    set!("--md-container", &rgba_str(cont, ga));
    set!("--md-container-high", &rgba_str(cont_high, (ga + 0.05).min(1.0)));
    set!(
        "--md-container-highest",
        &rgb_css(mix_rgb(surf, step, if dark { 0.24 } else { 0.14 }))
    );
    set!(
        "--md-outline",
        &rgb_css(mix_rgb(surf, ink, if dark { 0.46 } else { 0.42 }))
    );
    set!(
        "--md-outline-var",
        &rgb_css(mix_rgb(surf, ink, if dark { 0.24 } else { 0.18 }))
    );
    let glass_base = if dark {
        mix_rgb(mix_rgb(surf, white, 0.05), accent2, 0.035)
    } else {
        mix_rgb(surf, white, 0.55)
    };
    let tab_base = if dark {
        mix_rgb(mix_rgb(surf, white, 0.10), accent, 0.16)
    } else {
        mix_rgb(mix_rgb(surf, black, 0.04), accent, 0.12)
    };
    let tab_idle = if dark {
        mix_rgb(surf, white, 0.08)
    } else {
        mix_rgb(surf, black, 0.035)
    };
    let tab_hover = if dark {
        mix_rgb(surf, white, 0.13)
    } else {
        mix_rgb(surf, black, 0.06)
    };
    set!(
        "--glass-strip",
        &rgba_str(glass_base, (ga - if dark { 0.16 } else { 0.06 }).clamp(0.04, 1.0))
    );
    set!(
        "--glass-panel",
        &rgba_str(
            mix_rgb(glass_base, white, 0.03),
            (ga - if dark { 0.10 } else { 0.04 }).clamp(0.04, 1.0)
        )
    );
    set!(
        "--glass-tab",
        &rgba_str(tab_base, (ga - if dark { 0.18 } else { 0.12 }).clamp(0.10, 1.0))
    );
    set!(
        "--glass-tab-idle",
        &rgba_str(tab_idle, (ga - if dark { 0.42 } else { 0.30 }).clamp(0.04, 1.0))
    );
    set!(
        "--glass-tab-hover",
        &rgba_str(tab_hover, (ga - if dark { 0.28 } else { 0.20 }).clamp(0.06, 1.0))
    );
    let hi_a = (if dark { 0.12 } else { 0.35 }) * (0.35 + bs * 0.9);
    let edge_rgb = if dark { white } else { black };
    set!("--glass-hi", &rgba_str(white, hi_a));
    set!("--glass-hi-2", &rgba_str(white, hi_a * 0.28));
    set!("--glass-hi-strong", &rgba_str(white, hi_a * 1.75));
    set!("--glass-inset", &rgba_str(white, hi_a * 1.25));
    set!("--glass-inset-strong", &rgba_str(white, hi_a * 1.9));
    set!(
        "--glass-border",
        &rgba_str(edge_rgb, (if dark { 0.10 } else { 0.085 }) * (0.3 + bs * 1.25))
    );
    set!(
        "--glass-border-strong",
        &rgba_str(edge_rgb, (if dark { 0.16 } else { 0.14 }) * (0.3 + bs * 1.25))
    );
    set!(
        "--edge-shadow",
        &rgba_str(black, (if dark { 0.25 } else { 0.08 }) * (0.3 + ss))
    );
    set!("--shadow-tab", &format!("0 6px 18px rgba(0,0,0,{:.3})", 0.38 * ss));
    set!(
        "--shadow-panel",
        &format!(
            "0 24px 60px rgba(0,0,0,{:.3}),0 4px 14px rgba(0,0,0,{:.3})",
            0.55 * ss,
            0.35 * ss
        )
    );
    set!("--shadow-addr", &format!("0 2px 10px rgba(0,0,0,{:.3})", 0.22 * ss));
    set!("--shadow-soft", &format!("0 8px 26px rgba(0,0,0,{:.3})", 0.45 * ss));
    set!("--shadow-toast", &format!("0 10px 28px rgba(0,0,0,{:.3})", 0.45 * ss));
    let field_base = mix_rgb(glass_base, ink, if dark { 0.10 } else { 0.045 });
    let field_hover = mix_rgb(glass_base, ink, if dark { 0.16 } else { 0.08 });
    let field_focus = mix_rgb(glass_base, ink, if dark { 0.22 } else { 0.12 });
    set!("--field-bg", &rgba_str(field_base, if dark { 0.62 } else { 0.72 }));
    set!("--field-bg-hover", &rgba_str(field_hover, if dark { 0.72 } else { 0.82 }));
    set!("--field-bg-focus", &rgba_str(field_focus, if dark { 0.82 } else { 0.90 }));
    let ctrl_base = mix_rgb(glass_base, ink, if dark { 0.16 } else { 0.06 });
    let ctrl_hover = mix_rgb(glass_base, ink, if dark { 0.24 } else { 0.11 });
    set!("--control-bg", &rgba_str(ctrl_base, if dark { 0.55 } else { 0.60 }));
    set!("--control-bg-hover", &rgba_str(ctrl_hover, if dark { 0.68 } else { 0.72 }));
    set!("--accent-soft", &rgba_str(accent, if dark { 0.16 } else { 0.12 }));
    set!("--accent-faint", &rgba_str(accent, if dark { 0.25 } else { 0.20 }));
    set!("--focus-ring", &rgba_str(accent, 0.55));
    set!("--accent-glow", &rgba_str(accent, 0.80));
    let glow_base = if dark {
        [0.46, 0.30, 0.34, 0.24, 0.12]
    } else {
        [0.20, 0.16, 0.18, 0.12, 0.08]
    };
    glow_decl(&mut css, "--glow1", accent2, glow_base[0], gs);
    glow_decl(&mut css, "--glow2", accent, glow_base[1], gs);
    glow_decl(&mut css, "--glow3", mix_rgb(accent2, accent, 0.5), glow_base[2], gs);
    glow_decl(&mut css, "--glow4", mix_rgb(accent2, (99, 102, 241), 0.35), glow_base[3], gs);
    glow_decl(&mut css, "--glow5", mix_rgb(accent, (244, 114, 182), 0.25), glow_base[4], gs);
    let gb = t.glass_blur;
    set!("--blur-strip", &format!("{}px", gb + 8));
    set!("--blur-panel", &format!("{}px", gb + 16));
    set!("--blur-addr", &format!("{}px", gb.saturating_sub(4)));
    set!("--blur-tab", &format!("{}px", gb + 4));
    set!("--glass-sat", &format!("{:.2}", t.glass_saturation as f32 / 100.0));
    set!("--radius-panel", &format!("{}px", t.radius));
    let tab_radius = match t.tab_style.as_str() {
        "pill" => "999px".to_string(),
        "flat" => "4px".to_string(),
        _ => format!("{}px", t.tab_radius),
    };
    set!("--tab-radius", &tab_radius);
    set!("--fs", &format!("{}px", t.font_size));
    set!(
        "--panel-out",
        match t.anim.as_str() {
            "off" => "0ms",
            "reduced" => "60ms",
            _ => "200ms",
        }
    );
    let font_stack = if t.font_family == "Segoe UI" {
        "\"Segoe UI Variable Text\",\"Segoe UI\",system-ui,Arial,sans-serif".to_string()
    } else if t.font_family == "system-ui" {
        "system-ui,\"Segoe UI Variable Text\",\"Segoe UI\",Arial,sans-serif".to_string()
    } else {
        format!(
            "\"{}\",\"Segoe UI Variable Text\",\"Segoe UI\",system-ui,Arial,sans-serif",
            t.font_family
        )
    };
    let _ = write!(css, "--font-ui:{font_stack};");
    css.push_str("}body{font-family:var(--font-ui);}");
    if !t.show_home {
        css.push_str("#home{display:none}");
    }
    if !t.show_bookmarks {
        css.push_str("#bm{display:none}");
    }
    css
}

fn esc(s: &str) -> String {
    crate::util::html_escape(s)
}

fn cz_group(title: &str, desc: &str, body: &str) -> String {
    let mut out = String::from("<div class=\"cz-group\">");
    if !title.is_empty() {
        out.push_str(&format!("<div class=\"cz-group-title\">{}</div>", esc(title)));
    }
    if !desc.is_empty() {
        out.push_str(&format!("<div class=\"cz-group-desc\">{}</div>", esc(desc)));
    }
    out.push_str(body);
    out.push_str("</div>");
    out
}

fn cz_slider(label: &str, key: &str, min: u32, max: u32, unit: &str, val: u32) -> String {
    let pct = if max > min {
        ((val.saturating_sub(min)) as f32 / (max - min) as f32 * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    format!(
        "<div class=\"cz-field\"><div class=\"cz-field-head\"><span class=\"cz-label\">{label}</span>\
         <span class=\"cz-val\" data-val-for=\"{key}\">{val}{unit}</span></div>\
         <input class=\"cz-range\" type=\"range\" data-theme=\"{key}\" data-unit=\"{unit}\" min=\"{min}\" max=\"{max}\" \
         step=\"1\" value=\"{val}\" aria-label=\"{label}\" style=\"--pct:{pct:.1}%\"></div>",
        label = esc(label),
        key = key,
        val = val,
        unit = esc(unit),
        min = min,
        max = max,
    )
}

fn cz_color(label: &str, key: &str, val: &str) -> String {
    format!(
        "<div class=\"cz-row\"><span class=\"cz-label\">{label}</span><div class=\"cz-color\">\
         <label class=\"cz-swatch\" data-swatch=\"{key}\" style=\"background:{val}\">\
         <input type=\"color\" data-theme=\"{key}\" value=\"{val}\" aria-label=\"{label}\"></label>\
         <input class=\"cz-hex\" data-theme=\"{key}\" value=\"{val}\" maxlength=\"7\" spellcheck=\"false\" aria-label=\"{label} hex\">\
         </div></div>",
        label = esc(label),
        key = key,
        val = esc(val),
    )
}

fn cz_seg(label: &str, key: &str, opts: &[(&str, &str)], cur: &str) -> String {
    let mut btns = String::new();
    for (val, text) in opts {
        let on = if *val == cur { " on" } else { "" };
        btns.push_str(&format!(
            "<button class=\"cz-segbtn{on}\" type=\"button\" data-set=\"{key}\" data-val=\"{val}\">{text}</button>",
            key = key,
            val = esc(val),
            text = esc(text)
        ));
    }
    format!(
        "<div class=\"cz-row\"><span class=\"cz-label\">{label}</span><div class=\"cz-seg\" data-seg=\"{key}\">{btns}</div></div>",
        label = esc(label),
        key = key,
    )
}

fn cz_select(label: &str, key: &str, opts: &[(&str, &str)], cur: &str) -> String {
    let mut html = String::new();
    for (val, text) in opts {
        let selected = if *val == cur { " selected" } else { "" };
        let style = if key == "font_family" {
            format!(" style=\"font-family:'{}',sans-serif\"", esc(val))
        } else {
            String::new()
        };
        html.push_str(&format!(
            "<option value=\"{val}\"{selected}{style}>{text}</option>",
            val = esc(val),
            text = esc(text)
        ));
    }
    format!(
        "<div class=\"cz-row\"><span class=\"cz-label\">{label}</span><select class=\"cz-select\" data-theme=\"{key}\" aria-label=\"{label}\">{html}</select></div>",
        label = esc(label),
    )
}

fn cz_toggle(label: &str, key: &str, desc: &str, val: bool) -> String {
    let on = if val { " on" } else { "" };
    let checked = if val { " checked" } else { "" };
    let desc_html = if desc.is_empty() {
        String::new()
    } else {
        format!("<span class=\"cz-desc\">{}</span>", esc(desc))
    };
    format!(
        "<label class=\"cz-toggle\"><span class=\"cz-toggle-txt\"><span class=\"cz-label\">{label}</span>{desc_html}</span>\
         <span class=\"cz-switch{on}\"><input type=\"checkbox\" data-theme=\"{key}\"{checked}><span class=\"cz-knob\"></span></span></label>",
        label = esc(label),
    )
}

/// Complete HTML of the Customize appearance panel. Generated in Rust so the
/// browser engine renders controls from a single theme model instead of
/// building ~400 lines of DOM and storing duplicated state in JavaScript.
pub(crate) fn customize_panel_html(t: &Theme) -> String {
    let (name, preset_id) = preset_info(t);
    let mut out = String::with_capacity(14000);
    out.push_str(
        "<div class=\"cz-top\"><div class=\"cz-preview\"><div class=\"cz-pv-tabs\">\
         <div class=\"cz-pv-tab\"><span class=\"cz-pv-dot\"></span></div>\
         <div class=\"cz-pv-tab active\"><span class=\"cz-pv-dot\"></span></div>\
         <span class=\"cz-pv-plus\">+</span></div><div class=\"cz-pv-bar\">\
         <span class=\"cz-pv-btn\"></span><span class=\"cz-pv-btn\"></span><span class=\"cz-pv-btn\"></span>\
         <div class=\"cz-pv-addr\"><i></i></div></div><div class=\"cz-pv-page\">\
         <div class=\"cz-pv-title\"></div><div class=\"cz-pv-text\"></div>\
         <div class=\"cz-pv-text short\"></div><div class=\"cz-pv-pill\"></div></div></div>\
         <div class=\"cz-meta\"><div><div class=\"cz-meta-label\">Current theme</div>\
         <div class=\"cz-current\" data-cz-current>",
    );
    out.push_str(&esc(&name));
    out.push_str(
        "</div></div><button class=\"cz-reset\" type=\"button\" data-preset=\"violet\" data-keep-css=\"1\" \
         title=\"Reset appearance to Premium Violet (keeps custom CSS)\">Reset</button></div></div>",
    );
    out.push_str(
        "<div class=\"cz-tabs\"><button class=\"cz-tabbtn on\" type=\"button\" data-cztab=\"look\">Look</button>\
         <button class=\"cz-tabbtn\" type=\"button\" data-cztab=\"glass\">Glass</button>\
         <button class=\"cz-tabbtn\" type=\"button\" data-cztab=\"layout\">Layout</button>\
         <button class=\"cz-tabbtn\" type=\"button\" data-cztab=\"advanced\">Advanced</button></div>",
    );

    // ---- Look ----
    let mut grid = String::from("<div class=\"cz-presets\">");
    for p in presets() {
        let pt = p.theme;
        let on = if preset_id == Some(p.id) { " on" } else { "" };
        grid.push_str(&format!(
            "<button class=\"cz-preset{on}\" type=\"button\" data-preset=\"{id}\" title=\"{desc}\">\
             <span class=\"cz-preset-swatch\" style=\"--ps:{ps};--pa:{pa};--pb:{pb}\"></span>\
             <span class=\"cz-preset-name\">{name}</span></button>",
            id = esc(p.id),
            desc = esc(p.description),
            ps = esc(&pt.surface),
            pa = esc(&pt.accent),
            pb = esc(&pt.accent2),
            name = esc(p.name),
        ));
    }
    grid.push_str("</div>");
    let look = [
        cz_group(
            "Presets",
            "Start from a hand-tuned theme. Your custom CSS is kept.",
            &grid,
        ),
        cz_group(
            "Appearance",
            "Switch between dark and light UI. Picking one adjusts the surface to match.",
            &cz_seg("Scheme", "scheme", &[("dark", "Dark"), ("light", "Light")], &t.scheme),
        ),
        cz_group(
            "Colors",
            "",
            &format!(
                "{}{}{}",
                cz_color("Accent", "accent", &t.accent),
                cz_color("Secondary", "accent2", &t.accent2),
                cz_color("Surface", "surface", &t.surface)
            ),
        ),
        cz_group(
            "Background",
            "The glow behind the tabs and toolbar.",
            &format!(
                "{}{}",
                cz_seg(
                    "Style",
                    "background",
                    &[("mesh", "Mesh"), ("aurora", "Aurora"), ("minimal", "Minimal")],
                    &t.background
                ),
                cz_slider("Glow strength", "glow_strength", 0, 100, "%", t.glow_strength)
            ),
        ),
    ];
    out.push_str(&format!(
        "<div class=\"cz-pane\" data-czpane=\"look\">{}</div>",
        look.join("")
    ));

    // ---- Glass ----
    let glass = [
        cz_group(
            "Liquid glass",
            "Frosted glass over the tab strip, toolbar and panels.",
            &format!(
                "{}{}{}",
                cz_slider("Opacity", "glass_alpha", 5, 100, "%", t.glass_alpha),
                cz_slider("Blur", "glass_blur", 0, 40, "px", t.glass_blur),
                cz_slider(
                    "Saturation",
                    "glass_saturation",
                    100,
                    250,
                    "%",
                    t.glass_saturation
                )
            ),
        ),
        cz_group(
            "Edges & depth",
            "",
            &format!(
                "{}{}",
                cz_slider(
                    "Border strength",
                    "border_strength",
                    0,
                    100,
                    "%",
                    t.border_strength
                ),
                cz_slider(
                    "Shadow strength",
                    "shadow_strength",
                    0,
                    100,
                    "%",
                    t.shadow_strength
                )
            ),
        ),
    ];
    out.push_str(&format!(
        "<div class=\"cz-pane\" data-czpane=\"glass\" hidden>{}</div>",
        glass.join("")
    ));

    // ---- Layout ----
    let fonts = [
        ("Segoe UI", "Segoe UI"),
        ("Arial", "Arial"),
        ("Verdana", "Verdana"),
        ("Georgia", "Georgia"),
        ("Tahoma", "Tahoma"),
        ("Consolas", "Consolas"),
        ("Cantarell", "Cantarell"),
        ("Ubuntu", "Ubuntu"),
        ("Noto Sans", "Noto Sans"),
        ("DejaVu Sans", "DejaVu Sans"),
        ("SF Pro Text", "SF Pro Text"),
        ("system-ui", "system-ui"),
    ];
    let layout = [
        cz_group(
            "Density",
            "",
            &cz_seg(
                "Size",
                "density",
                &[("compact", "Compact"), ("normal", "Normal"), ("spacious", "Spacious")],
                &t.density,
            ),
        ),
        cz_group(
            "Tabs",
            "",
            &format!(
                "{}{}",
                cz_seg(
                    "Style",
                    "tab_style",
                    &[("rounded", "Rounded"), ("pill", "Pill"), ("flat", "Flat")],
                    &t.tab_style
                ),
                cz_slider("Tab radius", "tab_radius", 0, 24, "px", t.tab_radius)
            ),
        ),
        cz_group(
            "Window",
            "",
            &cz_slider("Corner radius", "radius", 0, 40, "px", t.radius),
        ),
        cz_group(
            "Motion",
            "",
            &cz_seg(
                "Animations",
                "anim",
                &[("full", "Full"), ("reduced", "Reduced"), ("off", "Off")],
                &t.anim,
            ),
        ),
        cz_group(
            "Toolbar",
            "",
            &format!(
                "{}{}",
                cz_toggle(
                    "Home button",
                    "show_home",
                    "Jump to your home page from the toolbar",
                    t.show_home
                ),
                cz_toggle(
                    "Bookmarks button",
                    "show_bookmarks",
                    "Quick access to bookmarks",
                    t.show_bookmarks
                )
            ),
        ),
        cz_group(
            "Typography",
            "",
            &format!(
                "{}{}<div class=\"cz-type-sample\">Kikya Browser · The quick brown fox jumps over the lazy dog</div>",
                cz_select("Font", "font_family", &fonts, &t.font_family),
                cz_slider("Font size", "font_size", 11, 18, "px", t.font_size)
            ),
        ),
        "<div class=\"cz-hint\">Font changes apply to the browser UI. Websites still use their own fonts.</div>"
            .to_string(),
    ];
    out.push_str(&format!(
        "<div class=\"cz-pane\" data-czpane=\"layout\" hidden>{}</div>",
        layout.join("")
    ));

    // ---- Advanced ----
    out.push_str(&format!(
        "<div class=\"cz-pane\" data-czpane=\"advanced\" hidden>{}{}<button class=\"cz-reset-all\" type=\"button\" data-reset=\"all\">Reset everything to defaults</button></div>",
        cz_group(
            "Custom CSS",
            "Injected into the browser UI (chrome) only. Max 20,000 characters. Applied live.",
            &format!(
                "<textarea class=\"cz-css\" data-theme=\"custom_css\" spellcheck=\"false\" \
                 placeholder=\"/* e.g. #tabs {{ padding-left: 16px; }} */\">{}</textarea>",
                esc(&t.custom_css)
            )
        ),
        "<div class=\"cz-about\">The theme is saved automatically in settings.json and travels with your profile and sync.</div>"
    ));
    out
}

/// Finds the preset matching a theme (ignoring custom CSS) and returns
/// `(display name, preset id)`.
pub(crate) fn preset_info(t: &Theme) -> (String, Option<&'static str>) {
    let mut cur = t.clone();
    cur.custom_css.clear();
    for p in presets() {
        if p.theme == cur {
            return (p.name.to_string(), Some(p.id));
        }
    }
    ("Custom".to_string(), None)
}

pub(crate) fn preset_by_id(id: &str) -> Option<Theme> {
    presets().into_iter().find(|p| p.id == id).map(|p| p.theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_sanitize_clamps_and_falls_back() {
        let mut t = Theme {
            scheme: "weird".into(),
            accent: "not-a-color".into(),
            accent2: "#ABCDEF".into(),
            surface: "#000".into(),
            glass_alpha: 0,
            glass_blur: 999,
            glass_saturation: 10,
            border_strength: 900,
            shadow_strength: 900,
            radius: 999,
            tab_radius: 999,
            density: "giant".into(),
            tab_style: "wavy".into(),
            font_family: "Comic Sans MS".into(),
            font_size: 99,
            anim: "zoom".into(),
            background: "stars".into(),
            glow_strength: 900,
            ..Theme::default()
        };
        t.sanitize_theme();
        assert_eq!(t.scheme, "dark");
        assert_eq!(t.accent, "#b8a6ff");
        assert_eq!(t.accent2, "#abcdef");
        assert_eq!(t.surface, "#131219");
        assert_eq!(t.glass_alpha, 5);
        assert_eq!(t.glass_blur, 40);
        assert_eq!(t.glass_saturation, 100);
        assert_eq!(t.border_strength, 100);
        assert_eq!(t.shadow_strength, 100);
        assert_eq!(t.radius, 40);
        assert_eq!(t.tab_radius, 24);
        assert_eq!(t.density, "normal");
        assert_eq!(t.tab_style, "rounded");
        assert_eq!(t.font_size, 18);
        assert_eq!(t.anim, "full");
        assert_eq!(t.background, "mesh");
        assert_eq!(t.glow_strength, 100);
    }

    #[test]
    fn theme_sanitize_caps_css_utf8_boundary() {
        let mut t = Theme { custom_css: "я".repeat(20_000), ..Theme::default() };
        t.sanitize_theme();
        assert!(t.custom_css.len() <= 20_000);
        assert!(t.custom_css.is_char_boundary(t.custom_css.len()));
    }

    #[test]
    fn presets_are_unique_and_sanitized() {
        let list = presets();
        assert!(list.len() >= 10);
        assert_eq!(list[0].id, "violet");
        assert_eq!(list[0].theme, Theme::default());
        let mut ids: Vec<&str> = list.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), list.len(), "preset ids must be unique");
        for p in &list {
            let mut t = p.theme.clone();
            let before = t.clone();
            t.sanitize_theme();
            assert_eq!(before, t, "preset {} should already be clean", p.id);
            assert!(parse_hex(&t.accent).is_some());
            assert!(parse_hex(&t.surface).is_some());
        }
    }

    #[test]
    fn legacy_theme_json_gets_new_defaults() {
        let old = r##"{"scheme":"dark","accent":"#a8c7fa","accent2":"#4285f4","surface":"#131314",
            "glass_alpha":78,"glass_blur":18,"radius":22,"tab_radius":16,"density":"normal",
            "tab_style":"rounded","font_family":"Segoe UI","font_size":14,"anim":"full",
            "show_home":true,"show_bookmarks":true,"custom_css":""}"##;
        let mut t: Theme = serde_json::from_str(old).unwrap();
        t.sanitize_theme();
        // Explicit legacy values stay intact, so old profiles keep Midnight.
        assert_eq!(t.accent, "#a8c7fa");
        assert_eq!(t.surface, "#131314");
        // Missing fields pick up the new Premium Violet defaults.
        assert_eq!(t.background, "mesh");
        assert_eq!(t.glow_strength, 100);
        assert_eq!(t.glass_saturation, 145);
        assert_eq!(t.border_strength, 48);
        assert_eq!(t.shadow_strength, 55);
    }

    #[test]
    fn luminance_and_parse_hex_helpers() {
        assert_eq!(parse_hex("#0b1622"), Some((11, 22, 34)));
        assert_eq!(parse_hex("0b1622"), None);
        assert!(is_dark_surface("#131314"));
        assert!(!is_dark_surface("#f8fafd"));
    }

    #[test]
    fn css_tokens_track_scheme_and_surface() {
        let dark = Theme::default();
        let css = theme_css(&dark);
        assert!(css.contains("color-scheme:dark;"));
        assert!(css.contains("--md-surface:#131219;"));
        assert!(css.contains("--md-primary:#b8a6ff;"));
        assert!(css.contains("--md-secondary:#7c5cff;"));
        assert!(css.contains("--tab-radius:10px;"));
        let mut light = Theme { scheme: "light".into(), surface: "#f7f5fc".into(), ..Theme::default() };
        light.sanitize_theme();
        let lcss = theme_css(&light);
        assert!(lcss.contains("color-scheme:light;"));
        assert!(lcss.contains("--md-surface:#f7f5fc;"));
        assert_ne!(css, lcss);
    }

    #[test]
    fn patch_keeps_scheme_and_surface_in_sync() {
        let mut t = Theme::default();
        assert!(t.apply_patch("scheme", &serde_json::json!("light")));
        assert_eq!(t.scheme, "light");
        assert_eq!(t.surface, "#f7f5fc");
        assert!(t.apply_patch("surface", &serde_json::json!("#101010")));
        assert_eq!(t.scheme, "dark");
        assert!(t.apply_patch("accent", &serde_json::json!("#ABCDEF")));
        assert_eq!(t.accent, "#abcdef");
        assert!(!t.apply_patch("accent", &serde_json::json!("nope")));
        assert!(t.apply_patch("glass_alpha", &serde_json::json!(500)));
        assert_eq!(t.glass_alpha, 100);
        assert!(!t.apply_patch("glass_alpha", &serde_json::json!(500)));
        assert_eq!(preset_info(&Theme::default()), ("Premium Violet".to_string(), Some("violet")));
        let midnight = preset_by_id("midnight").unwrap();
        assert_eq!(midnight.accent, "#a8c7fa");
        assert_eq!(midnight.surface, "#131314");
        assert_eq!(preset_by_id("daylight").unwrap().scheme, "light");
    }
}
