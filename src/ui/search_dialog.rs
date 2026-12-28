use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::gdk;
use gtk::glib;
use gtk::CompositeTemplate;
use std::cell::{Cell, RefCell};
use crate::backend::verse_key::{BIBLE_BOOKS, BibleBook, Testament};
use crate::backend::search::{SortMode, Tier, SearchSession};

mod imp {
    use super::*;

    #[derive(Debug, CompositeTemplate)]
    #[template(resource = "/io/github/noremacam/Spatha/ui/search_dialog.ui")]
    pub struct SpathaSearchDialog {
        #[template_child]
        pub search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub book_picker_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub book_picker_popover: TemplateChild<gtk::Popover>,
        #[template_child]
        pub book_picker_scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub all_books_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub search_ot_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub search_ot_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub search_ot_separator: TemplateChild<gtk::Separator>,
        #[template_child]
        pub search_apocrypha_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub search_apocrypha_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub search_apocrypha_separator: TemplateChild<gtk::Separator>,
        #[template_child]
        pub search_nt_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub search_nt_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub status_sort_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub result_count_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub sort_canonical_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub sort_relevance_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub results_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub results_scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub results_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub load_more_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub search_spinner: TemplateChild<gtk::Spinner>,
        #[template_child]
        pub searching_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub load_more_spinner_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub load_more_spinner: TemplateChild<gtk::Spinner>,

        pub active_bible: RefCell<String>,
        pub selected_filter_book: RefCell<Option<String>>,
        pub search_session: RefCell<Option<SearchSession>>,
        pub shown_count: Cell<usize>,
        pub last_rendered_tier: Cell<Option<Tier>>,
        pub generation: Cell<u64>,
        pub current_sort: Cell<SortMode>,
        pub settings: gio::Settings,
    }

    impl Default for SpathaSearchDialog {
        fn default() -> Self {
            Self {
                search_entry: TemplateChild::default(),
                book_picker_button: TemplateChild::default(),
                book_picker_popover: TemplateChild::default(),
                book_picker_scrolled_window: TemplateChild::default(),
                all_books_button: TemplateChild::default(),
                search_ot_label: TemplateChild::default(),
                search_ot_flowbox: TemplateChild::default(),
                search_ot_separator: TemplateChild::default(),
                search_apocrypha_label: TemplateChild::default(),
                search_apocrypha_flowbox: TemplateChild::default(),
                search_apocrypha_separator: TemplateChild::default(),
                search_nt_label: TemplateChild::default(),
                search_nt_flowbox: TemplateChild::default(),
                status_sort_box: TemplateChild::default(),
                result_count_label: TemplateChild::default(),
                sort_canonical_button: TemplateChild::default(),
                sort_relevance_button: TemplateChild::default(),
                results_stack: TemplateChild::default(),
                results_scrolled_window: TemplateChild::default(),
                results_list: TemplateChild::default(),
                load_more_button: TemplateChild::default(),
                search_spinner: TemplateChild::default(),
                searching_label: TemplateChild::default(),
                load_more_spinner_box: TemplateChild::default(),
                load_more_spinner: TemplateChild::default(),

                active_bible: RefCell::new("KJV".to_string()),
                selected_filter_book: RefCell::new(None),
                search_session: RefCell::new(None),
                shown_count: Cell::new(0),
                last_rendered_tier: Cell::new(None),
                generation: Cell::new(0),
                current_sort: Cell::new(SortMode::Canonical),
                settings: gio::Settings::new(crate::config::BASE_ID),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaSearchDialog {
        const NAME: &'static str = "SpathaSearchDialog";
        type Type = super::SpathaSearchDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for SpathaSearchDialog {
        fn signals() -> &'static [glib::subclass::Signal] {
            use once_cell::sync::Lazy;
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![glib::subclass::Signal::builder("passage-selected")
                    .param_types([String::static_type(), u32::static_type(), u32::static_type()])
                    .build()]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            crate::i18n::localize_widget_tree(&*self.obj());
            crate::ui::add_close_shortcut(&*self.obj());
            self.obj().setup_search();
        }
    }

    impl WidgetImpl for SpathaSearchDialog {}
    impl AdwDialogImpl for SpathaSearchDialog {}
}

glib::wrapper! {
    pub struct SpathaSearchDialog(ObjectSubclass<imp::SpathaSearchDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for SpathaSearchDialog {
    fn default() -> Self {
        Self::new("KJV")
    }
}

impl SpathaSearchDialog {
    pub fn new(active_bible: &str) -> Self {
        let dialog: Self = glib::Object::builder().build();
        *dialog.imp().active_bible.borrow_mut() = active_bible.to_string();
        dialog.setup_book_picker();
        dialog
    }

    fn setup_book_picker(&self) {
        let imp = self.imp();

        self.update_book_buttons();

        let dialog = self.clone();
        imp.all_books_button.connect_clicked(move |_| {
            dialog.set_filter_book(None);
            dialog.imp().book_picker_popover.popdown();
        });
    }

    pub fn set_active_bible(&self, active_bible: &str) {
        *self.imp().active_bible.borrow_mut() = active_bible.to_string();
        self.update_book_buttons();
        self.trigger_search();
    }

    pub fn update_book_buttons(&self) {
        let imp = self.imp();
        let bible = imp.active_bible.borrow().clone();
        let books = crate::backend::bible_db::BibleDb::get_books_for_module(&bible);

        // Clear existing children
        while let Some(child) = imp.search_ot_flowbox.first_child() {
            imp.search_ot_flowbox.remove(&child);
        }
        while let Some(child) = imp.search_apocrypha_flowbox.first_child() {
            imp.search_apocrypha_flowbox.remove(&child);
        }
        while let Some(child) = imp.search_nt_flowbox.first_child() {
            imp.search_nt_flowbox.remove(&child);
        }

        let mut ot_count = 0;
        let mut apocrypha_count = 0;
        let mut nt_count = 0;

        for book in books {
            if let Some(static_book) = crate::backend::verse_key::find_book(&book.name) {
                let btn = self.create_book_button(static_book);
                match static_book.testament {
                    Testament::OldTestament => {
                        imp.search_ot_flowbox.append(&btn);
                        ot_count += 1;
                    }
                    Testament::Apocrypha => {
                        imp.search_apocrypha_flowbox.append(&btn);
                        apocrypha_count += 1;
                    }
                    Testament::NewTestament => {
                        imp.search_nt_flowbox.append(&btn);
                        nt_count += 1;
                    }
                }
            }
        }

        imp.search_ot_label.set_visible(ot_count > 0);
        imp.search_ot_flowbox.set_visible(ot_count > 0);
        imp.search_ot_separator.set_visible(ot_count > 0 && (apocrypha_count > 0 || nt_count > 0));

        imp.search_apocrypha_label.set_visible(apocrypha_count > 0);
        imp.search_apocrypha_flowbox.set_visible(apocrypha_count > 0);
        imp.search_apocrypha_separator.set_visible(apocrypha_count > 0 && nt_count > 0);

        imp.search_nt_label.set_visible(nt_count > 0);
        imp.search_nt_flowbox.set_visible(nt_count > 0);

        self.update_book_selection_styles();
    }

    fn update_book_selection_styles(&self) {
        let imp = self.imp();
        let selected = imp.selected_filter_book.borrow().clone();

        if selected.is_none() {
            imp.all_books_button.add_css_class("selected");
        } else {
            imp.all_books_button.remove_css_class("selected");
        }

        for flowbox in [
            &*imp.search_ot_flowbox,
            &*imp.search_apocrypha_flowbox,
            &*imp.search_nt_flowbox,
        ] {
            let mut child = flowbox.first_child();
            while let Some(widget) = child {
                if let Some(btn) = widget
                    .downcast_ref::<gtk::FlowBoxChild>()
                    .and_then(|c| c.child())
                    .and_then(|c| c.downcast::<gtk::Button>().ok())
                {
                    let is_selected = selected.is_some()
                        && Some(btn.widget_name().as_str()) == selected.as_deref();
                    if is_selected {
                        btn.add_css_class("selected");
                    } else {
                        btn.remove_css_class("selected");
                    }
                }
                child = widget.next_sibling();
            }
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

        let dialog = self.clone();
        btn.connect_clicked(move |_| {
            dialog.set_filter_book(Some(book.name));
            dialog.imp().book_picker_popover.popdown();
        });

        btn
    }

    pub fn set_filter_book(&self, book: Option<&str>) {
        let imp = self.imp();
        let target = book.and_then(|name| {
            let n = name.trim();
            if n.is_empty() || n.eq_ignore_ascii_case("all books") {
                None
            } else {
                let canonical = BIBLE_BOOKS
                    .iter()
                    .find(|b| b.name.eq_ignore_ascii_case(n) || b.osis_name.eq_ignore_ascii_case(n))
                    .map(|b| b.name)
                    .unwrap_or(n);
                Some(canonical.to_string())
            }
        });

        *imp.selected_filter_book.borrow_mut() = target.clone();
        if let Some(ref name) = target {
            imp.book_picker_button.set_label(&crate::i18n::book_name(name));
        } else {
            imp.book_picker_button
                .set_label(&crate::i18n::tr("All Books"));
        }
        self.update_book_selection_styles();

        self.trigger_search();
    }

    pub fn filter_book(&self) -> Option<String> {
        self.imp().selected_filter_book.borrow().clone()
    }

    fn setup_search(&self) {
        let imp = self.imp();

        // Initialize sort order from GSettings
        let saved_sort = imp.settings.string("search-sort-order");
        let initial_sort = if saved_sort.as_str() == "relevance" {
            imp.sort_relevance_button.set_active(true);
            SortMode::Relevance
        } else {
            imp.sort_canonical_button.set_active(true);
            SortMode::Canonical
        };
        imp.current_sort.set(initial_sort);

        let dialog_canon = self.clone();
        imp.sort_canonical_button.connect_toggled(move |btn| {
            if btn.is_active() {
                dialog_canon.set_sort_mode(SortMode::Canonical);
            }
        });

        let dialog_rel = self.clone();
        imp.sort_relevance_button.connect_toggled(move |btn| {
            if btn.is_active() {
                dialog_rel.set_sort_mode(SortMode::Relevance);
            }
        });

        let dialog_more = self.clone();
        imp.load_more_button.connect_clicked(move |_| {
            dialog_more.load_more();
        });

        let dialog_search = self.clone();
        imp.search_entry.connect_search_changed(move |_| {
            dialog_search.trigger_search();
        });

        let dialog_act = self.clone();
        imp.search_entry.connect_activate(move |_| {
            dialog_act.trigger_search();
        });

        // Close search dialog on Escape
        let dialog_weak_stop = self.downgrade();
        imp.search_entry.connect_stop_search(move |_| {
            if let Some(dialog) = dialog_weak_stop.upgrade() {
                if dialog.imp().book_picker_popover.is_visible() {
                    dialog.imp().book_picker_popover.popdown();
                } else {
                    dialog.close();
                }
            }
        });

        let key_controller = gtk::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let dialog_weak_key = self.downgrade();
        key_controller.connect_key_pressed(move |_, keyval, _, state| {
            let ctrl_or_alt = state.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            );
            if !ctrl_or_alt && keyval == gdk::Key::Escape {
                if let Some(dialog) = dialog_weak_key.upgrade() {
                    if dialog.imp().book_picker_popover.is_visible() {
                        dialog.imp().book_picker_popover.popdown();
                        return glib::Propagation::Stop;
                    }
                    dialog.close();
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        self.add_controller(key_controller);

        // Persist sort preference on dialog close
        let dialog_close = self.clone();
        self.connect_closure(
            "closed",
            false,
            glib::closure_local!(move |_: super::SpathaSearchDialog| {
                dialog_close.save_sort_preference();
            }),
        );
    }

    pub fn save_sort_preference(&self) {
        let mode_str = match self.imp().current_sort.get() {
            SortMode::Canonical => "canonical",
            SortMode::Relevance => "relevance",
        };
        let _ = self.imp().settings.set_string("search-sort-order", mode_str);
    }

    pub fn set_sort_mode(&self, mode: SortMode) {
        let imp = self.imp();
        imp.current_sort.set(mode);
        self.save_sort_preference();

        let has_session = if let Some(ref mut session) = *imp.search_session.borrow_mut() {
            session.set_sort(mode);
            true
        } else {
            false
        };

        if has_session {
            while let Some(child) = imp.results_list.first_child() {
                imp.results_list.remove(&child);
            }
            imp.shown_count.set(0);
            imp.last_rendered_tier.set(None);
            self.render_next_page(20);
            imp.results_scrolled_window.vadjustment().set_value(0.0);
        }
    }

    pub fn trigger_search(&self) {
        let imp = self.imp();
        let query = imp.search_entry.text().trim().to_string();
        let book_filter = imp.selected_filter_book.borrow().clone();

        if query.is_empty() && book_filter.is_none() {
            *imp.search_session.borrow_mut() = None;
            while let Some(child) = imp.results_list.first_child() {
                imp.results_list.remove(&child);
            }
            imp.shown_count.set(0);
            imp.last_rendered_tier.set(None);
            imp.status_sort_box.set_visible(false);
            imp.load_more_button.set_visible(false);
            imp.load_more_spinner_box.set_visible(false);
            imp.search_spinner.set_spinning(false);
            imp.results_stack.set_visible_child_name("placeholder");
            return;
        }

        let gen = imp.generation.get().wrapping_add(1);
        imp.generation.set(gen);

        // Immediately show the searching throbber and message
        imp.status_sort_box.set_visible(false);
        imp.load_more_button.set_visible(false);
        imp.load_more_spinner_box.set_visible(false);
        imp.search_spinner.set_spinning(true);

        let search_msg = if let Some(ref filter) = book_filter {
            let book = crate::i18n::book_name(filter);
            if query.is_empty() {
                crate::i18n::tr_fmt("Loading {}…", &[book.as_str()])
            } else {
                crate::i18n::tr_fmt(
                    "Searching for “{}” in {}…",
                    &[query.as_str(), book.as_str()],
                )
            }
        } else {
            crate::i18n::tr_fmt("Searching for “{}”…", &[query.as_str()])
        };
        imp.searching_label.set_label(&search_msg);
        imp.results_stack.set_visible_child_name("searching");

        let bible = imp.active_bible.borrow().clone();
        let sort_mode = imp.current_sort.get();
        let dialog_weak = self.downgrade();

        glib::spawn_future_local(async move {
            let query_for_search = query.clone();
            let book_filter_for_search = book_filter.clone();
            let bible_for_search = bible.clone();

            let search_res = gio::spawn_blocking(move || {
                crate::backend::search::run_search(&bible_for_search, &query_for_search, book_filter_for_search.as_deref())
            }).await;

            let Some(dialog) = dialog_weak.upgrade() else {
                return;
            };

            // Drop stale results
            if dialog.imp().generation.get() != gen {
                return;
            }

            dialog.imp().search_spinner.set_spinning(false);

            let Ok(mut session) = search_res else {
                *dialog.imp().search_session.borrow_mut() = None;
                while let Some(child) = dialog.imp().results_list.first_child() {
                    dialog.imp().results_list.remove(&child);
                }
                dialog.imp().status_sort_box.set_visible(false);
                dialog.imp().load_more_button.set_visible(false);
                dialog.imp().load_more_spinner_box.set_visible(false);
                dialog.imp().results_stack.set_visible_child_name("no-results");
                return;
            };

            session.set_sort(sort_mode);
            let total = session.total();

            while let Some(child) = dialog.imp().results_list.first_child() {
                dialog.imp().results_list.remove(&child);
            }
            dialog.imp().shown_count.set(0);
            dialog.imp().last_rendered_tier.set(None);

            if total == 0 {
                *dialog.imp().search_session.borrow_mut() = None;
                dialog.imp().status_sort_box.set_visible(false);
                dialog.imp().load_more_button.set_visible(false);
                dialog.imp().load_more_spinner_box.set_visible(false);
                dialog.imp().results_stack.set_visible_child_name("no-results");
            } else {
                *dialog.imp().search_session.borrow_mut() = Some(session);
                dialog.imp().result_count_label.set_label(&format_count(total));
                dialog.imp().status_sort_box.set_visible(true);
                dialog.imp().results_stack.set_visible_child_name("results");
                dialog.render_next_page(20);
                dialog.imp().results_scrolled_window.vadjustment().set_value(0.0);
            }
        });
    }

    pub fn load_more(&self) {
        let imp = self.imp();
        let session_opt = imp.search_session.borrow().clone();
        let Some(session) = session_opt else {
            imp.load_more_button.set_visible(false);
            imp.load_more_spinner_box.set_visible(false);
            return;
        };

        let start = imp.shown_count.get();
        let total = session.total();
        if start >= total {
            imp.load_more_button.set_visible(false);
            imp.load_more_spinner_box.set_visible(false);
            return;
        }

        // Show spinner and message stating it's loading more results
        imp.load_more_button.set_visible(false);
        imp.load_more_spinner.set_spinning(true);
        imp.load_more_spinner_box.set_visible(true);

        let gen = imp.generation.get();
        let dialog_weak = self.downgrade();

        glib::spawn_future_local(async move {
            let hits = gio::spawn_blocking(move || {
                session.fetch_page(start, 20)
            }).await.unwrap_or_default();

            let Some(dialog) = dialog_weak.upgrade() else {
                return;
            };

            if dialog.imp().generation.get() != gen {
                return;
            }

            dialog.imp().load_more_spinner.set_spinning(false);
            dialog.imp().load_more_spinner_box.set_visible(false);

            dialog.append_hits(hits);
        });
    }

    pub fn render_next_page(&self, page_size: usize) {
        let imp = self.imp();
        let session_opt = imp.search_session.borrow().clone();
        let Some(session) = session_opt else {
            imp.load_more_button.set_visible(false);
            imp.load_more_spinner_box.set_visible(false);
            return;
        };

        let start = imp.shown_count.get();
        let total = session.total();
        if start >= total {
            imp.load_more_button.set_visible(false);
            imp.load_more_spinner_box.set_visible(false);
            return;
        }

        let hits = session.fetch_page(start, page_size);
        self.append_hits(hits);
    }

    fn append_hits(&self, hits: Vec<crate::backend::search::VerseRow>) {
        let imp = self.imp();
        let session_opt = imp.search_session.borrow().clone();
        let Some(session) = session_opt else {
            return;
        };

        let start = imp.shown_count.get();
        let total = session.total();
        let n = hits.len();
        let highlight_set = session.highlight_set();

        for hit in hits {
            let last_tier = imp.last_rendered_tier.get();
            if Some(hit.tier) != last_tier {
                imp.last_rendered_tier.set(Some(hit.tier));
                if let Some(header_title) = hit.tier.header_title() {
                    let already_showed_fuzzy = matches!(last_tier, Some(Tier::Fuzzy1) | Some(Tier::Fuzzy2));
                    let is_fuzzy = matches!(hit.tier, Tier::Fuzzy1 | Tier::Fuzzy2);
                    if !(already_showed_fuzzy && is_fuzzy) {
                        let header_row = adw::ActionRow::builder()
                            .title(crate::i18n::tr(header_title))
                            .activatable(false)
                            .selectable(false)
                            .build();
                        header_row.add_css_class("dim-label");
                        header_row.add_css_class("heading");
                        imp.results_list.append(&header_row);
                    }
                }
            }

            let highlighted = crate::backend::search::highlight_markup(&hit.text, highlight_set, hit.tier);
            let ref_str = crate::i18n::tr_reference(&hit.to_string());

            let row = adw::ActionRow::builder()
                .title(&ref_str)
                .subtitle(&highlighted)
                .subtitle_lines(0)
                .activatable(true)
                .build();

            let vk_book = hit.book.clone();
            let vk_chapter = hit.chapter;
            let vk_verse = hit.verse;
            let dialog = self.clone();
            row.connect_activated(move |_| {
                dialog.emit_by_name::<()>(
                    "passage-selected",
                    &[&vk_book, &vk_chapter, &vk_verse],
                );
                dialog.close();
            });

            imp.results_list.append(&row);
        }

        let new_shown = start + n;
        imp.shown_count.set(new_shown);
        imp.load_more_button.set_visible(new_shown < total);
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
}

fn format_count(total: usize) -> String {
    if total == 1 {
        crate::i18n::tr("1 verse found")
    } else {
        let count_str = format_thousands(total);
        crate::i18n::tr_fmt("{} verses found", &[count_str.as_str()])
    }
}

fn format_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    let len = s.len();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dialog_content_is_localized() {
        crate::ui::run_gtk_test(|| {
            let dlg = SpathaSearchDialog::default();
            crate::i18n::localize_widget_tree_for_lang("es", &dlg);
            let text = "Type a word or phrase (e.g. light, beginning, love)...";
            assert_eq!(
                dlg.imp().search_entry.placeholder_text().unwrap().as_str(),
                crate::i18n::tr_for_lang("es", text)
            );
        });
    }

    #[track_caller]
    fn pump_until<F: Fn() -> bool>(cond: F) {
        let ctx = glib::MainContext::default();
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(5) {
            while ctx.iteration(false) {}
            if cond() {
                // Pump a few extra iterations to let pending UI updates settle
                for _ in 0..5 {
                    while ctx.iteration(false) {}
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("Timed out waiting for condition in UI test");
    }

    fn count_result_rows(list: &gtk::ListBox) -> usize {
        let mut count = 0;
        let mut child = list.first_child();
        while let Some(w) = child {
            if let Some(row) = w.downcast_ref::<adw::ActionRow>() {
                if row.is_activatable() {
                    count += 1;
                }
            }
            child = w.next_sibling();
        }
        count
    }

    #[test]
    fn test_search_dialog_filter_and_search() {
        crate::ui::run_gtk_test(|| {
            let _ = crate::backend::bible_db::BibleDb::ensure_search_index("KJV", &[]);
            let dialog = SpathaSearchDialog::new("KJV");
            let imp = dialog.imp();

            imp.search_entry.set_text("beginning");
            dialog.trigger_search();
            pump_until(|| imp.results_stack.visible_child_name().as_deref() == Some("results"));

            let count_all = count_result_rows(&imp.results_list);
            assert_eq!(count_all, 20, "Broad search should show first 20 results");
            assert!(imp.load_more_button.is_visible(), "Should show 'Show 20 more' button");

            // Now select Genesis filter
            let expected_gen = crate::backend::search::run_search("KJV", "beginning", Some("Genesis")).total().min(20);
            dialog.set_filter_book(Some("Genesis"));
            pump_until(|| imp.results_stack.visible_child_name().as_deref() == Some("results") && count_result_rows(&imp.results_list) == expected_gen);
            assert_eq!(count_result_rows(&imp.results_list), expected_gen);

            // Now select John filter
            let expected_john = crate::backend::search::run_search("KJV", "beginning", Some("John")).total().min(20);
            dialog.set_filter_book(Some("John"));
            pump_until(|| imp.results_stack.visible_child_name().as_deref() == Some("results") && count_result_rows(&imp.results_list) == expected_john);
            assert_eq!(count_result_rows(&imp.results_list), expected_john);

            // Test empty query with a specific book filter: should list verses from that book
            imp.search_entry.set_text("");
            dialog.trigger_search();
            pump_until(|| count_result_rows(&imp.results_list) == 20);
            assert_eq!(count_result_rows(&imp.results_list), 20, "Selecting a book with empty query should show book verses");

            // Selecting "All Books" (None) with empty query returns to placeholder
            dialog.set_filter_book(None);
            pump_until(|| imp.results_stack.visible_child_name().as_deref() == Some("placeholder"));

            // Test user workflow: type "Jesus" then change filter to "Luke"
            imp.search_entry.set_text("Jesus");
            dialog.set_filter_book(Some("Luke"));
            pump_until(|| imp.results_stack.visible_child_name().as_deref() == Some("results"));
            assert!(count_result_rows(&imp.results_list) > 0, "Searching for Jesus with Luke filter must find verses");

            // Test user workflow: type "fool" and select "All Books"
            imp.search_entry.set_text("fool");
            dialog.set_filter_book(None);
            assert_eq!(imp.results_stack.visible_child_name().as_deref(), Some("searching"));
            assert!(imp.search_spinner.is_spinning());
            assert!(imp.searching_label.label().contains("fool"));

            pump_until(|| imp.results_stack.visible_child_name().as_deref() == Some("results"));
            assert!(!imp.search_spinner.is_spinning());
            assert_eq!(count_result_rows(&imp.results_list), 20, "Searching for fool across all books shows first 20 results");

            // Test pagination: click "Show 20 more"
            imp.load_more_button.emit_clicked();
            pump_until(|| count_result_rows(&imp.results_list) == 40);
            assert_eq!(count_result_rows(&imp.results_list), 40, "Paging should show 40 rows");
            assert!(!imp.load_more_spinner.is_spinning());
            assert!(!imp.load_more_spinner_box.is_visible());

            // Test sort toggle with active session
            dialog.set_sort_mode(SortMode::Relevance);
            assert_eq!(imp.current_sort.get(), SortMode::Relevance);
            assert_eq!(imp.settings.string("search-sort-order").as_str(), "relevance");
            assert_eq!(count_result_rows(&imp.results_list), 20);

            dialog.set_sort_mode(SortMode::Canonical);
            assert_eq!(imp.current_sort.get(), SortMode::Canonical);
            assert_eq!(imp.settings.string("search-sort-order").as_str(), "canonical");
            assert_eq!(count_result_rows(&imp.results_list), 20);
        });
    }

    #[test]
    fn test_search_dialog_book_picker_grid() {
        crate::ui::run_gtk_test(|| {
            let dialog = SpathaSearchDialog::new("KJV");
            let imp = dialog.imp();

            // Check button initial label
            assert_eq!(imp.book_picker_button.label().as_deref(), Some("All Books"));

            // Count OT flowbox buttons
            let mut ot_count = 0;
            let mut child = imp.search_ot_flowbox.first_child();
            while let Some(w) = child {
                if let Some(fb_child) = w.downcast_ref::<gtk::FlowBoxChild>() {
                    if let Some(btn) = fb_child.child().and_then(|c| c.downcast::<gtk::Button>().ok()) {
                        if ot_count == 0 {
                            assert_eq!(btn.label().as_deref(), Some("Gen"));
                            assert_eq!(btn.tooltip_text().as_deref(), Some("Genesis"));
                        }
                        ot_count += 1;
                    }
                }
                child = w.next_sibling();
            }
            assert_eq!(ot_count, 39, "Search OT grid should have 39 books");

            // Count NT flowbox buttons
            let mut nt_count = 0;
            let mut child = imp.search_nt_flowbox.first_child();
            while let Some(w) = child {
                if let Some(fb_child) = w.downcast_ref::<gtk::FlowBoxChild>() {
                    if let Some(btn) = fb_child.child().and_then(|c| c.downcast::<gtk::Button>().ok()) {
                        if nt_count == 0 {
                            assert_eq!(btn.label().as_deref(), Some("Matt"));
                            assert_eq!(btn.tooltip_text().as_deref(), Some("Matthew"));
                        }
                        nt_count += 1;
                    }
                }
                child = w.next_sibling();
            }
            assert_eq!(nt_count, 27, "Search NT grid should have 27 books");

            // Selecting a book updates the menu button label and active button highlight
            dialog.set_filter_book(Some("Rom"));
            assert_eq!(imp.book_picker_button.label().as_deref(), Some("Romans"));
            assert!(!imp.all_books_button.has_css_class("selected"));
            let mut rom_selected = false;
            let mut child = imp.search_nt_flowbox.first_child();
            while let Some(w) = child {
                if let Some(btn) = w
                    .downcast_ref::<gtk::FlowBoxChild>()
                    .and_then(|c| c.child())
                    .and_then(|c| c.downcast::<gtk::Button>().ok())
                {
                    if btn.tooltip_text().as_deref() == Some("Romans") {
                        rom_selected = btn.has_css_class("selected");
                    } else {
                        assert!(!btn.has_css_class("selected"));
                    }
                }
                child = w.next_sibling();
            }
            assert!(rom_selected, "Romans button should be marked selected");

            // Selecting all books reverts label and highlight
            dialog.set_filter_book(None);
            assert_eq!(imp.book_picker_button.label().as_deref(), Some("All Books"));
            assert!(imp.all_books_button.has_css_class("selected"));

            // Verify scripture book picker popover in search dialog dynamically fits all books
            let display = gtk::gdk::Display::default();
            let css_provider = display.as_ref().map(|d| {
                let p = gtk::CssProvider::new();
                p.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    d,
                    &p,
                    gtk::STYLE_PROVIDER_PRIORITY_USER,
                );
                p
            });
            struct ProviderDrop(Option<(gtk::gdk::Display, gtk::CssProvider)>);
            impl Drop for ProviderDrop {
                fn drop(&mut self) {
                    if let Some((d, p)) = &self.0 {
                        gtk::style_context_remove_provider_for_display(d, p);
                    }
                }
            }
            let _css_guard = ProviderDrop(display.zip(css_provider));

            assert_eq!(
                imp.book_picker_popover.height_request(),
                -1,
                "Search book picker popover should not hardcode height-request"
            );
            assert!(imp.book_picker_scrolled_window.propagates_natural_height());
            assert_eq!(imp.book_picker_scrolled_window.max_content_height(), -1);
            assert_eq!(
                imp.book_picker_scrolled_window.vscrollbar_policy(),
                gtk::PolicyType::Automatic
            );

            let books_box = imp.search_ot_flowbox.parent().unwrap();
            let outer_box = imp.book_picker_popover.child().unwrap();
            let (_, bb_nat_h, _, _) = books_box.measure(gtk::Orientation::Vertical, 496);
            let (sw_min_h, sw_nat_h, _, _) = imp
                .book_picker_scrolled_window
                .measure(gtk::Orientation::Vertical, 500);
            let (outer_min_h, outer_nat_h, _, _) =
                outer_box.measure(gtk::Orientation::Vertical, 508);
            let (_, all_books_nat_h, _, _) =
                imp.all_books_button.measure(gtk::Orientation::Vertical, 500);

            assert_eq!(
                imp.book_picker_popover.width_request(),
                524,
                "Search book picker popover should use compact 524px width"
            );
            assert_eq!(imp.search_ot_flowbox.max_children_per_line(), 8);
            assert_eq!(imp.search_nt_flowbox.max_children_per_line(), 8);
            assert!(
                outer_nat_h < 480,
                "Compact search book picker content height ({}) should be under 480px",
                outer_nat_h
            );

            assert!(
                sw_nat_h >= bb_nat_h,
                "Search ScrolledWindow natural height ({}) should fit books box ({})",
                sw_nat_h,
                bb_nat_h
            );
            assert!(
                sw_min_h < bb_nat_h,
                "Search ScrolledWindow minimum height ({}) must stay < books box ({}) so small screens can scroll",
                sw_min_h,
                bb_nat_h
            );
            assert!(
                outer_nat_h >= all_books_nat_h + bb_nat_h,
                "Search popover content natural height ({}) should fit All Books button ({}) + books ({})",
                outer_nat_h,
                all_books_nat_h,
                bb_nat_h
            );
            assert!(
                outer_min_h < outer_nat_h,
                "Search popover content minimum height ({}) must stay < natural height ({})",
                outer_min_h,
                outer_nat_h
            );

            // Verify Apocrypha is hidden for KJV
            assert!(!imp.search_apocrypha_label.property::<bool>("visible"), "Apocrypha section should be hidden for KJV");
            assert!(!imp.search_apocrypha_flowbox.property::<bool>("visible"));

            // Verify search dialog content height is large enough to contain the book picker popover
            assert!(dialog.content_height() >= 760, "Search dialog content height ({}) should be at least 760", dialog.content_height());

            // Switch to KJVA and verify 14 Apocrypha books appear
            dialog.set_active_bible("KJVA");
            assert!(imp.search_apocrypha_label.property::<bool>("visible"), "Apocrypha section should be visible for KJVA");
            assert!(imp.search_apocrypha_flowbox.property::<bool>("visible"));

            let mut apo_count = 0;
            let mut child = imp.search_apocrypha_flowbox.first_child();
            while let Some(w) = child {
                if let Some(fb_child) = w.downcast_ref::<gtk::FlowBoxChild>() {
                    if let Some(_) = fb_child.child().and_then(|c| c.downcast::<gtk::Button>().ok()) {
                        apo_count += 1;
                    }
                }
                child = w.next_sibling();
            }
            assert_eq!(apo_count, 14, "Search Apocrypha grid should have 14 books for KJVA");

            let (_, kjva_bb_nat_h, _, _) = books_box.measure(gtk::Orientation::Vertical, 496);
            let (kjva_sw_min_h, kjva_sw_nat_h, _, _) = imp
                .book_picker_scrolled_window
                .measure(gtk::Orientation::Vertical, 500);
            assert!(
                kjva_sw_nat_h > sw_nat_h,
                "Search KJVA ScrolledWindow natural height ({}) should grow beyond KJV ({})",
                kjva_sw_nat_h,
                sw_nat_h
            );
            assert!(
                kjva_sw_nat_h >= kjva_bb_nat_h,
                "Search KJVA ScrolledWindow natural height ({}) should fit KJVA books box ({})",
                kjva_sw_nat_h,
                kjva_bb_nat_h
            );
            assert!(
                kjva_sw_min_h < kjva_bb_nat_h,
                "Search KJVA ScrolledWindow minimum height ({}) must stay shrinkable (< {})",
                kjva_sw_min_h,
                kjva_bb_nat_h
            );

            // Switch back to KJV and verify hidden
            dialog.set_active_bible("KJV");
            assert!(!imp.search_apocrypha_label.property::<bool>("visible"), "Apocrypha section should be hidden again for KJV");
            assert!(!imp.search_apocrypha_flowbox.property::<bool>("visible"));
        });
    }

    #[test]
    fn test_search_dialog_escape_closes_dialog() {
        crate::ui::run_gtk_test(|| {
            let win = gtk::Window::new();
            let dialog = SpathaSearchDialog::new("KJV");
            dialog.present(Some(&win));

            let closed = std::rc::Rc::new(std::cell::Cell::new(false));
            let closed_clone = closed.clone();
            dialog.connect_closure(
                "closed",
                false,
                glib::closure_local!(move |_: super::SpathaSearchDialog| {
                    closed_clone.set(true);
                }),
            );

            // Test stop-search on search_entry closes the dialog
            let imp = dialog.imp();
            imp.search_entry.emit_by_name::<()>("stop-search", &[]);
            assert!(closed.get(), "SearchEntry stop-search signal should close the dialog");

            // Test key controller on dialog
            let win2 = gtk::Window::new();
            let dialog2 = SpathaSearchDialog::new("KJV");
            dialog2.present(Some(&win2));

            let closed2 = std::rc::Rc::new(std::cell::Cell::new(false));
            let closed2_clone = closed2.clone();
            dialog2.connect_closure(
                "closed",
                false,
                glib::closure_local!(move |_: super::SpathaSearchDialog| {
                    closed2_clone.set(true);
                }),
            );

            let mut key_ctrl: Option<gtk::EventControllerKey> = None;
            let controller_list = dialog2.observe_controllers();
            for i in 0..controller_list.n_items() {
                if let Some(item) = controller_list.item(i) {
                    if let Ok(kc) = item.downcast::<gtk::EventControllerKey>() {
                        key_ctrl = Some(kc);
                        break;
                    }
                }
            }
            assert!(key_ctrl.is_some(), "Dialog should have an EventControllerKey attached");
            let kc = key_ctrl.unwrap();
            assert_eq!(kc.propagation_phase(), gtk::PropagationPhase::Capture);

            let handled: bool = kc.emit_by_name("key-pressed", &[&gdk::Key::Escape, &9u32, &gdk::ModifierType::empty()]);
            assert!(handled, "Escape key should be handled");
            assert!(closed2.get(), "Escape key should have closed dialog2");

            // Test popover dismiss before dialog close
            let win3 = gtk::Window::new();
            let dialog3 = SpathaSearchDialog::new("KJV");
            dialog3.present(Some(&win3));

            let closed3 = std::rc::Rc::new(std::cell::Cell::new(false));
            let closed3_clone = closed3.clone();
            dialog3.connect_closure(
                "closed",
                false,
                glib::closure_local!(move |_: super::SpathaSearchDialog| {
                    closed3_clone.set(true);
                }),
            );

            dialog3.imp().book_picker_popover.popup();
            assert!(dialog3.imp().book_picker_popover.is_visible());

            let mut kc3: Option<gtk::EventControllerKey> = None;
            let controller_list3 = dialog3.observe_controllers();
            for i in 0..controller_list3.n_items() {
                if let Some(item) = controller_list3.item(i) {
                    if let Ok(kc) = item.downcast::<gtk::EventControllerKey>() {
                        kc3 = Some(kc);
                        break;
                    }
                }
            }
            let kc3 = kc3.unwrap();
            let handled: bool = kc3.emit_by_name("key-pressed", &[&gdk::Key::Escape, &9u32, &gdk::ModifierType::empty()]);
            assert!(handled);
            assert!(!dialog3.imp().book_picker_popover.is_visible(), "Popover should have closed");
            assert!(!closed3.get(), "Dialog should not have closed yet while popover was open");

            // Second Escape closes the dialog
            let handled: bool = kc3.emit_by_name("key-pressed", &[&gdk::Key::Escape, &9u32, &gdk::ModifierType::empty()]);
            assert!(handled);
            assert!(closed3.get(), "Dialog should now be closed");
        });
    }
}
