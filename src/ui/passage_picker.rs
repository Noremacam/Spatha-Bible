use adw::subclass::prelude::*;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;
use std::cell::{Cell, RefCell};
use tracing::info;

use crate::backend::verse_key::{BibleBook, Testament, VerseKey};

mod books_layout_imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct SpathaBooksPageLayout;

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaBooksPageLayout {
        const NAME: &'static str = "SpathaBooksPageLayout";
        type Type = super::SpathaBooksPageLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for SpathaBooksPageLayout {}

    impl LayoutManagerImpl for SpathaBooksPageLayout {
        fn request_mode(&self, widget: &gtk::Widget) -> gtk::SizeRequestMode {
            if let Some(child) = widget.first_child() {
                if child.should_layout() {
                    return child.request_mode();
                }
            }
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child() else {
                return (0, 0, -1, -1);
            };
            if !child.should_layout() {
                return (0, 0, -1, -1);
            }
            let (min, mut nat, min_base, nat_base) = child.measure(orientation, for_size);
            if orientation == gtk::Orientation::Vertical {
                if let Some(bin) = widget.downcast_ref::<SpathaBooksPageBin>() {
                    let bin_imp = bin.imp();
                    if bin_imp.filtered.get() {
                        nat = nat.max(bin_imp.unfiltered_nat_height.get());
                    } else {
                        bin_imp.unfiltered_nat_height.set(nat);
                    }
                }
            }
            (min, nat, min_base, nat_base)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            if let Some(child) = widget.first_child() {
                if child.should_layout() {
                    child.allocate(width, height, baseline, None);
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct SpathaBooksPageLayout(ObjectSubclass<books_layout_imp::SpathaBooksPageLayout>)
        @extends gtk::LayoutManager;
}

mod books_bin_imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct SpathaBooksPageBin {
        pub filtered: Cell<bool>,
        pub unfiltered_nat_height: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaBooksPageBin {
        const NAME: &'static str = "SpathaBooksPageBin";
        type Type = super::SpathaBooksPageBin;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<super::SpathaBooksPageLayout>();
        }
    }

    impl ObjectImpl for SpathaBooksPageBin {}
    impl BinImpl for SpathaBooksPageBin {}

    impl WidgetImpl for SpathaBooksPageBin {
        fn system_setting_changed(&self, settings: &gtk::SystemSetting) {
            self.parent_system_setting_changed(settings);
            if matches!(
                settings,
                gtk::SystemSetting::FontConfig
                    | gtk::SystemSetting::FontName
                    | gtk::SystemSetting::Dpi
                    | gtk::SystemSetting::Display
            ) {
                self.unfiltered_nat_height.set(0);
            }
        }
    }
}

glib::wrapper! {
    pub struct SpathaBooksPageBin(ObjectSubclass<books_bin_imp::SpathaBooksPageBin>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SpathaBooksPageBin {
    /// Sets whether the books grid is currently filtered by a search query.
    /// When filtered, the cached unfiltered natural height is preserved so the
    /// popover does not collapse or bounce while typing.
    pub fn set_filtered(&self, filtered: bool) {
        if self.imp().filtered.replace(filtered) != filtered {
            self.queue_resize();
        }
    }

    /// Clears the cached unfiltered natural height so the next measurement
    /// captures the updated canon or display scale height.
    pub fn reset_cached_height(&self) {
        self.imp().unfiltered_nat_height.set(0);
        self.queue_resize();
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/io/github/noremacam/Spatha/ui/passage_picker.ui")]
    pub struct SpathaPassagePicker {
        #[template_child]
        pub search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub translation_strip_container: TemplateChild<gtk::Box>,
        #[template_child]
        pub translation_strip_scrolled: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub translation_strip_fade_start: TemplateChild<gtk::Box>,
        #[template_child]
        pub translation_strip_fade_end: TemplateChild<gtk::Box>,
        #[template_child]
        pub translation_chips_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub download_translations_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub nav_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub books_page_bin: TemplateChild<SpathaBooksPageBin>,
        #[template_child]
        pub books_scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub ot_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub ot_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub ot_separator: TemplateChild<gtk::Separator>,
        #[template_child]
        pub apocrypha_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub apocrypha_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub apocrypha_separator: TemplateChild<gtk::Separator>,
        #[template_child]
        pub nt_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub nt_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub back_to_books_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub chapter_title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub chapters_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub back_to_chapters_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub verse_title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub verses_flowbox: TemplateChild<gtk::FlowBox>,

        pub selected_book: RefCell<Option<&'static BibleBook>>,
        pub selected_chapter: RefCell<u32>,
        pub current_translation: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaPassagePicker {
        const NAME: &'static str = "SpathaPassagePicker";
        type Type = super::SpathaPassagePicker;
        type ParentType = gtk::Popover;

        fn class_init(klass: &mut Self::Class) {
            SpathaBooksPageBin::ensure_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for SpathaPassagePicker {
        fn signals() -> &'static [glib::subclass::Signal] {
            use once_cell::sync::Lazy;
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![
                    glib::subclass::Signal::builder("passage-selected")
                        .param_types([String::static_type(), u32::static_type(), u32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("translation-selected")
                        .param_types([String::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("download-translations-requested").build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_widgets();
        }
    }

    impl WidgetImpl for SpathaPassagePicker {}
    impl PopoverImpl for SpathaPassagePicker {}
}

glib::wrapper! {
    pub struct SpathaPassagePicker(ObjectSubclass<imp::SpathaPassagePicker>)
        @extends gtk::Widget, gtk::Popover,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::ShortcutManager;
}

impl Default for SpathaPassagePicker {
    fn default() -> Self {
        Self::new()
    }
}

impl SpathaPassagePicker {
    pub fn new() -> Self {
        glib::Object::builder().build()
    }

    fn setup_widgets(&self) {
        crate::i18n::localize_widget_tree(self);
        let imp = self.imp();

        *imp.current_translation.borrow_mut() = "KJV".to_string();
        self.update_books_for_translation("KJV");

        // Back buttons
        let picker_clone = self.clone();
        imp.back_to_books_btn.connect_clicked(move |_| {
            picker_clone.imp().nav_stack.set_visible_child_name("books");
        });

        let picker_clone2 = self.clone();
        imp.back_to_chapters_btn.connect_clicked(move |_| {
            picker_clone2.imp().nav_stack.set_visible_child_name("chapters");
        });

        // Search entry activate
        let picker_clone3 = self.clone();
        imp.search_entry.connect_activate(move |entry| {
            let text = entry.text();
            if let Some(vk) = VerseKey::parse_user_input(&text) {
                info!("Quick-jump to passage: {}", vk);
                picker_clone3.emit_passage_selected(&vk.book, vk.chapter, vk.verse);
                picker_clone3.popdown();
            }
        });

        // Search entry live filtering
        let ot_fb = imp.ot_flowbox.clone();
        let apo_fb = imp.apocrypha_flowbox.clone();
        let nt_fb = imp.nt_flowbox.clone();
        let books_bin = imp.books_page_bin.clone();
        imp.search_entry.connect_search_changed(move |entry| {
            let query = crate::i18n::fold_for_match(&entry.text());
            books_bin.set_filtered(!query.is_empty());
            Self::filter_flowbox(&ot_fb, &query);
            Self::filter_flowbox(&apo_fb, &query);
            Self::filter_flowbox(&nt_fb, &query);
        });

        let picker_dl = self.clone();
        imp.download_translations_btn.connect_clicked(move |_| {
            picker_dl.emit_by_name::<()>("download-translations-requested", &[]);
            picker_dl.popdown();
        });

        let hadj = imp.translation_strip_scrolled.hadjustment();
        let picker_val = self.clone();
        hadj.connect_value_changed(move |_| {
            picker_val.sync_translation_strip_fade();
        });
        let picker_chg = self.clone();
        hadj.connect_changed(move |_| {
            picker_chg.sync_translation_strip_fade();
        });
    }

    fn sync_translation_strip_fade(&self) {
        let imp = self.imp();
        let hadj = imp.translation_strip_scrolled.hadjustment();
        let has_more_left = hadj.page_size() > 0.0 && hadj.value() > 1.0;
        let has_more_right = hadj.page_size() > 0.0
            && (hadj.value() + hadj.page_size() < hadj.upper() - 1.0);
        imp.translation_strip_fade_start.set_visible(has_more_left);
        imp.translation_strip_fade_end.set_visible(has_more_right);
    }

    pub fn set_translation_strip_visible(&self, visible: bool) {
        self.imp().translation_strip_container.set_visible(visible);
    }

    pub fn set_translations(&self, bibles: &[crate::backend::ModuleInfo], active: &str) {
        let imp = self.imp();
        while let Some(child) = imp.translation_chips_box.first_child() {
            imp.translation_chips_box.remove(&child);
        }

        for bible in bibles {
            let is_active = bible.name == active;
            let btn = gtk::Button::builder()
                .tooltip_text(format!("{} — {}", bible.name, bible.description))
                .valign(gtk::Align::Center)
                .build();
            btn.add_css_class("spatha-translation-chip");
            if is_active {
                btn.add_css_class("active");
            }

            if bible.is_locked {
                let row = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(4)
                    .valign(gtk::Align::Center)
                    .build();
                let lbl = gtk::Label::new(Some(&bible.name));
                let lock = gtk::Image::from_icon_name("changes-prevent-symbolic");
                lock.set_pixel_size(12);
                lock.add_css_class("module-lock-icon");
                lock.add_css_class("locked");
                row.append(&lbl);
                row.append(&lock);
                btn.set_child(Some(&row));
            } else {
                btn.set_label(&bible.name);
            }

            let picker_clone = self.clone();
            let name = bible.name.clone();
            btn.connect_clicked(move |_| {
                picker_clone.emit_by_name::<()>("translation-selected", &[&name]);
                picker_clone.popdown();
            });

            imp.translation_chips_box.append(&btn);
        }

        self.sync_translation_strip_height();
        self.sync_translation_strip_fade();
    }

    fn sync_translation_strip_height(&self) {
        let imp = self.imp();
        // GTK4 ignores min-content-height and the non-overlay horizontal scrollbar height
        // when measuring a GtkScrolledWindow with vscrollbar-policy="never".
        // Reserve explicit space for the chips plus the scrollbar below them.
        let (_, chips_nat_h, _, _) =
            imp.translation_chips_box.measure(gtk::Orientation::Vertical, -1);
        let scrollbar_h = imp
            .translation_strip_scrolled
            .hscrollbar()
            .measure(gtk::Orientation::Vertical, -1)
            .1;
        let scrollbar_lane = scrollbar_h.max(20);
        if chips_nat_h > 0 {
            imp.translation_strip_scrolled
                .set_height_request(chips_nat_h + scrollbar_lane);
        }
    }

    pub fn set_compact_width(&self, width: Option<i32>) {
        let imp = self.imp();
        let target_w = width.unwrap_or(524);
        self.set_width_request(target_w);
        let cols = match width {
            None => 8,
            Some(w) if w >= 524 => 8,
            Some(w) if w >= 440 => 6,
            Some(_) => 5,
        };
        for fb in [&imp.ot_flowbox, &imp.apocrypha_flowbox, &imp.nt_flowbox] {
            fb.set_min_children_per_line(cols);
            fb.set_max_children_per_line(cols);
        }
        imp.books_page_bin.reset_cached_height();
    }

    pub fn set_translation(&self, translation: &str) {
        let imp = self.imp();
        if *imp.current_translation.borrow() == translation {
            return;
        }
        *imp.current_translation.borrow_mut() = translation.to_string();
        self.update_books_for_translation(translation);
    }

    pub fn refresh_books(&self) {
        let trans = self.imp().current_translation.borrow().clone();
        self.update_books_for_translation(&trans);
    }

    pub fn update_books_for_translation(&self, translation: &str) {
        *self.imp().current_translation.borrow_mut() = translation.to_string();
        let books = crate::backend::bible_db::BibleDb::get_books_for_module(translation);
        self.update_books(&books);
    }

    pub fn update_books(&self, books: &[BibleBook]) {
        let imp = self.imp();

        // Clear existing flowboxes
        while let Some(child) = imp.ot_flowbox.first_child() {
            imp.ot_flowbox.remove(&child);
        }
        while let Some(child) = imp.apocrypha_flowbox.first_child() {
            imp.apocrypha_flowbox.remove(&child);
        }
        while let Some(child) = imp.nt_flowbox.first_child() {
            imp.nt_flowbox.remove(&child);
        }

        let mut ot_count = 0;
        let mut apocrypha_count = 0;
        let mut nt_count = 0;

        for book in books {
            if let Some(static_book) = crate::backend::verse_key::find_book(&book.name) {
                let btn = self.create_book_button(static_book);
                match static_book.testament {
                    Testament::OldTestament => {
                        imp.ot_flowbox.append(&btn);
                        ot_count += 1;
                    }
                    Testament::Apocrypha => {
                        imp.apocrypha_flowbox.append(&btn);
                        apocrypha_count += 1;
                    }
                    Testament::NewTestament => {
                        imp.nt_flowbox.append(&btn);
                        nt_count += 1;
                    }
                }
            }
        }

        // Show/hide sections based on whether books are present
        imp.ot_label.set_visible(ot_count > 0);
        imp.ot_flowbox.set_visible(ot_count > 0);
        imp.ot_separator.set_visible(ot_count > 0 && (apocrypha_count > 0 || nt_count > 0));

        imp.apocrypha_label.set_visible(apocrypha_count > 0);
        imp.apocrypha_flowbox.set_visible(apocrypha_count > 0);
        imp.apocrypha_separator.set_visible(apocrypha_count > 0 && nt_count > 0);

        imp.nt_label.set_visible(nt_count > 0);
        imp.nt_flowbox.set_visible(nt_count > 0);

        imp.books_page_bin.set_filtered(false);
        imp.books_page_bin.reset_cached_height();
    }

    fn filter_flowbox(flowbox: &gtk::FlowBox, query: &str) {
        let mut child = flowbox.first_child();
        while let Some(widget) = child {
            if let Some(btn) = widget.downcast_ref::<gtk::FlowBoxChild>() {
                if let Some(button) = btn.child().and_then(|w| w.downcast::<gtk::Button>().ok()) {
                    // The widget name holds the English book name, so that works in any UI language.
                    let visible = query.is_empty()
                        || [
                            button.label().unwrap_or_default(),
                            button.tooltip_text().unwrap_or_default(),
                            button.widget_name(),
                        ]
                        .iter()
                        .any(|text| crate::i18n::fold_for_match(text).contains(query));
                    btn.set_visible(visible);
                }
            }
            child = widget.next_sibling();
        }
    }

    fn create_book_button(&self, book: &'static BibleBook) -> gtk::Button {
        let btn = gtk::Button::builder()
            .name(book.name)
            .label(crate::i18n::book_abbreviation(book.osis_name))
            .tooltip_text(crate::i18n::book_name(book.name))
            .hexpand(true)
            .build();
        btn.add_css_class("flat");
        btn.add_css_class("book-grid-btn");

        let picker = self.clone();
        btn.connect_clicked(move |_| {
            picker.select_book(book);
        });

        btn
    }

    pub fn select_book(&self, book: &'static BibleBook) {
        let imp = self.imp();
        *imp.selected_book.borrow_mut() = Some(book);

        imp.chapter_title_label
            .set_label(&crate::i18n::tr_fmt("{} - Select Chapter", &[&crate::i18n::book_name(book.name)]));

        // Clear existing chapter buttons
        while let Some(child) = imp.chapters_flowbox.first_child() {
            imp.chapters_flowbox.remove(&child);
        }

        // Add 1..chapter_count buttons for this translation
        let translation = imp.current_translation.borrow().clone();
        let chapter_count =
            crate::backend::bible_db::BibleDb::get_book_chapter_count_for_module(
                &translation,
                book.name,
            );
        for ch in 1..=chapter_count {
            let btn = gtk::Button::builder()
                .label(&ch.to_string())
                .hexpand(true)
                .build();
            btn.add_css_class("flat");
            btn.add_css_class("book-grid-btn");
            btn.add_css_class("numeric");

            let picker = self.clone();
            btn.connect_clicked(move |_| {
                picker.select_chapter(ch);
            });

            imp.chapters_flowbox.append(&btn);
        }

        imp.nav_stack.set_visible_child_name("chapters");
    }

    pub fn select_chapter(&self, chapter: u32) {
        let imp = self.imp();
        *imp.selected_chapter.borrow_mut() = chapter;

        let book_name = imp.selected_book.borrow().map(|b| b.name).unwrap_or("Passage");
        let ch_str = chapter.to_string();
        imp.verse_title_label.set_label(&crate::i18n::tr_fmt(
            "{} {} - Select Verse",
            &[&crate::i18n::book_name(book_name), ch_str.as_str()],
        ));

        // Clear existing verse buttons
        while let Some(child) = imp.verses_flowbox.first_child() {
            imp.verses_flowbox.remove(&child);
        }

        // Add exact verse buttons for the chapter from the translation's versification database
        let translation = imp.current_translation.borrow().clone();
        let verse_count = crate::backend::bible_db::BibleDb::get_chapter_verse_count_for_module(
            &translation,
            book_name,
            chapter,
        );
        for v in 1..=verse_count {
            let btn = gtk::Button::builder()
                .label(&v.to_string())
                .hexpand(true)
                .build();
            btn.add_css_class("flat");
            btn.add_css_class("book-grid-btn");
            btn.add_css_class("numeric");

            let picker = self.clone();
            btn.connect_clicked(move |_| {
                picker.select_verse(v);
            });

            imp.verses_flowbox.append(&btn);
        }

        imp.nav_stack.set_visible_child_name("verses");
    }

    pub fn select_verse(&self, verse: u32) {
        let imp = self.imp();
        let book_name = imp.selected_book.borrow().map(|b| b.name).unwrap_or("John");
        let chapter = *imp.selected_chapter.borrow();

        info!("Selected passage: {} {}:{}", book_name, chapter, verse);
        self.emit_passage_selected(book_name, chapter, verse);
        self.popdown();

        // Reset stack to books for next time
        imp.nav_stack.set_visible_child_name("books");
    }

    pub fn connect_passage_selected<F: Fn(&Self, &str, u32, u32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("passage-selected", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let book = values[1].get::<String>().unwrap();
            let chapter = values[2].get::<u32>().unwrap();
            let verse = values[3].get::<u32>().unwrap();
            f(&obj, &book, chapter, verse);
            None
        })
    }

    pub fn connect_translation_selected<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("translation-selected", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let name = values[1].get::<String>().unwrap();
            f(&obj, &name);
            None
        })
    }

    pub fn connect_download_translations_requested<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("download-translations-requested", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);
            None
        })
    }

    fn emit_passage_selected(&self, book: &str, chapter: u32, verse: u32) {
        self.emit_by_name::<()>("passage-selected", &[&book, &chapter, &verse]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CssProviderGuard {
        display: gtk::gdk::Display,
        provider: gtk::CssProvider,
    }

    impl CssProviderGuard {
        fn load_app_css() -> Option<Self> {
            let display = gtk::gdk::Display::default()?;
            let provider = gtk::CssProvider::new();
            provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_USER,
            );
            Some(Self { display, provider })
        }
    }

    impl Drop for CssProviderGuard {
        fn drop(&mut self) {
            gtk::style_context_remove_provider_for_display(&self.display, &self.provider);
        }
    }

    struct DpiSettingGuard {
        settings: gtk::Settings,
        original_dpi: i32,
    }

    impl DpiSettingGuard {
        fn set(dpi: i32) -> Option<Self> {
            let settings = gtk::Settings::default()?;
            let original_dpi = settings.property::<i32>("gtk-xft-dpi");
            settings.set_property("gtk-xft-dpi", dpi);
            Some(Self {
                settings,
                original_dpi,
            })
        }
    }

    impl Drop for DpiSettingGuard {
        fn drop(&mut self) {
            self.settings.set_property("gtk-xft-dpi", self.original_dpi);
        }
    }

    #[test]
    fn test_passage_picker_books_grid() {
        crate::ui::run_gtk_test(|| {
            let _css_guard = CssProviderGuard::load_app_css();
            let picker = SpathaPassagePicker::new();
            let imp = picker.imp();

            // Count OT flowbox buttons
            let mut ot_count = 0;
            let mut first_ot_osis = String::new();
            let mut first_ot_tooltip = String::new();
            let mut child = imp.ot_flowbox.first_child();
            while let Some(w) = child {
                if let Some(fb_child) = w.downcast_ref::<gtk::FlowBoxChild>() {
                    if let Some(btn) = fb_child.child().and_then(|c| c.downcast::<gtk::Button>().ok()) {
                        if ot_count == 0 {
                            first_ot_osis = btn.label().unwrap_or_default().to_string();
                            first_ot_tooltip = btn.tooltip_text().unwrap_or_default().to_string();
                        }
                        ot_count += 1;
                    }
                }
                child = w.next_sibling();
            }
            assert_eq!(ot_count, 39, "Old Testament should have 39 books");
            assert_eq!(first_ot_osis, "Gen", "First OT book should have OSIS abbreviation 'Gen'");
            assert_eq!(first_ot_tooltip, "Genesis", "First OT book should have tooltip 'Genesis'");

            // Count NT flowbox buttons
            let mut nt_count = 0;
            let mut first_nt_osis = String::new();
            let mut first_nt_tooltip = String::new();
            let mut child = imp.nt_flowbox.first_child();
            while let Some(w) = child {
                if let Some(fb_child) = w.downcast_ref::<gtk::FlowBoxChild>() {
                    if let Some(btn) = fb_child.child().and_then(|c| c.downcast::<gtk::Button>().ok()) {
                        if nt_count == 0 {
                            first_nt_osis = btn.label().unwrap_or_default().to_string();
                            first_nt_tooltip = btn.tooltip_text().unwrap_or_default().to_string();
                        }
                        nt_count += 1;
                    }
                }
                child = w.next_sibling();
            }
            assert_eq!(nt_count, 27, "New Testament should have 27 books");
            assert_eq!(first_nt_osis, "Matt", "First NT book should have OSIS abbreviation 'Matt'");
            assert_eq!(first_nt_tooltip, "Matthew", "First NT book should have tooltip 'Matthew'");

            // Verify Apocrypha is hidden for KJV
            assert!(!imp.apocrypha_label.property::<bool>("visible"), "Apocrypha section should be hidden for default Protestant translation");
            assert!(!imp.apocrypha_flowbox.property::<bool>("visible"));

            // Verify scripture selector popover dynamically fits all books without a hardcoded height cap/floor
            assert_eq!(picker.height_request(), -1, "Popover should not hardcode height-request");
            assert!(imp.books_scrolled_window.propagates_natural_height());
            assert_eq!(imp.books_scrolled_window.max_content_height(), -1);
            assert_eq!(
                imp.books_scrolled_window.vscrollbar_policy(),
                gtk::PolicyType::Automatic
            );

            let books_box = imp.ot_flowbox.parent().expect("books box");
            let outer_box = picker.child().expect("popover outer box");
            // 524px popover width minus Adwaita contents padding (16px) and outer box margins (8px) = 500px;
            // minus inner box margins (4px) = 496px.
            let (_, bb_nat_h, _, _) = books_box.measure(gtk::Orientation::Vertical, 496);
            let (sw_min_h, sw_nat_h, _, _) =
                imp.books_scrolled_window.measure(gtk::Orientation::Vertical, 500);
            let (_, bin_nat_h, _, _) =
                imp.books_page_bin.measure(gtk::Orientation::Vertical, 500);
            let (outer_min_h, outer_nat_h, _, _) =
                outer_box.measure(gtk::Orientation::Vertical, 508);
            let (_, search_nat_h, _, _) =
                imp.search_entry.measure(gtk::Orientation::Vertical, 500);

            assert_eq!(picker.width_request(), 524, "Popover should use compact 524px width");
            assert_eq!(imp.ot_flowbox.max_children_per_line(), 8);
            assert_eq!(imp.nt_flowbox.max_children_per_line(), 8);
            assert!(
                outer_nat_h < 480,
                "Compact popover content natural height ({}) should be under 480px",
                outer_nat_h
            );

            assert!(
                sw_nat_h >= bb_nat_h,
                "ScrolledWindow natural height ({}) should fit books box height ({})",
                sw_nat_h,
                bb_nat_h
            );
            assert!(
                bin_nat_h >= sw_nat_h,
                "Books bin natural height ({}) should fit scrolled window height ({})",
                bin_nat_h,
                sw_nat_h
            );
            assert!(
                sw_min_h < bb_nat_h,
                "ScrolledWindow minimum height ({}) must stay smaller than content ({}) so small screens can scroll",
                sw_min_h,
                bb_nat_h
            );
            assert!(
                outer_min_h < outer_nat_h,
                "Popover content minimum height ({}) must stay smaller than natural height ({})",
                outer_min_h,
                outer_nat_h
            );
            assert!(
                outer_nat_h >= search_nat_h + bb_nat_h,
                "Popover content natural height ({}) should accommodate search ({}) + books ({})",
                outer_nat_h,
                search_nat_h,
                bb_nat_h
            );

            // Verify live search filtering keeps the popover natural height stable while allowing small-screen shrinking
            imp.search_entry.set_text("ps");
            imp.search_entry.emit_by_name::<()>("search-changed", &[]);
            let (_, filtered_sw_nat_h, _, _) =
                imp.books_scrolled_window.measure(gtk::Orientation::Vertical, 500);
            assert!(
                filtered_sw_nat_h < sw_nat_h,
                "Filtering to 'ps' should reduce scrolled window height ({} < {})",
                filtered_sw_nat_h,
                sw_nat_h
            );
            let (filtered_bin_min_h, filtered_bin_nat_h, _, _) =
                imp.books_page_bin.measure(gtk::Orientation::Vertical, 500);
            assert!(
                filtered_bin_nat_h >= sw_nat_h,
                "Filtered books bin natural height ({}) should stay at unfiltered height ({})",
                filtered_bin_nat_h,
                sw_nat_h
            );
            assert!(
                filtered_bin_min_h < sw_nat_h,
                "Filtered books bin minimum height ({}) must stay shrinkable (< {})",
                filtered_bin_min_h,
                sw_nat_h
            );
            imp.search_entry.set_text("");
            imp.search_entry.emit_by_name::<()>("search-changed", &[]);

            // Verify 2.0x text scaling (192 DPI) still fits all books naturally and remains shrinkable
            {
                let _dpi_guard = DpiSettingGuard::set(192 * 1024);
                let (_, scaled_bb_nat_h, _, _) =
                    books_box.measure(gtk::Orientation::Vertical, 496);
                let (scaled_sw_min_h, scaled_sw_nat_h, _, _) =
                    imp.books_scrolled_window.measure(gtk::Orientation::Vertical, 500);
                assert!(
                    scaled_sw_nat_h >= scaled_bb_nat_h,
                    "At 2.0x DPI scaling, ScrolledWindow natural height ({}) should fit books box ({})",
                    scaled_sw_nat_h,
                    scaled_bb_nat_h
                );
                assert!(
                    scaled_sw_min_h < scaled_bb_nat_h,
                    "At 2.0x DPI scaling, ScrolledWindow minimum height ({}) must stay < natural books height ({})",
                    scaled_sw_min_h,
                    scaled_bb_nat_h
                );
            }

            // Dynamically switch to KJVA (King James Version with Apocrypha)
            picker.set_translation("KJVA");
            assert!(imp.apocrypha_label.property::<bool>("visible"), "Apocrypha section should be visible for KJVA");
            assert!(imp.apocrypha_flowbox.property::<bool>("visible"));

            let mut kjva_apo_count = 0;
            let mut apo_child = imp.apocrypha_flowbox.first_child();
            while let Some(w) = apo_child {
                if let Some(fb_child) = w.downcast_ref::<gtk::FlowBoxChild>() {
                    if let Some(_) = fb_child.child().and_then(|c| c.downcast::<gtk::Button>().ok()) {
                        kjva_apo_count += 1;
                    }
                }
                apo_child = w.next_sibling();
            }
            assert_eq!(kjva_apo_count, 14, "KJVA should have 14 Apocrypha books");

            let (_, kjva_bb_nat_h, _, _) = books_box.measure(gtk::Orientation::Vertical, 496);
            let (kjva_sw_min_h, kjva_sw_nat_h, _, _) =
                imp.books_scrolled_window.measure(gtk::Orientation::Vertical, 500);
            assert!(
                kjva_sw_nat_h > sw_nat_h,
                "KJVA ScrolledWindow natural height ({}) should grow beyond KJV ({})",
                kjva_sw_nat_h,
                sw_nat_h
            );
            assert!(
                kjva_sw_nat_h >= kjva_bb_nat_h,
                "KJVA ScrolledWindow natural height ({}) should fit KJVA books box ({})",
                kjva_sw_nat_h,
                kjva_bb_nat_h
            );
            assert!(
                kjva_sw_min_h < kjva_bb_nat_h,
                "KJVA ScrolledWindow minimum height ({}) must stay shrinkable (< {})",
                kjva_sw_min_h,
                kjva_bb_nat_h
            );

            // Switch back to KJV and verify Apocrypha is hidden again and height shrinks back
            picker.set_translation("KJV");
            assert!(!imp.apocrypha_label.property::<bool>("visible"), "Apocrypha section should be hidden again when switching back to KJV");
            assert!(!imp.apocrypha_flowbox.property::<bool>("visible"));

            let (_, restored_bb_nat_h, _, _) = books_box.measure(gtk::Orientation::Vertical, 496);
            let (_, restored_sw_nat_h, _, _) =
                imp.books_scrolled_window.measure(gtk::Orientation::Vertical, 500);
            assert!(
                restored_sw_nat_h < kjva_sw_nat_h,
                "Switching back to KJV should shrink natural height ({} < {})",
                restored_sw_nat_h,
                kjva_sw_nat_h
            );
            assert!(
                restored_sw_nat_h >= restored_bb_nat_h,
                "Restored KJV natural height ({}) should fit KJV books box ({})",
                restored_sw_nat_h,
                restored_bb_nat_h
            );
        });
    }

    #[test]
    fn test_download_button_lines_up_with_translation_chips() {
        crate::ui::run_gtk_test(|| {
            let provider = gtk::CssProvider::new();
            provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
            gtk::style_context_add_provider_for_display(
                &gtk::gdk::Display::default().expect("display"),
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            // Few chips fit without a scrollbar; many overflow and show one
            let mut names = vec!["ASV", "KJV"];
            names.extend(["NASB1995"; 30]);
            for count in [2, names.len()] {
                let anchor = gtk::MenuButton::new();
                let picker = SpathaPassagePicker::new();
                anchor.set_popover(Some(&picker));
                let win = gtk::Window::builder()
                    .default_width(420)
                    .default_height(700)
                    .child(&anchor)
                    .build();
                win.present();
                picker.set_translation_strip_visible(true);
                picker.set_compact_width(Some(336));
                let imp = picker.imp();

                let bibles: Vec<_> = names[..count]
                    .iter()
                    .map(|n| {
                        crate::backend::module::ModuleInfo::new(
                            n,
                            n,
                            crate::backend::module::ModuleType::Bible,
                            "en",
                        )
                    })
                    .collect();
                picker.set_translations(&bibles, "KJV");
                picker.popup();
                let ctx = glib::MainContext::default();
                let hadj = imp.translation_strip_scrolled.hadjustment();
                let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while std::time::Instant::now() < end
                    && (hadj.page_size() <= 0.0
                        || (hadj.upper() > hadj.page_size() + 1.0) != (count > 2))
                {
                    ctx.iteration(false);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }

                assert!(hadj.page_size() > 0.0, "strip was never laid out");
                assert_eq!(hadj.upper() > hadj.page_size() + 1.0, count > 2);
                let center = |w: &gtk::Widget| {
                    let b = w.compute_bounds(&*imp.translation_strip_container).unwrap();
                    b.y() + b.height() / 2.0
                };
                let chip = center(&imp.translation_chips_box.first_child().unwrap());
                let dl = center(imp.download_translations_btn.upcast_ref());
                assert!(
                    (chip - dl).abs() <= 0.5,
                    "{count} chips: chip center {chip} vs download center {dl}"
                );
                picker.popdown();
                win.destroy();
            }
        });
    }

    #[test]
    fn test_passage_picker_translation_strip_and_compact_width() {
        crate::ui::run_gtk_test(|| {
            use std::rc::Rc;

            let picker = SpathaPassagePicker::new();
            let imp = picker.imp();

            assert!(!imp.translation_strip_container.property::<bool>("visible"));
            picker.set_translation_strip_visible(true);
            assert!(imp.translation_strip_container.property::<bool>("visible"));

            let bibles = vec![
                crate::backend::module::ModuleInfo::new(
                    "KJV",
                    "King James Version",
                    crate::backend::module::ModuleType::Bible,
                    "en",
                ),
                crate::backend::module::ModuleInfo::new(
                    "WEB",
                    "World English Bible",
                    crate::backend::module::ModuleType::Bible,
                    "en",
                ),
            ];
            picker.set_translations(&bibles, "KJV");

            let selected: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
            let selected_cb = selected.clone();
            picker.connect_translation_selected(move |_, name| {
                *selected_cb.borrow_mut() = Some(name.to_string());
            });

            let mut clicked = false;
            let mut chip = imp.translation_chips_box.first_child();
            while let Some(w) = chip {
                if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                    if btn.label().as_deref() == Some("KJV") {
                        assert!(btn.has_css_class("active"));
                    } else if btn.label().as_deref() == Some("WEB") {
                        assert!(!btn.has_css_class("active"));
                        btn.emit_clicked();
                        clicked = true;
                    }
                }
                chip = w.next_sibling();
            }
            assert!(clicked, "expected WEB chip button");
            assert_eq!(selected.borrow().as_deref(), Some("WEB"));

            // Compact width adapts width_request and FlowBox columns cleanly
            picker.set_compact_width(Some(336));
            assert_eq!(picker.width_request(), 336);
            assert_eq!(imp.ot_flowbox.max_children_per_line(), 5);
            assert_eq!(imp.nt_flowbox.min_children_per_line(), 5);

            picker.set_compact_width(Some(460));
            assert_eq!(picker.width_request(), 460);
            assert_eq!(imp.ot_flowbox.max_children_per_line(), 6);

            picker.set_compact_width(None);
            assert_eq!(picker.width_request(), 524);
            assert_eq!(imp.ot_flowbox.max_children_per_line(), 8);

            // With several translations at minimum width, the scrolled window must reserve
            // enough vertical height for both the chips and the non-overlay horizontal scrollbar.
            let many_bibles = vec![
                ("KJV", "King James Version"),
                ("KJVA", "King James Version with Apocrypha"),
                ("NASB", "New American Standard Bible"),
                ("NASB1995", "New American Standard Bible 1995"),
                ("NETtext", "NET Bible"),
                ("ESV", "English Standard Version"),
            ]
            .into_iter()
            .map(|(n, d)| {
                crate::backend::module::ModuleInfo::new(
                    n,
                    d,
                    crate::backend::module::ModuleType::Bible,
                    "en",
                )
            })
            .collect::<Vec<_>>();
            picker.set_translations(&many_bibles, "KJV");
            picker.set_compact_width(Some(336));
            let (_, chips_nat_h, _, _) =
                imp.translation_chips_box.measure(gtk::Orientation::Vertical, -1);
            let sw = imp.translation_strip_scrolled.clone();
            let (sw_min_h, sw_nat_h, _, _) = sw.measure(gtk::Orientation::Vertical, 260);
            assert!(
                sw_min_h >= chips_nat_h + 14 && sw_nat_h >= chips_nat_h + 14,
                "scrolled window (min={sw_min_h}, nat={sw_nat_h}) must fit chips ({chips_nat_h}) + scrollbar"
            );

            // Edge fade indicators follow horizontal overflow state and do not block clicks
            assert!(!imp.translation_strip_fade_start.can_target());
            assert!(!imp.translation_strip_fade_end.can_target());
            let hadj = sw.hadjustment();
            hadj.configure(0.0, 0.0, 500.0, 10.0, 100.0, 260.0);
            assert!(!imp.translation_strip_fade_start.property::<bool>("visible"));
            assert!(imp.translation_strip_fade_end.property::<bool>("visible"));
            hadj.set_value(120.0);
            assert!(imp.translation_strip_fade_start.property::<bool>("visible"));
            assert!(imp.translation_strip_fade_end.property::<bool>("visible"));
            hadj.set_value(240.0);
            assert!(imp.translation_strip_fade_start.property::<bool>("visible"));
            assert!(!imp.translation_strip_fade_end.property::<bool>("visible"));
        });
    }
}
