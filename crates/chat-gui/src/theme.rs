#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

use gpui::{Hsla, Rgba, rgb, rgba};
use serde::{Deserialize, Serialize};
use streuen_call_ui::{CallWindowTheme, RgbaColor};

/// Light or Dark appearance mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// Curated accent color presets for personalizing interactive controls and highlights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccentPreset {
    #[default]
    Ocean,
    Indigo,
    Emerald,
    Amber,
    Rose,
    Violet,
}

impl AccentPreset {
    pub const ALL: [Self; 6] = [
        Self::Ocean,
        Self::Indigo,
        Self::Emerald,
        Self::Amber,
        Self::Rose,
        Self::Violet,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ocean => "Ocean",
            Self::Indigo => "Indigo",
            Self::Emerald => "Emerald",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
            Self::Violet => "Violet",
        }
    }

    pub fn swatch_hex(self) -> u32 {
        match self {
            Self::Ocean => 0x0EA5E9,
            Self::Indigo => 0x6366F1,
            Self::Emerald => 0x10B981,
            Self::Amber => 0xF59E0B,
            Self::Rose => 0xF43F5E,
            Self::Violet => 0x8B5CF6,
        }
    }
}

/// Background surface palette family (pairs cleanly with both Light and Dark modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfaceTint {
    #[default]
    Neutral,
    Warm,
    Cool,
    HighContrast,
}

impl SurfaceTint {
    pub const ALL: [Self; 4] = [
        Self::Neutral,
        Self::Warm,
        Self::Cool,
        Self::HighContrast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Warm => "Warm",
            Self::Cool => "Cool",
            Self::HighContrast => "High Contrast",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Neutral => "Balanced modern grays",
            Self::Warm => "Soft stone & paper tones",
            Self::Cool => "Crisp slate & ice hues",
            Self::HighContrast => "Deep blacks / crisp whites",
        }
    }
}

/// User-customizable theme configuration persisted to disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub mode: ThemeMode,
    pub accent: AccentPreset,
    pub surface: SurfaceTint,
}

impl ThemeConfig {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_or_default(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(&self, path: &Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn load_or_default_web() -> Self {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .and_then(|s| s.get_item("streuen_gui_theme").ok().flatten())
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn save_web(&self) {
        if let Ok(json) = serde_json::to_string(self)
            && let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten())
        {
            let _ = storage.set_item("streuen_gui_theme", &json);
        }
    }

    pub fn palette(&self) -> ThemePalette {
        ThemePalette::from_config(*self)
    }
}

/// Resolved semantic color tokens for painting the GPUI interface.
#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub mode: ThemeMode,
    pub window_bg: Hsla,
    pub rail_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub surface_bg: Hsla,
    pub surface_elevated: Hsla,
    pub surface_hover: Hsla,
    pub surface_selected: Hsla,
    pub input_bg: Hsla,
    pub modal_backdrop: Hsla,

    pub border: Hsla,
    pub border_strong: Hsla,

    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,

    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    pub accent_fg: Hsla,

    pub success: Hsla,
    pub success_soft: Hsla,
    pub success_fg: Hsla,

    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub warning_fg: Hsla,

    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub danger_fg: Hsla,

    pub msg_self_author: Hsla,
    pub msg_peer_author: Hsla,
    pub msg_system: Hsla,
    pub selection_bg: Hsla,
}

impl gpui::Global for ThemePalette {}

fn hsla_to_rgba_color(color: Hsla) -> RgbaColor {
    let rgba: Rgba = color.into();
    RgbaColor::rgba(
        (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

impl From<ThemePalette> for CallWindowTheme {
    fn from(p: ThemePalette) -> Self {
        Self {
            window_bg: hsla_to_rgba_color(p.window_bg),
            stage_bg: hsla_to_rgba_color(p.rail_bg),
            surface_bg: hsla_to_rgba_color(p.surface_bg),
            surface_elevated: hsla_to_rgba_color(p.surface_elevated),
            surface_hover: hsla_to_rgba_color(p.surface_hover),
            input_bg: hsla_to_rgba_color(p.input_bg),
            border: hsla_to_rgba_color(p.border),
            text_primary: hsla_to_rgba_color(p.text_primary),
            text_secondary: hsla_to_rgba_color(p.text_secondary),
            text_muted: hsla_to_rgba_color(p.text_muted),
            accent: hsla_to_rgba_color(p.accent),
            accent_fg: hsla_to_rgba_color(p.accent_fg),
            success: hsla_to_rgba_color(p.success),
            success_fg: hsla_to_rgba_color(p.success_fg),
            warning: hsla_to_rgba_color(p.warning),
            warning_fg: hsla_to_rgba_color(p.warning_fg),
            danger: hsla_to_rgba_color(p.danger),
            danger_fg: hsla_to_rgba_color(p.danger_fg),
        }
    }
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn ca(hex_rgba: u32) -> Hsla {
    rgba(hex_rgba).into()
}

fn with_alpha(hex: u32, alpha: f32) -> Hsla {
    let base: Rgba = rgb(hex);
    Hsla::from(Rgba {
        r: base.r,
        g: base.g,
        b: base.b,
        a: alpha,
    })
}

impl ThemePalette {
    pub fn from_config(cfg: ThemeConfig) -> Self {
        let is_dark = cfg.mode == ThemeMode::Dark;

        let (
            window_bg,
            rail_bg,
            sidebar_bg,
            surface_bg,
            surface_elevated,
            surface_hover,
            input_bg,
            border,
            border_strong,
            text_primary,
            text_secondary,
            text_muted,
            modal_backdrop,
        ) = match (cfg.mode, cfg.surface) {
            (ThemeMode::Dark, SurfaceTint::Neutral) => (
                c(0x111317),
                c(0x0B0D10),
                c(0x161920),
                c(0x1B1F27),
                c(0x232833),
                c(0x282E3B),
                c(0x12151B),
                c(0x2A303D),
                c(0x3B4354),
                c(0xF3F5F8),
                c(0xB8C0CE),
                c(0x7C8598),
                ca(0x000000A8),
            ),
            (ThemeMode::Dark, SurfaceTint::Warm) => (
                c(0x161412),
                c(0x100E0C),
                c(0x1C1916),
                c(0x24201C),
                c(0x2E2924),
                c(0x36302A),
                c(0x151311),
                c(0x35302A),
                c(0x4A433B),
                c(0xF6F3EE),
                c(0xC5BDB2),
                c(0x8E857A),
                ca(0x000000AC),
            ),
            (ThemeMode::Dark, SurfaceTint::Cool) => (
                c(0x0D131C),
                c(0x080D14),
                c(0x121B28),
                c(0x182334),
                c(0x1F2D42),
                c(0x263750),
                c(0x0E1621),
                c(0x24344B),
                c(0x354B6B),
                c(0xEEF4FC),
                c(0xB0C2D9),
                c(0x738AA8),
                ca(0x030812B0),
            ),
            (ThemeMode::Dark, SurfaceTint::HighContrast) => (
                c(0x050506),
                c(0x000000),
                c(0x0C0D10),
                c(0x13151A),
                c(0x1C1F26),
                c(0x262A34),
                c(0x08090B),
                c(0x3B4150),
                c(0x5B6478),
                c(0xFFFFFF),
                c(0xD4DAE4),
                c(0x9AA3B5),
                ca(0x000000C8),
            ),
            (ThemeMode::Light, SurfaceTint::Neutral) => (
                c(0xF7F8FA),
                c(0xECEFF4),
                c(0xF1F3F7),
                c(0xFFFFFF),
                c(0xFFFFFF),
                c(0xE6EAF1),
                c(0xFFFFFF),
                c(0xDCE1EB),
                c(0xBCC5D6),
                c(0x111827),
                c(0x4B5563),
                c(0x6B7280),
                ca(0x0F172A66),
            ),
            (ThemeMode::Light, SurfaceTint::Warm) => (
                c(0xFAF7F2),
                c(0xF1ECE3),
                c(0xF5F0E8),
                c(0xFFFDF9),
                c(0xFFFFFF),
                c(0xEAE2D6),
                c(0xFFFFFF),
                c(0xE2D9CB),
                c(0xC5B9A6),
                c(0x1F1A15),
                c(0x574E44),
                c(0x7D7266),
                ca(0x1F181066),
            ),
            (ThemeMode::Light, SurfaceTint::Cool) => (
                c(0xF3F7FC),
                c(0xE6EEF8),
                c(0xEDF3FA),
                c(0xFFFFFF),
                c(0xFFFFFF),
                c(0xDFEAF7),
                c(0xFFFFFF),
                c(0xD1DFEF),
                c(0xAEC4DE),
                c(0x0F1C2E),
                c(0x3D526E),
                c(0x627A99),
                ca(0x0C1A2E66),
            ),
            (ThemeMode::Light, SurfaceTint::HighContrast) => (
                c(0xFFFFFF),
                c(0xF0F2F5),
                c(0xF7F8FA),
                c(0xFFFFFF),
                c(0xFFFFFF),
                c(0xE2E6EE),
                c(0xFFFFFF),
                c(0x8D96A8),
                c(0x4B5568),
                c(0x000000),
                c(0x272E3A),
                c(0x4B5563),
                ca(0x00000080),
            ),
        };

        let (accent_hex, accent_hover_hex, accent_fg_hex) = match (cfg.accent, is_dark) {
            (AccentPreset::Ocean, true) => (0x38BDF8, 0x7DD3FC, 0x082F49),
            (AccentPreset::Ocean, false) => (0x0284C7, 0x0369A1, 0xFFFFFF),
            (AccentPreset::Indigo, true) => (0x818CF8, 0xA5B4FC, 0x1E1B4B),
            (AccentPreset::Indigo, false) => (0x4F46E5, 0x4338CA, 0xFFFFFF),
            (AccentPreset::Emerald, true) => (0x34D399, 0x6EE7B7, 0x064E3B),
            (AccentPreset::Emerald, false) => (0x059669, 0x047857, 0xFFFFFF),
            (AccentPreset::Amber, true) => (0xFBBF24, 0xFCD34D, 0x451A03),
            (AccentPreset::Amber, false) => (0xD97706, 0xB45309, 0xFFFFFF),
            (AccentPreset::Rose, true) => (0xFB7185, 0xFDA4AF, 0x4C0519),
            (AccentPreset::Rose, false) => (0xE11D48, 0xBE123C, 0xFFFFFF),
            (AccentPreset::Violet, true) => (0xA78BFA, 0xC4B5FD, 0x2E1065),
            (AccentPreset::Violet, false) => (0x7C3AED, 0x6D28D9, 0xFFFFFF),
        };

        let accent = c(accent_hex);
        let accent_hover = c(accent_hover_hex);
        let accent_soft = with_alpha(accent_hex, if is_dark { 0.18 } else { 0.13 });
        let surface_selected = with_alpha(accent_hex, if is_dark { 0.22 } else { 0.15 });
        let selection_bg = with_alpha(accent_hex, if is_dark { 0.35 } else { 0.28 });
        let accent_fg = c(accent_fg_hex);

        let (success_hex, warning_hex, danger_hex) = if is_dark {
            (0x22C55E, 0xF59E0B, 0xEF4444)
        } else {
            (0x16A34A, 0xD97706, 0xDC2626)
        };

        let success = c(success_hex);
        let success_soft = with_alpha(success_hex, if is_dark { 0.18 } else { 0.13 });
        let success_fg = c(if is_dark { 0x052E16 } else { 0xFFFFFF });

        let warning = c(warning_hex);
        let warning_soft = with_alpha(warning_hex, if is_dark { 0.20 } else { 0.14 });
        let warning_fg = c(if is_dark { 0x451A03 } else { 0xFFFFFF });

        let danger = c(danger_hex);
        let danger_soft = with_alpha(danger_hex, if is_dark { 0.20 } else { 0.13 });
        let danger_fg = c(0xFFFFFF);

        let msg_self_author = success;
        let msg_peer_author = accent;
        let msg_system = warning;

        Self {
            mode: cfg.mode,
            window_bg,
            rail_bg,
            sidebar_bg,
            surface_bg,
            surface_elevated,
            surface_hover,
            surface_selected,
            input_bg,
            modal_backdrop,
            border,
            border_strong,
            text_primary,
            text_secondary,
            text_muted,
            accent,
            accent_hover,
            accent_soft,
            accent_fg,
            success,
            success_soft,
            success_fg,
            warning,
            warning_soft,
            warning_fg,
            danger,
            danger_soft,
            danger_fg,
            msg_self_author,
            msg_peer_author,
            msg_system,
            selection_bg,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_config_roundtrip_and_palettes() {
        let dir = std::env::temp_dir().join("streuen_gui_theme_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("theme.json");

        let cfg = ThemeConfig {
            mode: ThemeMode::Light,
            accent: AccentPreset::Emerald,
            surface: SurfaceTint::Warm,
        };
        cfg.save(&path);
        let loaded = ThemeConfig::load_or_default(&path);
        assert_eq!(loaded, cfg);

        // Verify all combinations generate valid palettes with distinct light/dark backgrounds.
        for accent in AccentPreset::ALL {
            for surface in SurfaceTint::ALL {
                let dark = ThemeConfig {
                    mode: ThemeMode::Dark,
                    accent,
                    surface,
                }
                .palette();
                let light = ThemeConfig {
                    mode: ThemeMode::Light,
                    accent,
                    surface,
                }
                .palette();
                assert!(dark.window_bg.l < 0.25);
                assert!(light.window_bg.l > 0.85);
                assert!(dark.text_primary.l > 0.85);
                assert!(light.text_primary.l < 0.25);

                // Verify ThemePalette -> CallWindowTheme conversion preserves light/dark contrast.
                let dark_call = CallWindowTheme::from(dark);
                let light_call = CallWindowTheme::from(light);
                assert!(dark_call.window_bg.r < 60);
                assert!(light_call.window_bg.r > 220);
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
