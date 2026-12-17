use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use gtk::CompositeTemplate;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::backend::{UserDataManager, VerseNote};

pub fn format_friendly_date(sqlite_timestamp: &str) -> String {
    let date_part = sqlite_timestamp
        .split_whitespace()
        .next()
        .unwrap_or(sqlite_timestamp);
    let parts: Vec<&str> = date_part.split('-').collect();
    if parts.len() == 3 {
        if let (Ok(year), Ok(month), Ok(day)) = (
            parts[0].parse::<i32>(),
            parts[1].parse::<u32>(),
            parts[2].parse::<u32>(),
        ) {
            let month_str = match month {
                1 => "Jan",
                2 => "Feb",
                3 => "Mar",
                4 => "Apr",
                5 => "May",
                6 => "Jun",
                7 => "Jul",
                8 => "Aug",
                9 => "Sep",
                10 => "Oct",
                11 => "Nov",
                12 => "Dec",
                _ => return date_part.to_string(),
            };
            let suffix = match day % 100 {
                11 | 12 | 13 => "th",
                _ => match day % 10 {
                    1 => "st",
                    2 => "nd",
                    3 => "rd",
                    _ => "th",
                },
            };
            return format!("{} {}{} {}", month_str, day, suffix, year);
        }
    }
    date_part.to_string()
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/io/github/noremacam/Spatha/ui/notes_manager_dialog.ui")]
    pub struct SpathaNotesManagerDialog {
        #[template_child]
        pub view_stack: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub books_column_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub books_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub chapters_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub chapters_column_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub chapters_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub chapter_notes_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub selected_chapter_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub miller_notes_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub miller_placeholder_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub miller_status_page: TemplateChild<adw::StatusPage>,

        #[template_child]
        pub date_notes_container: TemplateChild<gtk::Box>,

        #[template_child]
        pub notes_search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub search_count_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub search_sort_canonical_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub search_sort_date_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub search_results_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub search_results_list: TemplateChild<gtk::ListBox>,

        pub user_data: RefCell<Option<Rc<RefCell<UserDataManager>>>>,
        pub selected_book: RefCell<Option<String>>,
        pub selected_chapter: Cell<Option<u32>>,
        pub search_sort_by_date: Cell<bool>,
        pub search_date_ascending: Cell<bool>,
        pub is_updating_sort_buttons: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaNotesManagerDialog {
        const NAME: &'static str = "SpathaNotesManagerDialog";
        type Type = super::SpathaNotesManagerDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for SpathaNotesManagerDialog {
        fn signals() -> &'static [glib::subclass::Signal] {
            use once_cell::sync::Lazy;
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![glib::subclass::Signal::builder("note-selected")
                    .param_types([
                        String::static_type(),
                        u32::static_type(),
                        u32::static_type(),
                    ])
                    .build()]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            crate::i18n::localize_widget_tree(&*obj);
            crate::ui::add_close_shortcut(&*obj);

            // Search entry changed (both debounced search-changed and immediate text property notify)
            let dlg_search = obj.downgrade();
            self.notes_search_entry.connect_search_changed(move |_| {
                if let Some(dlg) = dlg_search.upgrade() {
                    dlg.refresh_search_results();
                }
            });
            let dlg_text = obj.downgrade();
            self.notes_search_entry.connect_notify_local(Some("text"), move |_, _| {
                if let Some(dlg) = dlg_text.upgrade() {
                    dlg.refresh_search_results();
                }
            });

            // Canonical sort button clicked
            let dlg_canon = obj.downgrade();
            self.search_sort_canonical_btn.connect_clicked(move |_| {
                if let Some(dlg) = dlg_canon.upgrade() {
                    let imp = dlg.imp();
                    if imp.is_updating_sort_buttons.get() {
                        return;
                    }
                    imp.is_updating_sort_buttons.set(true);
                    imp.search_sort_by_date.set(false);
                    imp.search_sort_canonical_btn.set_active(true);
                    imp.search_sort_date_btn.set_active(false);
                    imp.is_updating_sort_buttons.set(false);
                    dlg.refresh_search_results();
                }
            });

            // Date sort button clicked (toggles descending / ascending when clicked a second time)
            let dlg_date = obj.downgrade();
            self.search_sort_date_btn.connect_clicked(move |_| {
                if let Some(dlg) = dlg_date.upgrade() {
                    let imp = dlg.imp();
                    if imp.is_updating_sort_buttons.get() {
                        return;
                    }
                    imp.is_updating_sort_buttons.set(true);
                    if !imp.search_sort_by_date.get() {
                        // First click when switching from Canonical -> Date
                        imp.search_sort_by_date.set(true);
                        imp.search_date_ascending.set(false);
                    } else {
                        // Subsequent click while already in Date mode -> reverse order
                        let asc = !imp.search_date_ascending.get();
                        imp.search_date_ascending.set(asc);
                    }
                    let label = if imp.search_date_ascending.get() {
                        crate::i18n::tr("Date ↑")
                    } else {
                        crate::i18n::tr("Date ↓")
                    };
                    imp.search_sort_date_btn.set_label(&label);
                    imp.search_sort_date_btn.set_active(true);
                    imp.search_sort_canonical_btn.set_active(false);
                    imp.is_updating_sort_buttons.set(false);
                    dlg.refresh_search_results();
                }
            });

            // Focus search entry when switching to Search tab
            let dlg_tab = obj.downgrade();
            self.view_stack.connect_visible_child_name_notify(move |stack| {
                if let Some(dlg) = dlg_tab.upgrade() {
                    if stack.visible_child_name().as_deref() == Some("search") {
                        dlg.imp().notes_search_entry.grab_focus();
                    }
                }
            });
        }
    }

    impl WidgetImpl for SpathaNotesManagerDialog {}
    impl AdwDialogImpl for SpathaNotesManagerDialog {}
}

glib::wrapper! {
    pub struct SpathaNotesManagerDialog(ObjectSubclass<imp::SpathaNotesManagerDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl SpathaNotesManagerDialog {
    pub fn new(user_data: Rc<RefCell<UserDataManager>>) -> Self {
        let obj: Self = glib::Object::builder().build();
        *obj.imp().user_data.borrow_mut() = Some(user_data);
        obj.populate_books_column();
        obj.populate_date_view();
        obj.refresh_search_results();
        obj
    }

    pub fn populate_books_column(&self) {
        let imp = self.imp();
        while let Some(child) = imp.books_list.first_child() {
            imp.books_list.remove(&child);
        }

        let books = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().get_books_with_notes()
        } else {
            Vec::new()
        };

        if books.is_empty() {
            imp.books_column_box.set_visible(false);
            imp.chapters_revealer.set_reveal_child(false);
            imp.chapter_notes_revealer.set_reveal_child(false);
            imp.miller_placeholder_box.set_visible(true);
            imp.miller_status_page
                .set_title(&crate::i18n::tr("No Study Notes Yet"));
            imp.miller_status_page.set_description(Some(&crate::i18n::tr(
                "Select a verse in the reader to write your first study note.",
            )));
            return;
        }

        imp.books_column_box.set_visible(true);
        imp.miller_status_page
            .set_title(&crate::i18n::tr("Select a Book"));
        imp.miller_status_page.set_description(Some(&crate::i18n::tr(
            "Choose a book on the left to view chapters with study notes.",
        )));

        for (book_name, note_count) in books {
            let row = gtk::ListBoxRow::builder()
                .activatable(true)
                .selectable(true)
                .build();
            row.add_css_class("notes-miller-row");
            row.set_cursor_from_name(Some("pointer"));

            let hbox = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_top(8)
                .margin_bottom(8)
                .margin_start(10)
                .margin_end(10)
                .build();

            let title_lbl = gtk::Label::builder()
                .label(&book_name)
                .xalign(0.0)
                .hexpand(true)
                .build();
            title_lbl.add_css_class("notes-miller-item-title");

            let count_badge = gtk::Label::builder()
                .label(&format!("{}", note_count))
                .valign(gtk::Align::Center)
                .build();
            count_badge.add_css_class("notes-count-badge");

            hbox.append(&title_lbl);
            hbox.append(&count_badge);
            row.set_child(Some(&hbox));

            let dlg_weak = self.downgrade();
            let b_str = book_name.clone();
            let row_clone = row.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if let Some(dlg) = dlg_weak.upgrade() {
                    dlg.imp().books_list.select_row(Some(&row_clone));
                    dlg.select_book(&b_str);
                }
            });
            row.add_controller(click);

            let dlg_weak2 = self.downgrade();
            let b_str2 = book_name.clone();
            row.connect_activate(move |r| {
                if let Some(dlg) = dlg_weak2.upgrade() {
                    dlg.imp().books_list.select_row(Some(r));
                    dlg.select_book(&b_str2);
                }
            });

            imp.books_list.append(&row);
        }
    }

    pub fn select_book(&self, book: &str) {
        let imp = self.imp();
        *imp.selected_book.borrow_mut() = Some(book.to_string());
        imp.selected_chapter.set(None);

        imp.chapters_column_title
            .set_label(&crate::i18n::tr_fmt("{} Chapters", &[book]));
        imp.chapters_revealer.set_reveal_child(true);
        imp.chapter_notes_revealer.set_reveal_child(false);
        imp.miller_placeholder_box.set_visible(true);
        imp.miller_status_page
            .set_title(&crate::i18n::tr_fmt("Select a Chapter in {}", &[book]));
        imp.miller_status_page.set_description(Some(&crate::i18n::tr(
            "Choose a chapter from the middle column to view its study notes.",
        )));

        while let Some(child) = imp.chapters_list.first_child() {
            imp.chapters_list.remove(&child);
        }

        let chapters = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().get_chapters_with_notes(book)
        } else {
            Vec::new()
        };

        for (chapter_num, note_count) in chapters {
            let row = gtk::ListBoxRow::builder()
                .activatable(true)
                .selectable(true)
                .build();
            row.add_css_class("notes-miller-row");
            row.set_cursor_from_name(Some("pointer"));

            let hbox = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_top(8)
                .margin_bottom(8)
                .margin_start(10)
                .margin_end(10)
                .build();

            let ch_str = chapter_num.to_string();
            let title_lbl = gtk::Label::builder()
                .label(&crate::i18n::tr_fmt("Chapter {}", &[ch_str.as_str()]))
                .xalign(0.0)
                .hexpand(true)
                .build();
            title_lbl.add_css_class("notes-miller-item-title");

            let count_badge = gtk::Label::builder()
                .label(&format!("{}", note_count))
                .valign(gtk::Align::Center)
                .build();
            count_badge.add_css_class("notes-count-badge");

            hbox.append(&title_lbl);
            hbox.append(&count_badge);
            row.set_child(Some(&hbox));

            let dlg_weak = self.downgrade();
            let b_str = book.to_string();
            let row_clone = row.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if let Some(dlg) = dlg_weak.upgrade() {
                    dlg.imp().chapters_list.select_row(Some(&row_clone));
                    dlg.select_chapter(&b_str, chapter_num);
                }
            });
            row.add_controller(click);

            let dlg_weak2 = self.downgrade();
            let b_str2 = book.to_string();
            row.connect_activate(move |r| {
                if let Some(dlg) = dlg_weak2.upgrade() {
                    dlg.imp().chapters_list.select_row(Some(r));
                    dlg.select_chapter(&b_str2, chapter_num);
                }
            });

            imp.chapters_list.append(&row);
        }
    }

    pub fn select_chapter(&self, book: &str, chapter: u32) {
        let imp = self.imp();
        imp.selected_chapter.set(Some(chapter));
        let ch_str = chapter.to_string();
        imp.selected_chapter_label.set_label(&crate::i18n::tr_fmt(
            "Study Notes for {} {}",
            &[book, ch_str.as_str()],
        ));
        imp.miller_placeholder_box.set_visible(false);
        imp.chapter_notes_revealer.set_reveal_child(true);

        while let Some(child) = imp.miller_notes_list.first_child() {
            imp.miller_notes_list.remove(&child);
        }

        let notes = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().get_chapter_notes_detailed(book, chapter)
        } else {
            Vec::new()
        };

        for note in notes {
            let row = self.build_chapter_style_note_row(
                &note.verse_key.book,
                note.verse_key.chapter,
                note.verse_key.verse,
                &note.content,
            );
            imp.miller_notes_list.append(&row);
        }
    }

    fn build_chapter_style_note_row(
        &self,
        book: &str,
        chapter: u32,
        verse: u32,
        content: &str,
    ) -> gtk::ListBoxRow {
        let row = gtk::ListBoxRow::builder()
            .activatable(true)
            .selectable(false)
            .build();
        row.add_css_class("chapter-note-row");
        row.set_cursor_from_name(Some("pointer"));

        let box_layout = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .build();

        let verse_badge = gtk::Label::builder()
            .label(&format!("{}", verse))
            .valign(gtk::Align::Start)
            .xalign(0.0)
            .build();
        verse_badge.add_css_class("chapter-note-verse-num");
        verse_badge.add_css_class("accent");

        let content_label = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .build();
        if gtk::pango::parse_markup(content.trim(), '\0').is_ok() {
            content_label.set_markup(content.trim());
        } else {
            content_label.set_text(content.trim());
        }
        content_label.add_css_class("chapter-note-content");

        box_layout.append(&verse_badge);
        box_layout.append(&content_label);
        row.set_child(Some(&box_layout));

        self.attach_note_row_activation(&row, book, chapter, verse);
        row
    }

    fn build_full_reference_note_row(
        &self,
        note: &VerseNote,
        show_date_badge: bool,
    ) -> gtk::ListBoxRow {
        let row = gtk::ListBoxRow::builder()
            .activatable(true)
            .selectable(false)
            .build();
        row.add_css_class("chapter-note-row");
        row.set_cursor_from_name(Some("pointer"));

        let vbox = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(14)
            .margin_end(14)
            .build();

        let header_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();

        let ref_label = gtk::Label::builder()
            .label(&note.verse_key.to_string())
            .xalign(0.0)
            .hexpand(true)
            .build();
        ref_label.add_css_class("chapter-note-verse-num");
        ref_label.add_css_class("accent");

        header_box.append(&ref_label);

        if show_date_badge {
            let date_lbl = gtk::Label::builder()
                .label(&format_friendly_date(&note.updated_at))
                .xalign(1.0)
                .build();
            date_lbl.add_css_class("dim-label");
            date_lbl.add_css_class("caption");
            header_box.append(&date_lbl);
        }

        let content_label = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .hexpand(true)
            .build();
        if gtk::pango::parse_markup(note.content.trim(), '\0').is_ok() {
            content_label.set_markup(note.content.trim());
        } else {
            content_label.set_text(note.content.trim());
        }
        content_label.add_css_class("chapter-note-content");

        vbox.append(&header_box);
        vbox.append(&content_label);
        row.set_child(Some(&vbox));

        self.attach_note_row_activation(
            &row,
            &note.verse_key.book,
            note.verse_key.chapter,
            note.verse_key.verse,
        );
        row
    }

    fn attach_note_row_activation(
        &self,
        row: &gtk::ListBoxRow,
        book: &str,
        chapter: u32,
        verse: u32,
    ) {
        let dlg_weak = self.downgrade();
        let b_str = book.to_string();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            if let Some(dlg) = dlg_weak.upgrade() {
                dlg.emit_by_name::<()>("note-selected", &[&b_str, &chapter, &verse]);
            }
        });
        row.add_controller(click);

        let dlg_weak2 = self.downgrade();
        let b_str2 = book.to_string();
        row.connect_activate(move |_| {
            if let Some(dlg) = dlg_weak2.upgrade() {
                dlg.emit_by_name::<()>("note-selected", &[&b_str2, &chapter, &verse]);
            }
        });
    }

    pub fn populate_date_view(&self) {
        let imp = self.imp();
        while let Some(child) = imp.date_notes_container.first_child() {
            imp.date_notes_container.remove(&child);
        }

        let notes = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().get_all_notes_by_date(false)
        } else {
            Vec::new()
        };

        if notes.is_empty() {
            let status = adw::StatusPage::builder()
                .icon_name("x-office-calendar-symbolic")
                .title(crate::i18n::tr("No Study Notes Yet"))
                .description(crate::i18n::tr(
                    "Your study notes will appear here organized by date.",
                ))
                .build();
            imp.date_notes_container.append(&status);
            return;
        }

        let mut current_date_str: Option<String> = None;
        let mut current_list: Option<gtk::ListBox> = None;

        for note in notes {
            let friendly_date = format_friendly_date(&note.updated_at);
            if current_date_str.as_deref() != Some(friendly_date.as_str()) {
                current_date_str = Some(friendly_date.clone());

                let section_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(6)
                    .build();
                section_box.add_css_class("book-notes-chapter-section");

                let divider_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Center)
                    .margin_top(4)
                    .margin_bottom(2)
                    .build();
                divider_box.add_css_class("book-notes-chapter-divider");

                let date_label = gtk::Label::builder()
                    .label(&friendly_date)
                    .xalign(0.0)
                    .build();
                date_label.add_css_class("heading");
                date_label.add_css_class("book-notes-chapter-heading");

                let sep = gtk::Separator::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .hexpand(true)
                    .valign(gtk::Align::Center)
                    .build();

                divider_box.append(&date_label);
                divider_box.append(&sep);
                section_box.append(&divider_box);

                let list = gtk::ListBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .build();
                list.add_css_class("boxed-list");
                list.add_css_class("chapter-notes-list");

                section_box.append(&list);
                imp.date_notes_container.append(&section_box);
                current_list = Some(list);
            }

            if let Some(ref list) = current_list {
                let row = self.build_full_reference_note_row(&note, false);
                list.append(&row);
            }
        }
    }

    pub fn refresh_search_results(&self) {
        let imp = self.imp();
        while let Some(child) = imp.search_results_list.first_child() {
            imp.search_results_list.remove(&child);
        }

        let query = imp.notes_search_entry.text();
        let sort_by_date = imp.search_sort_by_date.get();
        let date_asc = imp.search_date_ascending.get();

        let matches = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().search_notes(query.as_str(), sort_by_date, date_asc)
        } else {
            Vec::new()
        };

        let count = matches.len();
        let count_text = if count == 1 {
            crate::i18n::tr("1 note")
        } else {
            let c_str = count.to_string();
            crate::i18n::tr_fmt("{} notes", &[c_str.as_str()])
        };
        imp.search_count_label.set_label(&count_text);

        if matches.is_empty() {
            imp.search_results_stack.set_visible_child_name("empty");
            return;
        }

        imp.search_results_stack.set_visible_child_name("results");
        for note in matches {
            let row = self.build_full_reference_note_row(&note, true);
            imp.search_results_list.append(&row);
        }
    }

    pub fn connect_note_selected<F: Fn(&Self, &str, u32, u32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("note-selected", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let book = values[1].get::<String>().unwrap();
            let chapter = values[2].get::<u32>().unwrap();
            let verse = values[3].get::<u32>().unwrap();
            f(&obj, &book, chapter, verse);
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::VerseKey;

    #[test]
    fn test_format_friendly_date() {
        assert_eq!(format_friendly_date("2026-01-26 14:30:00"), "Jan 26th 2026");
        assert_eq!(format_friendly_date("2026-08-01 09:00:00"), "Aug 1st 2026");
        assert_eq!(format_friendly_date("2026-09-02 09:00:00"), "Sep 2nd 2026");
        assert_eq!(format_friendly_date("2026-10-03 09:00:00"), "Oct 3rd 2026");
        assert_eq!(format_friendly_date("2026-11-11 09:00:00"), "Nov 11th 2026");
        assert_eq!(format_friendly_date("2026-11-21 09:00:00"), "Nov 21st 2026");
        assert_eq!(format_friendly_date("2026-12-22 09:00:00"), "Dec 22nd 2026");
        assert_eq!(format_friendly_date("2026-12-23 09:00:00"), "Dec 23rd 2026");
    }

    #[test]
    fn test_notes_manager_dialog_views_and_sorting() {
        crate::ui::run_gtk_test(|| {
            let temp_dir = std::env::temp_dir();
            let db_file = temp_dir.join(format!("spatha_notes_mgr_test_{}.db", glib::random_int()));
            let mgr = UserDataManager::new_with_path(db_file.clone());

            // Insert notes across books and chapters with specific dates
            mgr.save_note(&VerseKey::new("Revelation", 22, 20), "Amen. Even so, come, Lord Jesus.");
            mgr.save_note(&VerseKey::new("Matthew", 5, 3), "Blessed are the poor in spirit");
            mgr.save_note(&VerseKey::new("Matthew", 5, 14), "Ye are the light of the world");
            mgr.save_note(&VerseKey::new("Matthew", 28, 20), "I am with you alway");
            mgr.save_note(&VerseKey::new("Genesis", 1, 1), "In the beginning God created");

            // Update dates directly so we have distinct dates to test date grouping and date sorting
            if let Ok(conn) = rusqlite::Connection::open(&db_file) {
                let _ = conn.execute(
                    "UPDATE notes SET updated_at = '2026-01-26 10:00:00' WHERE book = 'Genesis'",
                    [],
                );
                let _ = conn.execute(
                    "UPDATE notes SET updated_at = '2026-02-15 12:00:00' WHERE book = 'Matthew' AND chapter = 5",
                    [],
                );
                let _ = conn.execute(
                    "UPDATE notes SET updated_at = '2026-03-01 18:00:00' WHERE book = 'Matthew' AND chapter = 28",
                    [],
                );
                let _ = conn.execute(
                    "UPDATE notes SET updated_at = '2026-04-10 08:00:00' WHERE book = 'Revelation'",
                    [],
                );
            }

            let ud = Rc::new(RefCell::new(mgr));
            let dlg = SpathaNotesManagerDialog::new(ud);
            let imp = dlg.imp();

            // 1. By Book View: Books column has 3 books in canonical order (Genesis [1], Matthew [3], Revelation [1])
            assert!(imp.books_list.row_at_index(0).is_some());
            assert!(imp.books_list.row_at_index(1).is_some());
            assert!(imp.books_list.row_at_index(2).is_some());
            assert!(imp.books_list.row_at_index(3).is_none());

            // Initially chapters and chapter notes revealers are hidden
            assert!(!imp.chapters_revealer.reveals_child());
            assert!(!imp.chapter_notes_revealer.reveals_child());

            // Activate Matthew (row index 1) -> reveals Column 2 (Chapters) with Chapter 5 and Chapter 28
            imp.books_list.row_at_index(1).unwrap().emit_activate();
            assert!(imp.chapters_revealer.reveals_child());
            assert!(!imp.chapter_notes_revealer.reveals_child());
            assert!(imp.chapters_list.row_at_index(0).is_some());
            assert!(imp.chapters_list.row_at_index(1).is_some());
            assert!(imp.chapters_list.row_at_index(2).is_none());

            // Activate Chapter 5 (row index 0) -> reveals Column 3 (Notes) with 2 notes (verses 3 & 14)
            imp.chapters_list.row_at_index(0).unwrap().emit_activate();
            assert!(imp.chapter_notes_revealer.reveals_child());
            assert_eq!(
                imp.selected_chapter_label.label().as_str(),
                "Study Notes for Matthew 5"
            );
            assert!(imp.miller_notes_list.row_at_index(0).is_some());
            assert!(imp.miller_notes_list.row_at_index(1).is_some());
            assert!(imp.miller_notes_list.row_at_index(2).is_none());

            // Track note-selected signal emission
            let selected_ref: Rc<RefCell<Option<(String, u32, u32)>>> = Rc::new(RefCell::new(None));
            let sel_clone = selected_ref.clone();
            dlg.connect_note_selected(move |_, b, c, v| {
                *sel_clone.borrow_mut() = Some((b.to_string(), c, v));
            });

            imp.miller_notes_list.row_at_index(1).unwrap().emit_activate();
            assert_eq!(
                *selected_ref.borrow(),
                Some(("Matthew".to_string(), 5, 14))
            );

            // 2. By Date View: Verify date headers ("Apr 10th 2026", "Mar 1st 2026", "Feb 15th 2026", "Jan 26th 2026")
            let mut date_headings = Vec::new();
            let mut child_opt = imp.date_notes_container.first_child();
            while let Some(section) = child_opt {
                if let Some(divider_box) = section.first_child() {
                    if let Some(lbl) = divider_box
                        .first_child()
                        .and_then(|w| w.downcast::<gtk::Label>().ok())
                    {
                        date_headings.push(lbl.label().to_string());
                    }
                }
                child_opt = section.next_sibling();
            }
            assert_eq!(
                date_headings,
                vec![
                    "Apr 10th 2026".to_string(),
                    "Mar 1st 2026".to_string(),
                    "Feb 15th 2026".to_string(),
                    "Jan 26th 2026".to_string(),
                ]
            );

            // 3. Search View & Sort Toggles
            assert!(imp.search_sort_canonical_btn.is_active());
            assert!(!imp.search_sort_date_btn.is_active());
            assert_eq!(imp.search_count_label.label().as_str(), "5 notes");

            // Click Date sort once -> sorts by Date Descending (newest first: Revelation 22:20 first, Genesis 1:1 last)
            imp.search_sort_date_btn.emit_clicked();
            assert!(imp.search_sort_date_btn.is_active());
            assert!(!imp.search_sort_canonical_btn.is_active());
            assert_eq!(imp.search_sort_date_btn.label().as_deref(), Some("Date ↓"));

            imp.search_results_list.row_at_index(0).unwrap().emit_activate();
            assert_eq!(
                *selected_ref.borrow(),
                Some(("Revelation".to_string(), 22, 20))
            );

            // Click Date sort a second time -> reverses to Date Ascending (oldest first: Genesis 1:1 first)
            imp.search_sort_date_btn.emit_clicked();
            assert_eq!(imp.search_sort_date_btn.label().as_deref(), Some("Date ↑"));
            imp.search_results_list.row_at_index(0).unwrap().emit_activate();
            assert_eq!(
                *selected_ref.borrow(),
                Some(("Genesis".to_string(), 1, 1))
            );

            // Click Date sort a third time -> swaps back to Date Descending
            imp.search_sort_date_btn.emit_clicked();
            assert_eq!(imp.search_sort_date_btn.label().as_deref(), Some("Date ↓"));
            imp.search_results_list.row_at_index(0).unwrap().emit_activate();
            assert_eq!(
                *selected_ref.borrow(),
                Some(("Revelation".to_string(), 22, 20))
            );

            // Filter by search query
            imp.notes_search_entry.set_text("light");
            assert_eq!(imp.search_count_label.label().as_str(), "1 note");
            imp.search_results_list.row_at_index(0).unwrap().emit_activate();
            assert_eq!(
                *selected_ref.borrow(),
                Some(("Matthew".to_string(), 5, 14))
            );

            let _ = std::fs::remove_file(db_file);
        });
    }
}

