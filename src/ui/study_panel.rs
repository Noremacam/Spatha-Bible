use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::gdk;
use gtk::glib;
use gtk::CompositeTemplate;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::backend::{UserDataManager, VerseKey};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PendingFormatting {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub big: bool,
    pub small: bool,
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/io/github/noremacam/Spatha/ui/study_panel.ui")]
    pub struct SpathaStudyPanel {
        #[template_child]
        pub notes_compose_card: TemplateChild<gtk::Box>,
        #[template_child]
        pub notes_verse_chip: TemplateChild<gtk::Label>,
        #[template_child]
        pub notes_status_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub expand_editor_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub notes_editor_scrolled: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub notes_placeholder_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub notes_toolbar: TemplateChild<gtk::Box>,
        #[template_child]
        pub note_bold_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub note_italic_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub note_underline_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub note_strikethrough_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub note_big_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub note_small_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub notes_textview: TemplateChild<gtk::TextView>,
        #[template_child]
        pub notes_feed_section: TemplateChild<gtk::Box>,
        #[template_child]
        pub notes_feed_heading: TemplateChild<gtk::Label>,
        #[template_child]
        pub chapter_scope_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub book_scope_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub notes_feed_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub chapter_notes_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub book_notes_container: TemplateChild<gtk::Box>,
        #[template_child]
        pub notes_bottom_bar: TemplateChild<gtk::Box>,
        #[template_child]
        pub all_study_notes_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub notes_total_count_label: TemplateChild<gtk::Label>,

        pub user_data: RefCell<Option<Rc<RefCell<UserDataManager>>>>,
        pub current_verse: RefCell<Option<VerseKey>>,
        pub feed_context: RefCell<Option<(String, u32)>>,
        pub is_loading_note: Cell<bool>,
        pub is_syncing_toolbar: Cell<bool>,
        pub is_syncing_scope: Cell<bool>,
        pub editor_expanded: Cell<bool>,
        pub pending_formatting: Cell<Option<PendingFormatting>>,
        pub just_inserted: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaStudyPanel {
        const NAME: &'static str = "SpathaStudyPanel";
        type Type = super::SpathaStudyPanel;
        type ParentType = gtk::Box;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for SpathaStudyPanel {
        fn signals() -> &'static [glib::subclass::Signal] {
            use once_cell::sync::Lazy;
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![
                    glib::subclass::Signal::builder("note-changed")
                        .param_types([
                            String::static_type(),
                            u32::static_type(),
                            u32::static_type(),
                            bool::static_type(),
                        ])
                        .build(),
                    glib::subclass::Signal::builder("chapter-note-selected")
                        .param_types([
                            String::static_type(),
                            u32::static_type(),
                            u32::static_type(),
                        ])
                        .build(),
                    glib::subclass::Signal::builder("open-notes-manager-requested").build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            crate::i18n::localize_widget_tree(&*obj);
            let buffer = self.notes_textview.buffer();
            setup_rich_tags(&buffer);

            let obj_weak = obj.downgrade();
            buffer.connect_changed(move |buf| {
                if let Some(panel) = obj_weak.upgrade() {
                    let imp = panel.imp();
                    if imp.is_loading_note.get() {
                        return;
                    }
                    if let Some(ref vk) = *imp.current_verse.borrow() {
                        if let Some(ref ud) = *imp.user_data.borrow() {
                            let markup = buffer_to_markup(buf);
                            ud.borrow().save_note(vk, &markup);
                            let (start, end) = buf.bounds();
                            let plain_text = buf.text(&start, &end, false);
                            let has_note = !plain_text.trim().is_empty();
                            panel.emit_by_name::<()>(
                                "note-changed",
                                &[&vk.book, &vk.chapter, &vk.verse, &has_note],
                            );
                        }
                    }
                    panel.sync_editor_status();
                    panel.refresh_notes_feed();
                    panel.refresh_total_notes_count();
                }
            });

            let obj_weak_insert = obj.downgrade();
            buffer.connect_local("insert-text", true, move |values| {
                if let Some(panel) = obj_weak_insert.upgrade() {
                    let imp = panel.imp();
                    if imp.is_loading_note.get() {
                        return None;
                    }
                    if let Some(pending) = imp.pending_formatting.get() {
                        let buf = values[0].get::<gtk::TextBuffer>().unwrap();
                        let end_iter = values[1].get::<gtk::TextIter>().unwrap();
                        let text = values[2].get::<String>().unwrap();
                        let char_count = text.chars().count() as i32;
                        let mut start_iter = end_iter;
                        start_iter.backward_chars(char_count);

                        setup_rich_tags(&buf);
                        let bold_tag = buf.tag_table().lookup("bold");
                        let italic_tag = buf.tag_table().lookup("italic");
                        let underline_tag = buf.tag_table().lookup("underline");
                        let strikethrough_tag = buf.tag_table().lookup("strikethrough");
                        let big_tag = buf.tag_table().lookup("big");
                        let small_tag = buf.tag_table().lookup("small");

                        if let Some(tag) = bold_tag {
                            if pending.bold {
                                buf.apply_tag(&tag, &start_iter, &end_iter);
                            } else {
                                buf.remove_tag(&tag, &start_iter, &end_iter);
                            }
                        }
                        if let Some(tag) = italic_tag {
                            if pending.italic {
                                buf.apply_tag(&tag, &start_iter, &end_iter);
                            } else {
                                buf.remove_tag(&tag, &start_iter, &end_iter);
                            }
                        }
                        if let Some(tag) = underline_tag {
                            if pending.underline {
                                buf.apply_tag(&tag, &start_iter, &end_iter);
                            } else {
                                buf.remove_tag(&tag, &start_iter, &end_iter);
                            }
                        }
                        if let Some(tag) = strikethrough_tag {
                            if pending.strikethrough {
                                buf.apply_tag(&tag, &start_iter, &end_iter);
                            } else {
                                buf.remove_tag(&tag, &start_iter, &end_iter);
                            }
                        }
                        if let Some(tag) = big_tag {
                            if pending.big {
                                buf.apply_tag(&tag, &start_iter, &end_iter);
                            } else {
                                buf.remove_tag(&tag, &start_iter, &end_iter);
                            }
                        }
                        if let Some(tag) = small_tag {
                            if pending.small {
                                buf.apply_tag(&tag, &start_iter, &end_iter);
                            } else {
                                buf.remove_tag(&tag, &start_iter, &end_iter);
                            }
                        }

                        imp.just_inserted.set(true);
                    }
                }
                None
            });

            let obj_weak_mark = obj.downgrade();
            buffer.connect_mark_set(move |_, _, mark| {
                if mark.name().as_deref() == Some("insert") {
                    if let Some(panel) = obj_weak_mark.upgrade() {
                        let imp = panel.imp();
                        if !imp.just_inserted.take() {
                            imp.pending_formatting.set(None);
                        }
                        sync_toolbar_states(imp);
                    }
                }
            });

            // Format toolbar buttons
            let obj_weak_b = obj.downgrade();
            self.note_bold_button.connect_toggled(move |_| {
                if let Some(panel) = obj_weak_b.upgrade() {
                    let imp = panel.imp();
                    if imp.is_syncing_toolbar.get() {
                        return;
                    }
                    let is_active = imp.note_bold_button.is_active();
                    toggle_format_with_imp(imp, "bold", Some(is_active));
                }
            });

            let obj_weak_i = obj.downgrade();
            self.note_italic_button.connect_toggled(move |_| {
                if let Some(panel) = obj_weak_i.upgrade() {
                    let imp = panel.imp();
                    if imp.is_syncing_toolbar.get() {
                        return;
                    }
                    let is_active = imp.note_italic_button.is_active();
                    toggle_format_with_imp(imp, "italic", Some(is_active));
                }
            });

            let obj_weak_u = obj.downgrade();
            self.note_underline_button.connect_toggled(move |_| {
                if let Some(panel) = obj_weak_u.upgrade() {
                    let imp = panel.imp();
                    if imp.is_syncing_toolbar.get() {
                        return;
                    }
                    let is_active = imp.note_underline_button.is_active();
                    toggle_format_with_imp(imp, "underline", Some(is_active));
                }
            });

            let obj_weak_s = obj.downgrade();
            self.note_strikethrough_button.connect_toggled(move |_| {
                if let Some(panel) = obj_weak_s.upgrade() {
                    let imp = panel.imp();
                    if imp.is_syncing_toolbar.get() {
                        return;
                    }
                    let is_active = imp.note_strikethrough_button.is_active();
                    toggle_format_with_imp(imp, "strikethrough", Some(is_active));
                }
            });

            let obj_weak_big = obj.downgrade();
            self.note_big_button.connect_toggled(move |_| {
                if let Some(panel) = obj_weak_big.upgrade() {
                    let imp = panel.imp();
                    if imp.is_syncing_toolbar.get() {
                        return;
                    }
                    let is_active = imp.note_big_button.is_active();
                    toggle_format_with_imp(imp, "big", Some(is_active));
                }
            });

            let obj_weak_small = obj.downgrade();
            self.note_small_button.connect_toggled(move |_| {
                if let Some(panel) = obj_weak_small.upgrade() {
                    let imp = panel.imp();
                    if imp.is_syncing_toolbar.get() {
                        return;
                    }
                    let is_active = imp.note_small_button.is_active();
                    toggle_format_with_imp(imp, "small", Some(is_active));
                }
            });

            // Keyboard shortcuts controller for rich text formatting
            let key_ctrl = gtk::EventControllerKey::new();
            key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            let obj_weak_key = obj.downgrade();
            key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
                if let Some(panel) = obj_weak_key.upgrade() {
                    let imp = panel.imp();
                    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                    let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
                    let alt = state.contains(gdk::ModifierType::ALT_MASK);

                    if ctrl && !shift && !alt && (keyval == gdk::Key::b || keyval == gdk::Key::B) {
                        toggle_format_with_imp(imp, "bold", None);
                        return glib::Propagation::Stop;
                    }

                    if ctrl && !shift && !alt && (keyval == gdk::Key::i || keyval == gdk::Key::I) {
                        toggle_format_with_imp(imp, "italic", None);
                        return glib::Propagation::Stop;
                    }

                    if ctrl && !shift && !alt && (keyval == gdk::Key::u || keyval == gdk::Key::U) {
                        toggle_format_with_imp(imp, "underline", None);
                        return glib::Propagation::Stop;
                    }

                    if (ctrl && shift && (keyval == gdk::Key::x || keyval == gdk::Key::X))
                        || (ctrl && alt && (keyval == gdk::Key::s || keyval == gdk::Key::S))
                    {
                        toggle_format_with_imp(imp, "strikethrough", None);
                        return glib::Propagation::Stop;
                    }

                    // Large text: Ctrl+Shift+> or Ctrl+]
                    if (ctrl && (keyval == gdk::Key::greater || (shift && keyval == gdk::Key::period)))
                        || (ctrl && !shift && keyval == gdk::Key::bracketright)
                    {
                        toggle_format_with_imp(imp, "big", None);
                        return glib::Propagation::Stop;
                    }

                    // Small text: Ctrl+Shift+< or Ctrl+[
                    if (ctrl && (keyval == gdk::Key::less || (shift && keyval == gdk::Key::comma)))
                        || (ctrl && !shift && keyval == gdk::Key::bracketleft)
                    {
                        toggle_format_with_imp(imp, "small", None);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            self.notes_textview.add_controller(key_ctrl);

            let focus_ctrl = gtk::EventControllerFocus::new();
            let obj_weak_enter = obj.downgrade();
            focus_ctrl.connect_enter(move |_| {
                if let Some(panel) = obj_weak_enter.upgrade() {
                    panel.imp().notes_compose_card.add_css_class("focused");
                }
            });
            let obj_weak_leave = obj.downgrade();
            focus_ctrl.connect_leave(move |_| {
                if let Some(panel) = obj_weak_leave.upgrade() {
                    panel.imp().notes_compose_card.remove_css_class("focused");
                }
            });
            self.notes_textview.add_controller(focus_ctrl);

            let obj_weak_expand = obj.downgrade();
            self.expand_editor_button.connect_clicked(move |_| {
                if let Some(panel) = obj_weak_expand.upgrade() {
                    let expanded = !panel.imp().editor_expanded.get();
                    panel.set_editor_expanded(expanded);
                }
            });

            let obj_weak_chap = obj.downgrade();
            self.chapter_scope_button.connect_clicked(move |_| {
                if let Some(panel) = obj_weak_chap.upgrade() {
                    if panel.imp().is_syncing_scope.get() {
                        return;
                    }
                    let target = panel
                        .imp()
                        .feed_context
                        .borrow()
                        .clone()
                        .or_else(|| {
                            panel
                                .imp()
                                .current_verse
                                .borrow()
                                .as_ref()
                                .map(|vk| (vk.book.clone(), vk.chapter))
                        });
                    if let Some((book, chapter)) = target {
                        panel.show_chapter_notes(&book, chapter);
                    } else {
                        panel.sync_scope_buttons(false);
                    }
                }
            });

            let obj_weak_book = obj.downgrade();
            self.book_scope_button.connect_clicked(move |_| {
                if let Some(panel) = obj_weak_book.upgrade() {
                    if panel.imp().is_syncing_scope.get() {
                        return;
                    }
                    let target_book = panel
                        .imp()
                        .feed_context
                        .borrow()
                        .as_ref()
                        .map(|(b, _)| b.clone())
                        .or_else(|| {
                            panel
                                .imp()
                                .current_verse
                                .borrow()
                                .as_ref()
                                .map(|vk| vk.book.clone())
                        });
                    if let Some(book) = target_book {
                        panel.show_book_notes(&book);
                    } else {
                        panel.sync_scope_buttons(true);
                    }
                }
            });

            let obj_weak_all = obj.downgrade();
            self.all_study_notes_button.connect_clicked(move |_| {
                if let Some(panel) = obj_weak_all.upgrade() {
                    panel.save_current_note();
                    panel.emit_by_name::<()>("open-notes-manager-requested", &[]);
                }
            });

            obj.sync_editor_status();
        }
    }

    impl WidgetImpl for SpathaStudyPanel {}
    impl BoxImpl for SpathaStudyPanel {}
}

pub fn setup_rich_tags(buffer: &gtk::TextBuffer) {
    let table = buffer.tag_table();
    if table.lookup("bold").is_none() {
        buffer.create_tag(Some("bold"), &[("weight", &700.to_value())]);
    }
    if table.lookup("italic").is_none() {
        buffer.create_tag(Some("italic"), &[("style", &gtk::pango::Style::Italic.to_value())]);
    }
    if table.lookup("underline").is_none() {
        buffer.create_tag(Some("underline"), &[("underline", &gtk::pango::Underline::Single.to_value())]);
    }
    if table.lookup("strikethrough").is_none() {
        buffer.create_tag(Some("strikethrough"), &[("strikethrough", &true.to_value())]);
    }
    if table.lookup("big").is_none() {
        buffer.create_tag(Some("big"), &[("scale", &1.25_f64.to_value())]);
    }
    if table.lookup("small").is_none() {
        buffer.create_tag(Some("small"), &[("scale", &0.8_f64.to_value())]);
    }
}

pub fn toggle_format(buffer: &gtk::TextBuffer, tag_name: &str) {
    setup_rich_tags(buffer);
    let tag = match buffer.tag_table().lookup(tag_name) {
        Some(t) => t,
        None => return,
    };

    if let Some((start, end)) = buffer.selection_bounds() {
        let mut all_have = true;
        let mut iter = start;
        while iter < end {
            if !iter.has_tag(&tag) {
                all_have = false;
                break;
            }
            if !iter.forward_char() {
                break;
            }
        }
        if all_have {
            buffer.remove_tag(&tag, &start, &end);
        } else {
            buffer.apply_tag(&tag, &start, &end);
            if tag_name == "big" {
                if let Some(small) = buffer.tag_table().lookup("small") {
                    buffer.remove_tag(&small, &start, &end);
                }
            } else if tag_name == "small" {
                if let Some(big) = buffer.tag_table().lookup("big") {
                    buffer.remove_tag(&big, &start, &end);
                }
            }
        }
    } else {
        let cursor_mark = buffer.get_insert();
        let iter = buffer.iter_at_mark(&cursor_mark);
        let mut word_start = iter;
        let mut word_end = iter;

        let in_word = iter.inside_word() || iter.starts_word() || iter.ends_word();
        if in_word {
            if !word_start.starts_word() {
                word_start.backward_word_start();
            }
            if !word_end.ends_word() {
                word_end.forward_word_end();
            }
            if word_start < word_end {
                let mut all_have = true;
                let mut check = word_start;
                while check < word_end {
                    if !check.has_tag(&tag) {
                        all_have = false;
                        break;
                    }
                    if !check.forward_char() {
                        break;
                    }
                }
                if all_have {
                    buffer.remove_tag(&tag, &word_start, &word_end);
                } else {
                    buffer.apply_tag(&tag, &word_start, &word_end);
                    if tag_name == "big" {
                        if let Some(small) = buffer.tag_table().lookup("small") {
                            buffer.remove_tag(&small, &word_start, &word_end);
                        }
                    } else if tag_name == "small" {
                        if let Some(big) = buffer.tag_table().lookup("big") {
                            buffer.remove_tag(&big, &word_start, &word_end);
                        }
                    }
                }
            }
        }
    }
}

pub fn get_cursor_formatting(buffer: &gtk::TextBuffer) -> PendingFormatting {
    setup_rich_tags(buffer);
    let bold_tag = buffer.tag_table().lookup("bold");
    let italic_tag = buffer.tag_table().lookup("italic");
    let underline_tag = buffer.tag_table().lookup("underline");
    let strikethrough_tag = buffer.tag_table().lookup("strikethrough");
    let big_tag = buffer.tag_table().lookup("big");
    let small_tag = buffer.tag_table().lookup("small");

    let has_tag_at_cursor = |tag: Option<&gtk::TextTag>| -> bool {
        let tag = match tag {
            Some(t) => t,
            None => return false,
        };
        if let Some((start, _)) = buffer.selection_bounds() {
            return start.has_tag(tag);
        }
        let mark = buffer.get_insert();
        let iter = buffer.iter_at_mark(&mark);
        if iter.has_tag(tag) {
            return true;
        }
        if !iter.is_start() {
            let mut prev = iter;
            if prev.backward_char() && prev.has_tag(tag) {
                return true;
            }
        }
        false
    };

    PendingFormatting {
        bold: has_tag_at_cursor(bold_tag.as_ref()),
        italic: has_tag_at_cursor(italic_tag.as_ref()),
        underline: has_tag_at_cursor(underline_tag.as_ref()),
        strikethrough: has_tag_at_cursor(strikethrough_tag.as_ref()),
        big: has_tag_at_cursor(big_tag.as_ref()),
        small: has_tag_at_cursor(small_tag.as_ref()),
    }
}

pub fn toggle_format_with_imp(
    imp: &imp::SpathaStudyPanel,
    tag_name: &str,
    target_active: Option<bool>,
) {
    let buffer = imp.notes_textview.buffer();
    setup_rich_tags(&buffer);

    if buffer.selection_bounds().is_some() {
        toggle_format(&buffer, tag_name);
        imp.pending_formatting.set(None);
    } else {
        let mut fmt = imp
            .pending_formatting
            .get()
            .unwrap_or_else(|| get_cursor_formatting(&buffer));

        let new_val = |cur: bool| -> bool {
            target_active.unwrap_or(!cur)
        };

        match tag_name {
            "bold" => fmt.bold = new_val(fmt.bold),
            "italic" => fmt.italic = new_val(fmt.italic),
            "underline" => fmt.underline = new_val(fmt.underline),
            "strikethrough" => fmt.strikethrough = new_val(fmt.strikethrough),
            "big" => {
                fmt.big = new_val(fmt.big);
                if fmt.big {
                    fmt.small = false;
                }
            }
            "small" => {
                fmt.small = new_val(fmt.small);
                if fmt.small {
                    fmt.big = false;
                }
            }
            _ => {}
        }

        imp.pending_formatting.set(Some(fmt));
    }

    imp.notes_textview.grab_focus();
    sync_toolbar_states(imp);
}

pub fn sync_toolbar_states(imp: &imp::SpathaStudyPanel) {
    if imp.is_syncing_toolbar.get() {
        return;
    }
    imp.is_syncing_toolbar.set(true);

    let buffer = imp.notes_textview.buffer();
    let fmt = imp
        .pending_formatting
        .get()
        .unwrap_or_else(|| get_cursor_formatting(&buffer));

    imp.note_bold_button.set_active(fmt.bold);
    imp.note_italic_button.set_active(fmt.italic);
    imp.note_underline_button.set_active(fmt.underline);
    imp.note_strikethrough_button.set_active(fmt.strikethrough);
    imp.note_big_button.set_active(fmt.big);
    imp.note_small_button.set_active(fmt.small);

    imp.is_syncing_toolbar.set(false);
}

pub fn buffer_to_markup(buffer: &gtk::TextBuffer) -> String {
    let (start, end) = buffer.bounds();
    let plain_total = buffer.text(&start, &end, false);
    if plain_total.is_empty() {
        return String::new();
    }

    let bold_tag = buffer.tag_table().lookup("bold");
    let italic_tag = buffer.tag_table().lookup("italic");
    let underline_tag = buffer.tag_table().lookup("underline");
    let strikethrough_tag = buffer.tag_table().lookup("strikethrough");
    let big_tag = buffer.tag_table().lookup("big");
    let small_tag = buffer.tag_table().lookup("small");

    let mut markup = String::new();
    let mut seg_start = start;

    while seg_start < end {
        let mut seg_end = seg_start;
        if !seg_end.forward_to_tag_toggle(Option::<&gtk::TextTag>::None) || seg_end > end {
            seg_end = end;
        }

        let chunk = buffer.text(&seg_start, &seg_end, false);
        if !chunk.is_empty() {
            let has_bold = bold_tag.as_ref().map_or(false, |t| seg_start.has_tag(t));
            let has_italic = italic_tag.as_ref().map_or(false, |t| seg_start.has_tag(t));
            let has_underline = underline_tag.as_ref().map_or(false, |t| seg_start.has_tag(t));
            let has_strikethrough = strikethrough_tag.as_ref().map_or(false, |t| seg_start.has_tag(t));
            let has_big = big_tag.as_ref().map_or(false, |t| seg_start.has_tag(t));
            let has_small = small_tag.as_ref().map_or(false, |t| seg_start.has_tag(t));

            let escaped = glib::markup_escape_text(&chunk);
            let mut formatted = escaped.to_string();
            if has_small {
                formatted = format!("<small>{}</small>", formatted);
            }
            if has_big {
                formatted = format!("<big>{}</big>", formatted);
            }
            if has_bold {
                formatted = format!("<b>{}</b>", formatted);
            }
            if has_italic {
                formatted = format!("<i>{}</i>", formatted);
            }
            if has_underline {
                formatted = format!("<u>{}</u>", formatted);
            }
            if has_strikethrough {
                formatted = format!("<s>{}</s>", formatted);
            }
            markup.push_str(&formatted);
        }

        seg_start = seg_end;
    }

    markup
}

pub fn load_markup_into_buffer(buffer: &gtk::TextBuffer, markup: &str) {
    buffer.set_text("");
    if markup.is_empty() {
        return;
    }

    setup_rich_tags(buffer);

    let bold_tag = buffer.tag_table().lookup("bold");
    let italic_tag = buffer.tag_table().lookup("italic");
    let underline_tag = buffer.tag_table().lookup("underline");
    let strikethrough_tag = buffer.tag_table().lookup("strikethrough");
    let big_tag = buffer.tag_table().lookup("big");
    let small_tag = buffer.tag_table().lookup("small");

    let mut is_bold = false;
    let mut is_italic = false;
    let mut is_underline = false;
    let mut is_strikethrough = false;
    let mut is_big = false;
    let mut is_small = false;

    let mut chars = markup.chars().peekable();
    let mut current_run = String::new();

    let flush_run = |buf: &gtk::TextBuffer,
                     text: &mut String,
                     bold: bool,
                     italic: bool,
                     underline: bool,
                     strikethrough: bool,
                     big: bool,
                     small: bool| {
        if text.is_empty() {
            return;
        }
        let mut end_iter = buf.end_iter();
        let start_offset = end_iter.offset();
        buf.insert(&mut end_iter, text);
        let run_start = buf.iter_at_offset(start_offset);
        let run_end = buf.end_iter();

        if bold {
            if let Some(ref t) = bold_tag {
                buf.apply_tag(t, &run_start, &run_end);
            }
        }
        if italic {
            if let Some(ref t) = italic_tag {
                buf.apply_tag(t, &run_start, &run_end);
            }
        }
        if underline {
            if let Some(ref t) = underline_tag {
                buf.apply_tag(t, &run_start, &run_end);
            }
        }
        if strikethrough {
            if let Some(ref t) = strikethrough_tag {
                buf.apply_tag(t, &run_start, &run_end);
            }
        }
        if big {
            if let Some(ref t) = big_tag {
                buf.apply_tag(t, &run_start, &run_end);
            }
        }
        if small {
            if let Some(ref t) = small_tag {
                buf.apply_tag(t, &run_start, &run_end);
            }
        }
        text.clear();
    };

    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag_content = String::new();
            while let Some(&next_c) = chars.peek() {
                chars.next();
                if next_c == '>' {
                    break;
                }
                tag_content.push(next_c);
            }
            let tag_trimmed = tag_content.trim().to_lowercase();
            let is_closing = tag_trimmed.starts_with('/');
            let tag_name = if is_closing {
                &tag_trimmed[1..]
            } else {
                tag_trimmed.split_whitespace().next().unwrap_or("")
            };

            match tag_name {
                "b" | "strong" => {
                    flush_run(buffer, &mut current_run, is_bold, is_italic, is_underline, is_strikethrough, is_big, is_small);
                    is_bold = !is_closing;
                }
                "i" | "em" => {
                    flush_run(buffer, &mut current_run, is_bold, is_italic, is_underline, is_strikethrough, is_big, is_small);
                    is_italic = !is_closing;
                }
                "u" | "ins" => {
                    flush_run(buffer, &mut current_run, is_bold, is_italic, is_underline, is_strikethrough, is_big, is_small);
                    is_underline = !is_closing;
                }
                "s" | "strike" | "del" => {
                    flush_run(buffer, &mut current_run, is_bold, is_italic, is_underline, is_strikethrough, is_big, is_small);
                    is_strikethrough = !is_closing;
                }
                "big" => {
                    flush_run(buffer, &mut current_run, is_bold, is_italic, is_underline, is_strikethrough, is_big, is_small);
                    is_big = !is_closing;
                }
                "small" => {
                    flush_run(buffer, &mut current_run, is_bold, is_italic, is_underline, is_strikethrough, is_big, is_small);
                    is_small = !is_closing;
                }
                _ => {
                    current_run.push('<');
                    current_run.push_str(&tag_content);
                    current_run.push('>');
                }
            }
        } else if c == '&' {
            let mut entity = String::new();
            while let Some(&next_c) = chars.peek() {
                if next_c == ';' {
                    chars.next();
                    break;
                } else if next_c.is_alphanumeric() || next_c == '#' {
                    entity.push(chars.next().unwrap());
                } else {
                    break;
                }
            }
            match entity.as_str() {
                "amp" => current_run.push('&'),
                "lt" => current_run.push('<'),
                "gt" => current_run.push('>'),
                "quot" => current_run.push('"'),
                "apos" => current_run.push('\''),
                _ => {
                    current_run.push('&');
                    current_run.push_str(&entity);
                }
            }
        } else {
            current_run.push(c);
        }
    }

    flush_run(buffer, &mut current_run, is_bold, is_italic, is_underline, is_strikethrough, is_big, is_small);
}

glib::wrapper! {
    pub struct SpathaStudyPanel(ObjectSubclass<imp::SpathaStudyPanel>)
        @extends gtk::Widget, gtk::Box,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Default for SpathaStudyPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl SpathaStudyPanel {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("orientation", gtk::Orientation::Vertical)
            .build()
    }

    pub fn set_user_data(&self, ud: Rc<RefCell<UserDataManager>>) {
        let imp = self.imp();
        *imp.user_data.borrow_mut() = Some(ud.clone());

        if let Some(ref vk) = *imp.current_verse.borrow() {
            imp.pending_formatting.set(None);
            imp.just_inserted.set(false);
            imp.is_loading_note.set(true);
            let note_text = ud.borrow().get_note(vk).unwrap_or_default();
            load_markup_into_buffer(&imp.notes_textview.buffer(), &note_text);
            imp.is_loading_note.set(false);
            sync_toolbar_states(imp);
        }
        self.sync_editor_status();
        self.refresh_notes_feed();
        self.refresh_total_notes_count();
    }

    fn sync_scope_buttons(&self, show_book: bool) {
        let imp = self.imp();
        if imp.is_syncing_scope.get() {
            return;
        }
        imp.is_syncing_scope.set(true);
        imp.chapter_scope_button.set_active(!show_book);
        imp.book_scope_button.set_active(show_book);
        imp.is_syncing_scope.set(false);
    }

    fn sync_editor_status(&self) {
        let imp = self.imp();
        let buf = imp.notes_textview.buffer();
        let (start, end) = buf.bounds();
        let text = buf.text(&start, &end, false);
        let is_empty = text.trim().is_empty();
        imp.notes_placeholder_label.set_visible(is_empty);
        if is_empty {
            imp.notes_status_label.set_visible(false);
        } else {
            imp.notes_status_label.set_label(&crate::i18n::tr("Saved"));
            imp.notes_status_label.set_visible(true);
        }
    }

    fn refresh_total_notes_count(&self) {
        let imp = self.imp();
        let count = imp
            .user_data
            .borrow()
            .as_ref()
            .map(|ud| ud.borrow().get_total_note_count())
            .unwrap_or(0);
        if count == 0 {
            imp.notes_total_count_label.set_visible(false);
        } else {
            let label = if count == 1 {
                crate::i18n::tr("1 note")
            } else {
                crate::i18n::tr_fmt("{} notes", &[&count.to_string()])
            };
            imp.notes_total_count_label.set_label(&label);
            imp.notes_total_count_label.set_visible(true);
        }
    }

    pub fn set_editor_expanded(&self, expanded: bool) {
        let imp = self.imp();
        imp.editor_expanded.set(expanded);
        imp.notes_feed_section.set_visible(!expanded);
        imp.notes_compose_card.set_vexpand(expanded);
        imp.notes_editor_scrolled.set_vexpand(expanded);
        imp.notes_editor_scrolled
            .set_max_content_height(if expanded { -1 } else { 176 });
        if expanded {
            imp.expand_editor_button
                .set_icon_name("view-restore-symbolic");
            imp.expand_editor_button
                .set_tooltip_text(Some(&crate::i18n::tr("Show notes list")));
        } else {
            imp.expand_editor_button
                .set_icon_name("view-fullscreen-symbolic");
            imp.expand_editor_button
                .set_tooltip_text(Some(&crate::i18n::tr("Expand editor")));
        }
    }

    fn load_verse_into_editor(&self, vk: &VerseKey) {
        let imp = self.imp();
        *imp.current_verse.borrow_mut() = Some(vk.clone());
        imp.notes_verse_chip.set_label(&vk.display_label());
        imp.pending_formatting.set(None);
        imp.just_inserted.set(false);
        imp.is_loading_note.set(true);
        let note_text = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().get_note(vk).unwrap_or_default()
        } else {
            String::new()
        };
        load_markup_into_buffer(&imp.notes_textview.buffer(), &note_text);
        imp.is_loading_note.set(false);
        sync_toolbar_states(imp);
        self.sync_editor_status();
    }

    pub fn set_active_verse(&self, vk: &VerseKey) {
        let imp = self.imp();

        // 1. Save note for previous verse if any
        if let Some(ref old_vk) = *imp.current_verse.borrow() {
            if old_vk != vk {
                if let Some(ref ud) = *imp.user_data.borrow() {
                    let buf = imp.notes_textview.buffer();
                    let markup = buffer_to_markup(&buf);
                    ud.borrow().save_note(old_vk, &markup);
                }
            }
        }

        // 2. Update active verse and live feed context
        *imp.feed_context.borrow_mut() = Some((vk.book.clone(), vk.chapter));

        // 3. Load note into always-available compose card and sync feed
        self.load_verse_into_editor(vk);
        self.refresh_notes_feed();
        self.refresh_total_notes_count();
    }

    fn build_note_row(
        &self,
        book: &str,
        chapter: u32,
        verse: u32,
        content: &str,
        is_active: bool,
    ) -> gtk::ListBoxRow {
        let row = gtk::ListBoxRow::builder()
            .activatable(true)
            .selectable(false)
            .build();
        row.add_css_class("chapter-note-row");
        if is_active {
            row.add_css_class("active-note");
        }
        row.set_cursor_from_name(Some("pointer"));

        let box_layout = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(10)
            .margin_end(10)
            .build();

        let verse_badge = gtk::Label::builder()
            .label(&format!("{}", verse))
            .valign(gtk::Align::Start)
            .xalign(0.5)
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

        let click = gtk::GestureClick::new();
        let panel_weak = self.downgrade();
        let book_str = book.to_string();
        click.connect_released(move |_, _, _, _| {
            if let Some(panel) = panel_weak.upgrade() {
                panel.emit_by_name::<()>(
                    "chapter-note-selected",
                    &[&book_str, &chapter, &verse],
                );
            }
        });
        row.add_controller(click);

        let panel_weak2 = self.downgrade();
        let book_str2 = book.to_string();
        row.connect_activate(move |_| {
            if let Some(panel) = panel_weak2.upgrade() {
                panel.emit_by_name::<()>(
                    "chapter-note-selected",
                    &[&book_str2, &chapter, &verse],
                );
            }
        });

        row
    }

    fn populate_chapter_feed(&self, book: &str, chapter: u32) {
        let imp = self.imp();
        while let Some(child) = imp.chapter_notes_list.first_child() {
            imp.chapter_notes_list.remove(&child);
        }

        let notes = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().get_chapter_notes(book, chapter)
        } else {
            Vec::new()
        };

        if notes.is_empty() {
            let empty_row = gtk::ListBoxRow::builder()
                .activatable(false)
                .selectable(false)
                .build();
            empty_row.add_css_class("spatha-note-empty-row");
            let empty_label = gtk::Label::builder()
                .label(crate::i18n::tr("No notes in this chapter yet"))
                .wrap(true)
                .xalign(0.0)
                .build();
            empty_label.add_css_class("spatha-note-empty-label");
            empty_row.set_child(Some(&empty_label));
            imp.chapter_notes_list.append(&empty_row);
            return;
        }

        let cur = imp.current_verse.borrow().clone();
        for (verse, content) in notes {
            let is_active = cur
                .as_ref()
                .is_some_and(|v| v.book == book && v.chapter == chapter && v.verse == verse);
            let row = self.build_note_row(book, chapter, verse, &content, is_active);
            imp.chapter_notes_list.append(&row);
        }
    }

    fn populate_book_feed(&self, book: &str) {
        let imp = self.imp();
        while let Some(child) = imp.book_notes_container.first_child() {
            imp.book_notes_container.remove(&child);
        }

        let notes = if let Some(ref ud) = *imp.user_data.borrow() {
            ud.borrow().get_book_notes(book)
        } else {
            Vec::new()
        };

        if notes.is_empty() {
            let empty_label = gtk::Label::builder()
                .label(crate::i18n::tr("No notes in this book yet"))
                .wrap(true)
                .xalign(0.0)
                .build();
            empty_label.add_css_class("spatha-note-empty-label");
            imp.book_notes_container.append(&empty_label);
            return;
        }

        let cur = imp.current_verse.borrow().clone();
        let mut current_chapter: Option<u32> = None;
        let mut current_list: Option<gtk::ListBox> = None;

        for (chapter, verse, content) in notes {
            if current_chapter != Some(chapter) {
                current_chapter = Some(chapter);

                let chapter_section = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(6)
                    .build();
                chapter_section.add_css_class("book-notes-chapter-section");

                let divider_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Center)
                    .margin_top(2)
                    .margin_bottom(2)
                    .build();
                divider_box.add_css_class("book-notes-chapter-divider");

                let chapter_label = gtk::Label::builder()
                    .label(&format!("{} {}", crate::i18n::book_name(book), chapter))
                    .xalign(0.0)
                    .build();
                chapter_label.add_css_class("heading");
                chapter_label.add_css_class("book-notes-chapter-heading");

                let sep = gtk::Separator::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .hexpand(true)
                    .valign(gtk::Align::Center)
                    .build();

                divider_box.append(&chapter_label);
                divider_box.append(&sep);
                chapter_section.append(&divider_box);

                let list = gtk::ListBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .build();
                list.add_css_class("spatha-note-feed-list");
                list.add_css_class("chapter-notes-list");

                chapter_section.append(&list);
                imp.book_notes_container.append(&chapter_section);
                current_list = Some(list);
            }

            if let Some(ref list) = current_list {
                let is_active = cur
                    .as_ref()
                    .is_some_and(|v| v.book == book && v.chapter == chapter && v.verse == verse);
                let row = self.build_note_row(book, chapter, verse, &content, is_active);
                list.append(&row);
            }
        }
    }

    fn refresh_notes_feed(&self) {
        let imp = self.imp();
        let target = imp.feed_context.borrow().clone().or_else(|| {
            imp.current_verse
                .borrow()
                .as_ref()
                .map(|vk| (vk.book.clone(), vk.chapter))
        });
        let Some((book, chapter)) = target else {
            return;
        };

        if imp.notes_feed_stack.visible_child_name().as_deref() == Some("book") {
            imp.notes_feed_heading.set_label(&crate::i18n::tr_fmt(
                "Notes in {}",
                &[&crate::i18n::book_name(&book)],
            ));
            self.populate_book_feed(&book);
        } else {
            let ch_str = chapter.to_string();
            imp.notes_feed_heading.set_label(&crate::i18n::tr_fmt(
                "Notes in {} {}",
                &[&crate::i18n::book_name(&book), ch_str.as_str()],
            ));
            self.populate_chapter_feed(&book, chapter);
        }
    }

    pub fn show_chapter_notes(&self, book: &str, chapter: u32) {
        let imp = self.imp();

        // 1. Save any current single-verse note in progress
        self.save_current_note();

        // 2. Keep active verse card aligned if none or in another chapter
        let needs_update = match *imp.current_verse.borrow() {
            Some(ref cur) => cur.book != book || cur.chapter != chapter,
            None => true,
        };
        if needs_update {
            let vk = VerseKey::new(book, chapter, 1);
            self.load_verse_into_editor(&vk);
        }

        // 3. Switch feed scope to Chapter and populate
        *imp.feed_context.borrow_mut() = Some((book.to_string(), chapter));
        self.set_editor_expanded(false);
        self.sync_scope_buttons(false);
        imp.notes_feed_stack.set_visible_child_name("chapter");

        let ch_str = chapter.to_string();
        imp.notes_feed_heading.set_label(&crate::i18n::tr_fmt(
            "Notes in {} {}",
            &[&crate::i18n::book_name(book), ch_str.as_str()],
        ));
        self.populate_chapter_feed(book, chapter);
        self.refresh_total_notes_count();
    }

    pub fn show_book_notes(&self, book: &str) {
        let imp = self.imp();

        // 1. Save any current single-verse note in progress
        self.save_current_note();

        // 2. Preserve chapter in feed_context if already in this book
        let chapter = imp
            .feed_context
            .borrow()
            .as_ref()
            .filter(|(b, _)| b == book)
            .map(|(_, c)| *c)
            .or_else(|| {
                imp.current_verse
                    .borrow()
                    .as_ref()
                    .filter(|vk| vk.book == book)
                    .map(|vk| vk.chapter)
            })
            .unwrap_or(1);
        *imp.feed_context.borrow_mut() = Some((book.to_string(), chapter));

        // 3. Switch feed scope to Book and populate
        self.set_editor_expanded(false);
        self.sync_scope_buttons(true);
        imp.notes_feed_stack.set_visible_child_name("book");
        imp.notes_feed_heading
            .set_label(&crate::i18n::tr_fmt("Notes in {}", &[&crate::i18n::book_name(book)]));
        self.populate_book_feed(book);
        self.refresh_total_notes_count();
    }

    /// Re-reads the panel's notes from the database after they changed elsewhere (e.g. an
    /// import), without saving the editor's current text over them. Keeps the panel on its
    /// own verse, chapter or book.
    pub fn reload_from_database(&self) {
        let imp = self.imp();
        let Some(vk) = imp.current_verse.borrow().clone() else {
            return;
        };

        imp.pending_formatting.set(None);
        imp.just_inserted.set(false);
        imp.is_loading_note.set(true);
        let note_text = match *imp.user_data.borrow() {
            Some(ref ud) => ud.borrow().get_note(&vk).unwrap_or_default(),
            None => String::new(),
        };
        load_markup_into_buffer(&imp.notes_textview.buffer(), &note_text);
        imp.is_loading_note.set(false);
        sync_toolbar_states(imp);
        self.sync_editor_status();
        self.refresh_notes_feed();
        self.refresh_total_notes_count();
    }

    pub fn is_showing_chapter_notes(&self) -> bool {
        !self.imp().editor_expanded.get()
            && self.imp().notes_feed_stack.visible_child_name().as_deref() == Some("chapter")
    }

    pub fn is_showing_book_notes(&self) -> bool {
        !self.imp().editor_expanded.get()
            && self.imp().notes_feed_stack.visible_child_name().as_deref() == Some("book")
    }

    pub fn focus_notes(&self) {
        self.imp().notes_textview.grab_focus();
    }

    pub fn set_color_scheme(&self, scheme: crate::ui::reader::ReaderColorScheme) {
        let is_amoled = matches!(scheme, crate::ui::reader::ReaderColorScheme::Amoled);
        if is_amoled {
            self.add_css_class("amoled-mode");
            self.imp().notes_textview.add_css_class("amoled-mode");
            self.imp().notes_textview.add_css_class("amoled-notes");
        } else {
            self.remove_css_class("amoled-mode");
            self.imp().notes_textview.remove_css_class("amoled-mode");
            self.imp().notes_textview.remove_css_class("amoled-notes");
        }
    }

    pub fn save_current_note(&self) {
        let imp = self.imp();
        if let Some(ref vk) = *imp.current_verse.borrow() {
            if let Some(ref ud) = *imp.user_data.borrow() {
                let buf = imp.notes_textview.buffer();
                let markup = buffer_to_markup(&buf);
                ud.borrow().save_note(vk, &markup);
            }
        }
    }

    pub fn connect_note_changed<F: Fn(&Self, &str, u32, u32, bool) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("note-changed", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let book = values[1].get::<String>().unwrap();
            let chapter = values[2].get::<u32>().unwrap();
            let verse = values[3].get::<u32>().unwrap();
            let has_note = values[4].get::<bool>().unwrap();
            f(&obj, &book, chapter, verse, has_note);
            None
        })
    }

    pub fn connect_chapter_note_selected<F: Fn(&Self, &str, u32, u32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("chapter-note-selected", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let book = values[1].get::<String>().unwrap();
            let chapter = values[2].get::<u32>().unwrap();
            let verse = values[3].get::<u32>().unwrap();
            f(&obj, &book, chapter, verse);
            None
        })
    }

    pub fn connect_open_notes_manager_requested<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("open-notes-manager-requested", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_markup_buffer_roundtrip() {
        crate::ui::run_gtk_test(|| {
            let buffer = gtk::TextBuffer::new(None);
            let original_markup = "Hello <b>bold</b> <i>italic</i> <u>underlined</u> <s>struck</s> <big>large</big> <small>tiny</small>!";
            load_markup_into_buffer(&buffer, original_markup);

            let serialized = buffer_to_markup(&buffer);
            assert_eq!(serialized, original_markup);
        });
    }

    #[test]
    fn test_toggle_format_selection() {
        crate::ui::run_gtk_test(|| {
            let buffer = gtk::TextBuffer::new(None);
            buffer.set_text("Word to format");

            // Select "Word" (offset 0 to 4)
            let start = buffer.iter_at_offset(0);
            let end = buffer.iter_at_offset(4);
            buffer.select_range(&start, &end);

            // Apply bold
            toggle_format(&buffer, "bold");
            let markup_bold = buffer_to_markup(&buffer);
            assert_eq!(markup_bold, "<b>Word</b> to format");

            // Apply large text to "Word" as well
            let start = buffer.iter_at_offset(0);
            let end = buffer.iter_at_offset(4);
            buffer.select_range(&start, &end);
            toggle_format(&buffer, "big");
            let markup_big = buffer_to_markup(&buffer);
            assert_eq!(markup_big, "<b><big>Word</big></b> to format");

            // Remove bold
            let start = buffer.iter_at_offset(0);
            let end = buffer.iter_at_offset(4);
            buffer.select_range(&start, &end);
            toggle_format(&buffer, "bold");
            let markup_no_bold = buffer_to_markup(&buffer);
            assert_eq!(markup_no_bold, "<big>Word</big> to format");
        });
    }

    #[test]
    fn test_legacy_plain_text_loading() {
        crate::ui::run_gtk_test(|| {
            let buffer = gtk::TextBuffer::new(None);
            let plain = "Simple plain text note with no formatting.";
            load_markup_into_buffer(&buffer, plain);

            let (start, end) = buffer.bounds();
            assert_eq!(buffer.text(&start, &end, false), plain);

            let serialized = buffer_to_markup(&buffer);
            assert_eq!(serialized, plain);
        });
    }

    #[test]
    fn test_insert_text_signal() {
        crate::ui::run_gtk_test(|| {
            let buffer = gtk::TextBuffer::new(None);
            setup_rich_tags(&buffer);
            buffer.connect_local("insert-text", true, |values| {
                let buf = values[0].get::<gtk::TextBuffer>().unwrap();
                let end_iter = values[1].get::<gtk::TextIter>().unwrap();
                let text = values[2].get::<String>().unwrap();
                let char_count = text.chars().count() as i32;
                let mut start_iter = end_iter;
                start_iter.backward_chars(char_count);
                if let Some(tag) = buf.tag_table().lookup("bold") {
                    buf.apply_tag(&tag, &start_iter, &end_iter);
                }
                None
            });
            buffer.insert_at_cursor("hello");
            let markup = buffer_to_markup(&buffer);
            assert_eq!(markup, "<b>hello</b>");
        });
    }

    #[test]
    fn test_pending_format_typing() {
        crate::ui::run_gtk_test(|| {
            let panel = SpathaStudyPanel::new();
            let vk = VerseKey::new("John", 3, 16);
            panel.set_active_verse(&vk);

            let imp = panel.imp();
            // Initially, no formatting is active
            assert!(!imp.note_bold_button.is_active());
            assert!(!imp.note_italic_button.is_active());
            assert!(!imp.note_underline_button.is_active());
            assert!(!imp.note_strikethrough_button.is_active());
            assert!(!imp.note_big_button.is_active());

            // 1. Toggle Bold button without any text selected
            toggle_format_with_imp(imp, "bold", None);
            assert!(imp.note_bold_button.is_active());

            // 2. Type "Bold text "
            imp.notes_textview.buffer().insert_at_cursor("Bold text ");
            assert!(imp.note_bold_button.is_active());

            // 3. Toggle Italic ON as well
            toggle_format_with_imp(imp, "italic", None);
            assert!(imp.note_bold_button.is_active());
            assert!(imp.note_italic_button.is_active());

            // 4. Type "bold and italic "
            imp.notes_textview.buffer().insert_at_cursor("bold and italic ");

            // 5. Toggle Bold OFF
            toggle_format_with_imp(imp, "bold", None);
            assert!(!imp.note_bold_button.is_active());
            assert!(imp.note_italic_button.is_active());

            // 6. Type "italic only"
            imp.notes_textview.buffer().insert_at_cursor("italic only");

            let markup = buffer_to_markup(&imp.notes_textview.buffer());
            assert_eq!(
                markup,
                "<b>Bold text </b><i><b>bold and italic </b></i><i>italic only</i>"
            );
        });
    }

    #[test]
    fn test_pending_format_navigation_and_all_tags() {
        crate::ui::run_gtk_test(|| {
            let panel = SpathaStudyPanel::new();
            let vk = VerseKey::new("Romans", 8, 28);
            panel.set_active_verse(&vk);

            let imp = panel.imp();

            // Toggle Underline, Strikethrough, and Big
            toggle_format_with_imp(imp, "underline", None);
            toggle_format_with_imp(imp, "strikethrough", None);
            toggle_format_with_imp(imp, "big", None);

            assert!(imp.note_underline_button.is_active());
            assert!(imp.note_strikethrough_button.is_active());
            assert!(imp.note_big_button.is_active());

            // Type text
            imp.notes_textview.buffer().insert_at_cursor("Styled text");
            let markup = buffer_to_markup(&imp.notes_textview.buffer());
            assert_eq!(markup, "<s><u><big>Styled text</big></u></s>");

            // Move cursor to start of buffer (simulating user navigation)
            let start = imp.notes_textview.buffer().start_iter();
            imp.notes_textview.buffer().place_cursor(&start);

            // Because cursor moved via navigation without typing, pending_formatting is cleared
            // and toolbar syncs to start position (which has the tags because "Styled text" starts at 0)
            assert!(imp.note_underline_button.is_active());
        });
    }

    #[test]
    fn test_small_text_and_mutual_exclusion() {
        crate::ui::run_gtk_test(|| {
            let panel = SpathaStudyPanel::new();
            let vk = VerseKey::new("Matthew", 5, 14);
            panel.set_active_verse(&vk);
            let imp = panel.imp();

            // Toggle Small
            toggle_format_with_imp(imp, "small", None);
            assert!(imp.note_small_button.is_active());
            assert!(!imp.note_big_button.is_active());

            // Type small text
            imp.notes_textview.buffer().insert_at_cursor("small text ");
            assert_eq!(buffer_to_markup(&imp.notes_textview.buffer()), "<small>small text </small>");

            // Toggling Big should turn off Small
            toggle_format_with_imp(imp, "big", None);
            assert!(imp.note_big_button.is_active());
            assert!(!imp.note_small_button.is_active());

            imp.notes_textview.buffer().insert_at_cursor("big text");
            assert_eq!(
                buffer_to_markup(&imp.notes_textview.buffer()),
                "<small>small text </small><big>big text</big>"
            );
        });
    }

    #[test]
    fn test_active_card_and_live_feed_sync() {
        crate::ui::run_gtk_test(|| {
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_study_panel_live_feed_{}.db",
                glib::random_int()
            ));
            let ud = Rc::new(RefCell::new(UserDataManager::new_with_path(temp_db.clone())));
            let panel = SpathaStudyPanel::new();
            panel.set_user_data(ud.clone());

            let vk1 = VerseKey::new("Acts", 1, 1);
            let vk11 = VerseKey::new("Acts", 1, 11);
            ud.borrow().save_note(&vk1, "First note");
            panel.set_active_verse(&vk11);

            let imp = panel.imp();
            assert_eq!(imp.notes_verse_chip.label().as_str(), "Acts 1:11");
            assert!(imp.notes_placeholder_label.property::<bool>("visible"));
            assert!(!imp.notes_status_label.property::<bool>("visible"));
            assert!(imp.notes_total_count_label.property::<bool>("visible"));
            assert_eq!(imp.notes_total_count_label.label().as_str(), "1 note");
            assert!(panel.is_showing_chapter_notes());

            // Typing immediately updates placeholder, status, live chapter feed, and total count
            imp.notes_textview.buffer().insert_at_cursor("Angels note");
            assert!(!imp.notes_placeholder_label.property::<bool>("visible"));
            assert!(imp.notes_status_label.property::<bool>("visible"));
            assert_eq!(imp.notes_status_label.label().as_str(), "Saved");
            assert_eq!(imp.notes_total_count_label.label().as_str(), "2 notes");

            let row0 = imp.chapter_notes_list.row_at_index(0).expect("row 0");
            let row1 = imp.chapter_notes_list.row_at_index(1).expect("row 1");
            assert!(!row0.has_css_class("active-note"));
            assert!(row1.has_css_class("active-note"));

            // Book scope switches feed view and heading
            imp.book_scope_button.emit_clicked();
            assert!(panel.is_showing_book_notes());
            assert!(imp.book_scope_button.is_active());
            assert!(!imp.chapter_scope_button.is_active());
            assert_eq!(imp.notes_feed_heading.label().as_str(), "Notes in Acts");

            // Expand hides feed and collapses restores it
            imp.expand_editor_button.emit_clicked();
            assert!(!imp.notes_feed_section.property::<bool>("visible"));
            assert!(imp.notes_compose_card.vexpands());
            assert!(!panel.is_showing_book_notes());

            imp.expand_editor_button.emit_clicked();
            assert!(imp.notes_feed_section.property::<bool>("visible"));
            assert!(!imp.notes_compose_card.vexpands());
            assert!(panel.is_showing_book_notes());

            let _ = std::fs::remove_file(&temp_db);
        });
    }
}





