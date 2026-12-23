//! Obsidian Glass design tokens from `DESIGN_SYSTEM.md`.

use core_model::HttpMethod;
use gpui_kit::{Hsla, linear_color_stop, linear_gradient, rgb, rgba};

/// Color palette and typography constants for Rustman's Obsidian Glass UI.
#[derive(Debug, Clone, Copy)]
pub struct ObsidianTheme {
    // 3-tier surface elevation
    pub bg_canvas: Hsla,
    pub bg_surface: Hsla,
    pub bg_elevated: Hsla,
    pub bg_hover: Hsla,

    // Borders
    pub border_hairline: Hsla,
    pub border_focus: Hsla,

    // Typography colors
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,

    // Accents
    pub accent_cyan: Hsla,
    pub accent_indigo: Hsla,

    // Status
    pub status_success: Hsla,
    pub status_warning: Hsla,
    pub status_danger: Hsla,
    pub status_info: Hsla,

    // Syntax highlighting (JSON / JS / cURL)
    pub syntax_key: Hsla,
    pub syntax_string: Hsla,
    pub syntax_number: Hsla,
    pub syntax_punctuation: Hsla,
    pub syntax_comment: Hsla,

    // Overlay backdrop
    pub backdrop: Hsla,
}

impl ObsidianTheme {
    /// Preferred UI sans font family (Windows 11 primary with fallback handled by OS).
    pub const FONT_UI: &'static str = "Segoe UI Variable";
    /// Preferred monospace font family for URL bar, editors, snippets, and JSON.
    pub const FONT_MONO: &'static str = "JetBrains Mono";

    /// Typography scale (in pixels).
    pub const TEXT_TITLE_PX: f32 = 13.0;
    pub const TEXT_BODY_PX: f32 = 13.0;
    pub const TEXT_MICRO_PX: f32 = 11.5;
    pub const TEXT_CODE_PX: f32 = 12.5;

    pub fn dark() -> Self {
        Self {
            bg_canvas: rgb(0x0B0D12).into(),
            bg_surface: rgb(0x11141C).into(),
            bg_elevated: rgb(0x171B26).into(),
            bg_hover: rgb(0x1D2230).into(),

            border_hairline: rgba(0xFFFFFF14).into(), // rgba(255, 255, 255, 0.08)
            border_focus: rgba(0x38BDF88C).into(),    // rgba(56, 189, 248, 0.55)

            text_primary: rgb(0xF1F5F9).into(),
            text_secondary: rgb(0x94A3B8).into(),
            text_muted: rgb(0x64748B).into(),

            accent_cyan: rgb(0x22D3EE).into(),
            accent_indigo: rgb(0x6366F1).into(),

            status_success: rgb(0x10B981).into(),
            status_warning: rgb(0xF59E0B).into(),
            status_danger: rgb(0xEF4444).into(),
            status_info: rgb(0x818CF8).into(),

            syntax_key: rgb(0x7DD3FC).into(),
            syntax_string: rgb(0x86EFAC).into(),
            syntax_number: rgb(0xFDBA74).into(),
            syntax_punctuation: rgb(0x94A3B8).into(),
            syntax_comment: rgb(0x64748B).into(),

            backdrop: rgba(0x0000008C).into(), // rgba(0, 0, 0, 0.55)
        }
    }

    /// Returns the semantic color for an HTTP method badge per `DESIGN_SYSTEM.md`.
    pub fn method_color(&self, method: HttpMethod) -> Hsla {
        match method {
            HttpMethod::Get => self.status_success,
            HttpMethod::Post => self.status_warning,
            HttpMethod::Put | HttpMethod::Patch => self.status_info,
            HttpMethod::Delete => self.status_danger,
            HttpMethod::Head | HttpMethod::Options => self.accent_cyan,
        }
    }

    /// Returns the semantic color for an HTTP status code.
    pub fn status_color(&self, status: u16) -> Hsla {
        match status {
            200..=299 => self.status_success,
            300..=499 => self.status_warning,
            500..=599 => self.status_danger,
            _ => self.text_secondary,
        }
    }

    /// Cyan-to-indigo gradient background for the primary **Send** button.
    pub fn send_button_gradient(&self) -> gpui_kit::Background {
        linear_gradient(
            135.0,
            linear_color_stop(self.accent_cyan, 0.0),
            linear_color_stop(self.accent_indigo, 1.0),
        )
    }

    /// Subtle tinted background for status/method pills.
    pub fn tint(color: Hsla, alpha: f32) -> Hsla {
        let mut c = color;
        c.a = alpha;
        c
    }
}

impl Default for ObsidianTheme {
    fn default() -> Self {
        Self::dark()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Rgba;

    #[test]
    fn dark_theme_matches_design_system_canvas() {
        let theme = ObsidianTheme::dark();
        let canvas: Rgba = theme.bg_canvas.into();
        let expected = rgb(0x0B0D12);
        assert!((canvas.r - expected.r).abs() < 0.01);
        assert!((canvas.g - expected.g).abs() < 0.01);
        assert!((canvas.b - expected.b).abs() < 0.01);
    }

    #[test]
    fn hairline_border_has_expected_alpha() {
        let theme = ObsidianTheme::dark();
        let border: Rgba = theme.border_hairline.into();
        assert!((border.a - (0x14 as f32 / 255.0)).abs() < 0.01);
    }

    #[test]
    fn method_colors_follow_design_system() {
        let theme = ObsidianTheme::dark();
        assert_eq!(theme.method_color(HttpMethod::Get), theme.status_success);
        assert_eq!(theme.method_color(HttpMethod::Post), theme.status_warning);
        assert_eq!(theme.method_color(HttpMethod::Delete), theme.status_danger);
        assert_eq!(theme.method_color(HttpMethod::Put), theme.status_info);
        assert_eq!(theme.method_color(HttpMethod::Patch), theme.status_info);
    }
}
