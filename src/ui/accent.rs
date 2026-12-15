use gtk::gdk;
use serde::Serialize;
use std::cell::RefCell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AccentChoice {
    #[default]
    System,
    Blue,
    Teal,
    Green,
    Yellow,
    Orange,
    Red,
    Pink,
    Purple,
    Slate,
}

pub const ALL_ACCENT_CHOICES: &[AccentChoice] = &[
    AccentChoice::System,
    AccentChoice::Blue,
    AccentChoice::Teal,
    AccentChoice::Green,
    AccentChoice::Yellow,
    AccentChoice::Orange,
    AccentChoice::Red,
    AccentChoice::Pink,
    AccentChoice::Purple,
    AccentChoice::Slate,
];

impl AccentChoice {
    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "blue" => Self::Blue,
            "teal" => Self::Teal,
            "green" => Self::Green,
            "yellow" => Self::Yellow,
            "orange" => Self::Orange,
            "red" => Self::Red,
            "pink" => Self::Pink,
            "purple" => Self::Purple,
            "slate" => Self::Slate,
            _ => Self::System,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Blue => "blue",
            Self::Teal => "teal",
            Self::Green => "green",
            Self::Yellow => "yellow",
            Self::Orange => "orange",
            Self::Red => "red",
            Self::Pink => "pink",
            Self::Purple => "purple",
            Self::Slate => "slate",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::System => "Follow Desktop",
            Self::Blue => "Blue",
            Self::Teal => "Teal",
            Self::Green => "Green",
            Self::Yellow => "Yellow",
            Self::Orange => "Orange",
            Self::Red => "Red",
            Self::Pink => "Pink",
            Self::Purple => "Purple",
            Self::Slate => "Slate",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::System => "accent-swatch-system",
            Self::Blue => "accent-swatch-blue",
            Self::Teal => "accent-swatch-teal",
            Self::Green => "accent-swatch-green",
            Self::Yellow => "accent-swatch-yellow",
            Self::Orange => "accent-swatch-orange",
            Self::Red => "accent-swatch-red",
            Self::Pink => "accent-swatch-pink",
            Self::Purple => "accent-swatch-purple",
            Self::Slate => "accent-swatch-slate",
        }
    }

    pub fn to_adw_accent_color(self) -> Option<adw::AccentColor> {
        match self {
            Self::System => None,
            Self::Blue => Some(adw::AccentColor::Blue),
            Self::Teal => Some(adw::AccentColor::Teal),
            Self::Green => Some(adw::AccentColor::Green),
            Self::Yellow => Some(adw::AccentColor::Yellow),
            Self::Orange => Some(adw::AccentColor::Orange),
            Self::Red => Some(adw::AccentColor::Red),
            Self::Pink => Some(adw::AccentColor::Pink),
            Self::Purple => Some(adw::AccentColor::Purple),
            Self::Slate => Some(adw::AccentColor::Slate),
        }
    }

    pub fn resolve_rgbas(self) -> (gdk::RGBA, gdk::RGBA, gdk::RGBA) {
        if let Some(adw_color) = self.to_adw_accent_color() {
            let bg = adw_color.to_rgba();
            let sl = adw::rgba_to_standalone(&bg, false);
            let sd = adw::rgba_to_standalone(&bg, true);
            (bg, sl, sd)
        } else {
            current_system_accent_rgbas()
        }
    }
}

/// Simple 8-bit sRGB triple used to derive CSS accent palettes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub fn from_rgba(rgba: &gdk::RGBA) -> Self {
        let to_u8 = |c: f32| -> u8 { (c.clamp(0.0, 1.0) * 255.0).round() as u8 };
        Self {
            r: to_u8(rgba.red()),
            g: to_u8(rgba.green()),
            b: to_u8(rgba.blue()),
        }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn to_rgba_css(self, alpha: f32) -> String {
        format!("rgba({}, {}, {}, {:.2})", self.r, self.g, self.b, alpha)
    }

    pub fn mix(self, other: Rgb, ratio: f32) -> Rgb {
        let t = ratio.clamp(0.0, 1.0);
        let blend = |c1: u8, c2: u8| -> u8 {
            ((c1 as f32) * (1.0 - t) + (c2 as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgb {
            r: blend(self.r, other.r),
            g: blend(self.g, other.g),
            b: blend(self.b, other.b),
        }
    }

    pub fn relative_luminance(self) -> f64 {
        let linearize = |c: u8| -> f64 {
            let s = (c as f64) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linearize(self.r) + 0.7152 * linearize(self.g) + 0.0722 * linearize(self.b)
    }
}

pub fn button_fg_for(bg: Rgb) -> &'static str {
    if bg.relative_luminance() > 0.55 {
        "#1a1a1a"
    } else {
        "#ffffff"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderThemeAccent {
    pub outline: String,
    pub highlight_bg: String,
    pub overscroll_bg: String,
    pub overscroll_hover: String,
    pub overscroll_active: String,
    pub overscroll_fg: String,
    pub overscroll_shadow: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReaderAccentPalette {
    pub light: ReaderThemeAccent,
    pub dark: ReaderThemeAccent,
    pub amoled: ReaderThemeAccent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentaryThemeAccent {
    pub accent_color: String,
    pub highlight_bg: String,
    pub highlight_border: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommentaryAccentPalette {
    pub light: CommentaryThemeAccent,
    pub dark: CommentaryThemeAccent,
    pub amoled: CommentaryThemeAccent,
}

pub fn current_system_accent_rgbas() -> (gdk::RGBA, gdk::RGBA, gdk::RGBA) {
    let style_mgr = adw::StyleManager::default();
    let bg = style_mgr.accent_color_rgba();
    let standalone_light = adw::rgba_to_standalone(&bg, false);
    let standalone_dark = adw::rgba_to_standalone(&bg, true);
    (bg, standalone_light, standalone_dark)
}

impl ReaderAccentPalette {
    pub fn from_rgba(
        bg: &gdk::RGBA,
        standalone_light: &gdk::RGBA,
        standalone_dark: &gdk::RGBA,
    ) -> Self {
        const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
        const WHITE: Rgb = Rgb {
            r: 255,
            g: 255,
            b: 255,
        };

        let bg_rgb = Rgb::from_rgba(bg);
        let sl_rgb = Rgb::from_rgba(standalone_light);
        let sd_rgb = Rgb::from_rgba(standalone_dark);
        let fg = button_fg_for(bg_rgb).to_string();

        let light = ReaderThemeAccent {
            outline: sl_rgb.to_hex(),
            highlight_bg: bg_rgb.to_rgba_css(0.16),
            overscroll_bg: bg_rgb.to_hex(),
            overscroll_hover: bg_rgb.mix(BLACK, 0.09).to_hex(),
            overscroll_active: bg_rgb.mix(BLACK, 0.18).to_hex(),
            overscroll_fg: fg.clone(),
            overscroll_shadow: format!("0 4px 16px {}", bg_rgb.to_rgba_css(0.30)),
        };

        let dark = ReaderThemeAccent {
            outline: sd_rgb.to_hex(),
            highlight_bg: bg_rgb.to_rgba_css(0.28),
            overscroll_bg: bg_rgb.to_hex(),
            overscroll_hover: bg_rgb.mix(WHITE, 0.12).to_hex(),
            overscroll_active: bg_rgb.mix(BLACK, 0.14).to_hex(),
            overscroll_fg: fg.clone(),
            overscroll_shadow: "0 4px 18px rgba(0, 0, 0, 0.45)".to_string(),
        };

        let amoled = ReaderThemeAccent {
            outline: sd_rgb.to_hex(),
            highlight_bg: bg_rgb.to_rgba_css(0.26),
            overscroll_bg: bg_rgb.to_hex(),
            overscroll_hover: bg_rgb.mix(WHITE, 0.12).to_hex(),
            overscroll_active: bg_rgb.mix(BLACK, 0.14).to_hex(),
            overscroll_fg: fg,
            overscroll_shadow: format!("0 4px 18px {}", bg_rgb.to_rgba_css(0.30)),
        };

        Self {
            light,
            dark,
            amoled,
        }
    }

    pub fn for_choice(choice: AccentChoice) -> Self {
        let (bg, standalone_light, standalone_dark) = choice.resolve_rgbas();
        Self::from_rgba(&bg, &standalone_light, &standalone_dark)
    }

    #[allow(dead_code)]
    pub fn from_current_system() -> Self {
        Self::for_choice(AccentChoice::System)
    }
}

impl CommentaryAccentPalette {
    pub fn from_rgba(standalone_light: &gdk::RGBA, standalone_dark: &gdk::RGBA) -> Self {
        let sl_rgb = Rgb::from_rgba(standalone_light);
        let sd_rgb = Rgb::from_rgba(standalone_dark);

        let light_hex = sl_rgb.to_hex();
        let dark_hex = sd_rgb.to_hex();

        Self {
            light: CommentaryThemeAccent {
                accent_color: light_hex.clone(),
                highlight_bg: sl_rgb.to_rgba_css(0.12),
                highlight_border: light_hex,
            },
            dark: CommentaryThemeAccent {
                accent_color: dark_hex.clone(),
                highlight_bg: sd_rgb.to_rgba_css(0.16),
                highlight_border: dark_hex.clone(),
            },
            amoled: CommentaryThemeAccent {
                accent_color: dark_hex.clone(),
                highlight_bg: sd_rgb.to_rgba_css(0.18),
                highlight_border: dark_hex,
            },
        }
    }

    pub fn for_choice(choice: AccentChoice) -> Self {
        let (_, standalone_light, standalone_dark) = choice.resolve_rgbas();
        Self::from_rgba(&standalone_light, &standalone_dark)
    }

    #[allow(dead_code)]
    pub fn from_current_system() -> Self {
        Self::for_choice(AccentChoice::System)
    }
}

pub fn build_gtk_accent_css(
    choice: AccentChoice,
    desktop_bg: &gdk::RGBA,
    override_colors: Option<(&gdk::RGBA, &gdk::RGBA)>,
) -> String {
    let desktop_rgb = Rgb::from_rgba(desktop_bg);
    let desktop_hex = desktop_rgb.to_hex();
    let desktop_fg = button_fg_for(desktop_rgb);

    let mut css = format!(
        "@define-color spatha_desktop_accent_bg {desktop_hex};\n\
         @define-color spatha_desktop_accent_fg {desktop_fg};\n"
    );

    if choice != AccentChoice::System {
        if let Some((bg, standalone)) = override_colors {
            let bg_rgb = Rgb::from_rgba(bg);
            let bg_hex = bg_rgb.to_hex();
            let bg_fg = button_fg_for(bg_rgb);
            let standalone_hex = Rgb::from_rgba(standalone).to_hex();

            css.push_str(&format!(
                "@define-color accent_bg_color {bg_hex};\n\
                 @define-color accent_fg_color {bg_fg};\n\
                 @define-color accent_color {standalone_hex};\n\
                 :root {{\n\
                   --accent-bg-color: {bg_hex};\n\
                   --accent-fg-color: {bg_fg};\n\
                   --accent-color: {standalone_hex};\n\
                 }}\n"
            ));
        }
    }

    css
}

pub fn apply_gtk_accent_css(choice: AccentChoice, is_dark: bool) {
    thread_local! {
        static ACCENT_CSS_PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    }

    let desktop_bg = adw::StyleManager::default().accent_color_rgba();
    let override_pair = choice.to_adw_accent_color().map(|adw_color| {
        let bg = adw_color.to_rgba();
        let standalone = adw::rgba_to_standalone(&bg, is_dark);
        (bg, standalone)
    });
    let css = build_gtk_accent_css(
        choice,
        &desktop_bg,
        override_pair.as_ref().map(|(bg, st)| (bg, st)),
    );

    ACCENT_CSS_PROVIDER.with(|slot| {
        let mut guard = slot.borrow_mut();
        let provider = guard.get_or_insert_with(|| {
            let p = gtk::CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
                );
            }
            p
        });
        provider.load_from_string(&css);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba_u8(r: u8, g: u8, b: u8) -> gdk::RGBA {
        gdk::RGBA::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
    }

    #[test]
    fn test_palette_derivation_and_bright_button_fg_fallback() {
        let bg = rgba_u8(0x35, 0x84, 0xe4);
        let sl = rgba_u8(0x1c, 0x71, 0xd8);
        let sd = rgba_u8(0x78, 0xae, 0xed);

        let reader = ReaderAccentPalette::from_rgba(&bg, &sl, &sd);
        assert_eq!(reader.light.outline, "#1c71d8");
        assert_eq!(reader.light.highlight_bg, "rgba(53, 132, 228, 0.16)");
        assert_eq!(reader.light.overscroll_bg, "#3584e4");
        assert_eq!(
            reader.light.overscroll_hover,
            Rgb {
                r: 0x35,
                g: 0x84,
                b: 0xe4
            }
            .mix(Rgb { r: 0, g: 0, b: 0 }, 0.09)
            .to_hex()
        );
        assert_eq!(
            reader.light.overscroll_active,
            Rgb {
                r: 0x35,
                g: 0x84,
                b: 0xe4
            }
            .mix(Rgb { r: 0, g: 0, b: 0 }, 0.18)
            .to_hex()
        );
        assert_eq!(reader.light.overscroll_fg, "#ffffff");
        assert_eq!(
            reader.light.overscroll_shadow,
            "0 4px 16px rgba(53, 132, 228, 0.30)"
        );

        assert_eq!(reader.dark.outline, "#78aeed");
        assert_eq!(reader.dark.highlight_bg, "rgba(53, 132, 228, 0.28)");
        assert_eq!(
            reader.dark.overscroll_shadow,
            "0 4px 18px rgba(0, 0, 0, 0.45)"
        );
        assert_eq!(reader.amoled.outline, "#78aeed");
        assert_eq!(reader.amoled.highlight_bg, "rgba(53, 132, 228, 0.26)");
        assert_eq!(
            reader.amoled.overscroll_shadow,
            "0 4px 18px rgba(53, 132, 228, 0.30)"
        );

        let commentary = CommentaryAccentPalette::from_rgba(&sl, &sd);
        assert_eq!(commentary.light.accent_color, "#1c71d8");
        assert_eq!(commentary.light.highlight_bg, "rgba(28, 113, 216, 0.12)");
        assert_eq!(commentary.light.highlight_border, "#1c71d8");
        assert_eq!(commentary.dark.accent_color, "#78aeed");
        assert_eq!(commentary.dark.highlight_bg, "rgba(120, 174, 237, 0.16)");
        assert_eq!(commentary.dark.highlight_border, "#78aeed");
        assert_eq!(commentary.amoled.accent_color, "#78aeed");
        assert_eq!(commentary.amoled.highlight_bg, "rgba(120, 174, 237, 0.18)");
        assert_eq!(commentary.amoled.highlight_border, "#78aeed");

        // Ultra-bright custom color (#ffff80) should select dark foreground text
        let bright_bg = rgba_u8(0xff, 0xff, 0x80);
        let bright_reader = ReaderAccentPalette::from_rgba(&bright_bg, &sl, &sd);
        assert_eq!(bright_reader.light.overscroll_fg, "#1a1a1a");
        assert_eq!(bright_reader.dark.overscroll_fg, "#1a1a1a");
        assert_eq!(bright_reader.amoled.overscroll_fg, "#1a1a1a");
    }

    #[test]
    fn test_all_libadwaita_accent_presets_produce_valid_palettes() {
        crate::ui::run_gtk_test(|| {
            let presets = [
                adw::AccentColor::Blue,
                adw::AccentColor::Teal,
                adw::AccentColor::Green,
                adw::AccentColor::Yellow,
                adw::AccentColor::Orange,
                adw::AccentColor::Red,
                adw::AccentColor::Pink,
                adw::AccentColor::Purple,
                adw::AccentColor::Slate,
            ];

            let is_hex = |s: &str| {
                s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
            };

            for preset in presets {
                let bg = preset.to_rgba();
                let sl = adw::rgba_to_standalone(&bg, false);
                let sd = adw::rgba_to_standalone(&bg, true);

                let reader = ReaderAccentPalette::from_rgba(&bg, &sl, &sd);
                let commentary = CommentaryAccentPalette::from_rgba(&sl, &sd);

                for theme in [&reader.light, &reader.dark, &reader.amoled] {
                    assert!(is_hex(&theme.outline));
                    assert!(theme.highlight_bg.starts_with("rgba("));
                    assert!(is_hex(&theme.overscroll_bg));
                    assert!(is_hex(&theme.overscroll_hover));
                    assert!(is_hex(&theme.overscroll_active));
                    assert_eq!(theme.overscroll_fg, "#ffffff");
                    assert!(theme.overscroll_shadow.contains("rgba("));
                }

                for theme in [&commentary.light, &commentary.dark, &commentary.amoled] {
                    assert!(is_hex(&theme.accent_color));
                    assert!(theme.highlight_bg.starts_with("rgba("));
                    assert!(is_hex(&theme.highlight_border));
                }

                assert!(
                    Rgb::from_rgba(&sl).relative_luminance()
                        < Rgb::from_rgba(&sd).relative_luminance(),
                    "standalone light should have lower luminance than standalone dark for {:?}",
                    preset
                );
            }
        });
    }

    #[test]
    fn test_accent_choice_roundtrip_and_order() {
        assert_eq!(ALL_ACCENT_CHOICES.len(), 10);
        assert_eq!(ALL_ACCENT_CHOICES[0], AccentChoice::System);

        for &choice in ALL_ACCENT_CHOICES {
            assert_eq!(AccentChoice::from_str(choice.as_str()), choice);
            assert_eq!(
                AccentChoice::from_str(&choice.as_str().to_ascii_uppercase()),
                choice
            );
        }

        assert_eq!(AccentChoice::from_str("unknown"), AccentChoice::System);
        assert_eq!(AccentChoice::from_str(""), AccentChoice::System);
    }

    #[test]
    fn test_build_gtk_accent_css_system_vs_override() {
        let desktop = rgba_u8(0x35, 0x84, 0xe4);
        let purple_bg = rgba_u8(0x91, 0x41, 0xac);
        let purple_standalone = rgba_u8(0xd0, 0x90, 0xe6);

        let sys_css = build_gtk_accent_css(
            AccentChoice::System,
            &desktop,
            Some((&purple_bg, &purple_standalone)),
        );
        assert!(sys_css.contains("@define-color spatha_desktop_accent_bg #3584e4;"));
        assert!(sys_css.contains("@define-color spatha_desktop_accent_fg #ffffff;"));
        assert!(!sys_css.contains("@define-color accent_bg_color"));
        assert!(!sys_css.contains("--accent-bg-color"));

        let purple_css = build_gtk_accent_css(
            AccentChoice::Purple,
            &desktop,
            Some((&purple_bg, &purple_standalone)),
        );
        assert!(purple_css.contains("@define-color spatha_desktop_accent_bg #3584e4;"));
        assert!(purple_css.contains("@define-color spatha_desktop_accent_fg #ffffff;"));
        assert!(purple_css.contains("@define-color accent_bg_color #9141ac;"));
        assert!(purple_css.contains("@define-color accent_fg_color #ffffff;"));
        assert!(purple_css.contains("@define-color accent_color #d090e6;"));
        assert!(purple_css.contains("--accent-bg-color: #9141ac;"));
        assert!(purple_css.contains("--accent-fg-color: #ffffff;"));
        assert!(purple_css.contains("--accent-color: #d090e6;"));
    }

    #[test]
    fn test_palettes_for_all_accent_choices() {
        crate::ui::run_gtk_test(|| {
            let is_hex = |s: &str| {
                s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
            };

            for &choice in ALL_ACCENT_CHOICES {
                let reader = ReaderAccentPalette::for_choice(choice);
                let commentary = CommentaryAccentPalette::for_choice(choice);

                for theme in [&reader.light, &reader.dark, &reader.amoled] {
                    assert!(is_hex(&theme.outline));
                    assert!(is_hex(&theme.overscroll_bg));
                    assert!(theme.highlight_bg.starts_with("rgba("));
                }
                for theme in [&commentary.light, &commentary.dark, &commentary.amoled] {
                    assert!(is_hex(&theme.accent_color));
                    assert!(is_hex(&theme.highlight_border));
                    assert!(theme.highlight_bg.starts_with("rgba("));
                }
            }
        });
    }

    #[test]
    fn test_style_css_checked_ring_specificity_beats_base_swatch_rule() {
        let css = include_str!("../../data/resources/style.css");
        for &choice in ALL_ACCENT_CHOICES {
            let selector = format!(
                "button.toggle.accent-swatch-btn.{}:checked",
                choice.css_class()
            );
            assert!(
                css.contains(&selector),
                "style.css must qualify checked ring selector for specificity: {}",
                selector
            );
        }
    }
}
