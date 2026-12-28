//! Right-hand Commentary Sidebar Widget.
//!
//! Renders full-chapter SWORD commentary using an embedded WebKit6 view matching
//! `SpathaReaderView` themes/fonts, or displays a centered empty state with a
//! direct button to open the Module Manager's Commentary Download tab.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use webkit6::prelude::*;

use crate::backend::{CommentaryEntry, ModuleInfo};
use crate::ui::reader::{ReaderColorScheme, SpathaReaderView};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsCommentaryEntry {
    start_verse: u32,
    end_verse: u32,
    badge: String,
    html: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingChapterRender {
    book: String,
    chapter: u32,
    module_name: String,
    entries: Vec<CommentaryEntry>,
    language: String,
    selected_verse: u32,
    empty_message_override: Option<String>,
}

mod imp {
    use super::*;

    #[derive(Debug)]
    pub struct SpathaCommentaryPanel {
        pub title_label: gtk::Label,
        pub stack: gtk::Stack,
        pub empty_label: gtk::Label,
        pub download_button: gtk::Button,
        pub selector_button: gtk::MenuButton,
        pub selector_label: gtk::Label,
        pub selector_list: gtk::ListBox,
        pub selector_popover: gtk::Popover,
        pub popover_download_button: gtk::Button,
        pub font_box: gtk::Box,
        pub font_menu_button: gtk::MenuButton,
        pub font_picker_items: RefCell<Vec<(&'static str, gtk::Image)>>,
        pub font_decrease_button: gtk::Button,
        pub font_increase_button: gtk::Button,
        pub web_view: webkit6::WebView,

        pub module_descriptions: RefCell<HashMap<String, String>>,
        pub current_color_scheme: Cell<ReaderColorScheme>,
        pub font_scale: Cell<f64>,
        pub current_font_family: RefCell<String>,
        pub use_desktop_accent: Cell<bool>,
        pub accent_choice: Cell<crate::ui::accent::AccentChoice>,
        pub template_loaded: Cell<bool>,
        pub web_view_initialized: Cell<bool>,
        pub(super) pending_render: RefCell<Option<PendingChapterRender>>,
        pub last_scrolled_verse: Cell<u32>,
        pub current_book: RefCell<String>,
        pub current_chapter: Cell<u32>,
    }

    impl Default for SpathaCommentaryPanel {
        fn default() -> Self {
            let title_label = gtk::Label::builder()
                .label(crate::i18n::tr("Commentary"))
                .halign(gtk::Align::Start)
                .valign(gtk::Align::Center)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            title_label.add_css_class("heading");

            let stack = gtk::Stack::builder()
                .hexpand(true)
                .vexpand(true)
                .transition_type(gtk::StackTransitionType::Crossfade)
                .build();

            let empty_label = gtk::Label::builder()
                .label(crate::i18n::tr("No commentaries are installed."))
                .wrap(true)
                .justify(gtk::Justification::Center)
                .build();
            empty_label.add_css_class("dim-label");

            let download_button = gtk::Button::builder()
                .label(crate::i18n::tr("Download Commentaries"))
                .halign(gtk::Align::Center)
                .build();
            download_button.add_css_class("suggested-action");
            download_button.add_css_class("pill");

            let selector_label = gtk::Label::builder()
                .label(crate::i18n::tr("Commentary"))
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();

            let selector_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .hexpand(true)
                .build();
            let selector_arrow = gtk::Image::from_icon_name("pan-down-symbolic");
            selector_arrow.set_halign(gtk::Align::End);
            selector_box.append(&selector_label);
            selector_box.append(&selector_arrow);

            let selector_list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .build();
            selector_list.add_css_class("navigation-sidebar");

            let popover_scroll = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .propagate_natural_width(true)
                .max_content_height(280)
                .min_content_width(300)
                .max_content_width(420)
                .child(&selector_list)
                .build();

            let popover_download_button = gtk::Button::builder()
                .has_frame(false)
                .build();
            let dl_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_top(4)
                .margin_bottom(4)
                .margin_start(8)
                .margin_end(8)
                .build();
            dl_box.append(&gtk::Image::from_icon_name("folder-download-symbolic"));
            dl_box.append(&gtk::Label::new(Some(&crate::i18n::tr(
                "Download Additional Commentaries…",
            ))));
            popover_download_button.set_child(Some(&dl_box));

            let popover_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .margin_top(6)
                .margin_bottom(6)
                .margin_start(6)
                .margin_end(6)
                .build();
            popover_box.append(&popover_scroll);
            popover_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            popover_box.append(&popover_download_button);

            let selector_popover = gtk::Popover::builder()
                .child(&popover_box)
                .build();

            let selector_button = gtk::MenuButton::builder()
                .child(&selector_box)
                .popover(&selector_popover)
                .hexpand(true)
                .tooltip_text(crate::i18n::tr("Select Commentary"))
                .build();

            let font_menu_button = gtk::MenuButton::builder()
                .child(&crate::ui::build_font_menu_button_content())
                .tooltip_text(crate::i18n::tr("Font"))
                .build();
            font_menu_button.add_css_class("spatha-font-menu-btn");
            font_menu_button
                .update_property(&[gtk::accessible::Property::Label(&crate::i18n::tr("Font"))]);

            let font_sep = gtk::Separator::builder()
                .orientation(gtk::Orientation::Vertical)
                .valign(gtk::Align::Center)
                .build();
            font_sep.add_css_class("spatha-control-group-sep");

            let font_decrease_button = gtk::Button::builder()
                .label("A−")
                .tooltip_text(crate::i18n::tr("Decrease Commentary Font Size"))
                .build();
            font_decrease_button.add_css_class("flat");
            font_decrease_button.add_css_class("font-size-btn");

            let font_increase_button = gtk::Button::builder()
                .label("A+")
                .tooltip_text(crate::i18n::tr("Increase Commentary Font Size"))
                .build();
            font_increase_button.add_css_class("flat");
            font_increase_button.add_css_class("font-size-btn");
            font_increase_button.add_css_class("font-increase-btn");

            let font_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            font_box.add_css_class("spatha-control-group");
            font_box.set_valign(gtk::Align::Center);
            font_box.set_visible(false);
            font_box.append(&font_menu_button);
            font_box.append(&font_sep);
            font_box.append(&font_decrease_button);
            font_box.append(&font_increase_button);

            let web_view = webkit6::WebView::new();
            web_view.set_hexpand(true);
            web_view.set_vexpand(true);

            Self {
                title_label,
                stack,
                empty_label,
                download_button,
                selector_button,
                selector_label,
                selector_list,
                selector_popover,
                popover_download_button,
                font_box,
                font_menu_button,
                font_picker_items: RefCell::new(Vec::new()),
                font_decrease_button,
                font_increase_button,
                web_view,
                module_descriptions: RefCell::new(HashMap::new()),
                current_color_scheme: Cell::new(ReaderColorScheme::System),
                font_scale: Cell::new(1.0),
                current_font_family: RefCell::new("system".to_string()),
                use_desktop_accent: Cell::new(true),
                accent_choice: Cell::new(crate::ui::accent::AccentChoice::System),
                template_loaded: Cell::new(false),
                web_view_initialized: Cell::new(false),
                pending_render: RefCell::new(None),
                last_scrolled_verse: Cell::new(1),
                current_book: RefCell::new(String::new()),
                current_chapter: Cell::new(0),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaCommentaryPanel {
        const NAME: &'static str = "SpathaCommentaryPanel";
        type Type = super::SpathaCommentaryPanel;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for SpathaCommentaryPanel {
        fn signals() -> &'static [glib::subclass::Signal] {
            use once_cell::sync::Lazy;
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![
                    glib::subclass::Signal::builder("open-commentary-downloads").build(),
                    glib::subclass::Signal::builder("font-size-step-requested")
                        .param_types([i32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("font-family-selected")
                        .param_types([String::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("commentary-selected")
                        .param_types([String::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("verse-reference-activated")
                        .param_types([String::static_type(), u32::static_type(), u32::static_type()])
                        .build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_ui();
        }
    }

    impl WidgetImpl for SpathaCommentaryPanel {}
    impl BoxImpl for SpathaCommentaryPanel {}
}

glib::wrapper! {
    pub struct SpathaCommentaryPanel(ObjectSubclass<imp::SpathaCommentaryPanel>)
        @extends gtk::Widget, gtk::Box,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Default for SpathaCommentaryPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl SpathaCommentaryPanel {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("orientation", gtk::Orientation::Vertical)
            .build()
    }

    fn setup_ui(&self) {
        let imp = self.imp();
        let top_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(10)
            .margin_bottom(4)
            .margin_start(12)
            .margin_end(12)
            .build();
        top_bar.append(&imp.title_label);
        top_bar.append(&imp.font_box);
        self.append(&top_bar);
        self.append(&imp.stack);

        // Empty State Page (centered text + direct Module Manager button)
        let empty_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .hexpand(true)
            .margin_start(24)
            .margin_end(24)
            .build();
        empty_box.append(&imp.empty_label);
        empty_box.append(&imp.download_button);
        imp.stack.add_named(&empty_box, Some("empty"));

        let panel_weak = self.downgrade();
        imp.download_button.connect_clicked(move |_| {
            if let Some(panel) = panel_weak.upgrade() {
                panel.emit_by_name::<()>("open-commentary-downloads", &[]);
            }
        });

        let panel_weak = self.downgrade();
        imp.popover_download_button.connect_clicked(move |_| {
            if let Some(panel) = panel_weak.upgrade() {
                panel.imp().selector_popover.popdown();
                panel.emit_by_name::<()>("open-commentary-downloads", &[]);
            }
        });

        // Content Page (selector header + commentary WebView)
        let content_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();

        let selector_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .margin_top(4)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        selector_row.append(&imp.selector_button);

        // Commentary has its own text size & font family, independent of the Bible readers.
        let font_popover = gtk::Popover::new();
        let cur_font = imp.current_font_family.borrow().clone();
        let panel_weak = self.downgrade();
        let (font_list, font_items) =
            crate::ui::build_font_picker_list(&cur_font, &font_popover, move |key| {
                if let Some(panel) = panel_weak.upgrade() {
                    panel.emit_by_name::<()>("font-family-selected", &[&key]);
                }
            });
        font_popover.set_child(Some(&font_list));
        imp.font_menu_button.set_popover(Some(&font_popover));
        *imp.font_picker_items.borrow_mut() = font_items;

        let panel_weak = self.downgrade();
        imp.font_decrease_button.connect_clicked(move |_| {
            if let Some(panel) = panel_weak.upgrade() {
                panel.emit_by_name::<()>("font-size-step-requested", &[&-1i32]);
            }
        });
        let panel_weak = self.downgrade();
        imp.font_increase_button.connect_clicked(move |_| {
            if let Some(panel) = panel_weak.upgrade() {
                panel.emit_by_name::<()>("font-size-step-requested", &[&1i32]);
            }
        });

        content_box.append(&selector_row);
        content_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content_box.append(&imp.web_view);
        imp.stack.add_named(&content_box, Some("content"));
        imp.stack.set_visible_child_name("empty");

        // Security hardening on commentary WebView
        if let Some(settings) = WebViewExt::settings(&imp.web_view) {
            settings.set_allow_file_access_from_file_urls(false);
            settings.set_allow_universal_access_from_file_urls(false);
        }

        if let Some(ucm) = imp.web_view.user_content_manager() {
            ucm.register_script_message_handler("scriptureRefClick", None);
            let panel_ref = self.downgrade();
            ucm.connect_script_message_received(Some("scriptureRefClick"), move |_, js_val| {
                if let Some(panel) = panel_ref.upgrade() {
                    let raw_ref = js_val.to_str();
                    panel.handle_scripture_ref_click(&raw_ref);
                }
            });
        }

        let panel_weak = self.downgrade();
        imp.web_view.connect_load_changed(move |_, event| {
            if event == webkit6::LoadEvent::Finished {
                if let Some(panel) = panel_weak.upgrade() {
                    let imp = panel.imp();
                    imp.template_loaded.set(true);
                    panel.apply_current_theme();
                    panel.apply_current_accent();
                    panel.set_font_scale(imp.font_scale.get());
                    let fam = imp.current_font_family.borrow().clone();
                    panel.set_font_family(&fam);
                    panel.flush_pending_render();
                }
            }
        });

        let style_mgr = adw::StyleManager::default();
        let panel_dark = self.downgrade();
        style_mgr.connect_dark_notify(move |_| {
            if let Some(panel) = panel_dark.upgrade() {
                panel.apply_current_theme();
            }
        });

        let panel_accent = self.downgrade();
        style_mgr.connect_accent_color_rgba_notify(move |_| {
            if let Some(panel) = panel_accent.upgrade() {
                if panel.imp().use_desktop_accent.get()
                    && panel.imp().accent_choice.get() == crate::ui::accent::AccentChoice::System
                {
                    panel.apply_current_accent();
                }
            }
        });
    }

    fn ensure_template_loaded(&self) {
        let imp = self.imp();
        if imp.web_view_initialized.get() {
            return;
        }
        imp.web_view_initialized.set(true);

        if let Ok(bytes) = gio::resources_lookup_data(
            "/io/github/noremacam/Spatha/reader/commentary_template.html",
            gio::ResourceLookupFlags::NONE,
        ) {
            let initial_class = if adw::StyleManager::default().is_dark() {
                "theme-dark"
            } else {
                "theme-light"
            };
            let raw_html = String::from_utf8_lossy(&bytes);
            let localized_html = crate::i18n::localize_html_template(&raw_html);
            let html_with_theme = localized_html
                .replace("class=\"theme-light\"", &format!("class=\"{}\"", initial_class));
            let html_with_opendyslexic =
                if let Some(od_css) = crate::ui::extract_opendyslexic_font_face_css() {
                    html_with_theme.replace("<style>", &format!("<style>\n{}\n", od_css))
                } else {
                    html_with_theme
                };
            let html_str = SpathaReaderView::resolve_font_assets_in_html(&html_with_opendyslexic);
            imp.web_view.load_html(&html_str, Some("sword://commentary/"));
        }
    }

    pub(crate) fn resolved_module_subtitle(&self, module_name: &str) -> String {
        self.imp()
            .module_descriptions
            .borrow()
            .get(module_name)
            .filter(|desc| !desc.is_empty())
            .cloned()
            .unwrap_or_else(|| module_name.to_string())
    }

    /// Updates the list of installed commentaries and switches between `"empty"` and `"content"`.
    pub fn set_installed_commentaries(&self, modules: &[ModuleInfo], active: Option<&str>) {
        let imp = self.imp();
        while let Some(child) = imp.selector_list.first_child() {
            imp.selector_list.remove(&child);
        }

        {
            let mut descriptions = imp.module_descriptions.borrow_mut();
            descriptions.clear();
            for m in modules {
                let desc = m.description.trim();
                if !desc.is_empty() {
                    descriptions.insert(m.name.clone(), desc.to_string());
                }
            }
        }

        if modules.is_empty() {
            imp.selector_label.set_label(&crate::i18n::tr("Commentary"));
            imp.selector_button
                .set_tooltip_text(Some(&crate::i18n::tr("Select Commentary")));
            imp.font_box.set_visible(false);
            imp.current_book.borrow_mut().clear();
            imp.current_chapter.set(0);
            imp.stack.set_visible_child_name("empty");
            return;
        }

        let active_mod = active
            .and_then(|name| modules.iter().find(|m| m.name == name))
            .unwrap_or(&modules[0]);
        let active_name = active_mod.name.as_str();
        imp.selector_label.set_label(active_name);
        let trimmed_desc = active_mod.description.trim();
        let tooltip = if !trimmed_desc.is_empty() && trimmed_desc != active_name {
            format!("{} — {}", active_name, trimmed_desc)
        } else {
            active_name.to_string()
        };
        imp.selector_button.set_tooltip_text(Some(&tooltip));
        imp.font_box.set_visible(true);

        for m in modules {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&m.name))
                .subtitle(glib::markup_escape_text(&m.description))
                .activatable(true)
                .build();

            if m.is_locked {
                let lock_icon = gtk::Image::from_icon_name("changes-prevent-symbolic");
                lock_icon.set_pixel_size(14);
                lock_icon.add_css_class("module-lock-icon");
                lock_icon.add_css_class("locked");
                lock_icon.set_tooltip_text(Some(&crate::i18n::tr(
                    "Locked — open Module Manager to unlock",
                )));
                row.add_suffix(&lock_icon);
            }

            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.add_css_class("accent");
            check.set_visible(m.name == active_name);
            row.add_suffix(&check);

            let panel_weak = self.downgrade();
            let name = m.name.clone();
            row.connect_activated(move |_| {
                if let Some(panel) = panel_weak.upgrade() {
                    panel.imp().selector_popover.popdown();
                    panel.emit_by_name::<()>("commentary-selected", &[&name]);
                }
            });
            imp.selector_list.append(&row);
        }

        imp.stack.set_visible_child_name("content");
        self.ensure_template_loaded();
    }

    /// Displays all commentary entries for a given chapter and optionally scrolls to `selected_verse`.
    pub fn display_chapter(
        &self,
        book: &str,
        chapter: u32,
        module_name: &str,
        entries: &[CommentaryEntry],
        language: &str,
        selected_verse: u32,
    ) {
        self.display_chapter_with_empty(
            book,
            chapter,
            module_name,
            entries,
            language,
            selected_verse,
            None,
        );
    }

    /// Displays an explicit locked-module notice when the selected commentary requires an unlock key.
    pub fn display_locked(&self, book: &str, chapter: u32, module_name: &str, language: &str) {
        let locked_msg = crate::i18n::tr_fmt(
            "\"{}\"{} Open the Module Manager to enter your unlock key.",
            &[
                module_name,
                &format!(" — {}", crate::i18n::tr("Encrypted module")),
            ],
        );
        self.display_chapter_with_empty(
            book,
            chapter,
            module_name,
            &[],
            language,
            1,
            Some(locked_msg),
        );
    }

    fn display_chapter_with_empty(
        &self,
        book: &str,
        chapter: u32,
        module_name: &str,
        entries: &[CommentaryEntry],
        language: &str,
        selected_verse: u32,
        empty_message_override: Option<String>,
    ) {
        let imp = self.imp();
        let display_book = crate::i18n::book_name(book);
        let chapter_title = format!("{} {}", display_book, chapter);
        imp.last_scrolled_verse.set(selected_verse);
        *imp.current_book.borrow_mut() = book.to_string();
        imp.current_chapter.set(chapter);

        if !imp.template_loaded.get() {
            self.ensure_template_loaded();
            *imp.pending_render.borrow_mut() = Some(PendingChapterRender {
                book: book.to_string(),
                chapter,
                module_name: module_name.to_string(),
                entries: entries.to_vec(),
                language: language.to_string(),
                selected_verse,
                empty_message_override,
            });
            return;
        }

        let js_entries: Vec<JsCommentaryEntry> = entries
            .iter()
            .map(|e| {
                let badge = if e.start_verse == 0 && e.end_verse == 0 {
                    crate::i18n::tr("Chapter Overview")
                } else if e.start_verse == e.end_verse {
                    crate::i18n::tr_fmt("Verse {}", &[&e.start_verse.to_string()])
                } else {
                    crate::i18n::tr_fmt(
                        "Verses {}–{}",
                        &[&e.start_verse.to_string(), &e.end_verse.to_string()],
                    )
                };
                JsCommentaryEntry {
                    start_verse: e.start_verse,
                    end_verse: e.end_verse,
                    badge,
                    html: e.html.clone(),
                }
            })
            .collect();

        let empty_msg = empty_message_override.unwrap_or_else(|| {
            crate::i18n::tr_fmt(
                "No commentary available for {} {} in {}.",
                &[&display_book, &chapter.to_string(), module_name],
            )
        });
        let bcp47_lang = crate::backend::repository::normalize_bcp47_lang(language);
        let text_dir = if crate::backend::repository::is_rtl_language(language) {
            "rtl"
        } else {
            "ltr"
        };

        let module_subtitle = self.resolved_module_subtitle(module_name);
        let script = format!(
            "loadCommentary({}, {}, {}, {}, {}, {}, {});",
            serde_json::to_string(&chapter_title).unwrap_or_else(|_| "\"\"".to_string()),
            serde_json::to_string(&module_subtitle).unwrap_or_else(|_| "\"\"".to_string()),
            serde_json::to_string(&js_entries).unwrap_or_else(|_| "[]".to_string()),
            serde_json::to_string(&empty_msg).unwrap_or_else(|_| "\"\"".to_string()),
            serde_json::to_string(&bcp47_lang).unwrap_or_else(|_| "\"en\"".to_string()),
            serde_json::to_string(text_dir).unwrap_or_else(|_| "\"ltr\"".to_string()),
            selected_verse
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    fn flush_pending_render(&self) {
        let pending = self.imp().pending_render.borrow_mut().take();
        if let Some(p) = pending {
            self.display_chapter_with_empty(
                &p.book,
                p.chapter,
                &p.module_name,
                &p.entries,
                &p.language,
                p.selected_verse,
                p.empty_message_override,
            );
        }
    }

    /// Scrolls the loaded chapter commentary to the entry covering `verse`.
    pub fn scroll_to_verse(&self, verse: u32) {
        let imp = self.imp();
        imp.last_scrolled_verse.set(verse);
        if !imp.template_loaded.get() {
            if let Some(ref mut pending) = *imp.pending_render.borrow_mut() {
                pending.selected_verse = verse;
            }
            return;
        }
        let script = format!("scrollToVerse({});", verse);
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn set_color_scheme(&self, scheme: ReaderColorScheme) {
        self.imp().current_color_scheme.set(scheme);
        self.apply_current_theme();
    }

    fn apply_current_theme(&self) {
        let imp = self.imp();
        if !imp.template_loaded.get() {
            return;
        }
        let script = format!("setTheme('{}');", imp.current_color_scheme.get().theme_script_arg());
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn set_use_desktop_accent(&self, enabled: bool) {
        self.imp().use_desktop_accent.set(enabled);
        self.apply_current_accent();
    }

    pub fn set_accent_choice(&self, choice: crate::ui::accent::AccentChoice) {
        self.imp().accent_choice.set(choice);
        self.apply_current_accent();
    }

    #[cfg(test)]
    pub fn use_desktop_accent(&self) -> bool {
        self.imp().use_desktop_accent.get()
    }

    #[cfg(test)]
    pub fn accent_choice(&self) -> crate::ui::accent::AccentChoice {
        self.imp().accent_choice.get()
    }

    fn apply_current_accent(&self) {
        let imp = self.imp();
        if !imp.template_loaded.get() {
            return;
        }
        let arg = if imp.use_desktop_accent.get() {
            let palette =
                crate::ui::accent::CommentaryAccentPalette::for_choice(imp.accent_choice.get());
            serde_json::to_string(&palette).unwrap_or_else(|_| "null".to_string())
        } else {
            "null".to_string()
        };
        let script = format!(
            "if (typeof setDesktopAccent === 'function') {{ setDesktopAccent({}); }}",
            arg
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn set_font_scale(&self, scale: f64) {
        let imp = self.imp();
        imp.font_scale.set(scale);
        if !imp.template_loaded.get() {
            return;
        }
        let script = format!("setFontScale({});", scale);
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn set_font_family(&self, font_family: &str) {
        let imp = self.imp();
        let normalized = crate::ui::normalize_font_family(font_family);
        *imp.current_font_family.borrow_mut() = normalized.to_string();
        for (key, check) in imp.font_picker_items.borrow().iter() {
            check.set_opacity(if *key == normalized { 1.0 } else { 0.0 });
        }
        if !imp.template_loaded.get() {
            return;
        }
        let escaped =
            serde_json::to_string(normalized).unwrap_or_else(|_| "\"system\"".to_string());
        let script = format!("setFontFamily({});", escaped);
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn current_font_family(&self) -> String {
        self.imp().current_font_family.borrow().clone()
    }

    pub fn connect_font_family_selected<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("font-family-selected", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let family = values[1].get::<String>().unwrap();
            f(&obj, &family);
            None
        })
    }

    pub fn connect_font_size_step_requested<F: Fn(&Self, i32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("font-size-step-requested", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let delta = values[1].get::<i32>().unwrap();
            f(&obj, delta);
            None
        })
    }

    /// Enables/disables the A−/A+ buttons based on whether the size can still change.
    pub fn set_font_buttons_sensitivity(&self, can_decrease: bool, can_increase: bool) {
        let imp = self.imp();
        imp.font_decrease_button.set_sensitive(can_decrease);
        imp.font_increase_button.set_sensitive(can_increase);
    }

    pub fn connect_open_commentary_downloads<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("open-commentary-downloads", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);
            None
        })
    }

    pub fn connect_commentary_selected<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("commentary-selected", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let name = values[1].get::<String>().unwrap();
            f(&obj, &name);
            None
        })
    }

    pub(crate) fn handle_scripture_ref_click(&self, raw_ref: &str) -> bool {
        let imp = self.imp();
        let cur_book = imp.current_book.borrow().clone();
        let cur_chapter = imp.current_chapter.get();
        let context = (!cur_book.is_empty() && cur_chapter > 0)
            .then_some((cur_book.as_str(), cur_chapter));
        if let Some(vk) = crate::backend::commentary_db::parse_scripture_reference(raw_ref, context)
        {
            self.emit_by_name::<()>(
                "verse-reference-activated",
                &[&vk.book, &vk.chapter, &vk.verse],
            );
            true
        } else {
            false
        }
    }

    pub fn connect_verse_reference_activated<F: Fn(&Self, &str, u32, u32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("verse-reference-activated", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let book = values[1].get::<String>().unwrap();
            let chapter = values[2].get::<u32>().unwrap();
            let verse = values[3].get::<u32>().unwrap();
            f(&obj, &book, chapter, verse);
            None
        })
    }

    #[cfg(test)]
    pub fn visible_page_name(&self) -> Option<String> {
        self.imp().stack.visible_child_name().map(|s| s.to_string())
    }

    #[cfg(test)]
    pub fn empty_message_text(&self) -> String {
        self.imp().empty_label.label().to_string()
    }

    #[cfg(test)]
    pub fn download_button(&self) -> &gtk::Button {
        &self.imp().download_button
    }

    #[cfg(test)]
    pub fn selector_button_label(&self) -> String {
        self.imp().selector_label.label().to_string()
    }

    #[cfg(test)]
    pub fn chapter_header_text(&self) -> String {
        let imp = self.imp();
        let book = imp.current_book.borrow();
        let ch = imp.current_chapter.get();
        if book.is_empty() || ch == 0 {
            String::new()
        } else {
            format!("{} {}", *book, ch)
        }
    }

    #[cfg(test)]
    pub fn selector_button(&self) -> &gtk::MenuButton {
        &self.imp().selector_button
    }

    #[cfg(test)]
    pub fn font_box(&self) -> &gtk::Box {
        &self.imp().font_box
    }

    #[cfg(test)]
    pub fn title_label(&self) -> &gtk::Label {
        &self.imp().title_label
    }

    #[cfg(test)]
    pub fn popover_download_button(&self) -> &gtk::Button {
        &self.imp().popover_download_button
    }

    #[cfg(test)]
    pub fn last_scrolled_verse(&self) -> u32 {
        self.imp().last_scrolled_verse.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_commentary_panel_empty_and_content_states() {
        crate::ui::run_gtk_test(|| {
            let panel = SpathaCommentaryPanel::new();
            assert_eq!(panel.title_label().label().as_str(), "Commentary");
            assert_eq!(panel.title_label().halign(), gtk::Align::Start);

            panel.set_installed_commentaries(&[], None);
            assert_eq!(panel.visible_page_name().as_deref(), Some("empty"));
            assert_eq!(panel.empty_message_text(), "No commentaries are installed.");
            assert!(!panel.font_box().is_visible());
            assert_eq!(
                panel.selector_button().tooltip_text().as_deref(),
                Some("Select Commentary")
            );

            let clicked = std::rc::Rc::new(Cell::new(0u32));
            let clicked_c = clicked.clone();
            panel.connect_open_commentary_downloads(move |_| {
                clicked_c.set(clicked_c.get() + 1);
            });
            panel.download_button().emit_clicked();
            assert_eq!(clicked.get(), 1);

            let mod_info = ModuleInfo::new("MHC", "Matthew Henry's Complete Commentary", crate::backend::ModuleType::Commentary, "en");
            panel.set_installed_commentaries(&[mod_info], Some("MHC"));
            assert_eq!(panel.visible_page_name().as_deref(), Some("content"));
            assert_eq!(panel.selector_button_label(), "MHC");
            assert!(panel.font_box().is_visible());
            assert!(panel.selector_button().hexpands());
            assert_eq!(
                panel.selector_button().tooltip_text().as_deref(),
                Some("MHC — Matthew Henry's Complete Commentary")
            );
            assert_eq!(
                panel.resolved_module_subtitle("MHC"),
                "Matthew Henry's Complete Commentary"
            );
            assert_eq!(panel.resolved_module_subtitle("UnknownMod"), "UnknownMod");

            panel.popover_download_button().emit_clicked();
            assert_eq!(clicked.get(), 2);

            panel.display_chapter(
                "John",
                3,
                "MHC",
                &[CommentaryEntry {
                    start_verse: 16,
                    end_verse: 17,
                    html: "<p>Real decoded text</p>".to_string(),
                }],
                "en",
                1,
            );
            assert_eq!(panel.chapter_header_text(), "John 3");
            panel.scroll_to_verse(16);
            assert_eq!(panel.last_scrolled_verse(), 16);

            panel.set_installed_commentaries(&[], None);
            assert_eq!(panel.visible_page_name().as_deref(), Some("empty"));
            assert!(!panel.font_box().is_visible());
            assert_eq!(
                panel.selector_button().tooltip_text().as_deref(),
                Some("Select Commentary")
            );
        });
    }

    #[test]
    fn test_commentary_panel_scripture_ref_click_signal() {
        crate::ui::run_gtk_test(|| {
            let panel = SpathaCommentaryPanel::new();
            let mod_info = ModuleInfo::new(
                "MHC",
                "Matthew Henry's Complete Commentary",
                crate::backend::ModuleType::Commentary,
                "en",
            );
            panel.set_installed_commentaries(&[mod_info], Some("MHC"));
            panel.display_chapter("John", 3, "MHC", &[], "en", 1);

            let received = std::rc::Rc::new(RefCell::new(Vec::<(String, u32, u32)>::new()));
            let rec_c = received.clone();
            panel.connect_verse_reference_activated(move |_, book, chapter, verse| {
                rec_c.borrow_mut().push((book.to_string(), chapter, verse));
            });

            assert!(panel.handle_scripture_ref_click("John 1:1"));
            assert!(panel.handle_scripture_ref_click("Gen.18.10-Gen.18.14"));
            assert!(panel.handle_scripture_ref_click("v. 16"));
            assert!(panel.handle_scripture_ref_click("ch. 5:2"));
            assert!(!panel.handle_scripture_ref_click("https://example.com/Gen.1.1"));
            assert!(!panel.handle_scripture_ref_click("; 10-14"));

            assert_eq!(
                *received.borrow(),
                vec![
                    ("John".to_string(), 1, 1),
                    ("Genesis".to_string(), 18, 10),
                    ("John".to_string(), 3, 16),
                    ("John".to_string(), 5, 2),
                ]
            );
        });
    }

    #[test]
    fn test_commentary_template_desktop_accent_hooks() {
        let html = include_str!("../../data/resources/reader/commentary_template.html");

        assert!(html.contains("function setDesktopAccent(palette)"));
        assert!(html.contains("function applyDesktopAccent()"));
        assert!(html.contains("'--accent-color'"));
        assert!(html.contains("'--highlight-bg'"));
        assert!(html.contains("'--highlight-border'"));

        let set_theme_start = html.find("function setTheme(theme)").expect("setTheme function");
        let set_theme_end = html[set_theme_start..]
            .find("var FONT_FAMILIES")
            .expect("setTheme end");
        let set_theme_body = &html[set_theme_start..set_theme_start + set_theme_end];
        assert!(
            set_theme_body.contains("applyDesktopAccent();"),
            "setTheme must re-apply desktop accent for the newly active theme"
        );
    }

    #[test]
    fn test_commentary_template_narrow_margins() {
        let html = include_str!("../../data/resources/reader/commentary_template.html");
        assert!(html.contains("padding: 0.8rem 0.85rem 2rem 0.85rem;"));
        assert!(html.contains("padding: 0.6rem 0.55rem;"));

        let media_start = html
            .find("@media (max-width: 340px)")
            .expect("narrow viewport media query");
        let style_end = html[media_start..]
            .find("</style>")
            .expect("closing style tag");
        let media_block = &html[media_start..media_start + style_end];

        assert!(media_block.contains("body {"));
        assert!(media_block.contains("padding: 0.6rem 0.48rem 1.75rem 0.48rem;"));
        assert!(media_block.contains(".com-entry {"));
        assert!(media_block.contains("padding: 0.5rem 0.34rem;"));
    }
}
