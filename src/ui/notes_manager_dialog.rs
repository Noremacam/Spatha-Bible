use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib, pango, CompositeTemplate};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use crate::backend::verse_key::{Testament, BIBLE_BOOKS};
use crate::backend::{UserDataManager, VerseKey, VerseNote};
use crate::i18n::{book_name, format_month_year, format_short_date, tr, tr_fmt};
use crate::ui::study_panel::{
    buffer_to_markup, get_cursor_formatting, load_markup_into_buffer, setup_rich_tags,
    toggle_format, PendingFormatting,
};
use crate::ui::{ReaderColorScheme, SpathaPassagePicker};

pub fn format_friendly_date(sqlite_timestamp: &str) -> String {
    let date_part = sqlite_timestamp
        .split(|c: char| c.is_whitespace() || c == 'T')
        .next()
        .unwrap_or(sqlite_timestamp);
    let parts: Vec<&str> = date_part.split('-').collect();
    if parts.len() == 3 {
        if let (Ok(year), Ok(month), Ok(day)) = (
            parts[0].parse::<i32>(),
            parts[1].parse::<u32>(),
            parts[2].parse::<u32>(),
        ) {
            if let Some(date) = format_short_date(day, month, year) {
                return date;
            }
        }
    }
    date_part.to_string()
}

fn format_date_group_label(sqlite_timestamp: &str) -> String {
    let date_part = sqlite_timestamp
        .split(|c: char| c.is_whitespace() || c == 'T')
        .next()
        .unwrap_or(sqlite_timestamp);
    let parts: Vec<&str> = date_part.split('-').collect();
    if parts.len() == 3 {
        if let (Ok(year), Ok(month), Ok(day)) = (
            parts[0].parse::<i32>(),
            parts[1].parse::<u32>(),
            parts[2].parse::<u32>(),
        ) {
            if let Ok(now) = glib::DateTime::now_local() {
                if now.year() == year
                    && now.month() as u32 == month
                    && now.day_of_month() as u32 == day
                {
                    return tr("Today");
                }
                if let Ok(yesterday) = now.add_days(-1) {
                    if yesterday.year() == year
                        && yesterday.month() as u32 == month
                        && yesterday.day_of_month() as u32 == day
                    {
                        return tr("Yesterday");
                    }
                }
            }
            if let Some(month_year) = format_month_year(month, year) {
                return month_year;
            }
        }
    }
    tr("Unknown Date")
}

/// Escapes `plain_text` for Pango markup and highlights case-insensitive occurrences
/// of every whitespace-separated term in `query`.
pub fn highlight_snippet_markup(plain_text: &str, query: &str) -> String {
    let text = plain_text.trim();
    if text.is_empty() {
        return String::new();
    }

    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect();
    if terms.is_empty() {
        return glib::markup_escape_text(text).to_string();
    }

    // Build a lowercased string alongside char-boundary maps back to `text`.
    let mut lowered = String::with_capacity(text.len());
    let mut lower_to_orig_start: Vec<usize> = Vec::with_capacity(text.len());
    let mut lower_to_orig_end: Vec<usize> = Vec::with_capacity(text.len());

    for (orig_idx, ch) in text.char_indices() {
        let orig_end = orig_idx + ch.len_utf8();
        for lch in ch.to_lowercase() {
            for _ in 0..lch.len_utf8() {
                lower_to_orig_start.push(orig_idx);
                lower_to_orig_end.push(orig_end);
            }
            lowered.push(lch);
        }
    }

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for term in &terms {
        let mut search_from = 0usize;
        while let Some(pos) = lowered[search_from..].find(term.as_str()) {
            let match_start = search_from + pos;
            let match_end = match_start + term.len();
            if match_end > 0 && match_end <= lower_to_orig_end.len() {
                let orig_s = lower_to_orig_start[match_start];
                let orig_e = lower_to_orig_end[match_end - 1];
                if orig_s < orig_e {
                    ranges.push((orig_s, orig_e));
                }
            }
            // Advance by one full UTF-8 character so overlapping terms remain searchable
            if let Some(ch) = lowered[match_start..].chars().next() {
                search_from = match_start + ch.len_utf8();
            } else {
                break;
            }
        }
    }

    if ranges.is_empty() {
        return glib::markup_escape_text(text).to_string();
    }

    ranges.sort_by_key(|&(s, e)| (s, e));
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }

    let mut out = String::with_capacity(text.len() + merged.len() * 48);
    let mut cursor = 0usize;
    for (s, e) in merged {
        if cursor < s {
            out.push_str(&glib::markup_escape_text(&text[cursor..s]));
        }
        out.push_str("<span bgcolor=\"#f5c211\" bgalpha=\"35%\" weight=\"bold\">");
        out.push_str(&glib::markup_escape_text(&text[s..e]));
        out.push_str("</span>");
        cursor = e;
    }
    if cursor < text.len() {
        out.push_str(&glib::markup_escape_text(&text[cursor..]));
    }
    out
}

/// Converts Spatha's simple Pango study-note markup into clean Markdown.
pub fn pango_markup_to_markdown(markup: &str) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut chars = markup.trim().chars().peekable();

    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag = String::new();
            while let Some(&nc) = chars.peek() {
                chars.next();
                if nc == '>' {
                    break;
                }
                tag.push(nc);
            }
            let trimmed = tag.trim().to_lowercase();
            let name = trimmed
                .strip_prefix('/')
                .unwrap_or(&trimmed)
                .split_whitespace()
                .next()
                .unwrap_or("");
            match name {
                "b" | "strong" => out.push_str("**"),
                "i" | "em" => out.push('*'),
                "s" | "strike" | "del" => out.push_str("~~"),
                "u" | "ins" | "big" | "small" => {}
                _ => {
                    out.push('<');
                    out.push_str(&tag);
                    out.push('>');
                }
            }
        } else if c == '&' {
            let mut entity = String::new();
            while let Some(&nc) = chars.peek() {
                if nc == ';' {
                    chars.next();
                    break;
                } else if nc.is_alphanumeric() || nc == '#' {
                    entity.push(chars.next().unwrap());
                } else {
                    break;
                }
            }
            match entity.as_str() {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ => {
                    out.push('&');
                    out.push_str(&entity);
                }
            }
        } else {
            out.push(c);
        }
    }

    out.trim().to_string()
}

/// Formats study notes as a canonically grouped Markdown document.
pub fn format_notes_as_markdown(
    notes: &[VerseNote],
    translation: &str,
    mut verse_lookup: impl FnMut(&VerseKey) -> Option<String>,
) -> String {
    let mut sorted: Vec<&VerseNote> = notes.iter().collect();
    sorted.sort_by(|a, b| {
        let idx_a = BIBLE_BOOKS
            .iter()
            .position(|bk| bk.name == a.verse_key.book)
            .unwrap_or(usize::MAX);
        let idx_b = BIBLE_BOOKS
            .iter()
            .position(|bk| bk.name == b.verse_key.book)
            .unwrap_or(usize::MAX);
        idx_a
            .cmp(&idx_b)
            .then_with(|| a.verse_key.book.cmp(&b.verse_key.book))
            .then_with(|| a.verse_key.chapter.cmp(&b.verse_key.chapter))
            .then_with(|| a.verse_key.verse.cmp(&b.verse_key.verse))
    });

    let mut md = format!("# {}\n", tr("Study Notes"));
    let mut current_book: Option<&str> = None;
    let trans_clean = translation.trim();

    for note in sorted {
        if current_book != Some(note.verse_key.book.as_str()) {
            current_book = Some(note.verse_key.book.as_str());
            md.push_str(&format!("\n## {}\n", book_name(&note.verse_key.book)));
        }
        md.push_str(&format!("\n### {}\n\n", note.verse_key.display_label()));
        if let Some(verse_text) = verse_lookup(&note.verse_key) {
            let trimmed_v = verse_text.trim();
            if !trimmed_v.is_empty() {
                if trans_clean.is_empty() {
                    md.push_str(&format!("> \"{}\"\n\n", trimmed_v));
                } else {
                    md.push_str(&format!("> \"{}\" ({})\n\n", trimmed_v, trans_clean));
                }
            }
        }
        let body = pango_markup_to_markdown(&note.content);
        if !body.is_empty() {
            md.push_str(&body);
            md.push_str("\n\n");
        }
        let date_str = format_friendly_date(&note.updated_at);
        if !date_str.is_empty() {
            md.push_str(&format!("_{}_\n", tr_fmt("Updated {}", &[&date_str])));
        }
    }

    md
}

fn count_words(text: &str) -> usize {
    text.split_whitespace().count()
}

fn format_word_count(text: &str) -> String {
    let words = count_words(text);
    if words == 1 {
        tr("1 word")
    } else {
        tr_fmt("{} words", &[&words.to_string()])
    }
}

fn set_label_markup_safe(label: &gtk::Label, markup: &str, fallback_plain: &str) {
    if pango::parse_markup(markup, '\0').is_ok() {
        label.set_markup(markup);
    } else {
        label.set_text(fallback_plain);
    }
}

#[derive(Debug, Clone)]
struct ListNoteEntry {
    verse_key: VerseKey,
    row: gtk::ListBoxRow,
    snippet_label: gtk::Label,
    date_label: gtk::Label,
}

#[derive(Debug, Clone)]
struct CardNoteEntry {
    verse_key: VerseKey,
    tile: gtk::Box,
    snippet_label: gtk::Label,
    date_label: gtk::Label,
}

#[derive(Debug)]
struct EditorWidgets {
    root: gtk::Box,
    drawer_close_btn: gtk::Button,
    verse_title: gtk::Label,
    status_label: gtk::Label,
    copy_btn: gtk::Button,
    copy_icon: gtk::Image,
    copy_label: gtk::Label,
    open_btn: gtk::Button,
    verse_context_card: gtk::Box,
    translation_tag: gtk::Label,
    verse_text: gtk::Label,
    editor_card: gtk::Box,
    textview: gtk::TextView,
    placeholder_label: gtk::Label,
    bold_btn: gtk::ToggleButton,
    italic_btn: gtk::ToggleButton,
    underline_btn: gtk::ToggleButton,
    strikethrough_btn: gtk::ToggleButton,
    small_btn: gtk::ToggleButton,
    big_btn: gtk::ToggleButton,
    word_count_label: gtk::Label,
    meta_label: gtk::Label,
    delete_btn: gtk::Button,
}

fn build_editor_widgets() -> EditorWidgets {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();
    root.add_css_class("notes-detail-pane");

    // Detail Header
    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    header.add_css_class("notes-detail-header");

    let drawer_close_btn = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(tr("Back to notes"))
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    drawer_close_btn.add_css_class("flat");
    drawer_close_btn.add_css_class("notes-drawer-close-btn");

    let title_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();

    let verse_title = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    verse_title.add_css_class("notes-detail-ref");

    let status_label = gtk::Label::builder()
        .xalign(0.0)
        .valign(gtk::Align::Center)
        .build();
    status_label.add_css_class("notes-detail-status");

    title_box.append(&verse_title);
    title_box.append(&status_label);

    let copy_btn = gtk::Button::builder()
        .tooltip_text(tr("Copy verse and note"))
        .valign(gtk::Align::Center)
        .build();
    copy_btn.add_css_class("notes-detail-subtle-btn");
    let copy_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(5)
        .build();
    let copy_icon = gtk::Image::from_icon_name("edit-copy-symbolic");
    let copy_label = gtk::Label::new(Some(&tr("Copy")));
    copy_box.append(&copy_icon);
    copy_box.append(&copy_label);
    copy_btn.set_child(Some(&copy_box));

    let open_btn = gtk::Button::builder()
        .tooltip_text(tr("Jump to this verse in the reader and close"))
        .valign(gtk::Align::Center)
        .build();
    open_btn.add_css_class("suggested-action");
    open_btn.add_css_class("notes-detail-open-btn");
    let open_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(5)
        .build();
    open_box.append(&gtk::Label::new(Some(&tr("Open in Reader"))));
    open_box.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    open_btn.set_child(Some(&open_box));

    header.append(&drawer_close_btn);
    header.append(&title_box);
    header.append(&copy_btn);
    header.append(&open_btn);

    // Scrollable Detail Body
    let body_scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .build();

    let body_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(14)
        .margin_end(14)
        .vexpand(true)
        .hexpand(true)
        .build();

    // Scripture Context Card
    let verse_context_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(5)
        .build();
    verse_context_card.add_css_class("notes-verse-context-card");

    let ctx_top = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .build();
    let ctx_kicker = gtk::Label::builder()
        .label(tr("Scripture Context"))
        .xalign(0.0)
        .hexpand(true)
        .build();
    ctx_kicker.add_css_class("notes-context-kicker");

    let translation_tag = gtk::Label::builder()
        .xalign(1.0)
        .valign(gtk::Align::Center)
        .build();
    translation_tag.add_css_class("notes-trans-pill");

    ctx_top.append(&ctx_kicker);
    ctx_top.append(&translation_tag);

    let verse_text = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .selectable(true)
        .xalign(0.0)
        .build();
    verse_text.add_css_class("notes-verse-context-text");

    verse_context_card.append(&ctx_top);
    verse_context_card.append(&verse_text);

    // Rich-Text Editor Card (reusing sidebar compose card styling)
    let editor_card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .overflow(gtk::Overflow::Hidden)
        .build();
    editor_card.add_css_class("spatha-note-compose-card");
    editor_card.add_css_class("notes-modal-editor-card");

    let overlay = gtk::Overlay::builder()
        .hexpand(true)
        .vexpand(true)
        .build();

    let textview = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(12)
        .right_margin(12)
        .top_margin(10)
        .bottom_margin(10)
        .hexpand(true)
        .vexpand(true)
        .build();
    textview.add_css_class("spatha-notes-textview");
    textview.add_css_class("notes-modal-textview");

    let editor_scrolled = gtk::ScrolledWindow::builder()
        .has_frame(false)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .min_content_height(140)
        .hexpand(true)
        .vexpand(true)
        .child(&textview)
        .build();
    overlay.set_child(Some(&editor_scrolled));

    let placeholder_label = gtk::Label::builder()
        .label(tr("Write a study note for this verse…"))
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .margin_start(12)
        .margin_end(12)
        .margin_top(10)
        .margin_bottom(10)
        .can_target(false)
        .wrap(true)
        .xalign(0.0)
        .build();
    placeholder_label.add_css_class("spatha-note-placeholder");
    overlay.add_overlay(&placeholder_label);

    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .hexpand(true)
        .build();
    toolbar.add_css_class("spatha-notes-toolbar");
    toolbar.add_css_class("spatha-note-compose-toolbar");

    let bold_btn = gtk::ToggleButton::builder()
        .icon_name("format-text-bold-symbolic")
        .tooltip_text(tr("Bold (Ctrl+B)"))
        .build();
    bold_btn.add_css_class("flat");

    let italic_btn = gtk::ToggleButton::builder()
        .icon_name("format-text-italic-symbolic")
        .tooltip_text(tr("Italic (Ctrl+I)"))
        .build();
    italic_btn.add_css_class("flat");

    let underline_btn = gtk::ToggleButton::builder()
        .icon_name("format-text-underline-symbolic")
        .tooltip_text(tr("Underline (Ctrl+U)"))
        .build();
    underline_btn.add_css_class("flat");

    let strikethrough_btn = gtk::ToggleButton::builder()
        .icon_name("format-text-strikethrough-symbolic")
        .tooltip_text(tr("Strikethrough (Ctrl+Shift+X)"))
        .build();
    strikethrough_btn.add_css_class("flat");

    let small_lbl = gtk::Label::new(None);
    small_lbl.set_markup("<b>A<small>-</small></b>");
    let small_btn = gtk::ToggleButton::builder()
        .child(&small_lbl)
        .tooltip_text(tr("Small Text (Ctrl+Shift+< / Ctrl+[)"))
        .build();
    small_btn.add_css_class("flat");

    let big_lbl = gtk::Label::new(None);
    big_lbl.set_markup("<b>A<small>+</small></b>");
    let big_btn = gtk::ToggleButton::builder()
        .child(&big_lbl)
        .tooltip_text(tr("Large Text (Ctrl+Shift+> / Ctrl+])"))
        .build();
    big_btn.add_css_class("flat");

    let spacer = gtk::Box::builder().hexpand(true).build();
    let word_count_label = gtk::Label::builder()
        .xalign(1.0)
        .valign(gtk::Align::Center)
        .margin_end(6)
        .build();
    word_count_label.add_css_class("dim-label");
    word_count_label.add_css_class("caption");

    toolbar.append(&bold_btn);
    toolbar.append(&italic_btn);
    toolbar.append(&underline_btn);
    toolbar.append(&strikethrough_btn);
    toolbar.append(&small_btn);
    toolbar.append(&big_btn);
    toolbar.append(&spacer);
    toolbar.append(&word_count_label);

    editor_card.append(&overlay);
    editor_card.append(&toolbar);

    body_box.append(&verse_context_card);
    body_box.append(&editor_card);
    body_scrolled.set_child(Some(&body_box));

    // Detail Footer
    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    footer.add_css_class("notes-detail-footer");

    let meta_label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    meta_label.add_css_class("dim-label");
    meta_label.add_css_class("caption");

    let delete_btn = gtk::Button::builder()
        .label(tr("Delete Note"))
        .valign(gtk::Align::Center)
        .build();
    delete_btn.add_css_class("flat");
    delete_btn.add_css_class("destructive-action");
    delete_btn.add_css_class("notes-delete-btn");

    footer.append(&meta_label);
    footer.append(&delete_btn);

    root.append(&header);
    root.append(&body_scrolled);
    root.append(&footer);

    EditorWidgets {
        root,
        drawer_close_btn,
        verse_title,
        status_label,
        copy_btn,
        copy_icon,
        copy_label,
        open_btn,
        verse_context_card,
        translation_tag,
        verse_text,
        editor_card,
        textview,
        placeholder_label,
        bold_btn,
        italic_btn,
        underline_btn,
        strikethrough_btn,
        small_btn,
        big_btn,
        word_count_label,
        meta_label,
        delete_btn,
    }
}

mod imp {
    use super::*;
    use once_cell::sync::Lazy;

    #[derive(Debug, CompositeTemplate)]
    #[template(resource = "/io/github/noremacam/Spatha/ui/notes_manager_dialog.ui")]
    pub struct SpathaNotesManagerDialog {
        #[template_child]
        pub toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub total_count_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub view_list_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub view_cards_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub new_note_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub export_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub filter_bar: TemplateChild<gtk::Box>,
        #[template_child]
        pub notes_search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub mode_recent_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub mode_book_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub sort_dir_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub book_filter_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub main_content_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub empty_status_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub no_matches_status_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub clear_filters_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub list_split_view: TemplateChild<adw::NavigationSplitView>,
        #[template_child]
        pub master_notes_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub library_summary_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub list_detail_nav_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub list_editor_slot: TemplateChild<adw::Bin>,
        #[template_child]
        pub cards_split_view: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub cards_summary_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub cards_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub cards_editor_slot: TemplateChild<adw::Bin>,

        pub(super) editor: RefCell<Option<EditorWidgets>>,
        pub settings: gio::Settings,
        pub user_data: RefCell<Option<Rc<RefCell<UserDataManager>>>>,
        pub active_translation: RefCell<String>,
        pub initial_verse: RefCell<Option<VerseKey>>,
        pub color_scheme: RefCell<ReaderColorScheme>,
        pub font_family: RefCell<String>,

        pub view_mode: RefCell<String>,
        pub group_by_book: Cell<bool>,
        pub sort_ascending: Cell<bool>,
        pub filter_book: RefCell<Option<String>>,

        pub selected_verse: RefCell<Option<VerseKey>>,
        pub active_draft: RefCell<Option<VerseKey>>,
        pub selected_updated_at: RefCell<Option<String>>,
        pub selected_has_saved_note: Cell<bool>,

        pub(super) list_entries: RefCell<Vec<ListNoteEntry>>,
        pub(super) card_entries: RefCell<Vec<CardNoteEntry>>,
        pub verse_text_cache: RefCell<HashMap<(String, u32), HashMap<u32, String>>>,
        pub copy_reset_source: RefCell<Option<glib::SourceId>>,

        pub pending_formatting: Cell<Option<PendingFormatting>>,
        pub just_inserted: Cell<bool>,
        pub is_loading_note: Cell<bool>,
        pub is_syncing_toolbar: Cell<bool>,
        pub is_syncing_controls: Cell<bool>,
        pub is_syncing_selection: Cell<bool>,
    }

    impl Default for SpathaNotesManagerDialog {
        fn default() -> Self {
            Self {
                toast_overlay: Default::default(),
                total_count_label: Default::default(),
                view_list_btn: Default::default(),
                view_cards_btn: Default::default(),
                new_note_button: Default::default(),
                export_button: Default::default(),
                filter_bar: Default::default(),
                notes_search_entry: Default::default(),
                mode_recent_btn: Default::default(),
                mode_book_btn: Default::default(),
                sort_dir_btn: Default::default(),
                book_filter_button: Default::default(),
                main_content_stack: Default::default(),
                empty_status_page: Default::default(),
                no_matches_status_page: Default::default(),
                clear_filters_btn: Default::default(),
                list_split_view: Default::default(),
                master_notes_list: Default::default(),
                library_summary_label: Default::default(),
                list_detail_nav_page: Default::default(),
                list_editor_slot: Default::default(),
                cards_split_view: Default::default(),
                cards_summary_label: Default::default(),
                cards_flowbox: Default::default(),
                cards_editor_slot: Default::default(),

                editor: RefCell::new(None),
                settings: gio::Settings::new(crate::config::BASE_ID),
                user_data: RefCell::new(None),
                active_translation: RefCell::new("KJV".to_string()),
                initial_verse: RefCell::new(None),
                color_scheme: RefCell::new(ReaderColorScheme::System),
                font_family: RefCell::new("system".to_string()),

                view_mode: RefCell::new("list".to_string()),
                group_by_book: Cell::new(false),
                sort_ascending: Cell::new(false),
                filter_book: RefCell::new(None),

                selected_verse: RefCell::new(None),
                active_draft: RefCell::new(None),
                selected_updated_at: RefCell::new(None),
                selected_has_saved_note: Cell::new(false),

                list_entries: RefCell::new(Vec::new()),
                card_entries: RefCell::new(Vec::new()),
                verse_text_cache: RefCell::new(HashMap::new()),
                copy_reset_source: RefCell::new(None),

                pending_formatting: Cell::new(None),
                just_inserted: Cell::new(false),
                is_loading_note: Cell::new(false),
                is_syncing_toolbar: Cell::new(false),
                is_syncing_controls: Cell::new(false),
                is_syncing_selection: Cell::new(false),
            }
        }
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
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![
                    glib::subclass::Signal::builder("note-selected")
                        .param_types([
                            String::static_type(),
                            u32::static_type(),
                            u32::static_type(),
                        ])
                        .build(),
                    glib::subclass::Signal::builder("note-mutated")
                        .param_types([
                            String::static_type(),
                            u32::static_type(),
                            u32::static_type(),
                            bool::static_type(),
                        ])
                        .build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            crate::i18n::localize_widget_tree(&*obj);
            crate::ui::add_close_shortcut(&*obj);

            // Build single reusable detail/editor widget
            let editor = build_editor_widgets();
            setup_rich_tags(&editor.textview.buffer());
            self.editor.replace(Some(editor));

            // Restore persisted view mode (list | cards)
            let saved_mode = self.settings.string("notes-manager-view-mode");
            let initial_mode = if saved_mode == "cards" {
                "cards"
            } else {
                "list"
            };
            obj.apply_view_mode(initial_mode, false);

            // Set up export menu + actions
            obj.setup_export_menu();

            // Set up "+ New Note" verse picker popover
            obj.setup_new_note_picker();

            // Wire editor signals, shortcuts, and formatting controls
            obj.setup_editor_signals();

            // Wire header/filter/list controls
            obj.setup_filter_and_view_signals();

            // Keyboard shortcuts (Ctrl+F for search, Esc to close Cards drawer first)
            obj.setup_shortcuts();

            // Responsive breakpoint for narrow / edge-snapped windows
            obj.setup_responsive_breakpoint();

            // Sync theme classes
            obj.sync_theme_classes();
        }

        fn dispose(&self) {
            if let Some(source_id) = self.copy_reset_source.borrow_mut().take() {
                source_id.remove();
            }
        }
    }

    impl WidgetImpl for SpathaNotesManagerDialog {}

    impl AdwDialogImpl for SpathaNotesManagerDialog {
        fn closed(&self) {
            if let Some(source_id) = self.copy_reset_source.borrow_mut().take() {
                source_id.remove();
            }
        }
    }
}

glib::wrapper! {
    pub struct SpathaNotesManagerDialog(ObjectSubclass<imp::SpathaNotesManagerDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl SpathaNotesManagerDialog {
    pub fn new(user_data: Rc<RefCell<UserDataManager>>) -> Self {
        Self::new_with_context(user_data, "KJV", None, ReaderColorScheme::System, "system")
    }

    pub fn new_with_context(
        user_data: Rc<RefCell<UserDataManager>>,
        active_translation: &str,
        initial_verse: Option<VerseKey>,
        color_scheme: ReaderColorScheme,
        font_family: &str,
    ) -> Self {
        let obj: Self = glib::Object::builder().build();
        {
            let imp = obj.imp();
            *imp.user_data.borrow_mut() = Some(user_data);
            let trans = if active_translation.trim().is_empty() {
                "KJV"
            } else {
                active_translation.trim()
            };
            *imp.active_translation.borrow_mut() = trans.to_string();
            *imp.initial_verse.borrow_mut() = initial_verse;
            if let Some(popover) = imp.new_note_button.popover() {
                if let Ok(picker) = popover.downcast::<SpathaPassagePicker>() {
                    picker.set_translation(trans);
                }
            }
        }
        obj.set_color_scheme(color_scheme);
        obj.set_font_family(font_family);
        obj.rebuild_book_filter_popover();
        obj.refresh_views(true);
        obj
    }

    pub fn set_color_scheme(&self, scheme: ReaderColorScheme) {
        *self.imp().color_scheme.borrow_mut() = scheme;
        self.sync_theme_classes();
    }

    fn sync_theme_classes(&self) {
        let scheme = *self.imp().color_scheme.borrow();
        let is_dark = match scheme {
            ReaderColorScheme::Light => false,
            ReaderColorScheme::Dark | ReaderColorScheme::Amoled => true,
            ReaderColorScheme::System => adw::StyleManager::default().is_dark(),
        };
        if is_dark {
            self.add_css_class("dark");
        } else {
            self.remove_css_class("dark");
        }
        if scheme == ReaderColorScheme::Amoled {
            self.add_css_class("amoled-mode");
        } else {
            self.remove_css_class("amoled-mode");
        }
    }

    pub fn set_font_family(&self, family: &str) {
        let imp = self.imp();
        *imp.font_family.borrow_mut() = family.to_string();
        if let Some(ref editor) = *imp.editor.borrow() {
            for cls in [
                "font-sans",
                "font-atkinson",
                "font-dyslexic",
                "font-classic-serif",
            ] {
                editor.verse_text.remove_css_class(cls);
            }
            match family {
                "sans" => editor.verse_text.add_css_class("font-sans"),
                "atkinson_hyperlegible" | "atkinson-hyperlegible" => {
                    editor.verse_text.add_css_class("font-atkinson");
                }
                "dyslexic" => editor.verse_text.add_css_class("font-dyslexic"),
                "classic-serif" => editor.verse_text.add_css_class("font-classic-serif"),
                _ => {}
            }
        }
    }

    pub fn set_view_mode(&self, mode: &str) {
        self.apply_view_mode(mode, true);
    }

    fn apply_view_mode(&self, mode: &str, persist: bool) {
        let normalized = if mode == "cards" { "cards" } else { "list" };
        let imp = self.imp();

        *imp.view_mode.borrow_mut() = normalized.to_string();
        if persist {
            let _ = imp
                .settings
                .set_string("notes-manager-view-mode", normalized);
        }

        imp.is_syncing_controls.set(true);
        imp.view_list_btn.set_active(normalized == "list");
        imp.view_cards_btn.set_active(normalized == "cards");
        imp.is_syncing_controls.set(false);

        // Detach editor from old slot before attaching to the new slot
        imp.list_editor_slot.set_child(None::<&gtk::Widget>);
        imp.cards_editor_slot.set_child(None::<&gtk::Widget>);
        if let Some(ref editor) = *imp.editor.borrow() {
            if normalized == "cards" {
                imp.cards_editor_slot.set_child(Some(&editor.root));
            } else {
                imp.list_editor_slot.set_child(Some(&editor.root));
            }
        }

        if normalized == "cards" {
            imp.cards_split_view.set_show_sidebar(false);
        }

        let current_stack = imp.main_content_stack.visible_child_name();
        if !matches!(
            current_stack.as_deref(),
            Some("empty") | Some("no_matches")
        ) {
            imp.main_content_stack.set_visible_child_name(normalized);
        }

        self.sync_drawer_close_button();
        self.sync_cards_grid_columns();
    }

    fn sync_cards_grid_columns(&self) {
        let imp = self.imp();
        let (min_cols, max_cols) = if imp.cards_split_view.is_collapsed() {
            (1, 2)
        } else if imp.cards_split_view.shows_sidebar() {
            (2, 2)
        } else {
            (2, 3)
        };
        imp.cards_flowbox.set_min_children_per_line(min_cols);
        imp.cards_flowbox.set_max_children_per_line(max_cols);
    }

    fn sync_drawer_close_button(&self) {
        let imp = self.imp();
        let Some(ref editor) = *imp.editor.borrow() else {
            return;
        };
        if imp.view_mode.borrow().as_str() == "cards" {
            editor
                .drawer_close_btn
                .set_icon_name("window-close-symbolic");
            editor
                .drawer_close_btn
                .set_tooltip_text(Some(&tr("Close note drawer")));
            editor.drawer_close_btn.set_visible(true);
        } else if imp.list_split_view.is_collapsed() {
            editor
                .drawer_close_btn
                .set_icon_name("go-previous-symbolic");
            editor
                .drawer_close_btn
                .set_tooltip_text(Some(&tr("Back to notes list")));
            editor.drawer_close_btn.set_visible(true);
        } else {
            editor.drawer_close_btn.set_visible(false);
        }
    }

    fn setup_export_menu(&self) {
        let actions = gio::SimpleActionGroup::new();

        let export_action = gio::SimpleAction::new("export-markdown", None);
        let dlg_exp = self.downgrade();
        export_action.connect_activate(move |_, _| {
            if let Some(dlg) = dlg_exp.upgrade() {
                dlg.open_export_markdown_dialog();
            }
        });
        actions.add_action(&export_action);

        let copy_action = gio::SimpleAction::new("copy-markdown", None);
        let dlg_copy = self.downgrade();
        copy_action.connect_activate(move |_, _| {
            if let Some(dlg) = dlg_copy.upgrade() {
                dlg.copy_all_notes_as_markdown();
            }
        });
        actions.add_action(&copy_action);

        self.insert_action_group("notes", Some(&actions));

        let menu = gio::Menu::new();
        menu.append(Some(&tr("Export All as Markdown…")), Some("notes.export-markdown"));
        menu.append(Some(&tr("Copy All as Markdown")), Some("notes.copy-markdown"));
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        self.imp().export_button.set_popover(Some(&popover));
    }

    fn setup_new_note_picker(&self) {
        let picker = SpathaPassagePicker::new();
        picker.set_translation_strip_visible(false);
        picker.set_translation(&self.imp().active_translation.borrow());

        let dlg_show = self.downgrade();
        picker.connect_show(move |p| {
            if let Some(dlg) = dlg_show.upgrade() {
                let w = dlg.width();
                if w > 0 {
                    p.set_compact_width(Some((w - 24).clamp(320, 524)));
                } else {
                    p.set_compact_width(None);
                }
            }
        });

        let dlg_sel = self.downgrade();
        picker.connect_passage_selected(move |_, book, chapter, verse| {
            if let Some(dlg) = dlg_sel.upgrade() {
                dlg.open_or_create_note(&VerseKey::new(book, chapter, verse));
            }
        });

        self.imp().new_note_button.set_popover(Some(&picker));
    }

    fn setup_editor_signals(&self) {
        let imp = self.imp();
        let Some(ref editor) = *imp.editor.borrow() else {
            return;
        };

        // Back / Close drawer button
        let dlg_close = self.downgrade();
        editor.drawer_close_btn.connect_clicked(move |_| {
            if let Some(dlg) = dlg_close.upgrade() {
                let imp = dlg.imp();
                if imp.view_mode.borrow().as_str() == "cards" {
                    imp.cards_split_view.set_show_sidebar(false);
                } else {
                    imp.list_split_view.set_show_content(false);
                }
            }
        });

        // Copy verse + note
        let dlg_copy = self.downgrade();
        editor.copy_btn.connect_clicked(move |_| {
            if let Some(dlg) = dlg_copy.upgrade() {
                dlg.copy_selected_note_to_clipboard();
            }
        });

        // Open in Reader
        let dlg_open = self.downgrade();
        editor.open_btn.connect_clicked(move |_| {
            if let Some(dlg) = dlg_open.upgrade() {
                dlg.emit_open_selected_note();
            }
        });

        // Delete Note (with Undo toast)
        let dlg_del = self.downgrade();
        editor.delete_btn.connect_clicked(move |_| {
            if let Some(dlg) = dlg_del.upgrade() {
                dlg.delete_selected_note();
            }
        });

        // TextBuffer auto-save & in-place preview sync
        let buffer = editor.textview.buffer();
        let dlg_buf = self.downgrade();
        buffer.connect_changed(move |_| {
            if let Some(dlg) = dlg_buf.upgrade() {
                dlg.on_editor_buffer_changed();
            }
        });

        // Pending formatting support on insert-text
        let dlg_ins = self.downgrade();
        buffer.connect_local("insert-text", true, move |values| {
            if let Some(dlg) = dlg_ins.upgrade() {
                let imp = dlg.imp();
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
                    let table = buf.tag_table();
                    let apply = |name: &str, on: bool| {
                        if let Some(tag) = table.lookup(name) {
                            if on {
                                buf.apply_tag(&tag, &start_iter, &end_iter);
                            } else {
                                buf.remove_tag(&tag, &start_iter, &end_iter);
                            }
                        }
                    };
                    apply("bold", pending.bold);
                    apply("italic", pending.italic);
                    apply("underline", pending.underline);
                    apply("strikethrough", pending.strikethrough);
                    apply("big", pending.big);
                    apply("small", pending.small);
                    imp.just_inserted.set(true);
                }
            }
            None
        });

        let dlg_mark = self.downgrade();
        buffer.connect_mark_set(move |_, _, mark| {
            if mark.name().as_deref() == Some("insert") {
                if let Some(dlg) = dlg_mark.upgrade() {
                    let imp = dlg.imp();
                    if !imp.just_inserted.take() {
                        imp.pending_formatting.set(None);
                    }
                    dlg.sync_toolbar_states();
                }
            }
        });

        // Formatting buttons
        let connect_fmt = |btn: &gtk::ToggleButton, tag: &'static str| {
            let dlg_w = self.downgrade();
            let btn_c = btn.clone();
            btn.connect_toggled(move |_| {
                if let Some(dlg) = dlg_w.upgrade() {
                    if dlg.imp().is_syncing_toolbar.get() {
                        return;
                    }
                    dlg.toggle_editor_format(tag, Some(btn_c.is_active()));
                }
            });
        };
        connect_fmt(&editor.bold_btn, "bold");
        connect_fmt(&editor.italic_btn, "italic");
        connect_fmt(&editor.underline_btn, "underline");
        connect_fmt(&editor.strikethrough_btn, "strikethrough");
        connect_fmt(&editor.small_btn, "small");
        connect_fmt(&editor.big_btn, "big");

        // Rich-text keyboard shortcuts
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let dlg_key = self.downgrade();
        key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
            if let Some(dlg) = dlg_key.upgrade() {
                let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
                let alt = state.contains(gdk::ModifierType::ALT_MASK);
                if ctrl && !shift && !alt && (keyval == gdk::Key::b || keyval == gdk::Key::B) {
                    dlg.toggle_editor_format("bold", None);
                    return glib::Propagation::Stop;
                }
                if ctrl && !shift && !alt && (keyval == gdk::Key::i || keyval == gdk::Key::I) {
                    dlg.toggle_editor_format("italic", None);
                    return glib::Propagation::Stop;
                }
                if ctrl && !shift && !alt && (keyval == gdk::Key::u || keyval == gdk::Key::U) {
                    dlg.toggle_editor_format("underline", None);
                    return glib::Propagation::Stop;
                }
                if (ctrl && shift && (keyval == gdk::Key::x || keyval == gdk::Key::X))
                    || (ctrl && alt && (keyval == gdk::Key::s || keyval == gdk::Key::S))
                {
                    dlg.toggle_editor_format("strikethrough", None);
                    return glib::Propagation::Stop;
                }
                if (ctrl && (keyval == gdk::Key::greater || (shift && keyval == gdk::Key::period)))
                    || (ctrl && !shift && keyval == gdk::Key::bracketright)
                {
                    dlg.toggle_editor_format("big", None);
                    return glib::Propagation::Stop;
                }
                if (ctrl && (keyval == gdk::Key::less || (shift && keyval == gdk::Key::comma)))
                    || (ctrl && !shift && keyval == gdk::Key::bracketleft)
                {
                    dlg.toggle_editor_format("small", None);
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        editor.textview.add_controller(key_ctrl);

        // Focus ring on editor card
        let focus_ctrl = gtk::EventControllerFocus::new();
        let card_enter = editor.editor_card.clone();
        focus_ctrl.connect_enter(move |_| card_enter.add_css_class("focused"));
        let card_leave = editor.editor_card.clone();
        focus_ctrl.connect_leave(move |_| card_leave.remove_css_class("focused"));
        editor.textview.add_controller(focus_ctrl);
    }

    fn setup_filter_and_view_signals(&self) {
        let imp = self.imp();

        // View mode switcher: List | Cards
        let dlg_list = self.downgrade();
        imp.view_list_btn.connect_toggled(move |btn| {
            if let Some(dlg) = dlg_list.upgrade() {
                if dlg.imp().is_syncing_controls.get() {
                    return;
                }
                if btn.is_active() {
                    dlg.set_view_mode("list");
                } else if !dlg.imp().view_cards_btn.is_active() {
                    dlg.imp().is_syncing_controls.set(true);
                    btn.set_active(true);
                    dlg.imp().is_syncing_controls.set(false);
                }
            }
        });

        let dlg_cards = self.downgrade();
        imp.view_cards_btn.connect_toggled(move |btn| {
            if let Some(dlg) = dlg_cards.upgrade() {
                if dlg.imp().is_syncing_controls.get() {
                    return;
                }
                if btn.is_active() {
                    dlg.set_view_mode("cards");
                } else if !dlg.imp().view_list_btn.is_active() {
                    dlg.imp().is_syncing_controls.set(true);
                    btn.set_active(true);
                    dlg.imp().is_syncing_controls.set(false);
                }
            }
        });

        // Search entry
        let dlg_search = self.downgrade();
        imp.notes_search_entry.connect_search_changed(move |_| {
            if let Some(dlg) = dlg_search.upgrade() {
                dlg.refresh_views(false);
            }
        });
        let dlg_search_text = self.downgrade();
        imp.notes_search_entry
            .connect_notify_local(Some("text"), move |_, _| {
                if let Some(dlg) = dlg_search_text.upgrade() {
                    dlg.refresh_views(false);
                }
            });

        // Recent | By Book toggle
        let dlg_rec = self.downgrade();
        imp.mode_recent_btn.connect_toggled(move |btn| {
            if let Some(dlg) = dlg_rec.upgrade() {
                let imp = dlg.imp();
                if imp.is_syncing_controls.get() {
                    return;
                }
                if btn.is_active() {
                    imp.is_syncing_controls.set(true);
                    imp.mode_book_btn.set_active(false);
                    imp.is_syncing_controls.set(false);
                    imp.group_by_book.set(false);
                    dlg.refresh_views(false);
                } else if !imp.mode_book_btn.is_active() {
                    imp.is_syncing_controls.set(true);
                    btn.set_active(true);
                    imp.is_syncing_controls.set(false);
                }
            }
        });

        let dlg_book = self.downgrade();
        imp.mode_book_btn.connect_toggled(move |btn| {
            if let Some(dlg) = dlg_book.upgrade() {
                let imp = dlg.imp();
                if imp.is_syncing_controls.get() {
                    return;
                }
                if btn.is_active() {
                    imp.is_syncing_controls.set(true);
                    imp.mode_recent_btn.set_active(false);
                    imp.is_syncing_controls.set(false);
                    imp.group_by_book.set(true);
                    dlg.refresh_views(false);
                } else if !imp.mode_recent_btn.is_active() {
                    imp.is_syncing_controls.set(true);
                    btn.set_active(true);
                    imp.is_syncing_controls.set(false);
                }
            }
        });

        // Sort direction button
        let dlg_dir = self.downgrade();
        imp.sort_dir_btn.connect_clicked(move |btn| {
            if let Some(dlg) = dlg_dir.upgrade() {
                let imp = dlg.imp();
                let asc = !imp.sort_ascending.get();
                imp.sort_ascending.set(asc);
                btn.set_icon_name(if asc {
                    "view-sort-ascending-symbolic"
                } else {
                    "view-sort-descending-symbolic"
                });
                dlg.refresh_views(false);
            }
        });

        // Clear filters button on no-matches state
        let dlg_clr = self.downgrade();
        imp.clear_filters_btn.connect_clicked(move |_| {
            if let Some(dlg) = dlg_clr.upgrade() {
                dlg.clear_filters();
            }
        });

        // Master list row selection
        let dlg_sel = self.downgrade();
        imp.master_notes_list.connect_row_selected(move |_, row_opt| {
            if let Some(dlg) = dlg_sel.upgrade() {
                let imp = dlg.imp();
                if imp.is_syncing_selection.get() {
                    return;
                }
                let Some(row) = row_opt else {
                    return;
                };
                let vk_opt = imp
                    .list_entries
                    .borrow()
                    .iter()
                    .find(|e| e.row == *row)
                    .map(|e| e.verse_key.clone());
                if let Some(vk) = vk_opt {
                    dlg.select_note(&vk, false);
                    if imp.list_split_view.is_collapsed() {
                        imp.list_split_view.set_show_content(true);
                    }
                }
            }
        });

        let dlg_coll = self.downgrade();
        imp.list_split_view.connect_collapsed_notify(move |_| {
            if let Some(dlg) = dlg_coll.upgrade() {
                dlg.sync_drawer_close_button();
            }
        });

        let dlg_sb = self.downgrade();
        imp.cards_split_view.connect_show_sidebar_notify(move |_| {
            if let Some(dlg) = dlg_sb.upgrade() {
                dlg.sync_drawer_close_button();
                dlg.sync_cards_grid_columns();
            }
        });

        let dlg_cc = self.downgrade();
        imp.cards_split_view.connect_collapsed_notify(move |_| {
            if let Some(dlg) = dlg_cc.upgrade() {
                dlg.sync_cards_grid_columns();
            }
        });
    }

    fn setup_shortcuts(&self) {
        // Ctrl+F focuses search entry
        let ctrl = gtk::ShortcutController::new();
        let dlg_find = self.downgrade();
        let find_action = gtk::CallbackAction::new(move |_, _| {
            if let Some(dlg) = dlg_find.upgrade() {
                let entry = &dlg.imp().notes_search_entry;
                entry.grab_focus();
                entry.select_region(0, -1);
            }
            glib::Propagation::Stop
        });
        ctrl.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>f"),
            Some(find_action),
        ));
        self.add_controller(ctrl);

        // Escape closes Cards drawer before closing the whole dialog
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let dlg_esc = self.downgrade();
        key_ctrl.connect_key_pressed(move |_, keyval, _, _| {
            if keyval == gdk::Key::Escape {
                if let Some(dlg) = dlg_esc.upgrade() {
                    let imp = dlg.imp();
                    if imp.view_mode.borrow().as_str() == "cards"
                        && imp.cards_split_view.shows_sidebar()
                    {
                        imp.cards_split_view.set_show_sidebar(false);
                        return glib::Propagation::Stop;
                    }
                }
            }
            glib::Propagation::Proceed
        });
        self.add_controller(key_ctrl);
    }

    fn setup_responsive_breakpoint(&self) {
        let condition = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            680.0,
            adw::LengthUnit::Sp,
        );
        let bp = adw::Breakpoint::new(condition);

        let dlg_apply = self.downgrade();
        bp.connect_apply(move |_| {
            if let Some(dlg) = dlg_apply.upgrade() {
                let imp = dlg.imp();
                imp.list_split_view.set_collapsed(true);
                imp.cards_split_view.set_collapsed(true);
                dlg.sync_drawer_close_button();
                dlg.sync_cards_grid_columns();
            }
        });

        let dlg_unapply = self.downgrade();
        bp.connect_unapply(move |_| {
            if let Some(dlg) = dlg_unapply.upgrade() {
                let imp = dlg.imp();
                imp.list_split_view.set_collapsed(false);
                // Preserve overlay sidebar visibility because set_collapsed(false)
                // automatically forces show-sidebar = true in libadwaita.
                let was_shown = imp.cards_split_view.shows_sidebar();
                imp.cards_split_view.set_collapsed(false);
                imp.cards_split_view.set_show_sidebar(was_shown);
                dlg.sync_drawer_close_button();
                dlg.sync_cards_grid_columns();
            }
        });

        self.add_breakpoint(bp);
    }

    fn lookup_verse_text(&self, vk: &VerseKey) -> Option<String> {
        let imp = self.imp();
        let chapter_key = (vk.book.clone(), vk.chapter);
        if let Some(ch_map) = imp.verse_text_cache.borrow().get(&chapter_key) {
            return ch_map.get(&vk.verse).cloned();
        }

        let trans = imp.active_translation.borrow().clone();
        let verses = crate::backend::sample_data::get_chapter_verses(&trans, &vk.book, vk.chapter);
        let mut ch_map = HashMap::with_capacity(verses.len());
        for (v_num, text) in verses {
            let cleaned = text.trim().to_string();
            if !cleaned.is_empty() {
                ch_map.insert(v_num, cleaned);
            }
        }
        let result = ch_map.get(&vk.verse).cloned();
        imp.verse_text_cache
            .borrow_mut()
            .insert(chapter_key, ch_map);
        result
    }

    fn clear_filters(&self) {
        let imp = self.imp();
        *imp.filter_book.borrow_mut() = None;
        imp.book_filter_button.set_label(&tr("All Books"));
        imp.notes_search_entry.set_text("");
        self.rebuild_book_filter_popover();
        self.refresh_views(false);
    }

    fn rebuild_book_filter_popover(&self) {
        let imp = self.imp();
        let books = imp
            .user_data
            .borrow()
            .as_ref()
            .map(|ud| ud.borrow().get_books_with_notes())
            .unwrap_or_default();

        let popover = gtk::Popover::new();
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(240)
            .build();

        let current_filter = imp.filter_book.borrow().clone();
        let all_btn = gtk::Button::builder()
            .label(tr("All Books"))
            .hexpand(true)
            .build();
        all_btn.add_css_class("flat");
        all_btn.add_css_class("spatha-all-books-btn");
        if current_filter.is_none() {
            all_btn.add_css_class("selected");
        }
        let dlg_all = self.downgrade();
        let pop_all = popover.downgrade();
        all_btn.connect_clicked(move |_| {
            if let Some(dlg) = dlg_all.upgrade() {
                *dlg.imp().filter_book.borrow_mut() = None;
                dlg.imp().book_filter_button.set_label(&tr("All Books"));
                dlg.rebuild_book_filter_popover();
                dlg.refresh_views(false);
            }
            if let Some(p) = pop_all.upgrade() {
                p.popdown();
            }
        });
        outer.append(&all_btn);

        if !books.is_empty() {
            outer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let scrolled = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .propagate_natural_height(true)
                .max_content_height(320)
                .build();
            let list_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .build();

            let mut ot: Vec<(String, u32)> = Vec::new();
            let mut apo: Vec<(String, u32)> = Vec::new();
            let mut nt: Vec<(String, u32)> = Vec::new();
            let mut other: Vec<(String, u32)> = Vec::new();

            for (name, count) in books {
                match BIBLE_BOOKS
                    .iter()
                    .find(|b| b.name == name)
                    .map(|b| b.testament)
                {
                    Some(Testament::OldTestament) => ot.push((name, count)),
                    Some(Testament::Apocrypha) => apo.push((name, count)),
                    Some(Testament::NewTestament) => nt.push((name, count)),
                    None => other.push((name, count)),
                }
            }

            let add_section = |title: &str, items: Vec<(String, u32)>| {
                if items.is_empty() {
                    return;
                }
                let hdr = gtk::Label::builder()
                    .label(title)
                    .xalign(0.0)
                    .margin_start(8)
                    .margin_top(4)
                    .build();
                hdr.add_css_class("notes-group-header-label");
                list_box.append(&hdr);

                for (b_name, count) in items {
                    let row_btn = gtk::Button::builder().hexpand(true).build();
                    row_btn.add_css_class("flat");
                    row_btn.add_css_class("notes-book-filter-row");
                    if current_filter.as_deref() == Some(b_name.as_str()) {
                        row_btn.add_css_class("selected");
                    }
                    let hbox = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(8)
                        .build();
                    let name_lbl = gtk::Label::builder()
                        .label(book_name(&b_name))
                        .xalign(0.0)
                        .hexpand(true)
                        .ellipsize(pango::EllipsizeMode::End)
                        .build();
                    let badge = gtk::Label::builder()
                        .label(count.to_string())
                        .valign(gtk::Align::Center)
                        .build();
                    badge.add_css_class("notes-count-badge");
                    hbox.append(&name_lbl);
                    hbox.append(&badge);
                    row_btn.set_child(Some(&hbox));

                    let dlg_b = self.downgrade();
                    let pop_b = popover.downgrade();
                    let b_clone = b_name.clone();
                    row_btn.connect_clicked(move |_| {
                        if let Some(dlg) = dlg_b.upgrade() {
                            *dlg.imp().filter_book.borrow_mut() = Some(b_clone.clone());
                            dlg.imp()
                                .book_filter_button
                                .set_label(&book_name(&b_clone));
                            dlg.rebuild_book_filter_popover();
                            dlg.refresh_views(false);
                        }
                        if let Some(p) = pop_b.upgrade() {
                            p.popdown();
                        }
                    });
                    list_box.append(&row_btn);
                }
            };

            add_section(&tr("Old Testament"), ot);
            add_section(&tr("Apocrypha / Deuterocanon"), apo);
            add_section(&tr("New Testament"), nt);
            add_section(&tr("Other"), other);

            scrolled.set_child(Some(&list_box));
            outer.append(&scrolled);
        }

        popover.set_child(Some(&outer));
        imp.book_filter_button.set_popover(Some(&popover));
    }

    fn query_filtered_notes(&self) -> (usize, Vec<VerseNote>) {
        let imp = self.imp();
        let Some(ref ud_rc) = *imp.user_data.borrow() else {
            return (0, Vec::new());
        };
        let ud = ud_rc.borrow();
        let total = ud.get_total_note_count();
        let query = imp.notes_search_entry.text();
        let group_by_book = imp.group_by_book.get();
        let sort_asc = imp.sort_ascending.get();
        let filter_book = imp.filter_book.borrow().clone();

        let mut notes = ud.search_notes(query.as_str(), !group_by_book, sort_asc);
        if group_by_book && sort_asc {
            notes.reverse();
        }
        if let Some(ref b) = filter_book {
            notes.retain(|n| n.verse_key.book == *b);
        }
        (total, notes)
    }

    fn refresh_views(&self, allow_initial_autoselect: bool) {
        let imp = self.imp();
        let (total_count, notes) = self.query_filtered_notes();
        let query = imp.notes_search_entry.text().to_string();
        let group_by_book = imp.group_by_book.get();
        let active_draft = imp.active_draft.borrow().clone();

        // Header count badge & export button sensitivity
        if total_count == 0 {
            imp.total_count_label.set_visible(false);
        } else {
            let lbl = if total_count == 1 {
                tr("1 note")
            } else {
                tr_fmt("{} notes", &[&total_count.to_string()])
            };
            imp.total_count_label.set_label(&lbl);
            imp.total_count_label.set_visible(true);
        }
        imp.export_button.set_sensitive(total_count > 0);

        // Library summary counts
        let unique_books: HashSet<&str> =
            notes.iter().map(|n| n.verse_key.book.as_str()).collect();
        let unique_chapters: HashSet<(&str, u32)> = notes
            .iter()
            .map(|n| (n.verse_key.book.as_str(), n.verse_key.chapter))
            .collect();
        let summary_text = if notes.len() == 1 {
            tr("1 note")
        } else {
            tr_fmt(
                "{} books · {} chapters",
                &[
                    &unique_books.len().to_string(),
                    &unique_chapters.len().to_string(),
                ],
            )
        };
        imp.library_summary_label.set_label(&summary_text);

        let cards_summary = if !query.trim().is_empty() || imp.filter_book.borrow().is_some() {
            if notes.len() == 1 {
                tr("1 matching note")
            } else {
                tr_fmt("{} matching notes", &[&notes.len().to_string()])
            }
        } else if notes.len() == 1 {
            tr("1 study note")
        } else {
            tr_fmt("{} study notes", &[&notes.len().to_string()])
        };
        imp.cards_summary_label.set_label(&cards_summary);

        // Decide stack state
        if total_count == 0 && active_draft.is_none() {
            self.clear_rendered_collections();
            imp.main_content_stack.set_visible_child_name("empty");
            return;
        }
        if notes.is_empty() && active_draft.is_none() {
            self.clear_rendered_collections();
            imp.main_content_stack.set_visible_child_name("no_matches");
            return;
        }

        let current_mode = imp.view_mode.borrow().clone();
        imp.main_content_stack
            .set_visible_child_name(&current_mode);

        // Determine target selection before rendering
        let current_sel = imp.selected_verse.borrow().clone();
        let target_sel: Option<VerseKey> = if let Some(ref draft) = active_draft {
            Some(draft.clone())
        } else if allow_initial_autoselect {
            let init_vk = imp.initial_verse.borrow().clone();
            init_vk
                .as_ref()
                .and_then(|vk| {
                    notes
                        .iter()
                        .find(|n| n.verse_key == *vk)
                        .or_else(|| {
                            notes.iter().find(|n| {
                                n.verse_key.book == vk.book
                                    && n.verse_key.chapter == vk.chapter
                            })
                        })
                })
                .map(|n| n.verse_key.clone())
                .or_else(|| notes.first().map(|n| n.verse_key.clone()))
        } else if let Some(ref cur) = current_sel {
            if notes.iter().any(|n| n.verse_key == *cur) {
                Some(cur.clone())
            } else {
                notes.first().map(|n| n.verse_key.clone())
            }
        } else {
            notes.first().map(|n| n.verse_key.clone())
        };

        // Rebuild List & Cards
        self.clear_rendered_collections();
        let mut last_group: Option<String> = None;
        let mut new_list_entries = Vec::with_capacity(notes.len());
        let mut new_card_entries = Vec::with_capacity(notes.len());

        for note in &notes {
            let group_title = if group_by_book {
                book_name(&note.verse_key.book)
            } else {
                format_date_group_label(&note.updated_at)
            };
            if last_group.as_deref() != Some(group_title.as_str()) {
                last_group = Some(group_title.clone());
                let header_row = gtk::ListBoxRow::builder()
                    .activatable(false)
                    .selectable(false)
                    .focusable(false)
                    .build();
                header_row.add_css_class("notes-group-header-row");
                let lbl = gtk::Label::builder()
                    .label(&group_title)
                    .xalign(0.0)
                    .build();
                lbl.add_css_class("notes-group-header-label");
                header_row.set_child(Some(&lbl));
                imp.master_notes_list.append(&header_row);
            }

            let list_entry = self.build_master_list_entry(note, &query);
            imp.master_notes_list.append(&list_entry.row);
            new_list_entries.push(list_entry);

            let card_entry = self.build_card_entry(note, &query);
            imp.cards_flowbox.insert(&card_entry.tile, -1);
            new_card_entries.push(card_entry);
        }

        *imp.list_entries.borrow_mut() = new_list_entries;
        *imp.card_entries.borrow_mut() = new_card_entries;

        if let Some(vk) = target_sel {
            let is_draft = active_draft.as_ref() == Some(&vk);
            let need_reload = is_draft || imp.selected_verse.borrow().as_ref() != Some(&vk);
            if need_reload {
                self.select_note(&vk, false);
            } else {
                self.sync_selection_highlights(&vk);
            }
        }
    }

    fn clear_rendered_collections(&self) {
        let imp = self.imp();
        imp.is_syncing_selection.set(true);
        while let Some(child) = imp.master_notes_list.first_child() {
            imp.master_notes_list.remove(&child);
        }
        while let Some(child) = imp.cards_flowbox.first_child() {
            imp.cards_flowbox.remove(&child);
        }
        imp.list_entries.borrow_mut().clear();
        imp.card_entries.borrow_mut().clear();
        imp.is_syncing_selection.set(false);
    }

    fn build_master_list_entry(&self, note: &VerseNote, query: &str) -> ListNoteEntry {
        let row = gtk::ListBoxRow::builder()
            .activatable(true)
            .selectable(true)
            .build();
        row.add_css_class("notes-master-row");
        row.set_cursor_from_name(Some("pointer"));

        let vbox = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(7)
            .margin_bottom(7)
            .margin_start(8)
            .margin_end(8)
            .build();

        let head = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();

        let ref_lbl = gtk::Label::builder()
            .xalign(0.0)
            .valign(gtk::Align::Center)
            .build();
        ref_lbl.add_css_class("spatha-verse-chip");
        let ref_plain = note.verse_key.display_label();
        let ref_markup = highlight_snippet_markup(&ref_plain, query);
        set_label_markup_safe(&ref_lbl, &ref_markup, &ref_plain);

        let date_lbl = gtk::Label::builder()
            .label(format_friendly_date(&note.updated_at))
            .xalign(1.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        date_lbl.add_css_class("notes-master-row-date");

        head.append(&ref_lbl);
        head.append(&date_lbl);

        let snippet_label = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .lines(2)
            .ellipsize(pango::EllipsizeMode::End)
            .width_chars(1)
            .max_width_chars(28)
            .build();
        snippet_label.add_css_class("notes-master-row-snippet");
        let snip_plain = note.plain_text.replace('\n', " ");
        let snip_markup = highlight_snippet_markup(&snip_plain, query);
        set_label_markup_safe(&snippet_label, &snip_markup, snip_plain.trim());

        vbox.append(&head);
        vbox.append(&snippet_label);
        row.set_child(Some(&vbox));

        ListNoteEntry {
            verse_key: note.verse_key.clone(),
            row,
            snippet_label,
            date_label: date_lbl,
        }
    }

    fn build_card_entry(&self, note: &VerseNote, query: &str) -> CardNoteEntry {
        let tile = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .hexpand(true)
            .build();
        tile.add_css_class("notes-card-tile");
        tile.set_cursor_from_name(Some("pointer"));

        let top = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();

        let ref_lbl = gtk::Label::builder()
            .xalign(0.0)
            .valign(gtk::Align::Center)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(18)
            .build();
        ref_lbl.add_css_class("spatha-verse-chip");
        let ref_plain = note.verse_key.display_label();
        let ref_markup = highlight_snippet_markup(&ref_plain, query);
        set_label_markup_safe(&ref_lbl, &ref_markup, &ref_plain);

        let date_lbl = gtk::Label::builder()
            .label(format_friendly_date(&note.updated_at))
            .xalign(1.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        date_lbl.add_css_class("notes-master-row-date");

        top.append(&ref_lbl);
        top.append(&date_lbl);
        tile.append(&top);

        if let Some(v_text) = self.lookup_verse_text(&note.verse_key) {
            let v_lbl = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .lines(1)
                .ellipsize(pango::EllipsizeMode::End)
                .width_chars(1)
                .max_width_chars(24)
                .build();
            v_lbl.add_css_class("notes-card-verse-preview");
            let quoted = format!("“{}”", v_text.trim());
            let v_markup = highlight_snippet_markup(&quoted, query);
            set_label_markup_safe(&v_lbl, &v_markup, &quoted);
            tile.append(&v_lbl);
        }

        let snippet_label = gtk::Label::builder()
            .xalign(0.0)
            .yalign(0.0)
            .hexpand(true)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .lines(3)
            .ellipsize(pango::EllipsizeMode::End)
            .width_chars(1)
            .max_width_chars(24)
            .vexpand(true)
            .build();
        snippet_label.add_css_class("notes-card-snippet");
        let snip_plain = note.plain_text.replace('\n', " ");
        let snip_markup = highlight_snippet_markup(&snip_plain, query);
        set_label_markup_safe(&snippet_label, &snip_markup, snip_plain.trim());
        tile.append(&snippet_label);

        let foot = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::End)
            .build();
        foot.add_css_class("notes-card-footer");

        let book_lbl = gtk::Label::builder()
            .label(book_name(&note.verse_key.book))
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .width_chars(1)
            .max_width_chars(14)
            .build();
        book_lbl.add_css_class("dim-label");
        book_lbl.add_css_class("caption");

        let open_btn = gtk::Button::builder()
            .label(tr("Open"))
            .tooltip_text(tr("Open in Reader"))
            .build();
        open_btn.add_css_class("flat");
        open_btn.add_css_class("notes-card-open-btn");

        let dlg_open = self.downgrade();
        let vk_open = note.verse_key.clone();
        open_btn.connect_clicked(move |_| {
            if let Some(dlg) = dlg_open.upgrade() {
                dlg.emit_by_name::<()>(
                    "note-selected",
                    &[&vk_open.book, &vk_open.chapter, &vk_open.verse],
                );
            }
        });

        foot.append(&book_lbl);
        foot.append(&open_btn);
        tile.append(&foot);

        // Clicking tile opens it in the slide-over editor drawer
        let click = gtk::GestureClick::new();
        let dlg_click = self.downgrade();
        let vk_click = note.verse_key.clone();
        click.connect_released(move |_, _, _, _| {
            if let Some(dlg) = dlg_click.upgrade() {
                dlg.select_note(&vk_click, false);
                dlg.imp().cards_split_view.set_show_sidebar(true);
            }
        });
        tile.add_controller(click);

        CardNoteEntry {
            verse_key: note.verse_key.clone(),
            tile,
            snippet_label,
            date_label: date_lbl,
        }
    }

    fn sync_selection_highlights(&self, vk: &VerseKey) {
        let imp = self.imp();
        imp.is_syncing_selection.set(true);
        let row_opt = imp
            .list_entries
            .borrow()
            .iter()
            .find(|e| e.verse_key == *vk)
            .map(|e| e.row.clone());
        imp.master_notes_list.select_row(row_opt.as_ref());

        for card in imp.card_entries.borrow().iter() {
            if card.verse_key == *vk {
                card.tile.add_css_class("selected");
            } else {
                card.tile.remove_css_class("selected");
            }
        }
        imp.is_syncing_selection.set(false);
    }

    pub fn select_note(&self, vk: &VerseKey, focus_editor: bool) {
        let imp = self.imp();
        *imp.selected_verse.borrow_mut() = Some(vk.clone());

        let detailed = imp
            .user_data
            .borrow()
            .as_ref()
            .and_then(|ud| ud.borrow().get_note_detailed(vk));

        let (content, updated_at_opt, has_saved) = match detailed {
            Some(n) => (n.content, Some(n.updated_at), true),
            None => (String::new(), None, false),
        };
        imp.selected_has_saved_note.set(has_saved);
        *imp.selected_updated_at.borrow_mut() = updated_at_opt.clone();

        if has_saved && imp.active_draft.borrow().as_ref() == Some(vk) {
            *imp.active_draft.borrow_mut() = None;
        }

        self.sync_selection_highlights(vk);

        let verse_opt = self.lookup_verse_text(vk);
        let trans = imp.active_translation.borrow().clone();

        if let Some(ref editor) = *imp.editor.borrow() {
            editor.verse_title.set_label(&vk.display_label());
            editor.translation_tag.set_label(&trans);

            if let Some(v_text) = verse_opt {
                editor
                    .verse_text
                    .set_label(&format!("“{}”", v_text.trim()));
                editor.verse_context_card.set_visible(true);
            } else {
                editor.verse_context_card.set_visible(false);
            }

            imp.pending_formatting.set(None);
            imp.just_inserted.set(false);
            imp.is_loading_note.set(true);
            load_markup_into_buffer(&editor.textview.buffer(), &content);
            imp.is_loading_note.set(false);

            self.sync_toolbar_states();
            self.sync_editor_status_and_meta(vk, has_saved, updated_at_opt.as_deref());

            if focus_editor {
                editor.textview.grab_focus();
            }
        }
    }

    pub fn open_or_create_note(&self, vk: &VerseKey) {
        let existing = self
            .imp()
            .user_data
            .borrow()
            .as_ref()
            .and_then(|ud| ud.borrow().get_note_detailed(vk));

        if existing.is_some() {
            *self.imp().active_draft.borrow_mut() = None;
            // Clear active search/book filters if they would hide the existing note
            let visible_now = {
                let (_, notes) = self.query_filtered_notes();
                notes.iter().any(|n| n.verse_key == *vk)
            };
            if !visible_now {
                *self.imp().filter_book.borrow_mut() = None;
                self.imp().book_filter_button.set_label(&tr("All Books"));
                self.imp().notes_search_entry.set_text("");
                self.rebuild_book_filter_popover();
                self.refresh_views(false);
            }
            self.select_note(vk, true);
        } else {
            *self.imp().active_draft.borrow_mut() = Some(vk.clone());
            let mode = self.imp().view_mode.borrow().clone();
            self.imp().main_content_stack.set_visible_child_name(&mode);
            self.select_note(vk, true);
        }

        let imp = self.imp();
        if imp.view_mode.borrow().as_str() == "cards" {
            imp.cards_split_view.set_show_sidebar(true);
        } else if imp.list_split_view.is_collapsed() {
            imp.list_split_view.set_show_content(true);
        }
        self.sync_drawer_close_button();
        self.sync_cards_grid_columns();
    }

    fn sync_editor_status_and_meta(
        &self,
        vk: &VerseKey,
        has_saved: bool,
        updated_at: Option<&str>,
    ) {
        let imp = self.imp();
        let Some(ref editor) = *imp.editor.borrow() else {
            return;
        };
        let buf = editor.textview.buffer();
        let (start, end) = buf.bounds();
        let plain = buf.text(&start, &end, false);
        let is_empty = plain.trim().is_empty();

        editor.placeholder_label.set_visible(is_empty);
        editor.word_count_label.set_label(&format_word_count(&plain));
        editor.delete_btn.set_visible(has_saved);
        editor.delete_btn.set_sensitive(has_saved);

        editor.status_label.remove_css_class("saved");
        editor.status_label.remove_css_class("draft");
        if is_empty {
            if imp.active_draft.borrow().as_ref() == Some(vk) {
                editor.status_label.set_label(&tr("Draft"));
                editor.status_label.add_css_class("draft");
                editor.status_label.set_visible(true);
            } else {
                editor.status_label.set_label(&tr("Empty"));
                editor.status_label.set_visible(true);
            }
        } else {
            editor.status_label.set_label(&tr("Saved"));
            editor.status_label.add_css_class("saved");
            editor.status_label.set_visible(true);
        }

        let ch_str = vk.chapter.to_string();
        let book_ch = tr_fmt("{} Ch. {}", &[&book_name(&vk.book), ch_str.as_str()]);
        if has_saved {
            if let Some(ts) = updated_at {
                let d_str = format_friendly_date(ts);
                editor
                    .meta_label
                    .set_label(&tr_fmt("Updated {} · {}", &[d_str.as_str(), book_ch.as_str()]));
            } else {
                editor.meta_label.set_label(&book_ch);
            }
        } else {
            editor
                .meta_label
                .set_label(&tr_fmt("New note draft · {}", &[book_ch.as_str()]));
        }
    }

    fn on_editor_buffer_changed(&self) {
        let imp = self.imp();
        if imp.is_loading_note.get() {
            return;
        }
        let Some(vk) = imp.selected_verse.borrow().clone() else {
            return;
        };
        let (markup, plain) = {
            let Some(ref editor) = *imp.editor.borrow() else {
                return;
            };
            let buf = editor.textview.buffer();
            let (start, end) = buf.bounds();
            let plain = buf.text(&start, &end, false).to_string();
            let markup = buffer_to_markup(&buf);
            (markup, plain)
        };

        let has_note = !plain.trim().is_empty();
        let was_draft = imp.active_draft.borrow().as_ref() == Some(&vk);
        let was_saved = imp.selected_has_saved_note.get();

        // Avoid persisting empty draft rows when user hasn't typed anything yet
        if !has_note && !was_saved {
            self.sync_editor_status_and_meta(&vk, false, None);
            return;
        }

        let saved_ts = if let Some(ref ud_rc) = *imp.user_data.borrow() {
            let ud = ud_rc.borrow();
            ud.save_note(&vk, &markup);
            ud.get_note_detailed(&vk).map(|n| n.updated_at)
        } else {
            None
        };

        imp.selected_has_saved_note.set(has_note);
        *imp.selected_updated_at.borrow_mut() = saved_ts.clone();
        if has_note && was_draft {
            *imp.active_draft.borrow_mut() = None;
        }

        self.sync_editor_status_and_meta(&vk, has_note, saved_ts.as_deref());

        // Update matching row/card snippet in-place to avoid losing focus/cursor while typing
        let query = imp.notes_search_entry.text().to_string();
        let snip_plain = plain.replace('\n', " ");
        let snip_markup = highlight_snippet_markup(&snip_plain, &query);
        let date_label_str = saved_ts
            .as_deref()
            .map(format_friendly_date)
            .unwrap_or_default();

        let mut updated_in_place = false;
        for entry in imp.list_entries.borrow().iter() {
            if entry.verse_key == vk {
                set_label_markup_safe(&entry.snippet_label, &snip_markup, snip_plain.trim());
                if !date_label_str.is_empty() {
                    entry.date_label.set_label(&date_label_str);
                }
                updated_in_place = true;
                break;
            }
        }
        for card in imp.card_entries.borrow().iter() {
            if card.verse_key == vk {
                set_label_markup_safe(&card.snippet_label, &snip_markup, snip_plain.trim());
                if !date_label_str.is_empty() {
                    card.date_label.set_label(&date_label_str);
                }
                break;
            }
        }

        // Only rebuild list/cards when a draft transitions into a newly saved note
        if has_note && (was_draft || !updated_in_place) {
            self.rebuild_book_filter_popover();
            self.refresh_views(false);
            if let Some(ref editor) = *imp.editor.borrow() {
                editor.textview.grab_focus();
            }
        }

        self.emit_by_name::<()>("note-mutated", &[&vk.book, &vk.chapter, &vk.verse, &has_note]);
    }

    fn toggle_editor_format(&self, tag_name: &str, target_active: Option<bool>) {
        let imp = self.imp();
        let Some(ref editor) = *imp.editor.borrow() else {
            return;
        };
        let buffer = editor.textview.buffer();
        setup_rich_tags(&buffer);

        if buffer.selection_bounds().is_some() {
            toggle_format(&buffer, tag_name);
            imp.pending_formatting.set(None);
        } else {
            let mut fmt = imp
                .pending_formatting
                .get()
                .unwrap_or_else(|| get_cursor_formatting(&buffer));
            let next = |cur: bool| target_active.unwrap_or(!cur);
            match tag_name {
                "bold" => fmt.bold = next(fmt.bold),
                "italic" => fmt.italic = next(fmt.italic),
                "underline" => fmt.underline = next(fmt.underline),
                "strikethrough" => fmt.strikethrough = next(fmt.strikethrough),
                "big" => {
                    fmt.big = next(fmt.big);
                    if fmt.big {
                        fmt.small = false;
                    }
                }
                "small" => {
                    fmt.small = next(fmt.small);
                    if fmt.small {
                        fmt.big = false;
                    }
                }
                _ => {}
            }
            imp.pending_formatting.set(Some(fmt));
        }

        editor.textview.grab_focus();
        self.sync_toolbar_states();
    }

    fn sync_toolbar_states(&self) {
        let imp = self.imp();
        if imp.is_syncing_toolbar.get() {
            return;
        }
        let Some(ref editor) = *imp.editor.borrow() else {
            return;
        };
        imp.is_syncing_toolbar.set(true);
        let fmt = imp
            .pending_formatting
            .get()
            .unwrap_or_else(|| get_cursor_formatting(&editor.textview.buffer()));
        editor.bold_btn.set_active(fmt.bold);
        editor.italic_btn.set_active(fmt.italic);
        editor.underline_btn.set_active(fmt.underline);
        editor.strikethrough_btn.set_active(fmt.strikethrough);
        editor.big_btn.set_active(fmt.big);
        editor.small_btn.set_active(fmt.small);
        imp.is_syncing_toolbar.set(false);
    }

    fn emit_open_selected_note(&self) {
        let Some(vk) = self.imp().selected_verse.borrow().clone() else {
            return;
        };
        self.emit_by_name::<()>("note-selected", &[&vk.book, &vk.chapter, &vk.verse]);
    }

    pub fn delete_selected_note(&self) {
        let imp = self.imp();
        let Some(vk) = imp.selected_verse.borrow().clone() else {
            return;
        };
        let snapshot = imp
            .user_data
            .borrow()
            .as_ref()
            .and_then(|ud| ud.borrow().get_note_detailed(&vk));
        let Some(snap) = snapshot else {
            return;
        };

        if let Some(ref ud_rc) = *imp.user_data.borrow() {
            ud_rc.borrow().delete_note(&vk);
        }

        *imp.active_draft.borrow_mut() = None;
        *imp.selected_verse.borrow_mut() = None;
        imp.selected_has_saved_note.set(false);
        *imp.selected_updated_at.borrow_mut() = None;

        self.emit_by_name::<()>("note-mutated", &[&vk.book, &vk.chapter, &vk.verse, &false]);
        self.rebuild_book_filter_popover();
        self.refresh_views(false);

        if imp.view_mode.borrow().as_str() == "cards" {
            imp.cards_split_view.set_show_sidebar(false);
        }

        let toast = adw::Toast::builder()
            .title(tr_fmt("Deleted note for {}", &[&vk.display_label()]))
            .button_label(tr("Undo"))
            .timeout(5)
            .build();
        let dlg_undo = self.downgrade();
        toast.connect_button_clicked(move |_| {
            if let Some(dlg) = dlg_undo.upgrade() {
                dlg.restore_deleted_note(&snap);
            }
        });
        imp.toast_overlay.add_toast(toast);
    }

    fn restore_deleted_note(&self, snap: &VerseNote) {
        if let Some(ref ud_rc) = *self.imp().user_data.borrow() {
            ud_rc.borrow().save_note_with_timestamp(
                &snap.verse_key,
                &snap.content,
                &snap.updated_at,
            );
        }
        self.emit_by_name::<()>(
            "note-mutated",
            &[
                &snap.verse_key.book,
                &snap.verse_key.chapter,
                &snap.verse_key.verse,
                &true,
            ],
        );
        self.rebuild_book_filter_popover();
        self.refresh_views(false);
        self.select_note(&snap.verse_key, false);
        if self.imp().view_mode.borrow().as_str() == "cards" {
            self.imp().cards_split_view.set_show_sidebar(true);
        }
    }

    fn copy_selected_note_to_clipboard(&self) {
        let imp = self.imp();
        let Some(vk) = imp.selected_verse.borrow().clone() else {
            return;
        };
        let plain = imp
            .editor
            .borrow()
            .as_ref()
            .map(|e| {
                let buf = e.textview.buffer();
                let (s, en) = buf.bounds();
                buf.text(&s, &en, false).trim().to_string()
            })
            .unwrap_or_default();

        let trans = imp.active_translation.borrow().clone();
        let mut out = String::new();
        out.push_str(&vk.display_label());
        if let Some(v_text) = self.lookup_verse_text(&vk) {
            out.push_str(&format!("\n“{}” ({})", v_text.trim(), trans));
        }
        if !plain.is_empty() {
            out.push_str(&format!("\n\n{}", plain));
        }
        self.clipboard().set_text(&out);

        if let Some(source_id) = imp.copy_reset_source.borrow_mut().take() {
            source_id.remove();
        }
        if let Some(ref editor) = *imp.editor.borrow() {
            editor.copy_icon.set_icon_name(Some("object-select-symbolic"));
            editor.copy_label.set_label(&tr("Copied"));
            editor.copy_btn.add_css_class("copied");
        }
        let dlg_weak = self.downgrade();
        let source_id = glib::timeout_add_local_once(Duration::from_millis(1800), move || {
            if let Some(dlg) = dlg_weak.upgrade() {
                let imp = dlg.imp();
                imp.copy_reset_source.borrow_mut().take();
                if let Some(ref editor) = *imp.editor.borrow() {
                    editor.copy_icon.set_icon_name(Some("edit-copy-symbolic"));
                    editor.copy_label.set_label(&tr("Copy"));
                    editor.copy_btn.remove_css_class("copied");
                }
            }
        });
        *imp.copy_reset_source.borrow_mut() = Some(source_id);
    }

    fn build_markdown_export(&self) -> (usize, String) {
        let notes = self
            .imp()
            .user_data
            .borrow()
            .as_ref()
            .map(|ud| ud.borrow().get_all_notes_by_date(false))
            .unwrap_or_default();
        let trans = self.imp().active_translation.borrow().clone();
        let md = format_notes_as_markdown(&notes, &trans, |vk| self.lookup_verse_text(vk));
        (notes.len(), md)
    }

    fn copy_all_notes_as_markdown(&self) {
        let (count, md) = self.build_markdown_export();
        if count == 0 {
            self.imp()
                .toast_overlay
                .add_toast(adw::Toast::new(&tr("No study notes to copy")));
            return;
        }
        self.clipboard().set_text(&md);
        let msg = if count == 1 {
            tr("Copied 1 note as Markdown")
        } else {
            tr_fmt("Copied {} notes as Markdown", &[&count.to_string()])
        };
        self.imp().toast_overlay.add_toast(adw::Toast::new(&msg));
    }

    fn open_export_markdown_dialog(&self) {
        let (count, md) = self.build_markdown_export();
        if count == 0 {
            self.imp()
                .toast_overlay
                .add_toast(adw::Toast::new(&tr("No study notes to export")));
            return;
        }

        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&tr("Markdown")));
        filter.add_pattern("*.md");
        filter.add_mime_type("text/markdown");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);

        let initial_name = glib::DateTime::now_local()
            .map(|d| {
                format!(
                    "spatha-study-notes-{:04}-{:02}-{:02}.md",
                    d.year(),
                    d.month(),
                    d.day_of_month()
                )
            })
            .unwrap_or_else(|_| "spatha-study-notes.md".to_string());

        let file_dialog = gtk::FileDialog::builder()
            .title(tr("Export Study Notes as Markdown"))
            .modal(true)
            .initial_name(initial_name)
            .filters(&filters)
            .default_filter(&filter)
            .build();

        let parent_win = self.root().and_downcast::<gtk::Window>();
        let dlg_weak = self.downgrade();
        file_dialog.save(
            parent_win.as_ref(),
            None::<&gio::Cancellable>,
            move |result| {
                let Ok(file) = result else { return };
                let Some(dlg) = dlg_weak.upgrade() else { return };
                let res = file.replace_contents(
                    md.as_bytes(),
                    None,
                    false,
                    gio::FileCreateFlags::REPLACE_DESTINATION,
                    None::<&gio::Cancellable>,
                );
                let toast_msg = match res {
                    Ok(_) => {
                        if count == 1 {
                            tr("Exported 1 note to Markdown")
                        } else {
                            tr_fmt("Exported {} notes to Markdown", &[&count.to_string()])
                        }
                    }
                    Err(e) => tr_fmt("Could not export notes: {}", &[e.message()]),
                };
                dlg.imp()
                    .toast_overlay
                    .add_toast(adw::Toast::new(&toast_msg));
            },
        );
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

    pub fn connect_note_mutated<F: Fn(&Self, &str, u32, u32, bool) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("note-mutated", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let book = values[1].get::<String>().unwrap();
            let chapter = values[2].get::<u32>().unwrap();
            let verse = values[3].get::<u32>().unwrap();
            let has_note = values[4].get::<bool>().unwrap();
            f(&obj, &book, chapter, verse, has_note);
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dialog_content_is_localized() {
        crate::ui::run_gtk_test(|| {
            let dlg: SpathaNotesManagerDialog = glib::Object::new();
            crate::i18n::localize_widget_tree_for_lang("es", &dlg);
            let imp = dlg.imp();
            let check = |actual: Option<glib::GString>, text: &str| {
                let translated = crate::i18n::tr_for_lang("es", text);
                assert_ne!(translated, text, "missing Spanish translation for {text:?}");
                assert_eq!(actual.as_deref(), Some(translated.as_str()), "widget text for {text:?}");
            };

            check(
                imp.notes_search_entry.placeholder_text(),
                "Search study notes or verse references… (Ctrl+F)",
            );
            check(imp.view_list_btn.tooltip_text(), "List view (Master–Detail)");
            check(imp.view_cards_btn.tooltip_text(), "Cards view (Grid + Drawer)");
            check(
                imp.new_note_button.tooltip_text(),
                "Create or open a study note for any verse",
            );
            check(imp.mode_recent_btn.label(), "Recent");
            check(imp.mode_book_btn.label(), "By Book");
            check(
                imp.empty_status_page.description(),
                "Select a verse in the reader or click New Note above to write your first study note.",
            );
            check(imp.clear_filters_btn.label(), "Clear Filters");
            check(Some(imp.list_detail_nav_page.title()), "Note");
            check(imp.list_split_view.sidebar().map(|s| s.title()), "Notes");
        });
    }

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
    fn test_highlight_snippet_markup() {
        let escaped = highlight_snippet_markup("Grace & Truth <love>", "");
        assert_eq!(escaped, "Grace &amp; Truth &lt;love&gt;");
        assert!(pango::parse_markup(&escaped, '\0').is_ok());

        let hl = highlight_snippet_markup("Ye are the LIGHT of the world & light", "light &");
        assert!(hl.contains("<span bgcolor=\"#f5c211\" bgalpha=\"35%\" weight=\"bold\">LIGHT</span>"));
        assert!(hl.contains("<span bgcolor=\"#f5c211\" bgalpha=\"35%\" weight=\"bold\">light</span>"));
        assert!(hl.contains("<span bgcolor=\"#f5c211\" bgalpha=\"35%\" weight=\"bold\">&amp;</span>"));
        assert!(pango::parse_markup(&hl, '\0').is_ok(), "Highlight markup must parse cleanly: {}", hl);
    }

    #[test]
    fn test_format_notes_as_markdown() {
        let md_body = pango_markup_to_markdown(
            "<b>Bold</b>, <i>italic</i>, <u>under</u>, <s>gone</s> &amp; <small>tiny</small>",
        );
        assert_eq!(md_body, "**Bold**, *italic*, under, ~~gone~~ & tiny");

        let notes = vec![
            VerseNote {
                id: 1,
                verse_key: VerseKey::new("Acts", 1, 1),
                content: "<b>Theophilus</b> note".into(),
                plain_text: "Theophilus note".into(),
                updated_at: "2026-12-27 10:00:00".into(),
            },
            VerseNote {
                id: 2,
                verse_key: VerseKey::new("Genesis", 1, 1),
                content: "Creation".into(),
                plain_text: "Creation".into(),
                updated_at: "2026-01-26 08:00:00".into(),
            },
        ];
        let out = format_notes_as_markdown(&notes, "KJV", |vk| {
            if *vk == VerseKey::new("Genesis", 1, 1) {
                Some("In the beginning God created the heaven and the earth.".into())
            } else {
                None
            }
        });
        assert!(out.contains("## Genesis"));
        assert!(out.contains("### Genesis 1:1"));
        assert!(out.contains("> \"In the beginning God created the heaven and the earth.\" (KJV)"));
        assert!(out.contains("## Acts"));
        assert!(out.contains("**Theophilus** note"));
        assert!(out.find("## Genesis").unwrap() < out.find("## Acts").unwrap());
    }

    #[test]
    fn test_notes_manager_studio_views_editing_undo_and_persistence() {
        crate::ui::run_gtk_test(|| {
            let temp_dir = std::env::temp_dir();
            let db_file =
                temp_dir.join(format!("spatha_notes_studio_test_{}.db", glib::random_int()));
            let mgr = UserDataManager::new_with_path(db_file.clone());

            mgr.save_note_with_timestamp(
                &VerseKey::new("Revelation", 22, 20),
                "Amen. Even so, come, Lord Jesus.",
                "2026-04-10 08:00:00",
            );
            mgr.save_note_with_timestamp(
                &VerseKey::new("Matthew", 5, 3),
                "Blessed are the poor in spirit",
                "2026-02-15 12:00:00",
            );
            mgr.save_note_with_timestamp(
                &VerseKey::new("Matthew", 5, 14),
                "Ye are the light of the world",
                "2026-02-16 12:00:00",
            );
            mgr.save_note_with_timestamp(
                &VerseKey::new("Genesis", 1, 1),
                "In the beginning God created",
                "2026-01-26 10:00:00",
            );

            let ud = Rc::new(RefCell::new(mgr));
            let dlg = SpathaNotesManagerDialog::new_with_context(
                ud.clone(),
                "KJV",
                Some(VerseKey::new("Matthew", 5, 14)),
                ReaderColorScheme::Amoled,
                "serif",
            );
            let imp = dlg.imp();

            // AMOLED styling applied
            assert!(dlg.has_css_class("amoled-mode"));
            assert!(dlg.has_css_class("dark"));

            // Auto-selection prefers initial_verse (zero dead space)
            assert_eq!(
                imp.main_content_stack.visible_child_name().as_deref(),
                Some("list")
            );
            assert_eq!(
                imp.selected_verse.borrow().as_ref(),
                Some(&VerseKey::new("Matthew", 5, 14))
            );
            assert_eq!(imp.total_count_label.label().as_str(), "4 notes");

            // Recent mode newest-first: Revelation 22:20 is first entry
            assert_eq!(
                imp.list_entries.borrow()[0].verse_key,
                VerseKey::new("Revelation", 22, 20)
            );

            // Switch to By Book -> Genesis 1:1 is first entry; reverse -> Revelation 22:20 is first
            imp.mode_book_btn.set_active(true);
            assert_eq!(
                imp.list_entries.borrow()[0].verse_key,
                VerseKey::new("Genesis", 1, 1)
            );
            imp.sort_dir_btn.emit_clicked();
            assert_eq!(
                imp.list_entries.borrow()[0].verse_key,
                VerseKey::new("Revelation", 22, 20)
            );
            imp.sort_dir_btn.emit_clicked();

            // Search filtering
            imp.notes_search_entry.set_text("light");
            assert_eq!(imp.list_entries.borrow().len(), 1);
            assert_eq!(imp.card_entries.borrow().len(), 1);
            imp.clear_filters_btn.emit_clicked();
            assert_eq!(imp.list_entries.borrow().len(), 4);

            // Book filter
            *imp.filter_book.borrow_mut() = Some("Matthew".to_string());
            dlg.refresh_views(false);
            assert_eq!(imp.list_entries.borrow().len(), 2);
            dlg.clear_filters();
            assert_eq!(imp.list_entries.borrow().len(), 4);

            // List <-> Cards toggle reparents the single editor and persists in GSettings
            imp.view_cards_btn.set_active(true);
            assert_eq!(
                imp.main_content_stack.visible_child_name().as_deref(),
                Some("cards")
            );
            assert_eq!(imp.settings.string("notes-manager-view-mode").as_str(), "cards");
            assert!(imp.list_editor_slot.child().is_none());
            assert!(imp.cards_editor_slot.child().is_some());

            // A freshly opened dialog restores "cards" mode
            let dlg2 = SpathaNotesManagerDialog::new_with_context(
                ud.clone(),
                "KJV",
                None,
                ReaderColorScheme::Light,
                "system",
            );
            assert_eq!(dlg2.imp().view_mode.borrow().as_str(), "cards");
            assert!(!dlg2.has_css_class("amoled-mode"));
            assert!(dlg2.imp().cards_editor_slot.child().is_some());

            // Switch back to list
            imp.view_list_btn.set_active(true);
            assert_eq!(imp.settings.string("notes-manager-view-mode").as_str(), "list");
            assert!(imp.list_editor_slot.child().is_some());
            assert!(imp.cards_editor_slot.child().is_none());

            // Track signals
            let mutated: Rc<RefCell<Vec<(String, u32, u32, bool)>>> =
                Rc::new(RefCell::new(Vec::new()));
            let mut_c = mutated.clone();
            dlg.connect_note_mutated(move |_, b, c, v, has| {
                mut_c.borrow_mut().push((b.to_string(), c, v, has));
            });
            let selected: Rc<RefCell<Option<(String, u32, u32)>>> =
                Rc::new(RefCell::new(None));
            let sel_c = selected.clone();
            dlg.connect_note_selected(move |_, b, c, v| {
                *sel_c.borrow_mut() = Some((b.to_string(), c, v));
            });

            // Inline editing saves to SQLite & emits note-mutated
            let matt_5_14 = VerseKey::new("Matthew", 5, 14);
            dlg.select_note(&matt_5_14, false);
            {
                let editor = imp.editor.borrow();
                editor
                    .as_ref()
                    .unwrap()
                    .textview
                    .buffer()
                    .set_text("City on a hill shines brightly");
            }
            assert_eq!(
                ud.borrow().get_note_detailed(&matt_5_14).unwrap().plain_text,
                "City on a hill shines brightly"
            );
            assert!(mutated
                .borrow()
                .iter()
                .any(|x| x == &("Matthew".to_string(), 5, 14, true)));

            // + New Note draft does not persist empty note until text is typed
            let rom_8_28 = VerseKey::new("Romans", 8, 28);
            dlg.open_or_create_note(&rom_8_28);
            assert_eq!(imp.active_draft.borrow().as_ref(), Some(&rom_8_28));
            assert!(ud.borrow().get_note_detailed(&rom_8_28).is_none());
            {
                let editor = imp.editor.borrow();
                editor
                    .as_ref()
                    .unwrap()
                    .textview
                    .buffer()
                    .set_text("All things work together for good");
            }
            assert!(imp.active_draft.borrow().is_none());
            assert_eq!(ud.borrow().get_total_note_count(), 5);

            // Calling open_or_create_note on an existing note selects it instead of drafting
            dlg.open_or_create_note(&VerseKey::new("Genesis", 1, 1));
            assert!(imp.active_draft.borrow().is_none());
            assert_eq!(
                imp.selected_verse.borrow().as_ref(),
                Some(&VerseKey::new("Genesis", 1, 1))
            );

            // Open in Reader emits note-selected
            {
                let editor = imp.editor.borrow();
                editor.as_ref().unwrap().open_btn.emit_clicked();
            }
            assert_eq!(*selected.borrow(), Some(("Genesis".to_string(), 1, 1)));

            // Delete removes from SQLite and restore_deleted_note preserves exact timestamp
            let snap = ud
                .borrow()
                .get_note_detailed(&VerseKey::new("Genesis", 1, 1))
                .unwrap();
            dlg.delete_selected_note();
            assert!(ud
                .borrow()
                .get_note_detailed(&VerseKey::new("Genesis", 1, 1))
                .is_none());
            assert_eq!(ud.borrow().get_total_note_count(), 4);
            assert!(mutated
                .borrow()
                .iter()
                .any(|x| x == &("Genesis".to_string(), 1, 1, false)));

            dlg.restore_deleted_note(&snap);
            let restored = ud
                .borrow()
                .get_note_detailed(&VerseKey::new("Genesis", 1, 1))
                .unwrap();
            assert_eq!(restored.content, snap.content);
            assert_eq!(restored.updated_at, "2026-01-26 10:00:00");
            assert_eq!(ud.borrow().get_total_note_count(), 5);

            let _ = std::fs::remove_file(db_file);
        });
    }

    #[test]
    fn test_cards_grid_multi_column_layout() {
        crate::ui::run_gtk_test(|| {
            let temp_dir = std::env::temp_dir();
            let db_file =
                temp_dir.join(format!("spatha_notes_cards_grid_test_{}.db", glib::random_int()));
            let mgr = UserDataManager::new_with_path(db_file.clone());

            mgr.save_note_with_timestamp(
                &VerseKey::new("John", 1, 14),
                "The phrase literally echoes the idea of pitching a tent or tabernacling among people. It links back to the presence of God dwelling with Israel in Exodus.",
                "2026-12-28 06:00:00",
            );
            mgr.save_note_with_timestamp(
                &VerseKey::new("John", 1, 1),
                "John opens by echoing Genesis 1:1, framing the Word as present before creation. The phrasing sets a cosmic tone for the entire Gospel.",
                "2026-12-28 05:00:00",
            );
            mgr.save_note_with_timestamp(
                &VerseKey::new("John", 1, 5),
                "Light and darkness form a recurring motif throughout John's Gospel. This verse frames light as persistent and undefeated.",
                "2026-12-28 04:00:00",
            );
            mgr.save_note_with_timestamp(
                &VerseKey::new("Genesis", 1, 1),
                "In the beginning God created the heavens and the earth. Echoed directly in John's prologue.",
                "2026-12-27 10:00:00",
            );

            let ud = Rc::new(RefCell::new(mgr));
            let dlg = SpathaNotesManagerDialog::new_with_context(
                ud,
                "KJV",
                Some(VerseKey::new("John", 1, 14)),
                ReaderColorScheme::Dark,
                "serif",
            );
            dlg.set_view_mode("cards");

            let window = gtk::Window::builder()
                .default_width(940)
                .default_height(650)
                .build();
            dlg.present(Some(&window));

            let ctx = glib::MainContext::default();
            for _ in 0..30 {
                while ctx.iteration(false) {}
            }

            let imp = dlg.imp();
            assert!(!imp.cards_split_view.shows_sidebar());
            assert_eq!(imp.cards_flowbox.min_children_per_line(), 2);
            assert_eq!(imp.cards_flowbox.max_children_per_line(), 3);

            // Every card's natural width must stay compact (not inflated by unwrapped label text)
            let tiles: Vec<gtk::Box> = imp
                .card_entries
                .borrow()
                .iter()
                .map(|c| c.tile.clone())
                .collect();
            assert_eq!(tiles.len(), 4);
            for tile in &tiles {
                let (_, nat_w, _, _) = tile.measure(gtk::Orientation::Horizontal, -1);
                assert!(
                    nat_w < 320,
                    "Card natural width should be < 320px, got {}px",
                    nat_w
                );
            }

            // Drawer closed: cards share the first row in multi-column grid
            let b0 = tiles[0]
                .compute_bounds(&*imp.cards_flowbox)
                .expect("tile 0 bounds");
            let b1 = tiles[1]
                .compute_bounds(&*imp.cards_flowbox)
                .expect("tile 1 bounds");
            assert!(
                b1.x() > b0.x() && (b1.y() - b0.y()).abs() < 2.0,
                "Expected card 1 beside card 0 on row 1, got {:?} and {:?}",
                b0,
                b1
            );
            assert!(
                b0.width() < 400.0,
                "Expected compact card width < 400px with drawer closed, got {}",
                b0.width()
            );

            // Drawer open: max_children_per_line drops to 2 and cards still sit side by side
            imp.cards_split_view.set_show_sidebar(true);
            for _ in 0..30 {
                while ctx.iteration(false) {}
            }
            assert_eq!(imp.cards_flowbox.min_children_per_line(), 2);
            assert_eq!(imp.cards_flowbox.max_children_per_line(), 2);

            let b0_open = tiles[0]
                .compute_bounds(&*imp.cards_flowbox)
                .expect("tile 0 bounds (drawer open)");
            let b1_open = tiles[1]
                .compute_bounds(&*imp.cards_flowbox)
                .expect("tile 1 bounds (drawer open)");
            assert!(
                b1_open.x() > b0_open.x() && (b1_open.y() - b0_open.y()).abs() < 2.0,
                "Expected card 1 beside card 0 with drawer open, got {:?} and {:?}",
                b0_open,
                b1_open
            );

            window.destroy();
            let _ = std::fs::remove_file(db_file);
        });
    }
}
