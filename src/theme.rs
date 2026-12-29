use std::sync::atomic::{AtomicU64, Ordering};

use gtk::prelude::*;
use gtk::{ApplicationWindow, CssProvider, EntryBuffer, gdk};

use crate::config::{AccentColor, ThemeConfig};

static NEXT_THEME: AtomicU64 = AtomicU64::new(1);

/// A per-window accent override. GTK owns all other appearance defaults.
pub struct AppTheme {
    display: gdk::Display,
    scope: String,
    provider: Option<CssProvider>,
    config: ThemeConfig,
    accent_display: EntryBuffer,
}

impl AppTheme {
    pub fn new(window: &ApplicationWindow, accent_display: EntryBuffer) -> Self {
        let scope = format!(
            "audition-theme-{}",
            NEXT_THEME.fetch_add(1, Ordering::Relaxed)
        );
        window.add_css_class(&scope);
        Self {
            display: WidgetExt::display(window),
            scope,
            provider: None,
            config: ThemeConfig::default(),
            accent_display,
        }
    }

    pub fn apply(&mut self, config: &ThemeConfig) {
        if self.config == *config {
            return;
        }
        self.remove_provider();
        if let Some(accent) = &config.accent_color {
            let provider = CssProvider::new();
            provider.load_from_string(&accent_css(&self.scope, accent));
            gtk::style_context_add_provider_for_display(
                &self.display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            self.provider = Some(provider);
        }
        self.config = config.clone();
        // Expressions on existing cells refresh without replacing sample models.
        self.accent_display
            .set_text(config.accent_color.as_ref().map_or("", AccentColor::as_str));
    }

    pub fn reset(&mut self) {
        self.apply(&ThemeConfig::default());
    }

    pub fn accent_override(&self) -> Option<&AccentColor> {
        self.config.accent_color.as_ref()
    }

    /// Shared color source for future waveform/spectrum drawing.
    /// Named-color lookup is the GTK 4.12-compatible native theme API.
    #[allow(deprecated)]
    pub fn accent_color(&self, widget: &impl IsA<gtk::Widget>) -> gdk::RGBA {
        if let Some(accent) = self.accent_override() {
            if let Ok(color) = gdk::RGBA::parse(accent.css_color()) {
                return color;
            }
        }
        let context = widget.style_context();
        context
            .lookup_color("accent_color")
            .or_else(|| context.lookup_color("theme_selected_bg_color"))
            .unwrap_or_else(|| widget.color())
    }

    fn remove_provider(&mut self) {
        if let Some(provider) = self.provider.take() {
            gtk::style_context_remove_provider_for_display(&self.display, &provider);
        }
    }
}

impl Drop for AppTheme {
    fn drop(&mut self) {
        self.remove_provider();
    }
}

fn accent_css(scope: &str, accent: &AccentColor) -> String {
    let color = accent.css_color();
    let foreground = if accent.is_opaque() {
        accent.foreground()
    } else {
        // A transparent tint cannot determine contrast without its backdrop.
        "@theme_fg_color"
    };
    format!(
        ".{scope} .audition-samples row:selected {{ background-color: {color}; color: {foreground}; }}\n\
         .{scope} .audition-samples row:selected label {{ color: {foreground}; }}\n\
         .{scope} .audition-samples:focus-visible {{ outline-color: {color}; }}\n\
         .{scope} .audition-samples :focus-visible {{ outline-color: {color}; }}\n\
         .{scope} .audition-playback-status {{ color: {color}; }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_styles_are_scoped_and_use_contrasting_selected_text() {
        let color = AccentColor::try_from("#ffcc00".to_owned()).unwrap();
        let css = accent_css("audition-theme-1", &color);
        assert!(
            css.lines()
                .all(|line| line.starts_with(".audition-theme-1 "))
        );
        assert!(css.contains("background-color: #ffcc00; color: #000000"));
        assert!(css.contains(".audition-samples:focus-visible { outline-color: #ffcc00; }"));
        assert!(css.contains(".audition-samples :focus-visible { outline-color: #ffcc00; }"));
        assert!(!css.contains("@define-color"));
    }

    #[test]
    fn translucent_accents_use_rgba_and_keep_theme_text() {
        let accent = AccentColor::try_from("#3366ff80".to_owned()).unwrap();
        let css = accent_css("audition-theme-1", &accent);
        assert!(css.contains("background-color: rgba(51, 102, 255, 0.50196078)"));
        assert!(css.contains("outline-color: rgba(51, 102, 255, 0.50196078)"));
        assert!(css.contains("color: @theme_fg_color"));
        let rgba = gdk::RGBA::parse(accent.css_color()).unwrap();
        assert!((rgba.alpha() - 128.0 / 255.0).abs() < 0.000001);
        assert!((rgba.red() - 51.0 / 255.0).abs() < 0.000001);
    }
}
