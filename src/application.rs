use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use tracing::info;

use crate::config;
use crate::window::SpathaWindow;

/// Styles for the blurred reader dock and dropdown popovers, or `None` when this GTK has no
/// `backdrop-filter` (those surfaces then keep their opaque backgrounds).
pub(crate) fn backdrop_blur_provider() -> Option<gtk::CssProvider> {
    let supported = std::rc::Rc::new(std::cell::Cell::new(true));
    let provider = gtk::CssProvider::new();
    let supported_err = supported.clone();
    provider.connect_parsing_error(move |_, _, _| supported_err.set(false));
    provider.load_from_resource("/io/github/noremacam/Spatha/backdrop-blur.css");
    supported.get().then_some(provider)
}

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct SpathaApplication {
        pub restart_requested: std::cell::Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaApplication {
        const NAME: &'static str = "SpathaApplication";
        type Type = super::SpathaApplication;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for SpathaApplication {}

    impl ApplicationImpl for SpathaApplication {
        fn activate(&self) {
            let app = self.obj();
            let (window, is_new) = if let Some(window) = app.active_window() {
                (window, false)
            } else {
                let window = SpathaWindow::new(&*app);
                (window.upcast(), true)
            };
            window.present();
            if is_new {
                if let Ok(spatha_win) = window.downcast::<SpathaWindow>() {
                    spatha_win.maybe_show_startup_verse_of_the_day();
                }
            }
        }

        fn startup(&self) {
            self.parent_startup();
            let app = self.obj();
            app.setup_gactions();
            app.setup_accels();

            let provider = gtk::CssProvider::new();
            provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_USER,
                );
                if let Some(blur) = backdrop_blur_provider() {
                    gtk::style_context_add_provider_for_display(
                        &display,
                        &blur,
                        gtk::STYLE_PROVIDER_PRIORITY_USER,
                    );
                }
                let theme = gtk::IconTheme::for_display(&display);
                theme.add_resource_path("/io/github/noremacam/Spatha/icons");
                for candidate in &[
                    "/app/share/icons",
                    "data/icons",
                ] {
                    let p = std::path::Path::new(candidate);
                    if p.exists() {
                        theme.add_search_path(p);
                        break;
                    }
                }
            }
            gtk::Window::set_default_icon_name(config::APP_ID);

            info!("SpathaApplication started: {}", config::APP_ID);
        }
    }

    impl GtkApplicationImpl for SpathaApplication {}
    impl AdwApplicationImpl for SpathaApplication {}
}

glib::wrapper! {
    pub struct SpathaApplication(ObjectSubclass<imp::SpathaApplication>)
        @extends gio::Application, gtk::Application, adw::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl Default for SpathaApplication {
    fn default() -> Self {
        Self::new()
    }
}

impl SpathaApplication {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("application-id", config::APP_ID)
            .property("flags", gio::ApplicationFlags::FLAGS_NONE)
            .build()
    }

    /// Quits; `main` then starts the application again.
    pub fn restart(&self) {
        self.imp().restart_requested.set(true);
        gio::Settings::sync();
        self.quit();
    }

    pub fn restart_requested(&self) -> bool {
        self.imp().restart_requested.get()
    }

    fn setup_gactions(&self) {
        // Quit action
        let quit_action = gio::ActionEntry::builder("quit")
            .activate(|app: &Self, _, _| {
                app.quit();
            })
            .build();

        // About action
        let about_action = gio::ActionEntry::builder("about")
            .activate(|app: &Self, _, _| {
                app.show_about_dialog();
            })
            .build();

        // Shortcuts action
        let shortcuts_action = gio::ActionEntry::builder("shortcuts")
            .activate(|app: &Self, _, _| {
                app.show_shortcuts_window();
            })
            .build();

        // Search action
        let search_action = gio::ActionEntry::builder("search")
            .activate(|app: &Self, _, _| {
                if let Some(win) = app.active_window().and_then(|w| w.downcast::<SpathaWindow>().ok()) {
                    win.open_search_dialog();
                }
            })
            .build();

        // Jump to passage action
        let jump_action = gio::ActionEntry::builder("jump")
            .activate(|app: &Self, _, _| {
                if let Some(win) = app.active_window().and_then(|w| w.downcast::<SpathaWindow>().ok()) {
                    win.open_passage_picker();
                }
            })
            .build();

        // Toggle Sidebar action
        let toggle_sidebar_action = gio::ActionEntry::builder("toggle-sidebar")
            .activate(|app: &Self, _, _| {
                if let Some(win) = app.active_window().and_then(|w| w.downcast::<SpathaWindow>().ok()) {
                    win.toggle_sidebar();
                }
            })
            .build();

        // Toggle Study Inspector action
        let toggle_study_action = gio::ActionEntry::builder("toggle-study")
            .activate(|app: &Self, _, _| {
                if let Some(win) = app.active_window().and_then(|w| w.downcast::<SpathaWindow>().ok()) {
                    win.toggle_study_panel();
                }
            })
            .build();

        // Toggle Commentary Sidebar action
        let toggle_commentary_action = gio::ActionEntry::builder("toggle-commentary")
            .activate(|app: &Self, _, _| {
                if let Some(win) = app.active_window().and_then(|w| w.downcast::<SpathaWindow>().ok()) {
                    win.toggle_commentary_sidebar();
                }
            })
            .build();

        // Previous Chapter action
        let prev_chapter_action = gio::ActionEntry::builder("prev-chapter")
            .activate(|app: &Self, _, _| {
                if let Some(win) = app.active_window().and_then(|w| w.downcast::<SpathaWindow>().ok()) {
                    win.step_chapter(-1);
                }
            })
            .build();

        // Next Chapter action
        let next_chapter_action = gio::ActionEntry::builder("next-chapter")
            .activate(|app: &Self, _, _| {
                if let Some(win) = app.active_window().and_then(|w| w.downcast::<SpathaWindow>().ok()) {
                    win.step_chapter(1);
                }
            })
            .build();

        self.add_action_entries([
            quit_action,
            about_action,
            shortcuts_action,
            search_action,
            jump_action,
            toggle_sidebar_action,
            toggle_study_action,
            toggle_commentary_action,
            prev_chapter_action,
            next_chapter_action,
        ]);
    }

    fn setup_accels(&self) {
        self.set_accels_for_action("app.quit", &["<Control>q"]);
        self.set_accels_for_action("app.shortcuts", &["<Control>question"]);
        self.set_accels_for_action("app.search", &["<Control>f"]);
        self.set_accels_for_action("app.jump", &["<Control>j"]);
        self.set_accels_for_action("app.toggle-sidebar", &["F9"]);
        self.set_accels_for_action("app.toggle-commentary", &["<Control><Shift>c", "<Control><Shift>C"]);
        self.set_accels_for_action("app.toggle-study", &["<Control><Shift>i", "<Control><Shift>I", "F8"]);
        self.set_accels_for_action("app.prev-chapter", &["<Alt>Left"]);
        self.set_accels_for_action("app.next-chapter", &["<Alt>Right"]);
        self.set_accels_for_action("win.history-back", &["<Control>bracketleft", "Back"]);
        self.set_accels_for_action("win.history-forward", &["<Control>bracketright", "Forward"]);
        self.set_accels_for_action("win.add-bookmark", &["<Control>d"]);
        self.set_accels_for_action("win.manage-modules", &["<Control>m"]);
        self.set_accels_for_action("win.preferences", &["<Control>comma"]);
        self.set_accels_for_action("win.zoom-in", &["<Control>plus", "<Control>equal", "<Control>KP_Add"]);
        self.set_accels_for_action("win.zoom-out", &["<Control>minus", "<Control>underscore", "<Control>KP_Subtract"]);
    }

    fn show_shortcuts_window(&self) {
        let builder = gtk::Builder::from_resource("/io/github/noremacam/Spatha/ui/shortcuts.ui");
        if let Some(shortcuts_window) = builder.object::<gtk::ShortcutsWindow>("shortcuts_window") {
            crate::i18n::localize_widget_tree(&shortcuts_window);
            if let Some(win) = self.active_window() {
                shortcuts_window.set_transient_for(Some(&win));
            }
            shortcuts_window.present();
        }
    }

    pub fn atkinson_hyperlegible_license_text() -> String {
        gio::resources_lookup_data(
            "/io/github/noremacam/Spatha/fonts/AtkinsonHyperlegible/OFL.txt",
            gio::ResourceLookupFlags::NONE,
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok())
        .unwrap_or_else(|| {
            include_str!("../data/resources/fonts/AtkinsonHyperlegible/OFL.txt").to_string()
        })
    }

    pub fn open_dyslexic_license_text() -> String {
        gio::resources_lookup_data(
            "/io/github/noremacam/Spatha/fonts/OpenDyslexic-OFL.txt",
            gio::ResourceLookupFlags::NONE,
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok())
        .unwrap_or_else(|| {
            include_str!("../data/resources/fonts/OpenDyslexic-OFL.txt").to_string()
        })
    }

    pub fn create_about_dialog() -> adw::AboutDialog {
        if let Some(display) = gtk::gdk::Display::default() {
            let theme = gtk::IconTheme::for_display(&display);
            theme.add_resource_path("/io/github/noremacam/Spatha/icons");
            for candidate in &[
                "/app/share/icons",
                "data/icons",
            ] {
                let p = std::path::Path::new(candidate);
                if p.exists() {
                    theme.add_search_path(p);
                    break;
                }
            }
        }

        let about = adw::AboutDialog::builder()
            .application_name(crate::i18n::tr("Spatha Bible"))
            .application_icon(config::APP_ID)
            .developer_name("Cameron VanNatta")
            .version(config::VERSION)
            .comments(crate::i18n::tr("Spatha Bible is an open-source Bible study application designed for GNOME with modern Libadwaita ergonomics. It features multi-translation scripture reading with side-by-side split views, personal study notes and color-coded bookmarks, fast passage search, and customizable fonts with light, dark, and AMOLED themes."))
            .website("https://github.com/Noremacam/Spatha-Bible")
            .issue_url("https://github.com/Noremacam/Spatha-Bible/issues")
            .license_type(gtk::License::Gpl20)
            .copyright("© 2026 Cameron VanNatta\n© CrossWire Bible Society")
            .build();

        let ofl_text = Self::atkinson_hyperlegible_license_text();
        let escaped_ofl = glib::markup_escape_text(&ofl_text);
        about.add_legal_section(
            &crate::i18n::tr("Atkinson Hyperlegible Font"),
            Some("Copyright (c) 2020-2024, Braille Institute of America, Inc., with Reserved Font Name Atkinson Hyperlegible."),
            gtk::License::Custom,
            Some(escaped_ofl.as_str()),
        );

        let opendyslexic_ofl = Self::open_dyslexic_license_text();
        let escaped_opendyslexic = glib::markup_escape_text(&opendyslexic_ofl);
        about.add_legal_section(
            &crate::i18n::tr("OpenDyslexic Font"),
            Some("Copyright (c) 2012-2019, Abbie Gonzalez (https://abbiecod.es), with Reserved Font Name OpenDyslexic."),
            gtk::License::Custom,
            Some(escaped_opendyslexic.as_str()),
        );

        about.add_legal_section(
            &crate::i18n::tr("Verse of the Day Dataset"),
            Some(&crate::i18n::tr("Verse of the Day dataset adapted from AO Lab (MIT License).")),
            gtk::License::MitX11,
            None,
        );

        about
    }

    fn show_about_dialog(&self) {
        let window = self.active_window();
        let about = Self::create_about_dialog();

        if let Some(win) = window {
            about.present(Some(&win));
        } else {
            about.present(gtk::Window::NONE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_about_dialog_metadata() {
        crate::ui::run_gtk_test(|| {
            let about = SpathaApplication::create_about_dialog();
            assert_eq!(about.developer_name().as_str(), "Cameron VanNatta");
            let comments = about.comments();
            assert!(comments.contains("Spatha Bible"));
            assert!(comments.contains("features"));
            assert!(!comments.contains("Xiphos"));
            assert!(!comments.contains("The Spatha Developers"));
            assert!(!comments.to_lowercase().contains("lexicon"));
            assert!(!comments.to_lowercase().contains("concordance"));
            assert!(!comments.to_lowercase().contains("commentar"));
            assert_eq!(about.website().as_str(), "https://github.com/Noremacam/Spatha-Bible");
            assert_eq!(
                about.issue_url().as_str(),
                "https://github.com/Noremacam/Spatha-Bible/issues"
            );
            assert_eq!(about.application_icon().as_str(), config::APP_ID);
            assert_eq!(about.license_type(), gtk::License::Gpl20);

            let copyright = about.copyright();
            assert!(copyright.contains("Cameron VanNatta"));
            assert!(!copyright.contains("Xiphos"));
            assert!(!copyright.contains("The Spatha Developers"));

            let ofl = SpathaApplication::atkinson_hyperlegible_license_text();
            assert!(ofl.contains("Copyright (c) 2020-2024, Braille Institute of America, Inc."));
            assert!(ofl.contains("SIL OPEN FONT LICENSE Version 1.1"));

            let od_ofl = SpathaApplication::open_dyslexic_license_text();
            assert!(od_ofl.contains("Abbie Gonzalez"));
            assert!(od_ofl.contains("SIL OPEN FONT LICENSE Version 1.1"));
        });
    }

    #[test]
    fn test_css_providers_parse_cleanly() {
        crate::ui::run_gtk_test(|| {
            let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let provider = gtk::CssProvider::new();
            let errors_cb = errors.clone();
            provider.connect_parsing_error(move |_, section, err| {
                errors_cb.borrow_mut().push(format!("{section}: {err}"));
            });
            provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
            assert!(
                errors.borrow().is_empty(),
                "style.css parsing errors: {:?}",
                *errors.borrow()
            );

            let has_backdrop_filter = gtk::major_version() > 4
                || (gtk::major_version() == 4 && gtk::minor_version() >= 22);
            if has_backdrop_filter {
                assert!(
                    backdrop_blur_provider().is_some(),
                    "backdrop-blur.css should parse cleanly on GTK 4.22+"
                );
            }
        });
    }

    #[test]
    fn test_about_dialog_icon_resolves_to_svg() {
        crate::ui::run_gtk_test(|| {
            let _about = SpathaApplication::create_about_dialog();
            let display = gtk::gdk::Display::default().expect("display");
            let theme = gtk::IconTheme::for_display(&display);
            // The About dialog draws its icon at 128px; check 1x and 2x (HiDPI).
            for scale in [1, 2] {
                let icon = theme.lookup_icon(
                    config::APP_ID,
                    &[],
                    128,
                    scale,
                    gtk::TextDirection::None,
                    gtk::IconLookupFlags::empty(),
                );
                // Either the bundled GResource copy or the installed hicolor
                // copy is fine; both are the scalable app icon. A PNG or a
                // missing-icon fallback means a stale or broken icon setup.
                let uri = icon.file().expect("icon file").uri();
                assert!(
                    uri.ends_with("/scalable/apps/io.github.noremacam.Spatha.svg"),
                    "unexpected icon at scale {scale}: {uri}"
                );
            }
        });
    }
}
