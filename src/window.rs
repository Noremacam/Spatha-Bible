use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib, CompositeTemplate};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tracing::info;

use crate::backend::{
    next_bookmark_color, normalize_bookmark_color, parse_bookmark_year_month, Bookmark,
    CommentaryDb, ModuleType, NavigationHistory, NavigationKind, SwordManager, UserDataManager,
    VerseKey, BOOKMARK_COLORS, HISTORY_DROPDOWN_LIMIT,
};
use crate::backend::backup::{parse_backup, serialize_backup, BackupError, BackupFile};
use crate::backend::user_data::ImportSummary;
use crate::i18n::{book_name, localize_widget_tree, tr, tr_fmt, tr_reference};
use crate::ui::accent::{apply_gtk_accent_css, AccentChoice, ALL_ACCENT_CHOICES};
use crate::ui::{
    AdjacentChapterData, ReaderColorScheme, SpathaCommentaryPanel, SpathaModuleManager,
    SpathaNotesManagerDialog, SpathaPassagePicker, SpathaReaderView, SpathaSearchDialog,
    SpathaStudyPanel, SpathaVerseOfTheDayDialog,
};

struct EnableAnimationsGuard {
    settings: gtk::Settings,
    _freeze_guard: glib::object::PropertyNotificationFreezeGuard,
}

impl Drop for EnableAnimationsGuard {
    fn drop(&mut self) {
        self.settings.set_gtk_enable_animations(true);
    }
}

/// Runs `f` with `gtk-enable-animations` temporarily disabled when GNOME's
/// reduced-motion preference is active, so `AdwOverlaySplitView` skips its
/// sidebar slide animation without disabling animations across the rest of the app.
fn with_sidebar_animations_suppressed<R>(f: impl FnOnce() -> R) -> R {
    let _guard = if crate::ui::prefers_reduced_motion() {
        gtk::Settings::default()
            .filter(|s| s.is_gtk_enable_animations())
            .map(|settings| {
                let freeze_guard = settings.freeze_notify();
                settings.set_gtk_enable_animations(false);
                EnableAnimationsGuard {
                    settings,
                    _freeze_guard: freeze_guard,
                }
            })
    } else {
        None
    };
    f()
}

fn set_sidebar_shown(sv: &adw::OverlaySplitView, shown: bool) {
    if sv.shows_sidebar() != shown {
        with_sidebar_animations_suppressed(|| sv.set_show_sidebar(shown));
    }
}

fn set_sidebar_collapsed(sv: &adw::OverlaySplitView, collapsed: bool) {
    if sv.is_collapsed() != collapsed {
        with_sidebar_animations_suppressed(|| sv.set_collapsed(collapsed));
    }
}

fn install_reduced_motion_dimming_handler(sv: &adw::OverlaySplitView) {
    let gesture = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    let sv_weak = sv.downgrade();
    gesture.connect_pressed(move |g, _, x, y| {
        if !crate::ui::prefers_reduced_motion() {
            return;
        }
        let Some(sv) = sv_weak.upgrade() else {
            return;
        };
        if !sv.is_collapsed() || !sv.shows_sidebar() {
            return;
        }
        let in_sidebar = sv.sidebar().is_some_and(|sidebar| {
            sv.pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|picked| picked == sidebar || picked.is_ancestor(&sidebar))
        });
        if !in_sidebar {
            g.set_state(gtk::EventSequenceState::Claimed);
            set_sidebar_shown(&sv, false);
        }
    });
    sv.add_controller(gesture);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryRecording {
    Record(NavigationKind),
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryMenuFontMode {
    /// Single view with enough room: font dropdown & size buttons live in the headerbar.
    None,
    /// Split view: each pane has its own size buttons, so only the font family submenu is in the menu.
    FontOnly,
    /// Narrow single view: both font size buttons and font family submenu move to the menu.
    FontAndSize,
}

#[derive(Clone, PartialEq, Debug)]
pub struct AppStateSnapshot {
    pub window_width: i32,
    pub window_height: i32,
    pub is_maximized: bool,
    pub active_bible: String,
    pub active_verse_key: String,
    pub secondary_bible: String,
    pub secondary_verse_key: String,
    pub split_view_enabled: bool,
    pub split_view_linked: bool,
    pub font_scale_bits: u64,
    pub secondary_font_scale_bits: u64,
    pub commentary_font_scale_bits: u64,
    pub color_scheme: String,
    pub font_family: String,
    pub commentary_font_family: String,
    pub sidebar_width_fraction_bits: u64,
}

/// What was last sent to a reader as its history swipe targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySwipeTargetsKey {
    history_mode: bool,
    bible: String,
    back: Option<VerseKey>,
    forward: Option<VerseKey>,
}

fn split_passage_reference(reference: &str) -> (&str, &str) {
    let trimmed = reference.trim();
    if let Some((book, rest)) = trimmed.rsplit_once(' ') {
        if rest.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
            return (book, rest);
        }
    }
    (trimmed, "")
}

fn set_passage_button_label(button: &gtk::MenuButton, reference: &str) {
    let reference = &tr_reference(reference);
    let (book, chapter_verse) = split_passage_reference(reference);
    let existing = button
        .child()
        .and_then(|w| w.downcast::<gtk::Box>().ok())
        .filter(|b| b.has_css_class("spatha-passage-content"))
        .and_then(|content| {
            let book_label = content.first_child()?.downcast::<gtk::Label>().ok()?;
            let ref_label = book_label.next_sibling()?.downcast::<gtk::Label>().ok()?;
            Some((book_label, ref_label))
        });

    if let Some((book_label, ref_label)) = existing {
        book_label.set_label(book);
        book_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        ref_label.set_label(chapter_verse);
        ref_label.set_visible(!chapter_verse.is_empty());
    } else {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build();
        content.add_css_class("spatha-passage-content");

        let book_label = gtk::Label::new(Some(book));
        book_label.add_css_class("spatha-passage-book");
        book_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let ref_label = gtk::Label::new(Some(chapter_verse));
        ref_label.add_css_class("spatha-passage-ref");
        ref_label.set_visible(!chapter_verse.is_empty());

        let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
        arrow.set_pixel_size(14);
        arrow.add_css_class("spatha-passage-arrow");

        content.append(&book_label);
        content.append(&ref_label);
        content.append(&arrow);
        button.set_child(Some(&content));
    }

    button.update_property(&[gtk::accessible::Property::Label(reference)]);
}

fn set_unified_pill_label(button: &gtk::MenuButton, reference: &str, translation: Option<&str>) {
    let reference = &tr_reference(reference);
    let (book, chapter_verse) = split_passage_reference(reference);
    let existing = button
        .child()
        .and_then(|w| w.downcast::<gtk::Box>().ok())
        .filter(|b| b.has_css_class("spatha-passage-content"))
        .and_then(|content| {
            let book_label = content.first_child()?.downcast::<gtk::Label>().ok()?;
            let ref_label = book_label.next_sibling()?.downcast::<gtk::Label>().ok()?;
            let dot_label = ref_label
                .next_sibling()?
                .downcast::<gtk::Label>()
                .ok()
                .filter(|l| l.has_css_class("spatha-pill-dot"))?;
            let trans_label = dot_label
                .next_sibling()?
                .downcast::<gtk::Label>()
                .ok()
                .filter(|l| l.has_css_class("spatha-pill-trans"))?;
            Some((book_label, ref_label, dot_label, trans_label))
        });

    if let Some((book_label, ref_label, dot_label, trans_label)) = existing {
        book_label.set_label(book);
        book_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        ref_label.set_label(chapter_verse);
        ref_label.set_visible(!chapter_verse.is_empty());
        if let Some(tr_code) = translation {
            dot_label.set_visible(true);
            trans_label.set_label(tr_code);
            trans_label.set_visible(true);
        } else {
            dot_label.set_visible(false);
            trans_label.set_visible(false);
        }
    } else {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build();
        content.add_css_class("spatha-passage-content");

        let book_label = gtk::Label::new(Some(book));
        book_label.add_css_class("spatha-passage-book");
        book_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let ref_label = gtk::Label::new(Some(chapter_verse));
        ref_label.add_css_class("spatha-passage-ref");
        ref_label.set_visible(!chapter_verse.is_empty());

        let dot_label = gtk::Label::new(Some("·"));
        dot_label.add_css_class("spatha-pill-dot");
        dot_label.set_visible(translation.is_some());

        let trans_label = gtk::Label::new(translation);
        trans_label.add_css_class("spatha-pill-trans");
        trans_label.set_visible(translation.is_some());

        let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
        arrow.set_pixel_size(14);
        arrow.add_css_class("spatha-passage-arrow");

        content.append(&book_label);
        content.append(&ref_label);
        content.append(&dot_label);
        content.append(&trans_label);
        content.append(&arrow);
        button.set_child(Some(&content));
    }

    let accessible_label = match translation {
        Some(tr_code) => format!("{reference} · {tr_code}"),
        None => reference.to_string(),
    };
    button.update_property(&[gtk::accessible::Property::Label(&accessible_label)]);
}

#[cfg(test)]
fn unified_pill_translation(button: &gtk::MenuButton) -> Option<String> {
    let content = button
        .child()
        .and_then(|w| w.downcast::<gtk::Box>().ok())
        .filter(|b| b.has_css_class("spatha-passage-content"))?;
    let book_label = content.first_child()?.downcast::<gtk::Label>().ok()?;
    let ref_label = book_label.next_sibling()?.downcast::<gtk::Label>().ok()?;
    let dot_label = ref_label.next_sibling()?.downcast::<gtk::Label>().ok()?;
    let trans_label = dot_label
        .next_sibling()?
        .downcast::<gtk::Label>()
        .ok()
        .filter(|l| l.has_css_class("spatha-pill-trans"))?;
    if trans_label.property::<bool>("visible") {
        Some(trans_label.text().to_string())
    } else {
        None
    }
}

#[cfg(test)]
fn passage_button_label(button: &gtk::MenuButton) -> Option<String> {
    if let Some(content) = button
        .child()
        .and_then(|w| w.downcast::<gtk::Box>().ok())
        .filter(|b| b.has_css_class("spatha-passage-content"))
    {
        if let Some(book_label) = content.first_child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
            if let Some(ref_label) = book_label.next_sibling().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                let book = book_label.text();
                let chv = ref_label.text();
                if chv.is_empty() {
                    return Some(book.to_string());
                }
                return Some(format!("{book} {chv}"));
            }
        }
    }
    button.label().map(|s| s.to_string())
}

mod imp {
    use super::*;

    #[derive(Debug, CompositeTemplate)]
    #[template(resource = "/io/github/noremacam/Spatha/ui/window.ui")]
    pub struct SpathaWindow {
        #[template_child]
        pub toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub header_bar: TemplateChild<adw::HeaderBar>,
        #[template_child]
        pub sidebar_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub history_nav_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub history_back_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub history_forward_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub header_bible_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub header_bible_button_content: TemplateChild<adw::ButtonContent>,
        #[template_child]
        pub header_nav_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub compact_pill_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub prev_chapter_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub passage_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub next_chapter_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub bookmark_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub primary_menu_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub header_font_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub header_font_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub font_decrease_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub font_increase_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub split_reader_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub commentary_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub search_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub split_view: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub commentary_split_view: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub commentary_sidebar_container: TemplateChild<gtk::Box>,
        #[template_child]
        pub commentary_resize_handle: TemplateChild<gtk::Separator>,
        #[template_child]
        pub reader_overlay: TemplateChild<gtk::Overlay>,
        #[template_child]
        pub reader_dock: TemplateChild<gtk::Box>,
        #[template_child]
        pub dock_prev_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub dock_bookmark_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub dock_search_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub dock_font_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub dock_split_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub dock_link_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub dock_commentary_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub dock_next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub sidebar_tabs: TemplateChild<gtk::Box>,
        #[template_child]
        pub sidebar_bookmarks_tab: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub sidebar_notes_tab: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub sidebar_stack: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub bookmarks_sort_bar: TemplateChild<gtk::Box>,
        #[template_child]
        pub bookmarks_sort_color_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub bookmarks_sort_date_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub bookmarks_container: TemplateChild<gtk::Box>,
        #[template_child]
        pub study_container: TemplateChild<gtk::Box>,
        #[template_child]
        pub reader_paned: TemplateChild<gtk::Paned>,
        #[template_child]
        pub primary_pane_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub primary_pane_bar: TemplateChild<gtk::CenterBox>,
        #[template_child]
        pub primary_bible_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub primary_font_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub primary_font_decrease_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub primary_font_increase_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub primary_pane_nav_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub primary_prev_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub primary_passage_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub primary_next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub primary_bookmark_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub reader_container: TemplateChild<gtk::Box>,
        #[template_child]
        pub secondary_pane_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub secondary_pane_bar: TemplateChild<gtk::CenterBox>,
        #[template_child]
        pub secondary_bible_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub secondary_font_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub secondary_font_decrease_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub secondary_font_increase_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub link_panes_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub secondary_pane_nav_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub secondary_prev_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub secondary_passage_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub secondary_next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub secondary_bookmark_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub secondary_reader_container: TemplateChild<gtk::Box>,
        #[template_child]
        pub sidebar_resize_handle: TemplateChild<gtk::Separator>,

        pub reader_view: RefCell<Option<SpathaReaderView>>,
        pub secondary_reader_view: RefCell<Option<SpathaReaderView>>,
        pub study_panel: RefCell<Option<SpathaStudyPanel>>,
        pub commentary_panel: RefCell<Option<SpathaCommentaryPanel>>,
        pub settings: gio::Settings,
        pub sword_mgr: Rc<RefCell<SwordManager>>,
        pub user_data: Rc<RefCell<UserDataManager>>,
        pub active_verse: RefCell<VerseKey>,
        pub secondary_verse: RefCell<VerseKey>,
        pub primary_history: RefCell<NavigationHistory>,
        pub secondary_history: RefCell<NavigationHistory>,
        pub history_clock_override_ms: Cell<Option<u64>>,
        pub active_bible: RefCell<String>,
        pub secondary_bible: RefCell<String>,
        pub active_commentary: RefCell<String>,
        pub last_commentary_chapter: RefCell<Option<(String, u32, String)>>,
        pub split_view_enabled: Cell<bool>,
        pub split_view_linked: Cell<bool>,
        pub current_color_scheme: RefCell<ReaderColorScheme>,
        pub current_accent_choice: Cell<AccentChoice>,
        pub theme_selector_items: RefCell<Vec<(ReaderColorScheme, gtk::Button, gtk::Image)>>,
        pub header_font_picker_items: RefCell<Vec<(&'static str, gtk::Image)>>,
        pub menu_font_picker_items: RefCell<Vec<(&'static str, gtk::Image)>>,
        pub primary_menu_font_mode: Cell<PrimaryMenuFontMode>,
        pub menu_font_decrease_button: RefCell<Option<gtk::Button>>,
        pub menu_font_increase_button: RefCell<Option<gtk::Button>>,
        pub menu_font_size_label: RefCell<Option<gtk::Label>>,
        pub header_font_box_width: Cell<i32>,
        pub dock_font_picker_items: RefCell<Vec<(&'static str, gtk::Image)>>,
        pub dock_font_decrease_button: RefCell<Option<gtk::Button>>,
        pub dock_font_increase_button: RefCell<Option<gtk::Button>>,
        pub dock_font_size_label: RefCell<Option<gtk::Label>>,
        pub menu_history_back_button: RefCell<Option<gtk::Button>>,
        pub menu_history_forward_button: RefCell<Option<gtk::Button>>,
        pub is_compact_layout: Cell<bool>,
        pub is_narrow_layout: Cell<bool>,
        pub compact_breakpoint: RefCell<Option<adw::Breakpoint>>,
        pub narrow_breakpoint: RefCell<Option<adw::Breakpoint>>,
        pub current_toast: RefCell<Option<adw::Toast>>,
        pub current_font_size: Cell<u32>,
        pub secondary_font_size: Cell<u32>,
        pub commentary_font_size: Cell<u32>,
        pub current_font_family: RefCell<String>,
        pub commentary_font_family: RefCell<String>,
        pub last_focused_secondary: Cell<bool>,
        /// Last history swipe targets sent to [primary, secondary] reader, to skip redundant renders.
        pub history_swipe_targets_sent: RefCell<[Option<HistorySwipeTargetsKey>; 2]>,
        pub bookmarks_sort_by_date: Cell<bool>,
        pub bookmarks_date_ascending: Cell<bool>,
        pub is_updating_bookmarks_sort: Cell<bool>,
        pub suppress_commentary_collapse_save: Cell<bool>,
        pub last_allocated_width: Cell<i32>,
        pub is_syncing_sidebar_tabs: Cell<bool>,
        pub state_dirty: Cell<bool>,
        pub last_saved_state: RefCell<Option<AppStateSnapshot>>,
        pub idle_save_source: RefCell<Option<glib::SourceId>>,
        pub idle_timeout_duration: Cell<std::time::Duration>,
        pub has_shown_startup_votd: Cell<bool>,
        pub votd_dialog: RefCell<Option<glib::WeakRef<SpathaVerseOfTheDayDialog>>>,
    }

    impl Default for SpathaWindow {
        fn default() -> Self {
            Self {
                toast_overlay: TemplateChild::default(),
                header_bar: TemplateChild::default(),
                sidebar_toggle: TemplateChild::default(),
                history_nav_box: TemplateChild::default(),
                history_back_button: TemplateChild::default(),
                history_forward_button: TemplateChild::default(),
                header_bible_button: TemplateChild::default(),
                header_bible_button_content: TemplateChild::default(),
                header_nav_box: TemplateChild::default(),
                compact_pill_button: TemplateChild::default(),
                prev_chapter_button: TemplateChild::default(),
                passage_button: TemplateChild::default(),
                next_chapter_button: TemplateChild::default(),
                bookmark_button: TemplateChild::default(),
                primary_menu_button: TemplateChild::default(),
                header_font_box: TemplateChild::default(),
                header_font_button: TemplateChild::default(),
                font_decrease_button: TemplateChild::default(),
                font_increase_button: TemplateChild::default(),
                split_reader_toggle: TemplateChild::default(),
                commentary_toggle: TemplateChild::default(),
                search_button: TemplateChild::default(),
                split_view: TemplateChild::default(),
                commentary_split_view: TemplateChild::default(),
                commentary_sidebar_container: TemplateChild::default(),
                commentary_resize_handle: TemplateChild::default(),
                reader_overlay: TemplateChild::default(),
                reader_dock: TemplateChild::default(),
                dock_prev_button: TemplateChild::default(),
                dock_bookmark_button: TemplateChild::default(),
                dock_search_button: TemplateChild::default(),
                dock_font_button: TemplateChild::default(),
                dock_split_toggle: TemplateChild::default(),
                dock_link_toggle: TemplateChild::default(),
                dock_commentary_toggle: TemplateChild::default(),
                dock_next_button: TemplateChild::default(),
                sidebar_tabs: TemplateChild::default(),
                sidebar_bookmarks_tab: TemplateChild::default(),
                sidebar_notes_tab: TemplateChild::default(),
                sidebar_stack: TemplateChild::default(),
                bookmarks_sort_bar: TemplateChild::default(),
                bookmarks_sort_color_btn: TemplateChild::default(),
                bookmarks_sort_date_btn: TemplateChild::default(),
                bookmarks_container: TemplateChild::default(),
                study_container: TemplateChild::default(),
                reader_paned: TemplateChild::default(),
                primary_pane_box: TemplateChild::default(),
                primary_pane_bar: TemplateChild::default(),
                primary_bible_button: TemplateChild::default(),
                primary_font_box: TemplateChild::default(),
                primary_font_decrease_button: TemplateChild::default(),
                primary_font_increase_button: TemplateChild::default(),
                primary_pane_nav_box: TemplateChild::default(),
                primary_prev_button: TemplateChild::default(),
                primary_passage_button: TemplateChild::default(),
                primary_next_button: TemplateChild::default(),
                primary_bookmark_button: TemplateChild::default(),
                reader_container: TemplateChild::default(),
                secondary_pane_box: TemplateChild::default(),
                secondary_pane_bar: TemplateChild::default(),
                secondary_bible_button: TemplateChild::default(),
                secondary_font_box: TemplateChild::default(),
                secondary_font_decrease_button: TemplateChild::default(),
                secondary_font_increase_button: TemplateChild::default(),
                link_panes_toggle: TemplateChild::default(),
                secondary_pane_nav_box: TemplateChild::default(),
                secondary_prev_button: TemplateChild::default(),
                secondary_passage_button: TemplateChild::default(),
                secondary_next_button: TemplateChild::default(),
                secondary_bookmark_button: TemplateChild::default(),
                secondary_reader_container: TemplateChild::default(),
                sidebar_resize_handle: TemplateChild::default(),
                reader_view: RefCell::new(None),
                secondary_reader_view: RefCell::new(None),
                study_panel: RefCell::new(None),
                commentary_panel: RefCell::new(None),
                settings: gio::Settings::new(crate::config::BASE_ID),
                sword_mgr: Rc::new(RefCell::new(SwordManager::new())),
                user_data: Rc::new(RefCell::new(UserDataManager::new())),
                active_verse: RefCell::new(VerseKey::default()),
                secondary_verse: RefCell::new(VerseKey::default()),
                primary_history: RefCell::new(NavigationHistory::new(VerseKey::default(), 0)),
                secondary_history: RefCell::new(NavigationHistory::new(VerseKey::default(), 0)),
                history_clock_override_ms: Cell::new(None),
                active_bible: RefCell::new("KJV".to_string()),
                secondary_bible: RefCell::new("KJV".to_string()),
                active_commentary: RefCell::new(String::new()),
                last_commentary_chapter: RefCell::new(None),
                split_view_enabled: Cell::new(false),
                split_view_linked: Cell::new(true),
                current_color_scheme: RefCell::new(ReaderColorScheme::System),
                current_accent_choice: Cell::new(AccentChoice::System),
                theme_selector_items: RefCell::new(Vec::new()),
                header_font_picker_items: RefCell::new(Vec::new()),
                menu_font_picker_items: RefCell::new(Vec::new()),
                primary_menu_font_mode: Cell::new(PrimaryMenuFontMode::None),
                menu_font_decrease_button: RefCell::new(None),
                menu_font_increase_button: RefCell::new(None),
                menu_font_size_label: RefCell::new(None),
                header_font_box_width: Cell::new(0),
                dock_font_picker_items: RefCell::new(Vec::new()),
                dock_font_decrease_button: RefCell::new(None),
                dock_font_increase_button: RefCell::new(None),
                dock_font_size_label: RefCell::new(None),
                menu_history_back_button: RefCell::new(None),
                menu_history_forward_button: RefCell::new(None),
                is_compact_layout: Cell::new(false),
                is_narrow_layout: Cell::new(false),
                compact_breakpoint: RefCell::new(None),
                narrow_breakpoint: RefCell::new(None),
                current_toast: RefCell::new(None),
                current_font_size: Cell::new(18),
                secondary_font_size: Cell::new(18),
                commentary_font_size: Cell::new(18),
                current_font_family: RefCell::new("system".to_string()),
                commentary_font_family: RefCell::new("system".to_string()),
                last_focused_secondary: Cell::new(false),
                history_swipe_targets_sent: RefCell::new([None, None]),
                bookmarks_sort_by_date: Cell::new(false),
                bookmarks_date_ascending: Cell::new(false),
                is_updating_bookmarks_sort: Cell::new(false),
                suppress_commentary_collapse_save: Cell::new(false),
                last_allocated_width: Cell::new(0),
                is_syncing_sidebar_tabs: Cell::new(false),
                state_dirty: Cell::new(false),
                last_saved_state: RefCell::new(None),
                idle_save_source: RefCell::new(None),
                idle_timeout_duration: Cell::new(std::time::Duration::from_secs(30)),
                has_shown_startup_votd: Cell::new(false),
                votd_dialog: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaWindow {
        const NAME: &'static str = "SpathaWindow";
        type Type = super::SpathaWindow;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for SpathaWindow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            localize_widget_tree(&*obj);
            obj.set_icon_name(Some(crate::config::APP_ID));
            set_passage_button_label(&self.passage_button, "John 1:1");
            set_unified_pill_label(&self.compact_pill_button, "John 1:1", Some("KJV"));
            set_passage_button_label(&self.primary_passage_button, "John 1:1");
            set_passage_button_label(&self.secondary_passage_button, "John 1:1");
            obj.setup_actions();
            obj.setup_sidebar_reduced_motion();
            obj.setup_high_contrast_monitor();
            obj.setup_reader();
            obj.setup_study_panel();
            obj.setup_sidebar_tabs();
            obj.setup_commentary_panel();
            obj.setup_navigation();
            obj.setup_primary_menu();
            obj.setup_responsive_breakpoints();
            obj.connect_realize(|win| win.sync_backdrop_blur());
            obj.populate_bookmarks();
            obj.restore_window_state();
            obj.populate_library();
            obj.setup_sidebar_resizing();
            obj.setup_commentary_resizing();
            obj.refresh_passage_display();
            obj.refresh_secondary_passage_display();
            obj.refresh_commentary_display();
            obj.check_search_button_sensitivity();
            obj.start_background_bible_indexing();
            obj.setup_idle_state_saver();
        }
    }

    impl WidgetImpl for SpathaWindow {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.obj().clamp_sidebar_for_allocated_width(width);
            if !self.is_compact_layout.get() {
                self.obj().update_header_bible_button_label_for_width(width);
            }
            self.parent_size_allocate(width, height, baseline);
        }
    }
    impl WindowImpl for SpathaWindow {
        fn close_request(&self) -> glib::Propagation {
            self.obj().save_app_state();
            glib::Propagation::Proceed
        }
    }
    impl ApplicationWindowImpl for SpathaWindow {}
    impl AdwApplicationWindowImpl for SpathaWindow {}
}

glib::wrapper! {
    pub struct SpathaWindow(ObjectSubclass<imp::SpathaWindow>)
        @extends gtk::Widget, gtk::Window, gtk::ApplicationWindow, adw::ApplicationWindow,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
                    gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl SpathaWindow {
    pub fn new<P: IsA<gtk::Application>>(app: &P) -> Self {
        glib::Object::builder()
            .property("application", app)
            .build()
    }

    fn setup_reader(&self) {
        let imp = self.imp();
        let reader = SpathaReaderView::new();
        let secondary_reader = SpathaReaderView::new();

        // Primary reader signals
        let win_verse = self.clone();
        reader.connect_verse_activated(move |_, v| {
            win_verse.set_last_focused_secondary(false);
            info!("Verse activated in primary reader: {}", v);
            let cur = win_verse.imp().active_verse.borrow().clone();
            let updated_vk = VerseKey::new(&cur.book, cur.chapter, v);
            let label = updated_vk.to_string();
            *win_verse.imp().active_verse.borrow_mut() = updated_vk.clone();
            win_verse.sync_unified_pill_label();
            set_passage_button_label(&win_verse.imp().primary_passage_button, &label);
            let _ = win_verse.imp().settings.set_string("active-verse-key", &label);
            if let Some(ref panel) = *win_verse.imp().study_panel.borrow() {
                panel.set_active_verse(&updated_vk);
            }

            win_verse.update_current_history_verse(false, v);
            if win_verse.imp().split_view_enabled.get() {
                let sec_bible = win_verse.imp().secondary_bible.borrow().clone();
                let book_available = crate::backend::bible_db::BibleDb::module_contains_book(&sec_bible, &cur.book);
                let is_linked = win_verse.imp().split_view_linked.get();
                let sec_vk = win_verse.imp().secondary_verse.borrow().clone();
                let same_passage = is_linked || (sec_vk.book == cur.book && sec_vk.chapter == cur.chapter);

                if book_available && same_passage {
                    *win_verse.imp().secondary_verse.borrow_mut() = updated_vk.clone();
                    set_passage_button_label(&win_verse.imp().secondary_passage_button, &label);
                    let _ = win_verse.imp().settings.set_string("secondary-verse-key", &label);
                    if !is_linked {
                        win_verse.update_current_history_verse(true, v);
                    }
                    if let Some(ref sec_reader) = *win_verse.imp().secondary_reader_view.borrow() {
                        sec_reader.highlight_verse(v);
                    }
                }
            }
            win_verse.sync_commentary_after_verse_click(false, v);
            win_verse.update_bookmark_buttons_state();
            win_verse.mark_state_changed();
        });

        let win_scroll = self.clone();
        reader.connect_verse_scrolled(move |_, v| {
            win_scroll.set_last_focused_secondary(false);
            if win_scroll.imp().split_view_enabled.get() && win_scroll.imp().split_view_linked.get() {
                if let Some(ref sec_reader) = *win_scroll.imp().secondary_reader_view.borrow() {
                    sec_reader.sync_scroll_to_verse(v);
                }
            }
        });

        let win_step = self.clone();
        reader.connect_chapter_step_requested(move |_, step| {
            win_step.set_last_focused_secondary(false);
            info!("Chapter step requested via overscroll button in primary reader: {}", step);
            win_step.step_chapter(step);
        });

        let win_pri_swipe_prog = self.clone();
        reader.connect_chapter_swipe_progress(move |_, progress| {
            win_pri_swipe_prog.set_last_focused_secondary(false);
            let imp = win_pri_swipe_prog.imp();
            if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                    sec_reader.mirror_swipe_progress(progress);
                }
            }
        });

        let win_pri_swipe_end = self.clone();
        reader.connect_chapter_swipe_ended(move |_, delta, duration_ms| {
            let imp = win_pri_swipe_end.imp();
            if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                    sec_reader.mirror_swipe_end(delta, duration_ms);
                }
            }
        });

        let win_pri_swipe_commit = self.clone();
        reader.connect_chapter_swipe_committed(move |_, step| {
            win_pri_swipe_commit.set_last_focused_secondary(false);
            info!("Chapter swipe committed in primary reader: {}", step);
            win_pri_swipe_commit.commit_chapter_from_swipe(step, false);
        });

        let win_pri_hist_commit = self.clone();
        reader.connect_history_swipe_committed(move |_, step| {
            info!("History swipe committed in primary reader: {}", step);
            win_pri_hist_commit.commit_history_from_swipe(step, false);
        });

        let win_context = self.clone();
        let reader_widget = reader.clone();
        reader.connect_verse_context_menu(move |_, start_verse, end_verse, x, y| {
            win_context.set_last_focused_secondary(false);
            info!(
                "Verse context menu requested in primary reader for verse(s): {}-{} at ({}, {})",
                start_verse, end_verse, x, y
            );
            win_context.show_verse_context_menu(&reader_widget, false, start_verse, end_verse, x, y);
        });

        let win_open_notes = self.clone();
        reader.connect_open_verse_notes(move |_, v| {
            win_open_notes.set_last_focused_secondary(false);
            win_open_notes.open_verse_notes_for_pane(false, v);
        });

        let win_open_chap_notes = self.clone();
        reader.connect_open_chapter_notes(move |_| {
            win_open_chap_notes.set_last_focused_secondary(false);
            win_open_chap_notes.open_chapter_notes_for_pane(false);
        });

        let win_copy_shortcut = self.clone();
        reader.connect_copy_requested(move |r| {
            win_copy_shortcut.set_last_focused_secondary(false);
            win_copy_shortcut.copy_focused_reader_selection(r, false);
        });

        // Secondary reader signals
        let win_sec_verse = self.clone();
        secondary_reader.connect_verse_activated(move |_, v| {
            win_sec_verse.set_last_focused_secondary(true);
            info!("Verse activated in secondary reader: {}", v);
            let cur = win_sec_verse.imp().secondary_verse.borrow().clone();
            let updated_vk = VerseKey::new(&cur.book, cur.chapter, v);
            let label = updated_vk.to_string();
            *win_sec_verse.imp().secondary_verse.borrow_mut() = updated_vk.clone();
            set_passage_button_label(&win_sec_verse.imp().secondary_passage_button, &label);
            let _ = win_sec_verse.imp().settings.set_string("secondary-verse-key", &label);
            if let Some(ref panel) = *win_sec_verse.imp().study_panel.borrow() {
                panel.set_active_verse(&updated_vk);
            }

            let is_unlinked_secondary = win_sec_verse.imp().split_view_enabled.get()
                && !win_sec_verse.imp().split_view_linked.get();
            win_sec_verse.update_current_history_verse(is_unlinked_secondary, v);

            if win_sec_verse.imp().split_view_enabled.get() {
                let pri_bible = win_sec_verse.imp().active_bible.borrow().clone();
                let book_available = crate::backend::bible_db::BibleDb::module_contains_book(&pri_bible, &cur.book);
                let is_linked = win_sec_verse.imp().split_view_linked.get();
                let pri_vk = win_sec_verse.imp().active_verse.borrow().clone();
                let same_passage = is_linked || (pri_vk.book == cur.book && pri_vk.chapter == cur.chapter);

                if book_available && same_passage {
                    *win_sec_verse.imp().active_verse.borrow_mut() = updated_vk.clone();
                    win_sec_verse.sync_unified_pill_label();
                    set_passage_button_label(&win_sec_verse.imp().primary_passage_button, &label);
                    let _ = win_sec_verse.imp().settings.set_string("active-verse-key", &label);
                    if !is_linked {
                        win_sec_verse.update_current_history_verse(false, v);
                    }
                    if let Some(ref pri_reader) = *win_sec_verse.imp().reader_view.borrow() {
                        pri_reader.highlight_verse(v);
                    }
                }
            }
            win_sec_verse.sync_commentary_after_verse_click(true, v);
            win_sec_verse.update_bookmark_buttons_state();
            win_sec_verse.mark_state_changed();
        });

        let win_sec_scroll = self.clone();
        secondary_reader.connect_verse_scrolled(move |_, v| {
            win_sec_scroll.set_last_focused_secondary(true);
            if win_sec_scroll.imp().split_view_enabled.get() && win_sec_scroll.imp().split_view_linked.get() {
                if let Some(ref pri_reader) = *win_sec_scroll.imp().reader_view.borrow() {
                    pri_reader.sync_scroll_to_verse(v);
                }
            }
        });

        let win_sec_step = self.clone();
        secondary_reader.connect_chapter_step_requested(move |_, step| {
            win_sec_step.set_last_focused_secondary(true);
            info!("Chapter step requested via overscroll button in secondary reader: {}", step);
            if win_sec_step.imp().split_view_linked.get() {
                win_sec_step.step_chapter(step);
            } else {
                win_sec_step.step_secondary_chapter(step);
            }
        });

        let win_sec_swipe_prog = self.clone();
        secondary_reader.connect_chapter_swipe_progress(move |_, progress| {
            win_sec_swipe_prog.set_last_focused_secondary(true);
            let imp = win_sec_swipe_prog.imp();
            if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                if let Some(ref pri_reader) = *imp.reader_view.borrow() {
                    pri_reader.mirror_swipe_progress(progress);
                }
            }
        });

        let win_sec_swipe_end = self.clone();
        secondary_reader.connect_chapter_swipe_ended(move |_, delta, duration_ms| {
            let imp = win_sec_swipe_end.imp();
            if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                if let Some(ref pri_reader) = *imp.reader_view.borrow() {
                    pri_reader.mirror_swipe_end(delta, duration_ms);
                }
            }
        });

        let win_sec_swipe_commit = self.clone();
        secondary_reader.connect_chapter_swipe_committed(move |_, step| {
            win_sec_swipe_commit.set_last_focused_secondary(true);
            info!("Chapter swipe committed in secondary reader: {}", step);
            win_sec_swipe_commit.commit_chapter_from_swipe(step, true);
        });

        let win_sec_hist_commit = self.clone();
        secondary_reader.connect_history_swipe_committed(move |_, step| {
            info!("History swipe committed in secondary reader: {}", step);
            win_sec_hist_commit.commit_history_from_swipe(step, true);
        });

        let win_sec_context = self.clone();
        let sec_reader_widget = secondary_reader.clone();
        secondary_reader.connect_verse_context_menu(move |_, start_verse, end_verse, x, y| {
            win_sec_context.set_last_focused_secondary(true);
            info!(
                "Verse context menu requested in secondary reader for verse(s): {}-{} at ({}, {})",
                start_verse, end_verse, x, y
            );
            win_sec_context.show_verse_context_menu(&sec_reader_widget, true, start_verse, end_verse, x, y);
        });

        let win_sec_open_notes = self.clone();
        secondary_reader.connect_open_verse_notes(move |_, v| {
            win_sec_open_notes.set_last_focused_secondary(true);
            win_sec_open_notes.open_verse_notes_for_pane(true, v);
        });

        let win_sec_open_chap_notes = self.clone();
        secondary_reader.connect_open_chapter_notes(move |_| {
            win_sec_open_chap_notes.set_last_focused_secondary(true);
            win_sec_open_chap_notes.open_chapter_notes_for_pane(true);
        });

        let win_sec_copy_shortcut = self.clone();
        secondary_reader.connect_copy_requested(move |r| {
            win_sec_copy_shortcut.set_last_focused_secondary(true);
            win_sec_copy_shortcut.copy_focused_reader_selection(r, true);
        });

        // Click & Focus detection on primary pane box
        let click_pri = gtk::GestureClick::new();
        click_pri.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_cp = self.clone();
        click_pri.connect_pressed(move |_, _, _, _| {
            win_cp.set_last_focused_secondary(false);
        });
        imp.primary_pane_box.add_controller(click_pri);

        let focus_pri = gtk::EventControllerFocus::new();
        focus_pri.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_fp = self.clone();
        focus_pri.connect_enter(move |_| {
            win_fp.set_last_focused_secondary(false);
        });
        imp.primary_pane_box.add_controller(focus_pri);

        // Ctrl + scroll wheel on primary pane adjusts primary font size
        let scroll_primary = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll_primary.set_propagation_phase(gtk::PropagationPhase::Capture);
        let pri_accum = Rc::new(Cell::new(0.0f64));
        let pri_accum_clone = pri_accum.clone();
        let win_pri_scroll = self.clone();
        scroll_primary.connect_scroll(move |controller, _dx, dy| {
            let state = controller.current_event_state();
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                let mut cur = pri_accum_clone.get();
                if (dy < 0.0 && cur > 0.0) || (dy > 0.0 && cur < 0.0) {
                    cur = 0.0;
                }
                cur += dy;
                while cur <= -1.0 {
                    win_pri_scroll.step_font_size(1);
                    cur += 1.0;
                }
                while cur >= 1.0 {
                    win_pri_scroll.step_font_size(-1);
                    cur -= 1.0;
                }
                pri_accum_clone.set(cur);
                glib::Propagation::Stop
            } else {
                pri_accum_clone.set(0.0);
                glib::Propagation::Proceed
            }
        });
        imp.primary_pane_box.add_controller(scroll_primary);

        // Click & Focus detection on secondary pane box
        let click_sec = gtk::GestureClick::new();
        click_sec.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_cs = self.clone();
        click_sec.connect_pressed(move |_, _, _, _| {
            win_cs.set_last_focused_secondary(true);
        });
        imp.secondary_pane_box.add_controller(click_sec);

        let focus_sec = gtk::EventControllerFocus::new();
        focus_sec.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_fs = self.clone();
        focus_sec.connect_enter(move |_| {
            win_fs.set_last_focused_secondary(true);
        });
        imp.secondary_pane_box.add_controller(focus_sec);

        // Ctrl + scroll wheel on secondary pane adjusts secondary font size
        let scroll_sec = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll_sec.set_propagation_phase(gtk::PropagationPhase::Capture);
        let sec_accum = Rc::new(Cell::new(0.0f64));
        let sec_accum_clone = sec_accum.clone();
        let win_sec_scroll = self.clone();
        scroll_sec.connect_scroll(move |controller, _dx, dy| {
            let state = controller.current_event_state();
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                let mut cur = sec_accum_clone.get();
                if (dy < 0.0 && cur > 0.0) || (dy > 0.0 && cur < 0.0) {
                    cur = 0.0;
                }
                cur += dy;
                while cur <= -1.0 {
                    win_sec_scroll.step_secondary_font_size(1);
                    cur += 1.0;
                }
                while cur >= 1.0 {
                    win_sec_scroll.step_secondary_font_size(-1);
                    cur -= 1.0;
                }
                sec_accum_clone.set(cur);
                glib::Propagation::Stop
            } else {
                sec_accum_clone.set(0.0);
                glib::Propagation::Proceed
            }
        });
        imp.secondary_pane_box.add_controller(scroll_sec);

        // Primary font scale
        let initial_scale = imp.settings.double("font-scale");
        let initial_size = if initial_scale > 0.0 {
            (initial_scale * 18.0).round().clamp(9.0, 36.0) as u32
        } else {
            18
        };
        imp.current_font_size.set(initial_size);
        reader.set_font_scale(initial_size as f64 / 18.0);

        // Secondary font scale (independent)
        let sec_scale = imp.settings.double("secondary-font-scale");
        let sec_size = if sec_scale > 0.0 {
            (sec_scale * 18.0).round().clamp(9.0, 36.0) as u32
        } else {
            18
        };
        imp.secondary_font_size.set(sec_size);
        secondary_reader.set_font_scale(sec_size as f64 / 18.0);

        // Commentary font scale (independent of both readers)
        let com_scale = imp.settings.double("commentary-font-scale");
        let com_size = if com_scale > 0.0 {
            (com_scale * 18.0).round().clamp(9.0, 36.0) as u32
        } else {
            18
        };
        imp.commentary_font_size.set(com_size);
        self.update_font_buttons_sensitivity();

        // Font family for readers
        let initial_font = imp.current_font_family.borrow().clone();
        reader.set_font_family(&initial_font);
        secondary_reader.set_font_family(&initial_font);

        while let Some(child) = imp.reader_container.first_child() {
            imp.reader_container.remove(&child);
        }
        imp.reader_container.append(&reader);
        imp.reader_view.replace(Some(reader));

        while let Some(child) = imp.secondary_reader_container.first_child() {
            imp.secondary_reader_container.remove(&child);
        }
        imp.secondary_reader_container.append(&secondary_reader);
        imp.secondary_reader_view.replace(Some(secondary_reader));
    }

    fn setup_study_panel(&self) {
        let imp = self.imp();
        let panel = SpathaStudyPanel::new();
        panel.set_user_data(imp.user_data.clone());
        panel.set_color_scheme(*imp.current_color_scheme.borrow());
        let cur = imp.active_verse.borrow().clone();
        panel.set_active_verse(&cur);

        let win_note_sync = self.clone();
        panel.connect_note_changed(move |_, book, chapter, verse, has_note| {
            win_note_sync.update_verse_note_indicator(book, chapter, verse, has_note);
            win_note_sync.mark_state_changed();
        });

        let win_chap_note_sel = self.clone();
        panel.connect_chapter_note_selected(move |_, book, chapter, verse| {
            win_chap_note_sel.select_chapter_note_verse(book, chapter, verse);
        });

        let win_open_mgr = self.clone();
        panel.connect_open_notes_manager_requested(move |_| {
            win_open_mgr.open_notes_manager_dialog();
        });

        while let Some(child) = imp.study_container.first_child() {
            imp.study_container.remove(&child);
        }
        imp.study_container.append(&panel);
        imp.study_panel.replace(Some(panel));
    }

    pub fn open_notes_manager_dialog(&self) {
        let imp = self.imp();
        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.save_current_note();
        }
        let is_sec = imp.split_view_enabled.get() && imp.last_focused_secondary.get();
        let active_vk = if is_sec {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        };
        let active_translation = if is_sec {
            imp.secondary_bible.borrow().clone()
        } else {
            imp.active_bible.borrow().clone()
        };
        let color_scheme = *imp.current_color_scheme.borrow();
        let font_family = imp.current_font_family.borrow().clone();

        let dialog = SpathaNotesManagerDialog::new_with_context(
            imp.user_data.clone(),
            &active_translation,
            Some(active_vk),
            color_scheme,
            &font_family,
        );
        let win = self.clone();
        dialog.connect_note_selected(move |dlg, book, chapter, verse| {
            win.select_chapter_note_verse(book, chapter, verse);
            dlg.close();
        });
        let win_sync = self.clone();
        dialog.connect_note_mutated(move |_, book, chapter, verse, has_note| {
            win_sync.update_verse_note_indicator(book, chapter, verse, has_note);
            if let Some(ref panel) = *win_sync.imp().study_panel.borrow() {
                panel.reload_from_database();
            }
            win_sync.mark_state_changed();
        });
        dialog.present(Some(self));
    }

    /// Writes every bookmark and study note to `file`. Returns (bookmarks, notes) written.
    pub fn export_backup_to_file(&self, file: &gio::File) -> Result<(usize, usize), BackupError> {
        let imp = self.imp();
        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.save_current_note();
        }
        let exported_at = glib::DateTime::now_utc()
            .and_then(|d| d.format("%Y-%m-%d %H:%M:%S"))
            .map(|s| s.to_string())
            .unwrap_or_default();
        let backup = imp
            .user_data
            .borrow()
            .export_backup(crate::config::VERSION, &exported_at)?;
        let json = serialize_backup(&backup);
        file.replace_contents(
            json.as_bytes(),
            None,
            false,
            gio::FileCreateFlags::REPLACE_DESTINATION,
            None::<&gio::Cancellable>,
        )
        .map_err(|e| BackupError::Io(e.message().to_string()))?;
        Ok((backup.bookmarks.len(), backup.notes.len()))
    }

    /// Reads and validates a backup file without changing anything.
    pub fn read_backup_file(&self, file: &gio::File) -> Result<BackupFile, BackupError> {
        let (bytes, _) = file
            .load_contents(None::<&gio::Cancellable>)
            .map_err(|e| BackupError::Io(e.message().to_string()))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| BackupError::Invalid("file is not UTF-8 text".into()))?;
        parse_backup(text)
    }

    /// Merges `backup` into the library and refreshes every view that shows bookmarks or notes.
    pub fn apply_backup_import(
        &self,
        backup: &BackupFile,
        replace_existing: bool,
    ) -> Result<ImportSummary, BackupError> {
        let imp = self.imp();
        // Persist whatever is in the notes editor first, so it takes part in the merge
        // instead of being written back over an imported note later.
        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.save_current_note();
        }

        let summary = imp
            .user_data
            .borrow()
            .import_backup(backup, replace_existing)?;

        self.populate_bookmarks();
        self.refresh_passage_display();
        if imp.split_view_enabled.get() {
            self.refresh_secondary_passage_display();
        }
        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.reload_from_database();
        }
        Ok(summary)
    }

    fn update_verse_note_indicator(&self, book: &str, chapter: u32, verse: u32, has_note: bool) {
        let imp = self.imp();
        let pri_vk = imp.active_verse.borrow().clone();
        if pri_vk.book == book && pri_vk.chapter == chapter {
            if let Some(ref reader) = *imp.reader_view.borrow() {
                reader.set_verse_has_note(verse, has_note);
            }
        }
        let sec_vk = imp.secondary_verse.borrow().clone();
        if sec_vk.book == book && sec_vk.chapter == chapter {
            if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                sec_reader.set_verse_has_note(verse, has_note);
            }
        }
        self.mark_current_history_interacted_for_verse(&VerseKey::new(book, chapter, verse));
    }

    fn update_verse_bookmark_indicator(&self, vk: &VerseKey, color: Option<&str>) {
        let imp = self.imp();
        let pri_vk = imp.active_verse.borrow().clone();
        if pri_vk.book == vk.book && pri_vk.chapter == vk.chapter {
            if let Some(ref reader) = *imp.reader_view.borrow() {
                reader.set_verse_bookmarked(vk.verse, color);
            }
        }
        let sec_vk = imp.secondary_verse.borrow().clone();
        if sec_vk.book == vk.book && sec_vk.chapter == vk.chapter {
            if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                sec_reader.set_verse_bookmarked(vk.verse, color);
            }
        }
    }

    pub fn open_verse_notes(&self, verse: u32) {
        self.open_verse_notes_for_pane(false, verse);
    }

    pub fn open_chapter_notes(&self) {
        self.open_chapter_notes_for_pane(false);
    }

    pub fn open_chapter_notes_for_pane(&self, is_secondary: bool) {
        let imp = self.imp();
        let vk = if is_secondary {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        };

        set_sidebar_shown(&imp.split_view, true);
        imp.sidebar_stack.set_visible_child_name("notes");

        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.show_chapter_notes(&vk.book, vk.chapter);
        }
    }

    pub fn select_chapter_note_verse(&self, book: &str, chapter: u32, verse: u32) {
        let imp = self.imp();
        let is_sec = imp.split_view_enabled.get() && imp.last_focused_secondary.get();
        let target_vk = VerseKey::new(book, chapter, verse);

        if is_sec {
            let cur = imp.secondary_verse.borrow().clone();
            if cur.book == book && cur.chapter == chapter {
                if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                    sec_reader.scroll_to_verse(verse);
                }
                if imp.split_view_linked.get() {
                    if let Some(ref pri_reader) = *imp.reader_view.borrow() {
                        pri_reader.scroll_to_verse(verse);
                    }
                }
            } else {
                self.set_secondary_passage(target_vk);
            }
            self.open_verse_notes_for_pane(true, verse);
        } else {
            let cur = imp.active_verse.borrow().clone();
            if cur.book == book && cur.chapter == chapter {
                if let Some(ref pri_reader) = *imp.reader_view.borrow() {
                    pri_reader.scroll_to_verse(verse);
                }
                if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                    if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                        sec_reader.scroll_to_verse(verse);
                    }
                }
            } else {
                self.set_active_passage(target_vk);
            }
            self.open_verse_notes_for_pane(false, verse);
        }
    }

    pub fn open_verse_notes_for_pane(&self, is_secondary: bool, verse: u32) {
        let imp = self.imp();
        let vk = if is_secondary {
            let cur = imp.secondary_verse.borrow().clone();
            let updated = VerseKey::new(&cur.book, cur.chapter, verse);
            let label = updated.to_string();
            *imp.secondary_verse.borrow_mut() = updated.clone();
            set_passage_button_label(&imp.secondary_passage_button, &label);
            let _ = imp.settings.set_string("secondary-verse-key", &label);
            if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                *imp.active_verse.borrow_mut() = updated.clone();
                self.sync_unified_pill_label();
                set_passage_button_label(&imp.primary_passage_button, &label);
                let _ = imp.settings.set_string("active-verse-key", &label);
            }
            updated
        } else {
            let cur = imp.active_verse.borrow().clone();
            let updated = VerseKey::new(&cur.book, cur.chapter, verse);
            let label = updated.to_string();
            *imp.active_verse.borrow_mut() = updated.clone();
            self.sync_unified_pill_label();
            set_passage_button_label(&imp.primary_passage_button, &label);
            let _ = imp.settings.set_string("active-verse-key", &label);
            if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                *imp.secondary_verse.borrow_mut() = updated.clone();
                set_passage_button_label(&imp.secondary_passage_button, &label);
                let _ = imp.settings.set_string("secondary-verse-key", &label);
            }
            updated
        };

        let history_secondary =
            is_secondary && imp.split_view_enabled.get() && !imp.split_view_linked.get();
        self.update_current_history_verse(history_secondary, verse);

        set_sidebar_shown(&imp.split_view, true);
        imp.sidebar_stack.set_visible_child_name("notes");
        self.update_bookmark_buttons_state();

        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.set_active_verse(&vk);
            panel.focus_notes();
        }
    }

    fn copy_verse_range_to_clipboard(
        &self,
        translation: &str,
        book: &str,
        chapter: u32,
        start_verse: u32,
        end_verse: u32,
    ) {
        let (start_verse, end_verse) = (start_verse.min(end_verse), start_verse.max(end_verse));
        let imp = self.imp();
        let keep_poetry = imp.settings.boolean("copy-poetry-formatting");
        let mgr = imp.sword_mgr.borrow();
        let range_text = if keep_poetry {
            mgr.get_verse_range_text_with_poetry(translation, book, chapter, start_verse, end_verse)
        } else {
            mgr.get_verse_range_text(translation, book, chapter, start_verse, end_verse)
        }
        .unwrap_or_default();
        drop(mgr);
        let clipboard_text = SwordManager::format_verse_range_for_clipboard(
            &range_text,
            book,
            chapter,
            start_verse,
            end_verse,
            translation,
        );
        self.clipboard().set_text(&clipboard_text);
        let ref_label = if end_verse > start_verse {
            format!("{} {}:{}-{}", book_name(book), chapter, start_verse, end_verse)
        } else {
            VerseKey::new(book, chapter, start_verse).display_label()
        };
        self.show_toast(&tr_fmt(
            "Copied {} ({}) to clipboard",
            &[&ref_label, translation],
        ));
    }

    fn copy_focused_reader_selection(&self, reader: &SpathaReaderView, is_secondary: bool) {
        let imp = self.imp();
        let (cur, translation) = if is_secondary {
            (
                imp.secondary_verse.borrow().clone(),
                imp.secondary_bible.borrow().clone(),
            )
        } else {
            (
                imp.active_verse.borrow().clone(),
                imp.active_bible.borrow().clone(),
            )
        };
        let (start_verse, end_verse) = reader
            .selected_verse_range()
            .unwrap_or((cur.verse, cur.verse));
        self.copy_verse_range_to_clipboard(
            &translation,
            &cur.book,
            cur.chapter,
            start_verse,
            end_verse,
        );
    }

    fn show_verse_context_menu(
        &self,
        reader: &SpathaReaderView,
        is_secondary: bool,
        start_verse: u32,
        end_verse: u32,
        x: i32,
        y: i32,
    ) {
        let popover = self.build_verse_context_menu_popover(
            reader,
            is_secondary,
            start_verse,
            end_verse,
            x,
            y,
        );
        popover.popup();
    }

    fn build_verse_context_menu_popover(
        &self,
        reader: &SpathaReaderView,
        is_secondary: bool,
        start_verse: u32,
        end_verse: u32,
        x: i32,
        y: i32,
    ) -> gtk::Popover {
        let (start_verse, end_verse) = (start_verse.min(end_verse), start_verse.max(end_verse));
        let is_multi_selection = end_verse > start_verse;

        let imp = self.imp();
        let cur = if is_secondary {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        };
        let vk = VerseKey::new(&cur.book, cur.chapter, start_verse);

        let popover = gtk::Popover::new();
        popover.set_parent(reader);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x, y, 1, 1)));
        popover.set_has_arrow(false);
        popover.connect_closed(|p| {
            p.unparent();
        });

        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        let translation = if is_secondary {
            imp.secondary_bible.borrow().clone()
        } else {
            imp.active_bible.borrow().clone()
        };

        // 1. Copy Verse(s) Button
        let copy_btn = gtk::Button::builder()
            .has_frame(false)
            .build();

        let copy_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let copy_icon = gtk::Image::from_icon_name("edit-copy-symbolic");
        let copy_label_text = if is_multi_selection {
            tr("Copy Verses")
        } else {
            tr("Copy Verse")
        };
        let copy_label = gtk::Label::new(Some(&copy_label_text));
        copy_label.set_xalign(0.0);
        copy_label.set_hexpand(true);
        copy_box.append(&copy_icon);
        copy_box.append(&copy_label);
        copy_btn.set_child(Some(&copy_box));

        let win_copy = self.clone();
        let popover_copy = popover.clone();
        let book_copy = cur.book.clone();
        let chapter_copy = cur.chapter;
        let trans_copy = translation.clone();
        copy_btn.connect_clicked(move |_| {
            win_copy.copy_verse_range_to_clipboard(
                &trans_copy,
                &book_copy,
                chapter_copy,
                start_verse,
                end_verse,
            );
            popover_copy.popdown();
        });
        menu_box.append(&copy_btn);

        // When multiple verses are selected, only show the Copy option in the right-click menu.
        if is_multi_selection {
            popover.set_child(Some(&menu_box));
            return popover;
        }

        let existing_bookmark = {
            let ud = imp.user_data.borrow();
            ud.get_bookmark_for_verse(&vk)
        };

        let stack = gtk::Stack::builder()
            .vhomogeneous(false)
            .hhomogeneous(false)
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .transition_duration(150)
            .build();

        // 2. Bookmark Submenu Trigger Button
        let bookmark_btn = gtk::Button::builder()
            .has_frame(false)
            .build();

        let bm_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();

        if let Some(ref bm) = existing_bookmark {
            let swatch = gtk::Box::builder()
                .valign(gtk::Align::Center)
                .build();
            swatch.add_css_class("bookmark-color-swatch");
            swatch.add_css_class(&format!("swatch-{}", normalize_bookmark_color(&bm.color)));
            let bm_label = gtk::Label::new(Some(&tr_fmt("Bookmark {}", &[&vk.display_label()])));
            bm_label.set_xalign(0.0);
            bm_label.set_hexpand(true);
            let arrow = gtk::Image::from_icon_name("pan-end-symbolic");
            bm_box.append(&swatch);
            bm_box.append(&bm_label);
            bm_box.append(&arrow);
        } else {
            let bm_icon = gtk::Image::from_icon_name("bookmark-new-symbolic");
            let bm_label = gtk::Label::new(Some(&tr_fmt("Bookmark {}", &[&vk.display_label()])));
            bm_label.set_xalign(0.0);
            bm_label.set_hexpand(true);
            let arrow = gtk::Image::from_icon_name("pan-end-symbolic");
            bm_box.append(&bm_icon);
            bm_box.append(&bm_label);
            bm_box.append(&arrow);
        }
        bookmark_btn.set_child(Some(&bm_box));

        let stack_to_colors = stack.clone();
        bookmark_btn.connect_clicked(move |_| {
            stack_to_colors.set_visible_child_name("colors");
        });
        menu_box.append(&bookmark_btn);

        // 3. Notes Button
        let notes_btn = gtk::Button::builder()
            .has_frame(false)
            .build();

        let notes_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let notes_icon = gtk::Image::from_icon_name("document-edit-symbolic");
        let notes_label = gtk::Label::new(Some(&tr_fmt("Study Notes for {}", &[&vk.display_label()])));
        notes_label.set_xalign(0.0);
        notes_label.set_hexpand(true);
        notes_box.append(&notes_icon);
        notes_box.append(&notes_label);
        notes_btn.set_child(Some(&notes_box));

        let win_notes = self.clone();
        let popover_clone2 = popover.clone();
        let verse_num = vk.verse;
        notes_btn.connect_clicked(move |_| {
            win_notes.open_verse_notes_for_pane(is_secondary, verse_num);
            popover_clone2.popdown();
        });
        menu_box.append(&notes_btn);

        // Submenu Page: Bookmark Color Choices
        let colors_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        let back_btn = gtk::Button::builder()
            .has_frame(false)
            .build();
        let back_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let back_icon = gtk::Image::from_icon_name("go-previous-symbolic");
        let back_label = gtk::Label::new(Some(&tr("Bookmark Color")));
        back_label.add_css_class("heading");
        back_label.set_xalign(0.0);
        back_label.set_hexpand(true);
        back_row.append(&back_icon);
        back_row.append(&back_label);
        back_btn.set_child(Some(&back_row));
        let stack_to_main = stack.clone();
        back_btn.connect_clicked(move |_| {
            stack_to_main.set_visible_child_name("main");
        });
        colors_box.append(&back_btn);
        colors_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let current_color = existing_bookmark
            .as_ref()
            .map(|b| normalize_bookmark_color(&b.color));

        for &(color_id, color_name) in BOOKMARK_COLORS {
            let color_btn = gtk::Button::builder()
                .has_frame(false)
                .build();
            let color_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .build();
            let swatch = gtk::Box::builder()
                .valign(gtk::Align::Center)
                .build();
            swatch.add_css_class("bookmark-color-swatch");
            swatch.add_css_class(&format!("swatch-{}", color_id));

            let lbl = gtk::Label::new(Some(&tr(color_name)));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);

            color_row.append(&swatch);
            color_row.append(&lbl);

            if current_color == Some(color_id) {
                let check = gtk::Image::from_icon_name("object-select-symbolic");
                color_row.append(&check);
            }

            color_btn.set_child(Some(&color_row));

            let win_color = self.clone();
            let popover_color = popover.clone();
            let vk_color = vk.clone();
            color_btn.connect_clicked(move |_| {
                win_color
                    .imp()
                    .user_data
                    .borrow()
                    .add_bookmark_with_color(&vk_color.to_string(), &vk_color, color_id);
                win_color.populate_bookmarks();
                win_color.update_verse_bookmark_indicator(&vk_color, Some(color_id));
                win_color.show_toast(&tr_fmt(
                    "Bookmarked {} ({})",
                    &[&vk_color.display_label(), &tr(color_name)],
                ));
                popover_color.popdown();
            });
            colors_box.append(&color_btn);
        }

        if let Some(ref bm) = existing_bookmark {
            colors_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let rm_btn = gtk::Button::builder()
                .has_frame(false)
                .build();
            let rm_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .build();
            let rm_icon = gtk::Image::from_icon_name("user-trash-symbolic");
            let rm_label = gtk::Label::new(Some(&tr("Remove Bookmark")));
            rm_label.set_xalign(0.0);
            rm_label.set_hexpand(true);
            rm_box.append(&rm_icon);
            rm_box.append(&rm_label);
            rm_btn.set_child(Some(&rm_box));

            let win_rm = self.clone();
            let popover_rm = popover.clone();
            let bm_id = bm.id;
            let vk_rm = vk.clone();
            rm_btn.connect_clicked(move |_| {
                win_rm.imp().user_data.borrow().delete_bookmark(bm_id);
                win_rm.populate_bookmarks();
                win_rm.update_verse_bookmark_indicator(&vk_rm, None);
                win_rm.show_toast(&tr_fmt("Removed bookmark for {}", &[&vk_rm.display_label()]));
                popover_rm.popdown();
            });
            colors_box.append(&rm_btn);
        }

        stack.add_named(&menu_box, Some("main"));
        stack.add_named(&colors_box, Some("colors"));
        stack.set_visible_child_name("main");

        popover.set_child(Some(&stack));
        popover
    }

    fn setup_actions(&self) {
        let imp = self.imp();

        let split_view = imp.split_view.clone();
        imp.sidebar_toggle.connect_toggled(move |btn| {
            set_sidebar_shown(&split_view, btn.is_active());
        });

        let sidebar_toggle = imp.sidebar_toggle.clone();
        let win_sidebar_notify = self.clone();
        imp.split_view.connect_show_sidebar_notify(move |sv| {
            let shown = sv.shows_sidebar();
            if sidebar_toggle.is_active() != shown {
                sidebar_toggle.set_active(shown);
            }
            if shown && sv.is_collapsed() {
                let com_sv = &win_sidebar_notify.imp().commentary_split_view;
                if com_sv.is_collapsed() {
                    set_sidebar_shown(com_sv, false);
                }
            }
            win_sidebar_notify.update_split_view_ui();
        });

        let commentary_split_view = imp.commentary_split_view.clone();
        imp.commentary_toggle.connect_toggled(move |btn| {
            set_sidebar_shown(&commentary_split_view, btn.is_active());
        });

        let commentary_split_view_dock = imp.commentary_split_view.clone();
        imp.dock_commentary_toggle.connect_toggled(move |btn| {
            set_sidebar_shown(&commentary_split_view_dock, btn.is_active());
        });

        let commentary_toggle = imp.commentary_toggle.clone();
        let dock_commentary_toggle = imp.dock_commentary_toggle.clone();
        let win_com_notify = self.clone();
        imp.commentary_split_view.connect_show_sidebar_notify(move |sv| {
            let shown = sv.shows_sidebar();
            if commentary_toggle.is_active() != shown {
                commentary_toggle.set_active(shown);
            }
            if dock_commentary_toggle.is_active() != shown {
                dock_commentary_toggle.set_active(shown);
            }
            if !win_com_notify.imp().suppress_commentary_collapse_save.get() {
                let _ = win_com_notify
                    .imp()
                    .settings
                    .set_boolean("commentary-sidebar-visible", shown);
            }
            if shown {
                if sv.is_collapsed() {
                    let left_sv = &win_com_notify.imp().split_view;
                    if left_sv.is_collapsed() {
                        set_sidebar_shown(left_sv, false);
                    }
                }
                win_com_notify.refresh_commentary_display();
            }
            win_com_notify.update_split_view_ui();
        });

        let win_split_toggle = self.clone();
        imp.split_reader_toggle.connect_toggled(move |btn| {
            win_split_toggle.set_split_view_enabled(btn.is_active());
        });

        let win_dock_split_toggle = self.clone();
        imp.dock_split_toggle.connect_toggled(move |btn| {
            win_dock_split_toggle.set_split_view_enabled(btn.is_active());
        });

        let win_link_toggle = self.clone();
        imp.link_panes_toggle.connect_toggled(move |btn| {
            win_link_toggle.set_split_view_linked(btn.is_active());
        });

        let win_dock_link_toggle = self.clone();
        imp.dock_link_toggle.connect_toggled(move |btn| {
            win_dock_link_toggle.set_split_view_linked(btn.is_active());
        });

        let win_search = self.clone();
        imp.search_button.connect_clicked(move |_| {
            win_search.open_search_dialog();
        });

        let win_dock_search = self.clone();
        imp.dock_search_button.connect_clicked(move |_| {
            win_dock_search.open_search_dialog();
        });

        // Single-view wide topbar font buttons (control primary reader)
        let win_dec = self.clone();
        imp.font_decrease_button.connect_clicked(move |_| {
            win_dec.set_last_focused_secondary(false);
            win_dec.step_font_size(-1);
        });

        let win_inc = self.clone();
        imp.font_increase_button.connect_clicked(move |_| {
            win_inc.set_last_focused_secondary(false);
            win_inc.step_font_size(1);
        });

        // Split-view primary pane font buttons
        let win_pri_dec = self.clone();
        imp.primary_font_decrease_button.connect_clicked(move |_| {
            win_pri_dec.set_last_focused_secondary(false);
            win_pri_dec.step_font_size(-1);
        });

        let win_pri_inc = self.clone();
        imp.primary_font_increase_button.connect_clicked(move |_| {
            win_pri_inc.set_last_focused_secondary(false);
            win_pri_inc.step_font_size(1);
        });

        // Split-view secondary pane font buttons (independent)
        let win_sec_dec = self.clone();
        imp.secondary_font_decrease_button.connect_clicked(move |_| {
            win_sec_dec.set_last_focused_secondary(true);
            win_sec_dec.step_secondary_font_size(-1);
        });

        let win_sec_inc = self.clone();
        imp.secondary_font_increase_button.connect_clicked(move |_| {
            win_sec_inc.set_last_focused_secondary(true);
            win_sec_inc.step_secondary_font_size(1);
        });

        self.update_font_buttons_sensitivity();

        // Keyboard actions and controllers for font zooming:
        // win.zoom-in / win.zoom-out actions (triggered by global accelerators)
        let win_zoom_in = self.clone();
        let zoom_in_action = gio::SimpleAction::new("zoom-in", None);
        zoom_in_action.connect_activate(move |_, _| {
            win_zoom_in.step_focused_font_size(1);
        });
        self.add_action(&zoom_in_action);

        let win_zoom_out = self.clone();
        let zoom_out_action = gio::SimpleAction::new("zoom-out", None);
        zoom_out_action.connect_activate(move |_, _| {
            win_zoom_out.step_focused_font_size(-1);
        });
        self.add_action(&zoom_out_action);

        // Window-level key capture controller to intercept Ctrl+ / Ctrl- before WebKit consumes them
        let key_controller = gtk::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_key = self.clone();
        key_controller.connect_key_pressed(move |_, keyval, _keycode, state| {
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                match keyval {
                    gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                        win_key.step_focused_font_size(1);
                        glib::Propagation::Stop
                    }
                    gdk::Key::minus | gdk::Key::underscore | gdk::Key::KP_Subtract => {
                        win_key.step_focused_font_size(-1);
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            } else {
                glib::Propagation::Proceed
            }
        });
        self.add_controller(key_controller);

        let win = self.clone();
        let color_action = gio::SimpleAction::new_stateful(
            "color-scheme",
            Some(&String::static_variant_type()),
            &"system".to_variant(),
        );
        color_action.connect_change_state(move |action, target| {
            if let Some(variant) = target {
                if let Some(scheme_str) = variant.get::<String>() {
                    action.set_state(variant);
                    win.apply_color_scheme(&scheme_str);
                }
            }
        });
        self.add_action(&color_action);

        let win_theme = self.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            let imp = win_theme.imp();
            if *imp.current_color_scheme.borrow() == ReaderColorScheme::System {
                win_theme.update_theme_selector_ui();
            }
            win_theme.refresh_gtk_accent_css();
        });

        let win_sys_accent = self.downgrade();
        adw::StyleManager::default().connect_accent_color_rgba_notify(move |_| {
            if let Some(win) = win_sys_accent.upgrade() {
                win.refresh_gtk_accent_css();
            }
        });

        let win_font = self.clone();
        let saved_font = imp.settings.string("font-family");
        let initial_font = if saved_font.is_empty() {
            "system".to_string()
        } else {
            saved_font.to_string()
        };
        *imp.current_font_family.borrow_mut() = initial_font.clone();
        let font_action = gio::SimpleAction::new_stateful(
            "set-font-family",
            Some(&String::static_variant_type()),
            &initial_font.to_variant(),
        );
        font_action.connect_change_state(move |action, target| {
            if let Some(variant) = target {
                if let Some(font_str) = variant.get::<String>() {
                    action.set_state(variant);
                    win_font.apply_font_family(&font_str);
                }
            }
        });
        self.add_action(&font_action);

        let win_bm = self.clone();
        let bm_action = gio::SimpleAction::new("add-bookmark", None);
        bm_action.connect_activate(move |_, _| {
            win_bm.bookmark_current_passage();
        });
        self.add_action(&bm_action);

        let win_mm = self.clone();
        let mm_action = gio::SimpleAction::new("manage-modules", None);
        mm_action.connect_activate(move |_, _| {
            win_mm.open_module_manager();
        });
        self.add_action(&mm_action);

        let win_votd = self.clone();
        let votd_action = gio::SimpleAction::new("show-verse-of-the-day", None);
        votd_action.connect_activate(move |_, _| {
            win_votd.show_verse_of_the_day();
        });
        self.add_action(&votd_action);

        let win_prefs = self.clone();
        let prefs_action = gio::SimpleAction::new("preferences", None);
        prefs_action.connect_activate(move |_, _| {
            win_prefs.open_preferences_dialog();
        });
        self.add_action(&prefs_action);

        let win_hist_back = self.clone();
        let hist_back_action = gio::SimpleAction::new("history-back", None);
        hist_back_action.connect_activate(move |_, _| {
            win_hist_back.request_history_step(false);
        });
        self.add_action(&hist_back_action);

        let win_hist_fwd = self.clone();
        let hist_fwd_action = gio::SimpleAction::new("history-forward", None);
        hist_fwd_action.connect_activate(move |_, _| {
            win_hist_fwd.request_history_step(true);
        });
        self.add_action(&hist_fwd_action);

        // Hardware mouse thumb buttons (8 = Back, 9 = Forward)
        let mouse_nav_gesture = gtk::GestureClick::builder().button(0).build();
        mouse_nav_gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_mouse_nav = self.clone();
        mouse_nav_gesture.connect_pressed(move |gesture, _, _, _| {
            match gesture.current_button() {
                8 => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    win_mouse_nav.request_history_step(false);
                }
                9 => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    win_mouse_nav.request_history_step(true);
                }
                _ => {}
            }
        });
        self.add_controller(mouse_nav_gesture);

        let win_hist_pref = self.downgrade();
        imp.settings.connect_changed(Some("persist-navigation-history"), move |settings, _| {
            if let Some(win) = win_hist_pref.upgrade() {
                if settings.boolean("persist-navigation-history") {
                    win.persist_navigation_history_if_enabled();
                } else {
                    win.imp().user_data.borrow().clear_navigation_history();
                }
            }
        });

        let win_swipe_pref = self.downgrade();
        imp.settings.connect_changed(Some("swipe-gesture"), move |_, _| {
            if let Some(win) = win_swipe_pref.upgrade() {
                win.refresh_history_swipe_targets(true);
            }
        });

        let win_red_letter_pref = self.downgrade();
        imp.settings.connect_changed(Some("show-red-letter-words"), move |settings, _| {
            if let Some(win) = win_red_letter_pref.upgrade() {
                win.apply_red_letter_enabled(settings.boolean("show-red-letter-words"));
            }
        });

        let win_accent_pref = self.downgrade();
        imp.settings.connect_changed(Some("use-desktop-accent-color"), move |settings, _| {
            if let Some(win) = win_accent_pref.upgrade() {
                win.apply_desktop_accent_enabled(settings.boolean("use-desktop-accent-color"));
            }
        });

        let win_accent_choice_pref = self.downgrade();
        imp.settings.connect_changed(Some("accent-color"), move |settings, _| {
            if let Some(win) = win_accent_choice_pref.upgrade() {
                win.apply_accent_color(&settings.string("accent-color"));
            }
        });

        let mgr = imp.sword_mgr.borrow();
        let bibles = mgr.list_modules(Some(crate::backend::module::ModuleType::Bible));
        let default_pri = bibles.first().map(|b| b.name.clone()).unwrap_or_else(|| "KJV".to_string());
        let default_sec = bibles
            .iter()
            .find(|b| b.name != default_pri)
            .map(|b| b.name.clone())
            .unwrap_or_else(|| default_pri.clone());

        let active_mod = imp.settings.string("active-bible");
        if !active_mod.is_empty() && mgr.is_installed(&active_mod) {
            *imp.active_bible.borrow_mut() = active_mod.to_string();
        } else {
            *imp.active_bible.borrow_mut() = default_pri.clone();
            let _ = imp.settings.set_string("active-bible", &default_pri);
        }

        let sec_mod = imp.settings.string("secondary-bible");
        if !sec_mod.is_empty() && mgr.is_installed(&sec_mod) {
            *imp.secondary_bible.borrow_mut() = sec_mod.to_string();
        } else {
            *imp.secondary_bible.borrow_mut() = default_sec.clone();
            let _ = imp.settings.set_string("secondary-bible", &default_sec);
        }
        drop(mgr);

        let active_key = imp.settings.string("active-verse-key");
        if let Some(vk) = VerseKey::parse(&active_key) {
            let label = vk.to_string();
            *imp.active_verse.borrow_mut() = vk;
            self.sync_unified_pill_label();
            set_passage_button_label(&imp.primary_passage_button, &label);
        }

        let sec_key = imp.settings.string("secondary-verse-key");
        if let Some(vk) = VerseKey::parse(&sec_key) {
            let label = vk.to_string();
            *imp.secondary_verse.borrow_mut() = vk;
            set_passage_button_label(&imp.secondary_passage_button, &label);
        } else {
            let pri_vk = imp.active_verse.borrow().clone();
            let label = pri_vk.to_string();
            *imp.secondary_verse.borrow_mut() = pri_vk;
            set_passage_button_label(&imp.secondary_passage_button, &label);
        }
    }

    pub fn set_split_view_enabled(&self, enabled: bool) {
        let imp = self.imp();
        imp.split_view_enabled.set(enabled);
        if imp.split_reader_toggle.is_active() != enabled {
            imp.split_reader_toggle.set_active(enabled);
        }
        if imp.dock_split_toggle.is_active() != enabled {
            imp.dock_split_toggle.set_active(enabled);
        }
        let _ = imp.settings.set_boolean("split-view-enabled", enabled);

        if enabled && imp.split_view_linked.get() {
            let pri_vk = imp.active_verse.borrow().clone();
            let label = pri_vk.to_string();
            *imp.secondary_verse.borrow_mut() = pri_vk;
            set_passage_button_label(&imp.secondary_passage_button, &label);
            let _ = imp.settings.set_string("secondary-verse-key", &label);
        } else if enabled {
            let sec_vk = imp.secondary_verse.borrow().clone();
            let now_ms = self.now_history_ms();
            let mut sec_hist = imp.secondary_history.borrow_mut();
            if sec_hist.current() != Some(&sec_vk) {
                if sec_hist.entries().len() <= 1 {
                    sec_hist.sync_tip_if_single_or_empty(sec_vk, now_ms);
                } else {
                    sec_hist.record_navigation(sec_vk, NavigationKind::Jump, now_ms);
                }
            }
        }

        self.update_split_view_ui();
        if enabled {
            self.refresh_secondary_passage_display();
        }
        self.update_bookmark_buttons_state();
        self.refresh_commentary_display();
        self.update_history_buttons_state();
        self.mark_state_changed();
    }

    pub fn set_split_view_linked(&self, linked: bool) {
        let imp = self.imp();
        imp.split_view_linked.set(linked);
        if imp.link_panes_toggle.is_active() != linked {
            imp.link_panes_toggle.set_active(linked);
        }
        if imp.dock_link_toggle.is_active() != linked {
            imp.dock_link_toggle.set_active(linked);
        }
        let _ = imp.settings.set_boolean("split-view-linked", linked);

        if linked {
            let pri_vk = imp.active_verse.borrow().clone();
            let label = pri_vk.to_string();
            *imp.secondary_verse.borrow_mut() = pri_vk;
            set_passage_button_label(&imp.secondary_passage_button, &label);
            let _ = imp.settings.set_string("secondary-verse-key", &label);
            if imp.split_view_enabled.get() {
                self.refresh_secondary_passage_display();
            }
        } else {
            let sec_vk = imp.secondary_verse.borrow().clone();
            let now_ms = self.now_history_ms();
            let mut sec_hist = imp.secondary_history.borrow_mut();
            if sec_hist.current() != Some(&sec_vk) {
                if sec_hist.entries().len() <= 1 {
                    sec_hist.sync_tip_if_single_or_empty(sec_vk, now_ms);
                } else {
                    sec_hist.record_navigation(sec_vk, NavigationKind::Jump, now_ms);
                }
            }
        }

        self.update_split_view_ui();
        self.update_bookmark_buttons_state();
        self.refresh_commentary_display();
        self.update_history_buttons_state();
        self.mark_state_changed();
    }

    fn update_split_view_ui(&self) {
        let imp = self.imp();

        // AdwBreakpoints switch from the original wide headerbar to the Focus-First unified
        // pill + floating reader dock when cramped (<= 720sp). apply_responsive_chrome() also
        // keeps the minimum window width in step with the dock.
        self.apply_responsive_chrome();
        self.update_font_buttons_sensitivity();

        let cur_alloc_w = if self.width() > 0 || imp.last_allocated_width.get() > 0 {
            self.current_window_width()
        } else {
            self.default_size().0.max(self.min_window_width())
        };
        self.clamp_sidebar_for_allocated_width(cur_alloc_w);
    }

    /// Blurs what's behind the reader dock and dropdown popovers only when the GPU draws the
    /// window and high contrast is off. GTK uses the Cairo renderer whenever it would
    /// otherwise be rendering in software. Popovers also need the compositor's help (see
    /// [`crate::ui::popovers_can_blur`]); without it they stay opaque.
    fn sync_backdrop_blur(&self) {
        let high_contrast = crate::ui::prefers_high_contrast();
        let on_gpu = self
            .renderer()
            .is_some_and(|r| !r.is::<gtk::gsk::CairoRenderer>());
        let allow_blur = on_gpu && !high_contrast;
        let dock = &self.imp().reader_dock;
        if high_contrast {
            self.add_css_class("spatha-high-contrast");
        } else {
            self.remove_css_class("spatha-high-contrast");
        }
        if allow_blur {
            dock.add_css_class("spatha-dock-blur");
        } else {
            dock.remove_css_class("spatha-dock-blur");
        }
        if allow_blur && crate::ui::popovers_can_blur(&WidgetExt::display(self)) {
            self.add_css_class("spatha-popover-blur");
        } else {
            self.remove_css_class("spatha-popover-blur");
        }
    }

    fn setup_high_contrast_monitor(&self) {
        self.sync_backdrop_blur();

        let style_mgr = adw::StyleManager::default();
        let win_weak = self.downgrade();
        let hc_id = style_mgr.connect_high_contrast_notify(move |_| {
            if let Some(win) = win_weak.upgrade() {
                win.sync_backdrop_blur();
            }
        });
        let hc_cell = RefCell::new(Some(hc_id));
        let style_mgr_destroy = style_mgr.clone();

        let gtk_contrast_cell = gtk::Settings::default().and_then(|settings| {
            if settings.find_property("gtk-interface-contrast").is_none() {
                return None;
            }
            let win_weak = self.downgrade();
            let id = settings.connect_notify_local(Some("gtk-interface-contrast"), move |_, _| {
                if let Some(win) = win_weak.upgrade() {
                    win.sync_backdrop_blur();
                }
            });
            Some((settings, RefCell::new(Some(id))))
        });

        self.connect_destroy(move |_| {
            if let Some(id) = hc_cell.borrow_mut().take() {
                style_mgr_destroy.disconnect(id);
            }
            if let Some((settings, cell)) = &gtk_contrast_cell {
                if let Some(id) = cell.borrow_mut().take() {
                    settings.disconnect(id);
                }
            }
        });
    }

    /// Smallest minimum window size; narrow enough for GNOME/Mutter edge snapping.
    const BASE_MIN_WINDOW_W: i32 = 380;
    const MIN_WINDOW_H: i32 = 400;
    /// Gap kept between the floating dock and each window edge at the minimum width.
    const DOCK_SIDE_GAP: i32 = 8;

    fn min_window_width(&self) -> i32 {
        self.width_request().max(Self::BASE_MIN_WINDOW_W)
    }

    /// Limits the window to the floating dock's width. The dock is an overlay child, so GTK
    /// doesn't count it towards the window's minimum and would let it be cut off. Hidden
    /// widgets measure as 0, so the dock is shown while measuring; the caller then sets its
    /// final visibility.
    fn update_min_window_width_for_dock(&self) {
        let dock = &self.imp().reader_dock;
        dock.set_visible(true);
        let (_, dock_w, _, _) = dock.measure(gtk::Orientation::Horizontal, -1);
        let min_w = (dock_w + 2 * Self::DOCK_SIDE_GAP).max(Self::BASE_MIN_WINDOW_W);
        self.set_size_request(min_w, Self::MIN_WINDOW_H);
    }

    const MIN_LEFT_SIDEBAR_W: f64 = 260.0;
    const MAX_LEFT_SIDEBAR_W: f64 = 510.0;
    const MIN_RIGHT_SIDEBAR_W: f64 = 280.0;
    const MAX_RIGHT_SIDEBAR_W: f64 = 540.0;
    const MAX_RIGHT_SIDEBAR_FRACTION: f64 = 0.42;

    fn effective_max_right_sidebar_width(com_sv_w: f64) -> f64 {
        (com_sv_w * Self::MAX_RIGHT_SIDEBAR_FRACTION)
            .round()
            .clamp(Self::MIN_RIGHT_SIDEBAR_W, Self::MAX_RIGHT_SIDEBAR_W)
    }

    fn compute_drag_resize_target(
        start_w: f64,
        delta_x: f64,
        win_w: f64,
        own_sv_w: f64,
        min_content_w: f64,
        other_docked_w: f64,
        min_sidebar_w: f64,
        max_sidebar_w: f64,
        is_right_sidebar: bool,
    ) -> (f64, f64) {
        let new_w = if is_right_sidebar {
            (start_w - delta_x).round()
        } else {
            (start_w + delta_x).round()
        };
        let effective_max_w = if is_right_sidebar {
            Self::effective_max_right_sidebar_width(own_sv_w).min(max_sidebar_w)
        } else {
            max_sidebar_w
        };
        let max_allowed =
            (win_w - min_content_w - other_docked_w).clamp(min_sidebar_w, effective_max_w);
        let target_w = new_w.clamp(min_sidebar_w, max_allowed);
        let fraction = (target_w / own_sv_w.max(min_sidebar_w)).clamp(0.05, 0.95);
        (target_w, fraction)
    }

    /// Returns the minimum horizontal width required by the center reader area
    /// for the active view mode so pane toolbars never clip or overlap buttons.
    fn effective_min_content_width(&self) -> f64 {
        let imp = self.imp();
        let split = imp.split_view_enabled.get();
        if !split || imp.reader_paned.orientation() == gtk::Orientation::Vertical {
            return self.min_window_width() as f64;
        }
        let linked = imp.split_view_linked.get();
        let base: f64 = if !linked { 860.0 } else { 580.0 };

        let (_, pri_nat, _, _) = imp.primary_pane_bar.measure(gtk::Orientation::Horizontal, -1);
        let (_, sec_nat, _, _) = imp.secondary_pane_bar.measure(gtk::Orientation::Horizontal, -1);
        // reader_paned splits 50/50 by default, so both halves need at least the wider bar.
        let per_pane_min = (pri_nat.max(sec_nat) as f64).max(0.0);
        if per_pane_min > 0.0 {
            return base.max(per_pane_min * 2.0 + 12.0);
        }
        base
    }

    /// Minimum horizontal window width required to show both split pane bars side-by-side
    /// without clipping or crowding buttons, accounting for the 50/50 split and paned handle.
    fn required_horizontal_split_width(&self) -> i32 {
        let imp = self.imp();
        let (pri_min, _, _, _) = imp.primary_pane_bar.measure(gtk::Orientation::Horizontal, -1);
        let (sec_min, _, _, _) = imp.secondary_pane_bar.measure(gtk::Orientation::Horizontal, -1);
        (pri_min.max(sec_min) * 2 + 12).max(pri_min + sec_min + 12)
    }

    fn update_reader_paned_orientation(&self, allocated_width: i32) {
        let imp = self.imp();
        let desired = if imp.is_compact_layout.get() {
            gtk::Orientation::Vertical
        } else if imp.split_view_enabled.get()
            && allocated_width > 0
            && allocated_width < self.required_horizontal_split_width()
        {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        };

        if imp.reader_paned.orientation() != desired {
            imp.reader_paned.set_orientation(desired);
        }
    }

    fn current_sidebar_width(
        sv: &adw::OverlaySplitView,
        min_w: f64,
        max_w: f64,
        win_w: f64,
    ) -> f64 {
        sv.sidebar()
            .map(|s| s.width() as f64)
            .filter(|&w| w > 0.0)
            .unwrap_or_else(|| {
                let frac = sv.sidebar_width_fraction();
                if frac > 0.0 {
                    (win_w * frac).clamp(min_w, max_w)
                } else {
                    min_w
                }
            })
            .clamp(min_w, max_w)
    }

    /// Computes `(left_collapse, right_collapse)` from the available sidebar budget
    /// (`win_w - min_content_w`) using Option A:
    /// - Tier 0 (`< MIN_LEFT`): both collapse to overlay drawers.
    /// - `MIN_LEFT <= available < MIN_RIGHT`: only left can dock; right stays collapsed.
    /// - Tier 1 (`MIN_RIGHT <= available < MIN_LEFT + MIN_RIGHT`): up to 1 sidebar stays docked,
    ///   and the second opens as an overlay drawer without closing the docked one.
    /// - Tier 2 (`>= MIN_LEFT + MIN_RIGHT`): both sidebars can be docked simultaneously.
    fn compute_sidebar_collapse_targets(&self, available: f64) -> (bool, bool) {
        let imp = self.imp();
        let left_shown = imp.split_view.shows_sidebar();
        let right_shown = imp.commentary_split_view.shows_sidebar();
        let left_docked = left_shown && !imp.split_view.is_collapsed();
        let right_docked = right_shown && !imp.commentary_split_view.is_collapsed();

        if available < Self::MIN_LEFT_SIDEBAR_W {
            (true, true)
        } else if available < Self::MIN_RIGHT_SIDEBAR_W {
            let left_collapse = if left_shown {
                false
            } else {
                imp.split_view.is_collapsed()
            };
            (left_collapse, true)
        } else if available < Self::MIN_LEFT_SIDEBAR_W + Self::MIN_RIGHT_SIDEBAR_W {
            if left_docked || (!right_docked && left_shown) {
                (false, true)
            } else if right_docked || right_shown {
                (true, false)
            } else {
                let left_collapsed = imp.split_view.is_collapsed();
                let right_collapsed = imp.commentary_split_view.is_collapsed();
                if left_collapsed && right_collapsed {
                    // Widening from Tier 0 into Tier 1: uncollapse the primary left sidebar.
                    (false, true)
                } else {
                    // Keep current collapsed states because AdwOverlaySplitView::set_collapsed(false)
                    // forces show-sidebar to true, which would reopen the other sidebar.
                    (left_collapsed, right_collapsed)
                }
            }
        } else {
            (false, false)
        }
    }

    /// Computes mutually-consistent `(max_left, max_right)` sidebar limits so that
    /// docked sidebars never push the center reader area below `min_content_w`.
    fn compute_docked_sidebar_max_widths(
        &self,
        available: f64,
        win_w: f64,
        left_docked: bool,
        right_docked: bool,
    ) -> (f64, f64) {
        let imp = self.imp();
        if left_docked && right_docked {
            let left_w = Self::current_sidebar_width(
                &imp.split_view,
                Self::MIN_LEFT_SIDEBAR_W,
                Self::MAX_LEFT_SIDEBAR_W,
                win_w,
            );
            let com_sv_w = (win_w - left_w).max(Self::MIN_RIGHT_SIDEBAR_W);
            let right_max_cap = Self::effective_max_right_sidebar_width(com_sv_w);
            let right_w = Self::current_sidebar_width(
                &imp.commentary_split_view,
                Self::MIN_RIGHT_SIDEBAR_W,
                right_max_cap,
                com_sv_w,
            );
            if left_w + right_w <= available {
                let max_left = (available - right_w)
                    .clamp(Self::MIN_LEFT_SIDEBAR_W, Self::MAX_LEFT_SIDEBAR_W);
                let max_right = (available - left_w)
                    .clamp(Self::MIN_RIGHT_SIDEBAR_W, right_max_cap);
                (max_left, max_right)
            } else {
                let total = (left_w + right_w).max(1.0);
                let left_cap = (available - Self::MIN_RIGHT_SIDEBAR_W)
                    .clamp(Self::MIN_LEFT_SIDEBAR_W, Self::MAX_LEFT_SIDEBAR_W);
                let left_budget = (available * (left_w / total))
                    .clamp(Self::MIN_LEFT_SIDEBAR_W, left_cap);
                let right_budget_cap = Self::effective_max_right_sidebar_width(
                    (win_w - left_budget).max(Self::MIN_RIGHT_SIDEBAR_W),
                );
                let right_budget = (available - left_budget)
                    .clamp(Self::MIN_RIGHT_SIDEBAR_W, right_budget_cap);
                (left_budget, right_budget)
            }
        } else {
            let left_w = if left_docked {
                Self::current_sidebar_width(
                    &imp.split_view,
                    Self::MIN_LEFT_SIDEBAR_W,
                    Self::MAX_LEFT_SIDEBAR_W,
                    win_w,
                )
            } else {
                0.0
            };
            let com_sv_w = (win_w - left_w).max(Self::MIN_RIGHT_SIDEBAR_W);
            let right_max_cap = Self::effective_max_right_sidebar_width(com_sv_w);
            let max_left = available.clamp(Self::MIN_LEFT_SIDEBAR_W, Self::MAX_LEFT_SIDEBAR_W);
            let max_right = available.clamp(Self::MIN_RIGHT_SIDEBAR_W, right_max_cap);
            (max_left, max_right)
        }
    }

    fn setup_sidebar_tabs(&self) {
        let imp = self.imp();

        let sync_from_stack = |win: &SpathaWindow| {
            let imp = win.imp();
            if imp.is_syncing_sidebar_tabs.get() {
                return;
            }
            let show_notes = imp.sidebar_stack.visible_child_name().as_deref() == Some("notes");
            imp.is_syncing_sidebar_tabs.set(true);
            imp.sidebar_bookmarks_tab.set_active(!show_notes);
            imp.sidebar_notes_tab.set_active(show_notes);
            imp.is_syncing_sidebar_tabs.set(false);
        };

        sync_from_stack(self);

        let win_bm = self.clone();
        imp.sidebar_bookmarks_tab.connect_clicked(move |_| {
            let imp = win_bm.imp();
            if imp.is_syncing_sidebar_tabs.get() {
                return;
            }
            imp.is_syncing_sidebar_tabs.set(true);
            imp.sidebar_bookmarks_tab.set_active(true);
            imp.sidebar_notes_tab.set_active(false);
            imp.sidebar_stack.set_visible_child_name("bookmarks");
            imp.is_syncing_sidebar_tabs.set(false);
        });

        let win_notes = self.clone();
        imp.sidebar_notes_tab.connect_clicked(move |_| {
            let imp = win_notes.imp();
            if imp.is_syncing_sidebar_tabs.get() {
                return;
            }
            imp.is_syncing_sidebar_tabs.set(true);
            imp.sidebar_bookmarks_tab.set_active(false);
            imp.sidebar_notes_tab.set_active(true);
            imp.sidebar_stack.set_visible_child_name("notes");
            imp.is_syncing_sidebar_tabs.set(false);
        });

        let win_stack = self.clone();
        imp.sidebar_stack.connect_visible_child_name_notify(move |_| {
            let imp = win_stack.imp();
            if imp.is_syncing_sidebar_tabs.get() {
                return;
            }
            let show_notes = imp.sidebar_stack.visible_child_name().as_deref() == Some("notes");
            imp.is_syncing_sidebar_tabs.set(true);
            imp.sidebar_bookmarks_tab.set_active(!show_notes);
            imp.sidebar_notes_tab.set_active(show_notes);
            imp.is_syncing_sidebar_tabs.set(false);
        });
    }

    pub fn clamp_sidebar_for_allocated_width(&self, allocated_width: i32) {
        let imp = self.imp();
        if allocated_width <= 0 {
            return;
        }
        imp.last_allocated_width.set(allocated_width);
        let win_w = allocated_width as f64;
        self.update_reader_paned_orientation(allocated_width);
        let min_content_w = self.effective_min_content_width();
        let available = (win_w - min_content_w).max(0.0);

        let (left_collapse, right_collapse) = self.compute_sidebar_collapse_targets(available);
        if imp.split_view.is_collapsed() != left_collapse
            || imp.commentary_split_view.is_collapsed() != right_collapse
        {
            imp.suppress_commentary_collapse_save.set(true);
            if imp.split_view.is_collapsed() != left_collapse {
                set_sidebar_collapsed(&imp.split_view, left_collapse);
            }
            if imp.commentary_split_view.is_collapsed() != right_collapse {
                let was_shown = imp.commentary_split_view.shows_sidebar();
                let wants_shown = imp.settings.boolean("commentary-sidebar-visible");
                set_sidebar_collapsed(&imp.commentary_split_view, right_collapse);
                if !right_collapse && !was_shown && !wants_shown {
                    set_sidebar_shown(&imp.commentary_split_view, false);
                }
            }
            imp.suppress_commentary_collapse_save.set(false);
        }

        let left_docked = imp.split_view.shows_sidebar() && !imp.split_view.is_collapsed();
        let right_docked =
            imp.commentary_split_view.shows_sidebar() && !imp.commentary_split_view.is_collapsed();
        let (max_left, max_right) =
            self.compute_docked_sidebar_max_widths(available, win_w, left_docked, right_docked);

        if (imp.split_view.max_sidebar_width() - max_left).abs() > 0.5 {
            imp.split_view.set_max_sidebar_width(max_left);
        }
        if (imp.commentary_split_view.max_sidebar_width() - max_right).abs() > 0.5 {
            imp.commentary_split_view.set_max_sidebar_width(max_right);
        }
    }

    fn clamp_sidebar_and_paned_for_width(&self) {
        let w = self.current_window_width();
        self.clamp_sidebar_for_allocated_width(w);
    }

    pub fn step_font_size(&self, delta: i32) {
        let imp = self.imp();
        let cur = imp.current_font_size.get() as i32;
        let new_size = (cur + delta).clamp(9, 36) as u32;
        if new_size != imp.current_font_size.get() {
            imp.current_font_size.set(new_size);
            let scale = new_size as f64 / 18.0;
            if let Some(ref reader) = *imp.reader_view.borrow() {
                reader.set_font_scale(scale);
            }
            let _ = imp.settings.set_double("font-scale", scale);
            self.update_font_buttons_sensitivity();
            info!("Primary font size stepped to {}pt (scale: {:.3})", new_size, scale);
            self.mark_state_changed();
        }
    }

    pub fn step_secondary_font_size(&self, delta: i32) {
        let imp = self.imp();
        let cur = imp.secondary_font_size.get() as i32;
        let new_size = (cur + delta).clamp(9, 36) as u32;
        if new_size != imp.secondary_font_size.get() {
            imp.secondary_font_size.set(new_size);
            let scale = new_size as f64 / 18.0;
            if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                sec_reader.set_font_scale(scale);
            }
            let _ = imp.settings.set_double("secondary-font-scale", scale);
            self.update_font_buttons_sensitivity();
            info!("Secondary font size stepped to {}pt (scale: {:.3})", new_size, scale);
            self.mark_state_changed();
        }
    }

    pub fn step_commentary_font_size(&self, delta: i32) {
        let imp = self.imp();
        let cur = imp.commentary_font_size.get() as i32;
        let new_size = (cur + delta).clamp(9, 36) as u32;
        if new_size != imp.commentary_font_size.get() {
            imp.commentary_font_size.set(new_size);
            let scale = new_size as f64 / 18.0;
            if let Some(ref panel) = *imp.commentary_panel.borrow() {
                panel.set_font_scale(scale);
            }
            let _ = imp.settings.set_double("commentary-font-scale", scale);
            self.update_font_buttons_sensitivity();
            info!("Commentary font size stepped to {}pt (scale: {:.3})", new_size, scale);
            self.mark_state_changed();
        }
    }

    /// True when keyboard focus is inside the commentary sidebar.
    fn commentary_has_focus(&self) -> bool {
        let imp = self.imp();
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(self) else {
            return false;
        };
        match *imp.commentary_panel.borrow() {
            Some(ref panel) => focus == *panel.upcast_ref::<gtk::Widget>() || focus.is_ancestor(panel),
            None => false,
        }
    }

    pub fn last_focused_secondary(&self) -> bool {
        self.imp().last_focused_secondary.get()
    }

    pub fn set_last_focused_secondary(&self, is_secondary: bool) {
        let changed = self.imp().last_focused_secondary.get() != is_secondary;
        self.imp().last_focused_secondary.set(is_secondary);
        if changed && self.imp().split_view_enabled.get() && !self.imp().split_view_linked.get() {
            self.refresh_commentary_display();
            self.update_history_buttons_state();
            self.update_bookmark_buttons_state();
            self.update_font_buttons_sensitivity();
        } else if changed && self.imp().split_view_enabled.get() {
            self.update_font_buttons_sensitivity();
        }
    }

    pub fn step_focused_font_size(&self, delta: i32) {
        let imp = self.imp();
        if self.commentary_has_focus() {
            self.step_commentary_font_size(delta);
        } else if imp.split_view_enabled.get() && imp.last_focused_secondary.get() {
            self.step_secondary_font_size(delta);
        } else {
            self.step_font_size(delta);
        }
    }

    pub fn update_font_buttons_sensitivity(&self) {
        let imp = self.imp();
        let pri_cur = imp.current_font_size.get();
        imp.font_decrease_button.set_sensitive(pri_cur > 9);
        imp.font_increase_button.set_sensitive(pri_cur < 36);
        imp.primary_font_decrease_button.set_sensitive(pri_cur > 9);
        imp.primary_font_increase_button.set_sensitive(pri_cur < 36);
        if let Some(ref btn) = *imp.menu_font_decrease_button.borrow() {
            btn.set_sensitive(pri_cur > 9);
        }
        if let Some(ref btn) = *imp.menu_font_increase_button.borrow() {
            btn.set_sensitive(pri_cur < 36);
        }
        if let Some(ref lbl) = *imp.menu_font_size_label.borrow() {
            lbl.set_label(&format!("{}pt", pri_cur));
        }

        let sec_cur = imp.secondary_font_size.get();
        imp.secondary_font_decrease_button.set_sensitive(sec_cur > 9);
        imp.secondary_font_increase_button.set_sensitive(sec_cur < 36);

        let dock_cur = if imp.split_view_enabled.get() && imp.last_focused_secondary.get() {
            sec_cur
        } else {
            pri_cur
        };
        if let Some(ref btn) = *imp.dock_font_decrease_button.borrow() {
            btn.set_sensitive(dock_cur > 9);
        }
        if let Some(ref btn) = *imp.dock_font_increase_button.borrow() {
            btn.set_sensitive(dock_cur < 36);
        }
        if let Some(ref lbl) = *imp.dock_font_size_label.borrow() {
            lbl.set_label(&format!("{}pt", dock_cur));
        }

        let com_cur = imp.commentary_font_size.get();
        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            panel.set_font_buttons_sensitivity(com_cur > 9, com_cur < 36);
        }
    }

    pub fn open_search_dialog(&self) {
        let cur_trans = self.imp().active_bible.borrow().clone();
        if !crate::backend::bible_db::BibleDb::is_module_ready(&cur_trans) {
            self.show_toast(&tr_fmt("Indexing search database for {}…", &[&cur_trans]));
            return;
        }

        let dialog = SpathaSearchDialog::new(&cur_trans);
        let win = self.clone();
        dialog.connect_passage_selected(move |_, book, chapter, verse| {
            let vk = VerseKey::new(book, chapter, verse);
            win.set_active_passage(vk);
        });
        dialog.present(Some(self));
    }

    pub fn open_passage_picker(&self) {
        let imp = self.imp();
        if imp.split_view_enabled.get() && !imp.split_view_linked.get() {
            imp.primary_passage_button.popup();
        } else if imp.is_compact_layout.get() {
            imp.compact_pill_button.popup();
        } else {
            imp.passage_button.popup();
        }
    }

    fn sync_reduced_motion(&self) {
        let reduced = crate::ui::prefers_reduced_motion();
        let allow_gestures = !reduced;
        let imp = self.imp();
        for sv in [&*imp.split_view, &*imp.commentary_split_view] {
            sv.set_enable_show_gesture(allow_gestures);
            sv.set_enable_hide_gesture(allow_gestures);
        }
        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_reduced_motion(reduced);
        }
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_reduced_motion(reduced);
        }
    }

    fn setup_sidebar_reduced_motion(&self) {
        let imp = self.imp();
        install_reduced_motion_dimming_handler(&imp.split_view);
        install_reduced_motion_dimming_handler(&imp.commentary_split_view);
        self.sync_reduced_motion();

        if let Some(settings) = gtk::Settings::default() {
            if settings.find_property("gtk-interface-reduced-motion").is_some() {
                let win_weak = self.downgrade();
                let handler_id = settings.connect_notify_local(
                    Some("gtk-interface-reduced-motion"),
                    move |_, _| {
                        if let Some(win) = win_weak.upgrade() {
                            win.sync_reduced_motion();
                        }
                    },
                );
                let settings_destroy = settings.clone();
                let handler_cell = RefCell::new(Some(handler_id));
                self.connect_destroy(move |_| {
                    if let Some(id) = handler_cell.borrow_mut().take() {
                        settings_destroy.disconnect(id);
                    }
                });
                return;
            }
        }

        if let Some(a11y_settings) = crate::ui::a11y_interface_settings() {
            let win_weak = self.downgrade();
            let handler_id = a11y_settings.connect_changed(Some("reduced-motion"), move |_, _| {
                if let Some(win) = win_weak.upgrade() {
                    win.sync_reduced_motion();
                }
            });
            let handler_cell = RefCell::new(Some(handler_id));
            self.connect_destroy(move |_| {
                if let Some(id) = handler_cell.borrow_mut().take() {
                    a11y_settings.disconnect(id);
                }
            });
        }
    }

    pub fn toggle_sidebar(&self) {
        let imp = self.imp();
        let cur = imp.split_view.shows_sidebar();
        set_sidebar_shown(&imp.split_view, !cur);
    }

    pub fn toggle_commentary_sidebar(&self) {
        let imp = self.imp();
        let cur = imp.commentary_split_view.shows_sidebar();
        set_sidebar_shown(&imp.commentary_split_view, !cur);
    }

    fn setup_commentary_panel(&self) {
        let imp = self.imp();
        let panel = SpathaCommentaryPanel::new();

        let win_open = self.clone();
        panel.connect_open_commentary_downloads(move |_| {
            win_open.open_module_manager_tab(Some("commentaries_catalog"));
        });

        let win_sel = self.clone();
        panel.connect_commentary_selected(move |_, name| {
            win_sel.set_active_commentary(name);
        });

        let win_ref = self.clone();
        panel.connect_verse_reference_activated(move |_, book, chapter, verse| {
            win_ref.navigate_from_commentary_reference(book, chapter, verse);
        });

        let win_font = self.clone();
        panel.connect_font_size_step_requested(move |_, delta| {
            win_font.step_commentary_font_size(delta);
        });

        let win_com_font = self.clone();
        panel.connect_font_family_selected(move |_, family| {
            win_com_font.apply_commentary_font_family(family);
        });

        // Ctrl + scroll wheel over the commentary adjusts only the commentary text size
        let scroll_com = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll_com.set_propagation_phase(gtk::PropagationPhase::Capture);
        let com_accum = Rc::new(Cell::new(0.0f64));
        let win_com_scroll = self.clone();
        scroll_com.connect_scroll(move |controller, _dx, dy| {
            let state = controller.current_event_state();
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                let mut cur = com_accum.get();
                if (dy < 0.0 && cur > 0.0) || (dy > 0.0 && cur < 0.0) {
                    cur = 0.0;
                }
                cur += dy;
                while cur <= -1.0 {
                    win_com_scroll.step_commentary_font_size(1);
                    cur += 1.0;
                }
                while cur >= 1.0 {
                    win_com_scroll.step_commentary_font_size(-1);
                    cur -= 1.0;
                }
                com_accum.set(cur);
                glib::Propagation::Stop
            } else {
                com_accum.set(0.0);
                glib::Propagation::Proceed
            }
        });
        panel.add_controller(scroll_com);

        imp.commentary_sidebar_container.append(&panel);
        *imp.commentary_panel.borrow_mut() = Some(panel);
    }

    pub fn target_commentary_verse_key(&self) -> VerseKey {
        let imp = self.imp();
        if imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && imp.last_focused_secondary.get()
        {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        }
    }

    pub fn navigate_from_commentary_reference(&self, book: &str, chapter: u32, verse: u32) {
        let imp = self.imp();
        let vk = VerseKey::new(book, chapter, verse.max(1));
        let target_secondary = imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && imp.last_focused_secondary.get();

        if target_secondary {
            let cur = imp.secondary_verse.borrow().clone();
            if cur.book == vk.book && cur.chapter == vk.chapter {
                let label = vk.to_string();
                *imp.secondary_verse.borrow_mut() = vk.clone();
                set_passage_button_label(&imp.secondary_passage_button, &label);
                let _ = imp.settings.set_string("secondary-verse-key", &label);
                self.record_pane_history(true, &vk, NavigationKind::Jump);
                if self.is_history_persistence_enabled() {
                    imp.user_data.borrow().add_history(&vk);
                }
                if let Some(ref panel) = *imp.study_panel.borrow() {
                    panel.set_active_verse(&vk);
                }
                if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                    sec_reader.scroll_to_verse(vk.verse);
                }
                self.refresh_commentary_display();
                self.update_bookmark_buttons_state();
                self.mark_state_changed();
            } else {
                self.set_secondary_passage(vk.clone());
                if vk.verse == 1 {
                    if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                        sec_reader.highlight_verse(1);
                    }
                }
            }
        } else {
            let cur = imp.active_verse.borrow().clone();
            if cur.book == vk.book && cur.chapter == vk.chapter {
                let label = vk.to_string();
                *imp.active_verse.borrow_mut() = vk.clone();
                self.sync_unified_pill_label();
                set_passage_button_label(&imp.primary_passage_button, &label);
                let _ = imp.settings.set_string("active-verse-key", &label);
                self.record_pane_history(false, &vk, NavigationKind::Jump);
                if self.is_history_persistence_enabled() {
                    imp.user_data.borrow().add_history(&vk);
                }
                if let Some(ref panel) = *imp.study_panel.borrow() {
                    panel.set_active_verse(&vk);
                }
                if let Some(ref reader) = *imp.reader_view.borrow() {
                    reader.scroll_to_verse(vk.verse);
                }
                if imp.split_view_linked.get() {
                    *imp.secondary_verse.borrow_mut() = vk.clone();
                    set_passage_button_label(&imp.secondary_passage_button, &label);
                    let _ = imp.settings.set_string("secondary-verse-key", &label);
                    if imp.split_view_enabled.get() {
                        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                            sec_reader.scroll_to_verse(vk.verse);
                        }
                    }
                }
                self.refresh_commentary_display();
                self.update_bookmark_buttons_state();
                self.mark_state_changed();
            } else {
                self.set_active_passage(vk.clone());
                if vk.verse == 1 {
                    if let Some(ref reader) = *imp.reader_view.borrow() {
                        reader.highlight_verse(1);
                    }
                    if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                            sec_reader.highlight_verse(1);
                        }
                    }
                }
            }
        }

        if imp.commentary_split_view.is_collapsed() && imp.commentary_split_view.shows_sidebar() {
            imp.suppress_commentary_collapse_save.set(true);
            set_sidebar_shown(&imp.commentary_split_view, false);
            imp.suppress_commentary_collapse_save.set(false);
        }
    }

    pub fn set_active_commentary(&self, name: &str) {
        let imp = self.imp();
        if *imp.active_commentary.borrow() != name {
            *imp.active_commentary.borrow_mut() = name.to_string();
            let _ = imp.settings.set_string("active-commentary", name);
        }
        let commentaries = {
            let mgr = imp.sword_mgr.borrow();
            mgr.list_modules(Some(ModuleType::Commentary))
        };
        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            panel.set_installed_commentaries(&commentaries, Some(name));
        }
        *imp.last_commentary_chapter.borrow_mut() = None;
        self.refresh_commentary_display();
    }

    pub fn refresh_commentary_modules(&self, preferred: Option<&str>) {
        let imp = self.imp();
        let commentaries = {
            let mgr = imp.sword_mgr.borrow();
            mgr.list_modules(Some(ModuleType::Commentary))
        };

        let cur = imp.active_commentary.borrow().clone();
        let next_active = preferred
            .filter(|p| commentaries.iter().any(|m| m.name == *p))
            .map(str::to_string)
            .or_else(|| {
                if !cur.is_empty() && commentaries.iter().any(|m| m.name == cur) {
                    Some(cur)
                } else {
                    commentaries.first().map(|m| m.name.clone())
                }
            })
            .unwrap_or_default();

        *imp.active_commentary.borrow_mut() = next_active.clone();
        let _ = imp.settings.set_string("active-commentary", &next_active);

        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            let active_opt = if next_active.is_empty() {
                None
            } else {
                Some(next_active.as_str())
            };
            panel.set_installed_commentaries(&commentaries, active_opt);
        }
        *imp.last_commentary_chapter.borrow_mut() = None;
        self.refresh_commentary_display();
    }

    pub fn refresh_commentary_display(&self) {
        let imp = self.imp();
        let mod_name = imp.active_commentary.borrow().clone();
        let Some(ref panel) = *imp.commentary_panel.borrow() else {
            return;
        };

        if mod_name.is_empty() {
            *imp.last_commentary_chapter.borrow_mut() = None;
            panel.set_installed_commentaries(&[], None);
            return;
        }

        let vk = self.target_commentary_verse_key();
        let key_tuple = (vk.book.clone(), vk.chapter, mod_name.clone());
        if imp.last_commentary_chapter.borrow().as_ref() == Some(&key_tuple) {
            panel.scroll_to_verse(vk.verse);
            return;
        }

        let (data_paths, lang, is_locked) = {
            let mgr = imp.sword_mgr.borrow();
            (
                mgr.data_paths().to_vec(),
                mgr.module_language(&mod_name),
                mgr.is_module_locked(&mod_name),
            )
        };

        if is_locked {
            *imp.last_commentary_chapter.borrow_mut() = Some(key_tuple);
            panel.display_locked(&vk.book, vk.chapter, &mod_name, &lang);
            return;
        }

        if let Some(db) = CommentaryDb::for_module(&mod_name) {
            let entries = db.get_chapter_entries(&vk.book, vk.chapter);
            *imp.last_commentary_chapter.borrow_mut() = Some(key_tuple);
            panel.display_chapter(&vk.book, vk.chapter, &mod_name, &entries, &lang, vk.verse);
        } else {
            // Index SWORD commentary module on background thread if not yet cached in SQLite
            *imp.last_commentary_chapter.borrow_mut() = Some(key_tuple.clone());
            panel.display_chapter(&vk.book, vk.chapter, &mod_name, &[], &lang, vk.verse);

            let win_weak = self.downgrade();
            let mod_clone = mod_name;
            glib::spawn_future_local(async move {
                let m_for_bg = mod_clone.clone();
                let res = gio::spawn_blocking(move || {
                    CommentaryDb::for_module_or_index(&m_for_bg, &data_paths)
                })
                .await;
                if let Ok(Ok(_)) = res {
                    if let Some(win) = win_weak.upgrade() {
                        if *win.imp().active_commentary.borrow() == mod_clone {
                            *win.imp().last_commentary_chapter.borrow_mut() = None;
                            win.refresh_commentary_display();
                        }
                    }
                }
            });
        }
    }

    fn sync_commentary_after_verse_click(&self, is_secondary: bool, verse: u32) {
        let imp = self.imp();
        if imp.active_commentary.borrow().is_empty() {
            return;
        }
        let target_is_secondary = imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && imp.last_focused_secondary.get();
        if target_is_secondary != is_secondary && imp.split_view_enabled.get() && !imp.split_view_linked.get() {
            return;
        }

        let vk = self.target_commentary_verse_key();
        let mod_name = imp.active_commentary.borrow().clone();
        let matches_loaded = imp.last_commentary_chapter.borrow().as_ref()
            == Some(&(vk.book.clone(), vk.chapter, mod_name));
        if matches_loaded {
            if let Some(ref panel) = *imp.commentary_panel.borrow() {
                panel.scroll_to_verse(verse);
            }
        } else {
            self.refresh_commentary_display();
        }
    }

    pub fn toggle_study_panel(&self) {
        let imp = self.imp();
        if !imp.split_view.shows_sidebar() {
            set_sidebar_shown(&imp.split_view, true);
            imp.sidebar_stack.set_visible_child_name("notes");
        } else if imp.sidebar_stack.visible_child_name().as_deref() != Some("notes") {
            imp.sidebar_stack.set_visible_child_name("notes");
        } else {
            imp.sidebar_stack.set_visible_child_name("bookmarks");
        }
    }

    pub fn show_toast(&self, msg: &str) {
        let imp = self.imp();
        if let Some(old_toast) = imp.current_toast.borrow_mut().take() {
            old_toast.dismiss();
        }
        let toast = adw::Toast::new(msg);
        *imp.current_toast.borrow_mut() = Some(toast.clone());
        imp.toast_overlay.add_toast(toast);
    }

    pub fn open_module_manager(&self) {
        self.open_module_manager_tab(None);
    }

    pub fn create_module_manager_dialog(
        &self,
        initial_tab: Option<&str>,
    ) -> (
        SpathaModuleManager,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
    ) {
        let dialog = SpathaModuleManager::new(self.imp().sword_mgr.clone());
        if *self.imp().current_color_scheme.borrow() == ReaderColorScheme::Amoled {
            dialog.add_css_class("amoled-mode");
        }
        let (votd_row, history_row, red_letter_row, copy_poetry_row, desktop_accent_row) =
            self.populate_preferences_page(&dialog.preferences_page(), &dialog);

        let win = self.clone();
        dialog.connect_module_installed(move |_, mod_name| {
            let (is_commentary, is_locked) = win
                .imp()
                .sword_mgr
                .borrow()
                .get_module(mod_name)
                .map_or((false, false), |m| {
                    (m.module_type == ModuleType::Commentary, m.is_locked)
                });
            win.populate_library();
            if is_locked {
                win.show_toast(&tr_fmt(
                    "\"{}\" downloaded — enter unlock key to read",
                    &[mod_name],
                ));
                return;
            }
            if is_commentary {
                win.refresh_commentary_modules(Some(mod_name));
            } else {
                win.check_search_button_sensitivity();
                win.update_passage_picker_books();
                if win.imp().active_bible.borrow().eq_ignore_ascii_case(mod_name) {
                    win.refresh_passage_display();
                }
                if win.imp().split_view_enabled.get()
                    && win.imp().secondary_bible.borrow().eq_ignore_ascii_case(mod_name)
                {
                    win.refresh_secondary_passage_display();
                }
            }
            win.show_toast(&tr_fmt("\"{}\" installed and ready to read", &[mod_name]));
        });
        let win_un = self.clone();
        dialog.connect_module_uninstalled(move |_, mod_name| {
            let fallback_name = {
                let mgr = win_un.imp().sword_mgr.borrow();
                let bibles = mgr.list_modules(Some(ModuleType::Bible));
                bibles
                    .iter()
                    .find(|b| !b.is_locked)
                    .or_else(|| bibles.first())
                    .map(|b| b.name.clone())
                    .unwrap_or_else(|| "KJV".to_string())
            };

            let current_pri = win_un.imp().active_bible.borrow().clone();
            let current_sec = win_un.imp().secondary_bible.borrow().clone();
            let current_com = win_un.imp().active_commentary.borrow().clone();

            if current_sec == mod_name {
                win_un.set_secondary_bible(&fallback_name);
            }
            if current_pri == mod_name {
                win_un.set_active_bible(&fallback_name);
                win_un.show_toast(&tr_fmt(
                    "\"{}\" uninstalled. Switched to {}",
                    &[mod_name, &fallback_name],
                ));
                return;
            }
            if current_com == mod_name {
                *win_un.imp().active_commentary.borrow_mut() = String::new();
            }

            win_un.populate_library();
            win_un.show_toast(&tr_fmt("\"{}\" uninstalled", &[mod_name]));
        });

        if let Some(tab) = initial_tab {
            dialog.show_tab(tab);
        }

        (
            dialog,
            votd_row,
            history_row,
            red_letter_row,
            copy_poetry_row,
            desktop_accent_row,
        )
    }

    pub fn open_module_manager_tab(&self, initial_tab: Option<&str>) {
        let (dialog, ..) = self.create_module_manager_dialog(initial_tab);
        dialog.present(Some(self));
    }

    pub fn maybe_show_startup_verse_of_the_day(&self) {
        let imp = self.imp();
        if imp.has_shown_startup_votd.get() {
            return;
        }
        imp.has_shown_startup_votd.set(true);

        if !imp.settings.boolean("show-verse-of-the-day-on-startup") {
            return;
        }

        let win_weak = self.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(win) = win_weak.upgrade() {
                if win.is_visible() && win.imp().settings.boolean("show-verse-of-the-day-on-startup")
                {
                    win.show_verse_of_the_day();
                }
            }
        });
    }

    pub fn show_verse_of_the_day(&self) -> SpathaVerseOfTheDayDialog {
        self.show_verse_of_the_day_for_date(crate::backend::verse_of_the_day::SimpleDate::today_local())
    }

    pub fn show_verse_of_the_day_for_date(
        &self,
        date: crate::backend::verse_of_the_day::SimpleDate,
    ) -> SpathaVerseOfTheDayDialog {
        let imp = self.imp();
        let active_bible = imp.active_bible.borrow().clone();
        let secondary_bible = imp.secondary_bible.borrow().clone();
        let secondary_opt = if !secondary_bible.is_empty() && secondary_bible != active_bible {
            Some(secondary_bible)
        } else {
            None
        };
        let color_scheme = *imp.current_color_scheme.borrow();
        let font_family = imp.current_font_family.borrow().clone();

        // Reuse and refresh if already open so we never stack duplicate dialogs
        if let Some(existing) = imp.votd_dialog.borrow().as_ref().and_then(|w| w.upgrade()) {
            if existing.is_mapped() {
                existing.set_color_scheme(color_scheme);
                existing.set_font_family(&font_family);
                existing.load_for_date(date, &active_bible);
                return existing;
            }
        }

        let dialog = SpathaVerseOfTheDayDialog::new_for_date(
            imp.sword_mgr.clone(),
            date,
            &active_bible,
            secondary_opt.as_deref(),
            color_scheme,
            &font_family,
        );

        let win = self.clone();
        dialog.connect_open_in_reader(move |_, book, chapter, verse, translation| {
            let should_switch = {
                let imp = win.imp();
                let current = imp.active_bible.borrow().clone();
                let is_installed = imp.sword_mgr.borrow().is_installed(translation);
                is_installed && !current.eq_ignore_ascii_case(translation)
            };
            if should_switch {
                win.set_active_bible(translation);
            }
            win.set_last_focused_secondary(false);
            win.set_active_passage(VerseKey::new(book, chapter, verse));
            win.present();
        });

        *imp.votd_dialog.borrow_mut() = Some(dialog.downgrade());
        dialog.present(Some(self));
        dialog
    }

    fn populate_preferences_page(
        &self,
        page: &adw::PreferencesPage,
        owner_dialog: &SpathaModuleManager,
    ) -> (
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
    ) {
        let imp = self.imp();

        let win = self.downgrade();
        let language_group = adw::PreferencesGroup::new();
        language_group.add(&crate::ui::language_row::build_language_row(
            &imp.settings,
            move || {
                let Some(win) = win.upgrade() else { return };
                win.save_app_state();
                if let Some(app) = win.application().and_downcast::<crate::application::SpathaApplication>() {
                    app.restart();
                }
            },
        ));
        page.add(&language_group);

        let startup_group = adw::PreferencesGroup::builder()
            .title(tr("Startup"))
            .build();

        let votd_row = adw::SwitchRow::builder()
            .title(tr("Show Verse of the Day on startup"))
            .subtitle(tr(
                "Display the daily verse dialog automatically when the application launches.",
            ))
            .build();

        imp.settings
            .bind("show-verse-of-the-day-on-startup", &votd_row, "active")
            .flags(gio::SettingsBindFlags::DEFAULT)
            .build();

        startup_group.add(&votd_row);
        page.add(&startup_group);

        let accent_group = adw::PreferencesGroup::builder()
            .title(tr("Accent Color"))
            .build();

        let current_accent = AccentChoice::from_str(&imp.settings.string("accent-color"));
        let accent_flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .max_children_per_line(if owner_dialog.is_narrow() { 5 } else { 9 })
            .min_children_per_line(5)
            .column_spacing(4)
            .row_spacing(6)
            .valign(gtk::Align::Center)
            .build();
        accent_flow.add_css_class("accent-color-flowbox");

        // "Follow Desktop" sits outside the flow so the divider keeps it apart
        // from the fixed colors even when those wrap onto a second line.
        let accent_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .margin_top(14)
            .margin_bottom(14)
            .margin_start(12)
            .margin_end(12)
            .build();

        let accent_flow_weak = accent_flow.downgrade();
        owner_dialog.connect_narrow_changed(move |_, narrow| {
            if let Some(flow) = accent_flow_weak.upgrade() {
                flow.set_max_children_per_line(if narrow { 5 } else { 9 });
            }
        });

        let mut first_swatch_btn: Option<gtk::ToggleButton> = None;
        let mut swatch_btns: Vec<(AccentChoice, glib::WeakRef<gtk::ToggleButton>)> = Vec::new();
        for &choice in ALL_ACCENT_CHOICES {
            let label = tr(choice.display_name());
            let btn = gtk::ToggleButton::builder()
                .tooltip_text(&label)
                .build();
            btn.update_property(&[gtk::accessible::Property::Label(&label)]);
            btn.add_css_class("accent-swatch-btn");
            btn.add_css_class(choice.css_class());

            if let Some(ref group_head) = first_swatch_btn {
                btn.set_group(Some(group_head));
            } else {
                first_swatch_btn = Some(btn.clone());
            }

            let dot = gtk::Box::builder()
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();
            dot.add_css_class("accent-swatch-dot");

            if choice == AccentChoice::System {
                let icon = gtk::Image::builder()
                    .icon_name("computer-symbolic")
                    .pixel_size(14)
                    .halign(gtk::Align::Center)
                    .valign(gtk::Align::Center)
                    .hexpand(true)
                    .vexpand(true)
                    .can_target(false)
                    .build();
                icon.add_css_class("accent-swatch-system-icon");
                dot.append(&icon);
            }

            btn.set_child(Some(&dot));
            btn.set_active(choice == current_accent);

            let settings_toggle = imp.settings.clone();
            btn.connect_toggled(move |b| {
                if b.is_active() && settings_toggle.string("accent-color").as_str() != choice.as_str() {
                    let _ = settings_toggle.set_string("accent-color", choice.as_str());
                }
            });

            if choice == AccentChoice::System {
                btn.set_valign(gtk::Align::Center);
                accent_box.append(&btn);
                accent_box.append(
                    &gtk::Separator::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .margin_top(4)
                        .margin_bottom(4)
                        .build(),
                );
            } else {
                accent_flow.insert(&btn, -1);
                if let Some(flow_child) = btn
                    .parent()
                    .and_then(|p| p.downcast::<gtk::FlowBoxChild>().ok())
                {
                    flow_child.set_focusable(false);
                }
            }
            swatch_btns.push((choice, btn.downgrade()));
        }

        accent_box.append(&accent_flow);

        let accent_picker_row = adw::PreferencesRow::builder()
            .activatable(false)
            .focusable(false)
            .child(&accent_box)
            .build();
        accent_group.add(&accent_picker_row);

        let accent_sync_handler: Rc<RefCell<Option<glib::SignalHandlerId>>> =
            Rc::new(RefCell::new(None));
        let handler_id = imp.settings.connect_changed(Some("accent-color"), move |settings, _| {
            let active_choice = AccentChoice::from_str(&settings.string("accent-color"));
            for (choice, weak_btn) in &swatch_btns {
                if let Some(btn) = weak_btn.upgrade() {
                    let should_be_active = *choice == active_choice;
                    if btn.is_active() != should_be_active {
                        btn.set_active(should_be_active);
                    }
                }
            }
        });
        *accent_sync_handler.borrow_mut() = Some(handler_id);

        let settings_for_destroy = imp.settings.clone();
        let handler_for_destroy = accent_sync_handler.clone();
        owner_dialog.connect_destroy(move |_| {
            if let Some(id) = handler_for_destroy.borrow_mut().take() {
                settings_for_destroy.disconnect(id);
            }
        });

        let desktop_accent_row = adw::SwitchRow::builder()
            .title(tr("Use in reader and commentary"))
            .subtitle(tr(
                "Apply the accent color to verse highlights, chapter navigation buttons, and commentary text.",
            ))
            .build();

        imp.settings
            .bind("use-desktop-accent-color", &desktop_accent_row, "active")
            .flags(gio::SettingsBindFlags::DEFAULT)
            .build();

        accent_group.add(&desktop_accent_row);
        page.add(&accent_group);

        let reading_group = adw::PreferencesGroup::builder()
            .title(tr("Reading"))
            .build();

        let red_letter_row = adw::SwitchRow::builder()
            .title(tr("Words of Christ in red"))
            .subtitle(tr(
                "Highlight the words of Jesus in red when supported by the translation.",
            ))
            .build();

        imp.settings
            .bind("show-red-letter-words", &red_letter_row, "active")
            .flags(gio::SettingsBindFlags::DEFAULT)
            .build();

        reading_group.add(&red_letter_row);

        let copy_poetry_row = adw::SwitchRow::builder()
            .title(tr("Keep poetry formatting when copying"))
            .subtitle(tr(
                "Copy poetic passages with their line breaks, indentation and stanza breaks.",
            ))
            .build();

        imp.settings
            .bind("copy-poetry-formatting", &copy_poetry_row, "active")
            .flags(gio::SettingsBindFlags::DEFAULT)
            .build();

        reading_group.add(&copy_poetry_row);
        page.add(&reading_group);

        let nav_group = adw::PreferencesGroup::builder()
            .title(tr("Navigation"))
            .build();

        let history_row = adw::SwitchRow::builder()
            .title(tr("Remember navigation history"))
            .subtitle(tr(
                "Keep Back and Forward passage history across application restarts.",
            ))
            .build();

        imp.settings
            .bind("persist-navigation-history", &history_row, "active")
            .flags(gio::SettingsBindFlags::DEFAULT)
            .build();

        nav_group.add(&history_row);

        let swipe_row = adw::ActionRow::builder()
            .title(tr("Two-finger swipe"))
            .subtitle(tr(
                "Swipe left or right to go through your history or to change chapters.",
            ))
            .build();

        let history_btn = gtk::ToggleButton::builder().label(tr("History")).build();
        let chapters_btn = gtk::ToggleButton::builder().label(tr("Chapters")).build();
        // Grouped toggle buttons behave like radio buttons: exactly one is pressed.
        chapters_btn.set_group(Some(&history_btn));
        let swipe_choices = [("history", history_btn.clone()), ("chapters", chapters_btn.clone())];

        let current_swipe = imp.settings.string("swipe-gesture");
        let swipe_choice_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .valign(gtk::Align::Center)
            .css_classes(["linked"])
            .build();
        for (value, btn) in &swipe_choices {
            btn.set_active(current_swipe.as_str() == *value);
            let settings_toggle = imp.settings.clone();
            let value = *value;
            btn.connect_toggled(move |b| {
                if b.is_active() && settings_toggle.string("swipe-gesture").as_str() != value {
                    let _ = settings_toggle.set_string("swipe-gesture", value);
                }
            });
            swipe_choice_box.append(btn);
        }

        // Keep the buttons in sync if the setting changes elsewhere while the dialog is open.
        let weak_choices: Vec<(&'static str, glib::WeakRef<gtk::ToggleButton>)> = swipe_choices
            .iter()
            .map(|(v, b)| (*v, b.downgrade()))
            .collect();
        let swipe_handler = imp.settings.connect_changed(Some("swipe-gesture"), move |settings, _| {
            let active = settings.string("swipe-gesture");
            for (value, weak_btn) in &weak_choices {
                if let Some(btn) = weak_btn.upgrade() {
                    if active.as_str() == *value && !btn.is_active() {
                        btn.set_active(true);
                    }
                }
            }
        });
        let swipe_handler = Rc::new(RefCell::new(Some(swipe_handler)));
        let settings_for_swipe_destroy = imp.settings.clone();
        owner_dialog.connect_destroy(move |_| {
            if let Some(id) = swipe_handler.borrow_mut().take() {
                settings_for_swipe_destroy.disconnect(id);
            }
        });
        swipe_row.add_suffix(&swipe_choice_box);

        nav_group.add(&swipe_row);
        page.add(&nav_group);

        page.add(&self.build_privacy_group(owner_dialog));
        page.add(&self.build_backup_group());

        (
            votd_row,
            history_row,
            red_letter_row,
            copy_poetry_row,
            desktop_accent_row,
        )
    }

    pub fn create_preferences_dialog_all_rows(
        &self,
    ) -> (
        SpathaModuleManager,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
        adw::SwitchRow,
    ) {
        self.create_module_manager_dialog(Some("preferences"))
    }

    pub fn create_preferences_dialog_rows(
        &self,
    ) -> (SpathaModuleManager, adw::SwitchRow, adw::SwitchRow) {
        let (dialog, votd_row, history_row, _, _, _) = self.create_preferences_dialog_all_rows();
        (dialog, votd_row, history_row)
    }

    pub fn create_preferences_dialog(&self) -> (SpathaModuleManager, adw::SwitchRow) {
        let (dialog, votd_row, _) = self.create_preferences_dialog_rows();
        (dialog, votd_row)
    }

    pub fn open_preferences_dialog(&self) {
        self.open_module_manager_tab(Some("preferences"));
    }

    fn build_privacy_group(&self, owner_dialog: &impl IsA<gtk::Widget>) -> adw::PreferencesGroup {
        let imp = self.imp();
        let group = adw::PreferencesGroup::builder()
            .title(tr("Network Safety"))
            .build();

        let warning_row = adw::ActionRow::builder()
            .title(tr("Network safety warning"))
            .build();

        let show_again_btn = gtk::Button::builder()
            .label(tr("Show Again"))
            .valign(gtk::Align::Center)
            .build();

        let update_row = |row: &adw::ActionRow, btn: &gtk::Button, approved: bool| {
            if approved {
                row.set_subtitle(&tr(
                    "Warning dismissed. Online repository access is currently allowed.",
                ));
                btn.set_sensitive(true);
            } else {
                row.set_subtitle(&tr(
                    "Warning active. Repositories are hidden and network connections are blocked until approved.",
                ));
                btn.set_sensitive(false);
            }
        };

        update_row(
            &warning_row,
            &show_again_btn,
            imp.settings.boolean("network-access-approved"),
        );

        let settings_click = imp.settings.clone();
        show_again_btn.connect_clicked(move |_| {
            let _ = settings_click.set_boolean("network-access-approved", false);
        });

        let row_weak = warning_row.downgrade();
        let btn_weak = show_again_btn.downgrade();
        let handler_id =
            imp.settings
                .connect_changed(Some("network-access-approved"), move |settings, _| {
                    let (Some(row), Some(btn)) = (row_weak.upgrade(), btn_weak.upgrade()) else {
                        return;
                    };
                    update_row(&row, &btn, settings.boolean("network-access-approved"));
                });
        let handler_id = Rc::new(RefCell::new(Some(handler_id)));
        let settings_for_destroy = imp.settings.clone();
        owner_dialog.connect_destroy(move |_| {
            if let Some(id) = handler_id.borrow_mut().take() {
                settings_for_destroy.disconnect(id);
            }
        });

        warning_row.add_suffix(&show_again_btn);
        group.add(&warning_row);
        group
    }

    fn build_backup_group(&self) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(tr("Backup"))
            .description(tr(
                "Save your bookmarks and study notes to a file, or bring them in from one.",
            ))
            .build();

        let export_row = adw::ActionRow::builder()
            .title(tr("Export Bookmarks & Notes…"))
            .use_markup(false)
            .subtitle(tr("Save all bookmarks and study notes to a single file."))
            .activatable(true)
            .build();
        export_row.add_suffix(&gtk::Image::from_icon_name("document-save-symbolic"));

        let import_row = adw::ActionRow::builder()
            .title(tr("Import Bookmarks & Notes…"))
            .use_markup(false)
            .subtitle(tr("Add bookmarks and study notes from a backup file."))
            .activatable(true)
            .build();
        import_row.add_suffix(&gtk::Image::from_icon_name("document-open-symbolic"));

        // Close Preferences before opening the file chooser so the result toast is visible.
        fn close_parent_dialog(row: &adw::ActionRow) {
            if let Some(dialog) = row
                .ancestor(adw::Dialog::static_type())
                .and_then(|w| w.downcast::<adw::Dialog>().ok())
            {
                dialog.close();
            }
        }

        let win_weak = self.downgrade();
        export_row.connect_activated(move |row| {
            close_parent_dialog(row);
            if let Some(win) = win_weak.upgrade() {
                win.open_export_backup_dialog();
            }
        });

        let win_weak = self.downgrade();
        import_row.connect_activated(move |row| {
            close_parent_dialog(row);
            if let Some(win) = win_weak.upgrade() {
                win.open_import_backup_dialog();
            }
        });

        group.add(&export_row);
        group.add(&import_row);
        group
    }

    fn backup_file_filters() -> (gtk::FileFilter, gio::ListStore) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&tr("Spatha Backup")));
        filter.add_pattern("*.json");
        filter.add_mime_type("application/json");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        (filter, filters)
    }

    pub fn open_export_backup_dialog(&self) {
        let (filter, filters) = Self::backup_file_filters();
        let initial_name = glib::DateTime::now_local()
            .map(|d| crate::backend::backup::default_backup_filename(&d))
            .unwrap_or_else(|_| "spatha-backup.json".to_string());
        let dialog = gtk::FileDialog::builder()
            .title(tr("Export Bookmarks & Notes"))
            .modal(true)
            .initial_name(initial_name)
            .filters(&filters)
            .default_filter(&filter)
            .build();

        let win = self.clone();
        dialog.save(Some(self), None::<&gio::Cancellable>, move |result| {
            // An error here means the user dismissed the chooser
            let Ok(file) = result else { return };
            match win.export_backup_to_file(&file) {
                Ok((bookmarks, notes)) => win.show_toast(&tr_fmt(
                    "Exported {} bookmarks and {} notes",
                    &[&bookmarks.to_string(), &notes.to_string()],
                )),
                Err(e) => {
                    tracing::error!("Backup export failed: {}", e);
                    win.show_toast(&e.user_message());
                }
            }
        });
    }

    pub fn open_import_backup_dialog(&self) {
        let (filter, filters) = Self::backup_file_filters();
        let dialog = gtk::FileDialog::builder()
            .title(tr("Import Bookmarks & Notes"))
            .modal(true)
            .filters(&filters)
            .default_filter(&filter)
            .build();

        let win = self.clone();
        dialog.open(Some(self), None::<&gio::Cancellable>, move |result| {
            let Ok(file) = result else { return };
            match win.read_backup_file(&file) {
                Ok(backup) => win.confirm_and_import_backup(backup),
                Err(e) => {
                    tracing::error!("Backup import failed: {}", e);
                    win.show_toast(&e.user_message());
                }
            }
        });
    }

    /// Imports `backup`, asking once whether to replace existing items when any would change.
    fn confirm_and_import_backup(&self, backup: BackupFile) {
        let imp = self.imp();
        // Save the open note first so it is counted when looking for conflicts.
        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.save_current_note();
        }
        let preview = imp.user_data.borrow().preview_import(&backup);
        if preview.conflicts == 0 {
            self.finish_backup_import(&backup, false);
            return;
        }

        let alert = adw::AlertDialog::new(
            Some(&tr("Replace Existing Items?")),
            Some(&tr_fmt(
                "{} imported items would replace your bookmarks or notes on the same verses. Everything else will be added.",
                &[&preview.conflicts.to_string()],
            )),
        );
        alert.add_responses(&[
            ("cancel", &tr("Cancel")),
            ("keep", &tr("Keep Mine")),
            ("replace", &tr("Replace Mine")),
        ]);
        alert.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("keep"));
        alert.set_close_response("cancel");

        let win = self.clone();
        alert.connect_response(None, move |_, response| match response {
            "keep" => win.finish_backup_import(&backup, false),
            "replace" => win.finish_backup_import(&backup, true),
            _ => {}
        });
        alert.present(Some(self));
    }

    fn finish_backup_import(&self, backup: &BackupFile, replace_existing: bool) {
        match self.apply_backup_import(backup, replace_existing) {
            Ok(summary) if summary.bookmarks + summary.notes == 0 => {
                self.show_toast(&tr("Nothing new to import"))
            }
            Ok(summary) => self.show_toast(&tr_fmt(
                "Imported {} bookmarks and {} notes",
                &[&summary.bookmarks.to_string(), &summary.notes.to_string()],
            )),
            Err(e) => {
                tracing::error!("Backup import failed: {}", e);
                self.show_toast(&e.user_message());
            }
        }
    }

    pub fn set_bookmark_for_verse(&self, vk: &VerseKey, color: Option<&str>) {
        let imp = self.imp();
        let title = vk.to_string();
        let existing = imp.user_data.borrow().get_bookmark_for_verse(vk);

        match color {
            Some(raw_color) => {
                let color_id = normalize_bookmark_color(raw_color);
                let color_name = BOOKMARK_COLORS
                    .iter()
                    .find(|(id, _)| *id == color_id)
                    .map(|(_, name)| *name)
                    .unwrap_or("Yellow");

                if let Some(bm) = existing {
                    imp.user_data.borrow().update_bookmark_color(bm.id, color_id);
                } else {
                    imp.user_data
                        .borrow()
                        .add_bookmark_with_color(&title, vk, color_id);
                }
                self.populate_bookmarks();
                self.update_verse_bookmark_indicator(vk, Some(color_id));
                self.update_bookmark_buttons_state();
                self.mark_current_history_interacted_for_verse(vk);
                self.show_toast(&tr_fmt("Bookmarked {} ({})", &[&vk.display_label(), &tr(color_name)]));
                info!("Bookmarked {} ({})", title, color_id);
            }
            None => {
                if let Some(bm) = existing {
                    imp.user_data.borrow().delete_bookmark(bm.id);
                    self.populate_bookmarks();
                    self.update_verse_bookmark_indicator(vk, None);
                    self.update_bookmark_buttons_state();
                    self.mark_current_history_interacted_for_verse(vk);
                    self.show_toast(&tr_fmt("Removed bookmark for {}", &[&vk.display_label()]));
                    info!("Removed bookmark for {}", title);
                }
            }
        }
    }

    pub fn bookmark_passage_for_pane(&self, is_secondary: bool) {
        let imp = self.imp();
        let vk = if is_secondary {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        };

        let current_color = imp
            .user_data
            .borrow()
            .get_bookmark_for_verse(&vk)
            .map(|b| b.color);
        let next_color = next_bookmark_color(current_color.as_deref());
        self.set_bookmark_for_verse(&vk, next_color);
    }

    pub fn bookmark_current_passage(&self) {
        let imp = self.imp();
        let is_secondary = imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && imp.last_focused_secondary.get();
        self.bookmark_passage_for_pane(is_secondary);
    }

    fn apply_bookmark_button_style(
        button: &gtk::Button,
        vk: &VerseKey,
        color: Option<&str>,
        default_tooltip_key: &str,
    ) {
        button.remove_css_class("bookmark-btn-active");
        for &(color_id, _) in BOOKMARK_COLORS {
            button.remove_css_class(&format!("bookmark-btn-{}", color_id));
        }

        if let Some(raw_color) = color {
            let color_id = normalize_bookmark_color(raw_color);
            let color_name = BOOKMARK_COLORS
                .iter()
                .find(|(id, _)| *id == color_id)
                .map(|(_, name)| *name)
                .unwrap_or("Yellow");
            if button.icon_name().as_deref() != Some("user-bookmarks-symbolic") {
                button.set_icon_name("user-bookmarks-symbolic");
            }
            button.add_css_class("bookmark-btn-active");
            button.add_css_class(&format!("bookmark-btn-{}", color_id));
            button.set_tooltip_text(Some(&tr_fmt(
                "Bookmarked {} ({})",
                &[&vk.display_label(), &tr(color_name)],
            )));
        } else {
            if button.icon_name().as_deref() != Some("bookmark-new-symbolic") {
                button.set_icon_name("bookmark-new-symbolic");
            }
            button.set_tooltip_text(Some(&tr(default_tooltip_key)));
        }
    }

    pub fn update_bookmark_buttons_state(&self) {
        let imp = self.imp();
        let pri_vk = imp.active_verse.borrow().clone();
        let sec_vk = imp.secondary_verse.borrow().clone();

        let (pri_color, sec_color) = {
            let ud = imp.user_data.borrow();
            let p_col = ud.get_bookmark_for_verse(&pri_vk).map(|b| b.color);
            let s_col = if sec_vk == pri_vk {
                p_col.clone()
            } else {
                ud.get_bookmark_for_verse(&sec_vk).map(|b| b.color)
            };
            (p_col, s_col)
        };

        let focus_secondary = imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && imp.last_focused_secondary.get();
        let (dock_vk, dock_color) = if focus_secondary {
            (&sec_vk, sec_color.as_deref())
        } else {
            (&pri_vk, pri_color.as_deref())
        };

        Self::apply_bookmark_button_style(
            &imp.bookmark_button,
            &pri_vk,
            pri_color.as_deref(),
            "Bookmark Current Passage (Ctrl+D)",
        );
        Self::apply_bookmark_button_style(
            &imp.dock_bookmark_button,
            dock_vk,
            dock_color,
            "Bookmark Current Passage (Ctrl+D)",
        );
        Self::apply_bookmark_button_style(
            &imp.primary_bookmark_button,
            &pri_vk,
            pri_color.as_deref(),
            "Bookmark Left Pane Passage",
        );
        Self::apply_bookmark_button_style(
            &imp.secondary_bookmark_button,
            &sec_vk,
            sec_color.as_deref(),
            "Bookmark Right Pane Passage",
        );
    }

    pub fn build_bookmark_options_popover(
        &self,
        parent: &gtk::Widget,
        is_secondary: bool,
    ) -> gtk::Popover {
        let mut child_opt = parent.first_child();
        while let Some(child) = child_opt {
            let next = child.next_sibling();
            if let Ok(existing_pop) = child.downcast::<gtk::Popover>() {
                if existing_pop.is_visible() {
                    existing_pop.popdown();
                }
                if existing_pop.parent().is_some() {
                    existing_pop.unparent();
                }
            }
            child_opt = next;
        }

        let imp = self.imp();
        let vk = if is_secondary {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        };
        let existing_bookmark = imp.user_data.borrow().get_bookmark_for_verse(&vk);
        let current_color = existing_bookmark
            .as_ref()
            .map(|b| normalize_bookmark_color(&b.color));

        let popover = gtk::Popover::new();
        popover.set_parent(parent);
        let pop_pos = if parent == imp.dock_bookmark_button.upcast_ref::<gtk::Widget>() {
            gtk::PositionType::Top
        } else {
            gtk::PositionType::Bottom
        };
        popover.set_position(pop_pos);
        popover.set_has_arrow(true);
        popover.connect_closed(|p| {
            if p.parent().is_some() {
                p.unparent();
            }
        });

        let options_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        for &(color_id, color_name) in BOOKMARK_COLORS {
            let color_btn = gtk::Button::builder().has_frame(false).build();
            let color_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .build();
            let swatch = gtk::Box::builder().valign(gtk::Align::Center).build();
            swatch.add_css_class("bookmark-color-swatch");
            swatch.add_css_class(&format!("swatch-{}", color_id));

            let lbl = gtk::Label::new(Some(&tr(color_name)));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);

            color_row.append(&swatch);
            color_row.append(&lbl);

            if current_color == Some(color_id) {
                let check = gtk::Image::from_icon_name("object-select-symbolic");
                color_row.append(&check);
            }

            color_btn.set_child(Some(&color_row));

            let win_color = self.clone();
            let popover_color = popover.clone();
            let vk_color = vk.clone();
            color_btn.connect_clicked(move |_| {
                popover_color.popdown();
                win_color.set_bookmark_for_verse(&vk_color, Some(color_id));
            });
            options_box.append(&color_btn);
        }

        options_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let rm_btn = gtk::Button::builder()
            .has_frame(false)
            .sensitive(existing_bookmark.is_some())
            .build();
        let rm_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let rm_icon = gtk::Image::from_icon_name("user-trash-symbolic");
        let rm_label = gtk::Label::new(Some(&tr("Remove Bookmark")));
        rm_label.set_xalign(0.0);
        rm_label.set_hexpand(true);
        rm_box.append(&rm_icon);
        rm_box.append(&rm_label);
        rm_btn.set_child(Some(&rm_box));

        let win_rm = self.clone();
        let popover_rm = popover.clone();
        let vk_rm = vk.clone();
        rm_btn.connect_clicked(move |_| {
            popover_rm.popdown();
            win_rm.set_bookmark_for_verse(&vk_rm, None);
        });
        options_box.append(&rm_btn);

        popover.set_child(Some(&options_box));
        popover
    }

    pub fn show_bookmark_options_popover(&self, parent: &gtk::Widget, is_secondary: bool) {
        let popover = self.build_bookmark_options_popover(parent, is_secondary);
        popover.popup();
    }

    fn attach_bookmark_button_context_menu(&self, button: &gtk::Button, is_secondary: bool) {
        let right_click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_rc = self.clone();
        let btn_rc = button.clone();
        right_click.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if win_rc.imp().split_view_enabled.get() && !win_rc.imp().split_view_linked.get() {
                win_rc.set_last_focused_secondary(is_secondary);
            }
            win_rc.show_bookmark_options_popover(btn_rc.upcast_ref::<gtk::Widget>(), is_secondary);
        });
        button.add_controller(right_click);
    }

    fn build_font_picker_list(&self, is_primary_menu: bool, popover: &gtk::Popover) -> gtk::Box {
        let imp = self.imp();
        let current = imp.current_font_family.borrow().clone();
        let win = self.clone();
        let (list, items) = crate::ui::build_font_picker_list(&current, popover, move |key| {
            win.apply_font_family(key);
        });

        if is_primary_menu {
            *imp.menu_font_picker_items.borrow_mut() = items;
        } else {
            *imp.header_font_picker_items.borrow_mut() = items;
        }

        list
    }

    fn update_font_picker_ui(&self) {
        let imp = self.imp();
        let current = imp.current_font_family.borrow().clone();
        for (key, check) in imp.header_font_picker_items.borrow().iter() {
            check.set_opacity(if current == *key { 1.0 } else { 0.0 });
        }
        for (key, check) in imp.dock_font_picker_items.borrow().iter() {
            check.set_opacity(if current == *key { 1.0 } else { 0.0 });
        }
        for (key, check) in imp.menu_font_picker_items.borrow().iter() {
            check.set_opacity(if current == *key { 1.0 } else { 0.0 });
        }
    }

    fn setup_primary_menu(&self) {
        let imp = self.imp();

        // Wide headerbar font dropdown popover (original layout)
        let header_font_popover = gtk::Popover::new();
        let header_font_list = self.build_font_picker_list(false, &header_font_popover);
        header_font_popover.set_child(Some(&header_font_list));
        imp.header_font_button.set_popover(Some(&header_font_popover));
        imp.header_font_button
            .update_property(&[gtk::accessible::Property::Label(&tr("Font"))]);

        // Compact floating dock typography popover (size stepper + font picker)
        let dock_font_popover = gtk::Popover::new();
        dock_font_popover.set_position(gtk::PositionType::Top);

        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        let size_row = self.build_dock_font_size_selector();
        outer.append(&size_row);
        outer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let current = imp.current_font_family.borrow().clone();
        let win = self.clone();
        let (dock_font_list, dock_items) =
            crate::ui::build_font_picker_list(&current, &dock_font_popover, move |key| {
                win.apply_font_family(key);
            });
        *imp.dock_font_picker_items.borrow_mut() = dock_items;
        outer.append(&dock_font_list);

        dock_font_popover.set_child(Some(&outer));
        imp.dock_font_button.set_popover(Some(&dock_font_popover));
        imp.dock_font_button
            .update_property(&[gtk::accessible::Property::Label(&tr("Typography & Font"))]);

        imp.primary_menu_font_mode.set(PrimaryMenuFontMode::None);
        self.rebuild_primary_menu(PrimaryMenuFontMode::None);
    }

    fn set_primary_menu_font_mode(&self, mode: PrimaryMenuFontMode) {
        let imp = self.imp();
        if imp.primary_menu_font_mode.get() == mode {
            return;
        }
        imp.primary_menu_font_mode.set(mode);
        self.rebuild_primary_menu(mode);
    }

    pub fn primary_menu_font_mode(&self) -> PrimaryMenuFontMode {
        self.imp().primary_menu_font_mode.get()
    }

    fn setup_responsive_breakpoints(&self) {
        let imp = self.imp();

        // Libadwaita picks the LAST matching breakpoint, so add broader (720sp) before narrower (580sp).
        // Header/dock visibility and reader_paned orientation are NOT driven by breakpoint setters
        // to avoid races with imperative single/split updates; apply_responsive_chrome() and
        // update_reader_paned_orientation() own those centrally.
        let compact_cond = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            720.0,
            adw::LengthUnit::Sp,
        );
        let bp_compact = adw::Breakpoint::new(compact_cond);
        *imp.compact_breakpoint.borrow_mut() = Some(bp_compact.clone());
        self.add_breakpoint(bp_compact);

        let narrow_cond = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            580.0,
            adw::LengthUnit::Sp,
        );
        let bp_narrow = adw::Breakpoint::new(narrow_cond);
        bp_narrow.add_setter(&*imp.history_nav_box, "visible", Some(&false.to_value()));
        bp_narrow.add_setter(&*imp.primary_font_box, "visible", Some(&false.to_value()));
        bp_narrow.add_setter(&*imp.secondary_font_box, "visible", Some(&false.to_value()));
        bp_narrow.add_setter(&*imp.primary_prev_button, "visible", Some(&false.to_value()));
        bp_narrow.add_setter(&*imp.primary_next_button, "visible", Some(&false.to_value()));
        bp_narrow.add_setter(&*imp.secondary_prev_button, "visible", Some(&false.to_value()));
        bp_narrow.add_setter(&*imp.secondary_next_button, "visible", Some(&false.to_value()));
        *imp.narrow_breakpoint.borrow_mut() = Some(bp_narrow.clone());
        self.add_breakpoint(bp_narrow);

        let win_bp = self.clone();
        self.connect_current_breakpoint_notify(move |win| {
            let imp = win.imp();
            for btn in [
                &imp.header_bible_button,
                &imp.passage_button,
                &imp.compact_pill_button,
                &imp.header_font_button,
                &imp.dock_font_button,
            ] {
                if let Some(pop) = btn.popover() {
                    if pop.is_visible() {
                        pop.popdown();
                    }
                }
            }
            let cur = win.current_breakpoint();
            let compact = cur.is_some();
            let narrow = cur.is_some() && cur == *imp.narrow_breakpoint.borrow();
            win_bp.set_responsive_layout_state(compact, narrow);
        });
    }

    pub fn set_responsive_layout_state(&self, compact: bool, narrow: bool) {
        let imp = self.imp();
        let prev_compact = imp.is_compact_layout.get();
        let prev_narrow = imp.is_narrow_layout.get();
        if prev_compact == compact && prev_narrow == narrow {
            return;
        }
        imp.is_compact_layout.set(compact);
        imp.is_narrow_layout.set(narrow);

        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_floating_dock_active(compact);
        }
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_floating_dock_active(compact);
        }

        self.apply_responsive_chrome();
        if prev_narrow != narrow && !compact {
            self.rebuild_primary_menu(imp.primary_menu_font_mode.get());
        }
        self.update_history_buttons_state();
        self.update_bookmark_buttons_state();
        self.update_font_buttons_sensitivity();
        self.clamp_sidebar_and_paned_for_width();
    }

    fn apply_responsive_chrome(&self) {
        let imp = self.imp();
        let compact = imp.is_compact_layout.get();
        let split = imp.split_view_enabled.get();
        let linked = imp.split_view_linked.get();

        // Measured with the split-only link button even in wide mode, so the minimum is
        // already right before the dock appears.
        imp.dock_link_toggle.set_visible(split);
        self.update_min_window_width_for_dock();
        imp.dock_link_toggle.set_visible(compact && split);
        imp.reader_dock.set_visible(compact);
        if compact {
            imp.toast_overlay.add_css_class("spatha-compact-toast");
        } else {
            imp.toast_overlay.remove_css_class("spatha-compact-toast");
        }
        imp.split_reader_toggle.set_visible(!compact);
        imp.search_button.set_visible(!compact);
        imp.commentary_toggle.set_visible(!compact);
        imp.header_nav_box.set_visible(!compact && (!split || linked));
        imp.compact_pill_button.set_visible(compact && (!split || linked));
        imp.link_panes_toggle.set_visible(!compact);

        imp.primary_pane_bar.set_visible(split);
        imp.secondary_pane_box.set_visible(split);
        imp.primary_pane_nav_box.set_visible(split && !linked);
        imp.secondary_pane_nav_box.set_visible(split && !linked);
        self.update_reader_paned_orientation(self.current_window_width());

        if compact {
            imp.header_bible_button.set_visible(false);
            imp.header_font_box.set_visible(false);
            imp.primary_menu_font_mode.set(PrimaryMenuFontMode::None);
            self.rebuild_primary_menu(PrimaryMenuFontMode::None);
        } else {
            imp.header_bible_button.set_visible(!split);
            if split {
                imp.header_font_box.set_visible(false);
                self.set_primary_menu_font_mode(PrimaryMenuFontMode::FontOnly);
            } else {
                self.update_header_bible_button_label();
            }
        }

        if let Some(p) = imp
            .compact_pill_button
            .popover()
            .and_then(|p| p.downcast::<SpathaPassagePicker>().ok())
        {
            p.set_translation_strip_visible(!split);
        }
        self.sync_unified_pill_label();
    }

    fn rebuild_primary_menu(&self, mode: PrimaryMenuFontMode) {
        let imp = self.imp();
        let narrow = imp.is_narrow_layout.get();
        let menu = gio::Menu::new();

        let appearance_section = gio::Menu::new();
        let theme_item = gio::MenuItem::new(None, None);
        theme_item.set_attribute_value("custom", Some(&"theme_selector".to_variant()));
        appearance_section.append_item(&theme_item);

        if narrow {
            let history_item = gio::MenuItem::new(None, None);
            history_item.set_attribute_value("custom", Some(&"history_nav_row".to_variant()));
            appearance_section.append_item(&history_item);
        }

        if mode == PrimaryMenuFontMode::FontAndSize {
            let font_size_item = gio::MenuItem::new(None, None);
            font_size_item.set_attribute_value("custom", Some(&"font_size_selector".to_variant()));
            appearance_section.append_item(&font_size_item);
        }

        if mode != PrimaryMenuFontMode::None {
            let font_submenu = gio::Menu::new();
            let font_list_item = gio::MenuItem::new(None, None);
            font_list_item.set_attribute_value("custom", Some(&"font_picker_list".to_variant()));
            font_submenu.append_item(&font_list_item);
            appearance_section.append_submenu(Some(&tr("Font")), &font_submenu);
        }

        menu.append_section(None, &appearance_section);

        let actions_section = gio::Menu::new();
        actions_section.append(
            Some(&tr("Verse of the Day")),
            Some("win.show-verse-of-the-day"),
        );
        actions_section.append(Some(&tr("Manage Modules…")), Some("win.manage-modules"));
        menu.append_section(Some(&tr("Tools")), &actions_section);

        let app_section = gio::Menu::new();
        app_section.append(Some(&tr("Preferences")), Some("win.preferences"));
        app_section.append(Some(&tr("Keyboard Shortcuts")), Some("app.shortcuts"));
        app_section.append(Some(&tr("About Spatha Bible")), Some("app.about"));
        menu.append_section(None, &app_section);

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        let theme_selector = self.build_theme_selector();
        popover.add_child(&theme_selector, "theme_selector");

        if narrow {
            let history_row = self.build_menu_history_nav_row(popover.upcast_ref::<gtk::Popover>());
            popover.add_child(&history_row, "history_nav_row");
        } else {
            *imp.menu_history_back_button.borrow_mut() = None;
            *imp.menu_history_forward_button.borrow_mut() = None;
        }

        if mode == PrimaryMenuFontMode::FontAndSize {
            let font_size_selector = self.build_menu_font_size_selector();
            popover.add_child(&font_size_selector, "font_size_selector");
        } else {
            *imp.menu_font_decrease_button.borrow_mut() = None;
            *imp.menu_font_increase_button.borrow_mut() = None;
            *imp.menu_font_size_label.borrow_mut() = None;
        }

        if mode != PrimaryMenuFontMode::None {
            let font_list = self.build_font_picker_list(true, popover.upcast_ref::<gtk::Popover>());
            popover.add_child(&font_list, "font_picker_list");
        } else {
            imp.menu_font_picker_items.borrow_mut().clear();
        }

        imp.primary_menu_button.set_popover(Some(&popover));
    }

    fn build_menu_font_size_selector(&self) -> gtk::Box {
        let imp = self.imp();
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .build();
        outer.add_css_class("menu-font-size-box");

        let group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        group.add_css_class("spatha-control-group");

        let dec_btn = gtk::Button::builder()
            .label("A−")
            .tooltip_text(tr("Decrease Font Size (Ctrl+-)"))
            .hexpand(true)
            .build();
        dec_btn.add_css_class("flat");
        dec_btn.add_css_class("font-size-btn");

        let size_label = gtk::Label::builder()
            .label(&format!("{}pt", imp.current_font_size.get()))
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        size_label.add_css_class("menu-font-size-label");

        let inc_btn = gtk::Button::builder()
            .label("A+")
            .tooltip_text(tr("Increase Font Size (Ctrl++)"))
            .hexpand(true)
            .build();
        inc_btn.add_css_class("flat");
        inc_btn.add_css_class("font-size-btn");
        inc_btn.add_css_class("font-increase-btn");

        let cur = imp.current_font_size.get();
        dec_btn.set_sensitive(cur > 9);
        inc_btn.set_sensitive(cur < 36);

        let win_dec = self.clone();
        dec_btn.connect_clicked(move |_| {
            win_dec.set_last_focused_secondary(false);
            win_dec.step_font_size(-1);
        });

        let win_inc = self.clone();
        inc_btn.connect_clicked(move |_| {
            win_inc.set_last_focused_secondary(false);
            win_inc.step_font_size(1);
        });

        group.append(&dec_btn);
        group.append(&size_label);
        group.append(&inc_btn);
        outer.append(&group);

        *imp.menu_font_decrease_button.borrow_mut() = Some(dec_btn);
        *imp.menu_font_increase_button.borrow_mut() = Some(inc_btn);
        *imp.menu_font_size_label.borrow_mut() = Some(size_label);

        outer
    }

    fn build_menu_history_nav_row(&self, popover: &gtk::Popover) -> gtk::Box {
        let imp = self.imp();
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .margin_top(2)
            .margin_bottom(2)
            .build();
        outer.add_css_class("spatha-menu-history-row");

        let back_btn = gtk::Button::builder()
            .tooltip_text(tr("Go Back"))
            .hexpand(true)
            .sensitive(imp.history_back_button.get_sensitive())
            .build();
        back_btn.add_css_class("flat");
        let back_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .halign(gtk::Align::Center)
            .build();
        back_box.append(&gtk::Image::from_icon_name("spatha-history-back-symbolic"));
        back_box.append(&gtk::Label::new(Some(&tr("Back"))));
        back_btn.set_child(Some(&back_box));

        let fwd_btn = gtk::Button::builder()
            .tooltip_text(tr("Go Forward"))
            .hexpand(true)
            .sensitive(imp.history_forward_button.get_sensitive())
            .build();
        fwd_btn.add_css_class("flat");
        let fwd_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .halign(gtk::Align::Center)
            .build();
        fwd_box.append(&gtk::Label::new(Some(&tr("Forward"))));
        fwd_box.append(&gtk::Image::from_icon_name("spatha-history-forward-symbolic"));
        fwd_btn.set_child(Some(&fwd_box));

        let win_back = self.clone();
        let pop_back = popover.clone();
        back_btn.connect_clicked(move |_| {
            pop_back.popdown();
            win_back.navigate_history_back();
        });

        let win_fwd = self.clone();
        let pop_fwd = popover.clone();
        fwd_btn.connect_clicked(move |_| {
            pop_fwd.popdown();
            win_fwd.navigate_history_forward();
        });

        outer.append(&back_btn);
        outer.append(&fwd_btn);

        *imp.menu_history_back_button.borrow_mut() = Some(back_btn);
        *imp.menu_history_forward_button.borrow_mut() = Some(fwd_btn);

        outer
    }

    fn build_dock_font_size_selector(&self) -> gtk::Box {
        let imp = self.imp();
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .build();
        outer.add_css_class("menu-font-size-box");

        let group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        group.add_css_class("spatha-control-group");

        let dec_btn = gtk::Button::builder()
            .label("A−")
            .tooltip_text(tr("Decrease Font Size (Ctrl+-)"))
            .hexpand(true)
            .build();
        dec_btn.add_css_class("flat");
        dec_btn.add_css_class("font-size-btn");

        let size_label = gtk::Label::builder()
            .label(&format!("{}pt", imp.current_font_size.get()))
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        size_label.add_css_class("menu-font-size-label");

        let inc_btn = gtk::Button::builder()
            .label("A+")
            .tooltip_text(tr("Increase Font Size (Ctrl++)"))
            .hexpand(true)
            .build();
        inc_btn.add_css_class("flat");
        inc_btn.add_css_class("font-size-btn");
        inc_btn.add_css_class("font-increase-btn");

        let cur = imp.current_font_size.get();
        dec_btn.set_sensitive(cur > 9);
        inc_btn.set_sensitive(cur < 36);

        let win_dec = self.clone();
        dec_btn.connect_clicked(move |_| {
            let imp = win_dec.imp();
            if imp.split_view_enabled.get() && imp.last_focused_secondary.get() {
                win_dec.step_secondary_font_size(-1);
            } else {
                win_dec.step_font_size(-1);
            }
        });

        let win_inc = self.clone();
        inc_btn.connect_clicked(move |_| {
            let imp = win_inc.imp();
            if imp.split_view_enabled.get() && imp.last_focused_secondary.get() {
                win_inc.step_secondary_font_size(1);
            } else {
                win_inc.step_font_size(1);
            }
        });

        group.append(&dec_btn);
        group.append(&size_label);
        group.append(&inc_btn);
        outer.append(&group);

        *imp.dock_font_decrease_button.borrow_mut() = Some(dec_btn);
        *imp.dock_font_increase_button.borrow_mut() = Some(inc_btn);
        *imp.dock_font_size_label.borrow_mut() = Some(size_label);

        outer
    }

    fn build_theme_selector(&self) -> gtk::Box {
        let imp = self.imp();
        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(22)
            .halign(gtk::Align::Center)
            .build();
        container.add_css_class("theme-selector-box");

        imp.theme_selector_items.borrow_mut().clear();

        let options = [
            (ReaderColorScheme::Light, "theme-light", "Light Mode"),
            (ReaderColorScheme::Dark, "theme-dark", "Dark Mode"),
            (ReaderColorScheme::Amoled, "theme-amoled", "AMOLED Mode (Pitch Black)"),
        ];

        for (scheme, css_class, tooltip) in options {
            let overlay = gtk::Overlay::builder()
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();

            let btn = gtk::Button::builder()
                .tooltip_text(tr(tooltip))
                .width_request(44)
                .height_request(44)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();
            btn.add_css_class("theme-selector-btn");
            btn.add_css_class(css_class);

            let check = gtk::Image::builder()
                .icon_name("object-select-symbolic")
                .pixel_size(12)
                .halign(gtk::Align::End)
                .valign(gtk::Align::End)
                .can_target(false)
                .visible(false)
                .build();
            check.add_css_class("theme-selector-check");

            overlay.set_child(Some(&btn));
            overlay.add_overlay(&check);

            let win = self.clone();
            let target_str = scheme.to_str();
            btn.connect_clicked(move |_| {
                win.apply_color_scheme(target_str);
            });

            imp.theme_selector_items
                .borrow_mut()
                .push((scheme, btn, check));
            container.append(&overlay);
        }

        self.update_theme_selector_ui();
        container
    }

    fn update_theme_selector_ui(&self) {
        let imp = self.imp();
        let current = *imp.current_color_scheme.borrow();
        for (scheme, btn, check) in imp.theme_selector_items.borrow().iter() {
            if *scheme == current {
                btn.add_css_class("selected");
                check.set_visible(true);
            } else {
                btn.remove_css_class("selected");
                check.set_visible(false);
            }
        }
    }

    pub fn apply_color_scheme(&self, scheme_str: &str) {
        let imp = self.imp();
        let style_mgr = adw::StyleManager::default();

        let scheme = match scheme_str.to_lowercase().as_str() {
            "light" => ReaderColorScheme::Light,
            "dark" => ReaderColorScheme::Dark,
            "amoled" => ReaderColorScheme::Amoled,
            "system" | "default" | "" => ReaderColorScheme::System,
            _ => ReaderColorScheme::System,
        };
        *imp.current_color_scheme.borrow_mut() = scheme;

        if let Some(action) = self
            .lookup_action("color-scheme")
            .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
        {
            action.set_state(&scheme.to_str().to_variant());
        }

        match scheme {
            ReaderColorScheme::Amoled => {
                self.add_css_class("amoled-mode");
                style_mgr.set_color_scheme(adw::ColorScheme::ForceDark);
            }
            ReaderColorScheme::Dark => {
                self.remove_css_class("amoled-mode");
                style_mgr.set_color_scheme(adw::ColorScheme::ForceDark);
            }
            ReaderColorScheme::Light => {
                self.remove_css_class("amoled-mode");
                style_mgr.set_color_scheme(adw::ColorScheme::ForceLight);
            }
            ReaderColorScheme::System => {
                self.remove_css_class("amoled-mode");
                style_mgr.set_color_scheme(adw::ColorScheme::Default);
            }
        }

        self.refresh_gtk_accent_css();
        self.update_theme_selector_ui();

        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_color_scheme(scheme);
        }
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_color_scheme(scheme);
        }
        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.set_color_scheme(scheme);
        }
        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            panel.set_color_scheme(scheme);
        }
        if let Some(votd) = imp.votd_dialog.borrow().as_ref().and_then(|w| w.upgrade()) {
            votd.set_color_scheme(scheme);
        }

        let normalized = scheme.to_str();
        let _ = imp.settings.set_string("color-scheme", normalized);
        info!("Applied color scheme: {}", normalized);
        self.mark_state_changed();
    }

    pub fn apply_font_family(&self, family: &str) {
        let imp = self.imp();
        let normalized = crate::ui::normalize_font_family(family);
        *imp.current_font_family.borrow_mut() = normalized.to_string();

        if let Some(action) = self
            .lookup_action("set-font-family")
            .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
        {
            action.set_state(&normalized.to_variant());
        }
        self.update_font_picker_ui();

        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_font_family(normalized);
        }
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_font_family(normalized);
        }
        if let Some(votd) = imp.votd_dialog.borrow().as_ref().and_then(|w| w.upgrade()) {
            votd.set_font_family(normalized);
        }

        let _ = imp.settings.set_string("font-family", normalized);
        info!("Applied font family: {}", normalized);
        self.mark_state_changed();
    }

    pub fn apply_commentary_font_family(&self, family: &str) {
        let imp = self.imp();
        let normalized = crate::ui::normalize_font_family(family);
        *imp.commentary_font_family.borrow_mut() = normalized.to_string();

        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            panel.set_font_family(normalized);
        }

        let _ = imp.settings.set_string("commentary-font-family", normalized);
        info!("Applied commentary font family: {}", normalized);
        self.mark_state_changed();
    }

    pub fn apply_red_letter_enabled(&self, enabled: bool) {
        let imp = self.imp();
        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_red_letter_enabled(enabled);
        }
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_red_letter_enabled(enabled);
        }
        info!(
            "Red-letter words of Christ {}",
            if enabled { "enabled" } else { "disabled" }
        );
    }

    fn refresh_gtk_accent_css(&self) {
        let choice = self.imp().current_accent_choice.get();
        let is_dark = adw::StyleManager::default().is_dark();
        apply_gtk_accent_css(choice, is_dark);
    }

    pub fn apply_accent_color(&self, choice_str: &str) {
        let imp = self.imp();
        let choice = AccentChoice::from_str(choice_str);
        imp.current_accent_choice.set(choice);
        self.refresh_gtk_accent_css();

        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_accent_choice(choice);
        }
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_accent_choice(choice);
        }
        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            panel.set_accent_choice(choice);
        }
        info!("Applied accent color: {}", choice.as_str());
    }

    pub fn apply_desktop_accent_enabled(&self, enabled: bool) {
        let imp = self.imp();
        if enabled {
            self.add_css_class("use-desktop-accent");
        } else {
            self.remove_css_class("use-desktop-accent");
        }
        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_use_desktop_accent(enabled);
        }
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_use_desktop_accent(enabled);
        }
        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            panel.set_use_desktop_accent(enabled);
        }
        info!(
            "Desktop accent color {}",
            if enabled { "enabled" } else { "disabled" }
        );
    }

    fn setup_navigation(&self) {
        let imp = self.imp();

        // Wide Main Header Passage Picker (original layout)
        let picker = SpathaPassagePicker::new();
        let act_trans = imp.active_bible.borrow().clone();
        picker.set_translation(&act_trans);
        let win_clone = self.clone();
        picker.connect_passage_selected(move |_, book, chapter, verse| {
            let vk = VerseKey::new(book, chapter, verse);
            win_clone.set_active_passage(vk);
        });
        imp.passage_button.set_popover(Some(&picker));

        // Compact Unified Pill Passage & Translation Picker
        let compact_picker = SpathaPassagePicker::new();
        compact_picker.set_translation(&act_trans);
        compact_picker.set_translation_strip_visible(!imp.split_view_enabled.get());
        let win_cp_clone = self.clone();
        compact_picker.connect_passage_selected(move |_, book, chapter, verse| {
            let vk = VerseKey::new(book, chapter, verse);
            win_cp_clone.set_active_passage(vk);
        });
        let win_tr_clone = self.clone();
        compact_picker.connect_translation_selected(move |_, name| {
            win_tr_clone.set_active_bible(name);
        });
        let win_dl_clone = self.clone();
        compact_picker.connect_download_translations_requested(move |_| {
            win_dl_clone.open_module_manager_tab(Some("catalog"));
        });
        let win_picker_show = self.clone();
        compact_picker.connect_show(move |p| {
            let w = win_picker_show.current_window_width();
            if w < 560 {
                p.set_compact_width(Some((w - 24).clamp(320, 524)));
            } else {
                p.set_compact_width(None);
            }
        });
        imp.compact_pill_button.set_popover(Some(&compact_picker));

        // Left / Primary Pane Passage Picker
        let pri_picker = SpathaPassagePicker::new();
        pri_picker.set_translation(&act_trans);
        let win_pri_clone = self.clone();
        pri_picker.connect_passage_selected(move |_, book, chapter, verse| {
            win_pri_clone.set_last_focused_secondary(false);
            let vk = VerseKey::new(book, chapter, verse);
            win_pri_clone.set_active_passage(vk);
        });
        let win_pri_show = self.clone();
        pri_picker.connect_show(move |p| {
            let w = win_pri_show.current_window_width();
            if w < 560 {
                p.set_compact_width(Some((w - 24).clamp(320, 524)));
            } else {
                p.set_compact_width(None);
            }
        });
        imp.primary_passage_button.set_popover(Some(&pri_picker));

        // Right / Secondary Pane Passage Picker
        let sec_picker = SpathaPassagePicker::new();
        let sec_trans = imp.secondary_bible.borrow().clone();
        sec_picker.set_translation(&sec_trans);
        let win_sec_clone = self.clone();
        sec_picker.connect_passage_selected(move |_, book, chapter, verse| {
            win_sec_clone.set_last_focused_secondary(true);
            let vk = VerseKey::new(book, chapter, verse);
            win_sec_clone.set_secondary_passage(vk);
        });
        let win_sec_show = self.clone();
        sec_picker.connect_show(move |p| {
            let w = win_sec_show.current_window_width();
            if w < 560 {
                p.set_compact_width(Some((w - 24).clamp(320, 524)));
            } else {
                p.set_compact_width(None);
            }
        });
        imp.secondary_passage_button.set_popover(Some(&sec_picker));

        // Wide Main Header Prev/Next
        let win_prev = self.clone();
        imp.prev_chapter_button.connect_clicked(move |_| {
            win_prev.request_chapter_step(-1, false);
        });

        let win_next = self.clone();
        imp.next_chapter_button.connect_clicked(move |_| {
            win_next.request_chapter_step(1, false);
        });

        // Floating Dock Prev/Next (targets last focused pane in unlinked split view)
        let win_dock_prev = self.clone();
        imp.dock_prev_button.connect_clicked(move |_| {
            let imp = win_dock_prev.imp();
            if imp.split_view_enabled.get()
                && !imp.split_view_linked.get()
                && imp.last_focused_secondary.get()
            {
                win_dock_prev.step_secondary_chapter(-1);
            } else {
                win_dock_prev.step_chapter(-1);
            }
        });

        let win_dock_next = self.clone();
        imp.dock_next_button.connect_clicked(move |_| {
            let imp = win_dock_next.imp();
            if imp.split_view_enabled.get()
                && !imp.split_view_linked.get()
                && imp.last_focused_secondary.get()
            {
                win_dock_next.step_secondary_chapter(1);
            } else {
                win_dock_next.step_chapter(1);
            }
        });

        // Main Header History Back/Forward
        self.attach_history_button_handlers(&imp.history_back_button, false);
        self.attach_history_button_handlers(&imp.history_forward_button, true);

        // Left / Primary Pane Prev/Next
        let win_pri_prev = self.clone();
        imp.primary_prev_button.connect_clicked(move |_| {
            win_pri_prev.set_last_focused_secondary(false);
            win_pri_prev.request_chapter_step(-1, false);
        });

        let win_pri_next = self.clone();
        imp.primary_next_button.connect_clicked(move |_| {
            win_pri_next.set_last_focused_secondary(false);
            win_pri_next.request_chapter_step(1, false);
        });

        // Right / Secondary Pane Prev/Next
        let win_sec_prev = self.clone();
        imp.secondary_prev_button.connect_clicked(move |_| {
            win_sec_prev.set_last_focused_secondary(true);
            win_sec_prev.request_chapter_step(-1, true);
        });

        let win_sec_next = self.clone();
        imp.secondary_next_button.connect_clicked(move |_| {
            win_sec_next.set_last_focused_secondary(true);
            win_sec_next.request_chapter_step(1, true);
        });

        // Dedicated Bookmark Buttons
        let win_bm = self.clone();
        imp.bookmark_button.connect_clicked(move |_| {
            win_bm.bookmark_passage_for_pane(false);
        });
        self.attach_bookmark_button_context_menu(&imp.bookmark_button, false);

        let win_dock_bm = self.clone();
        imp.dock_bookmark_button.connect_clicked(move |_| {
            win_dock_bm.bookmark_current_passage();
        });
        let dock_right_click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        dock_right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_dock_rc = self.clone();
        let btn_dock_rc = imp.dock_bookmark_button.clone();
        dock_right_click.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let imp = win_dock_rc.imp();
            let is_secondary = imp.split_view_enabled.get()
                && !imp.split_view_linked.get()
                && imp.last_focused_secondary.get();
            win_dock_rc.show_bookmark_options_popover(
                btn_dock_rc.upcast_ref::<gtk::Widget>(),
                is_secondary,
            );
        });
        imp.dock_bookmark_button.add_controller(dock_right_click);

        let win_pri_bm = self.clone();
        imp.primary_bookmark_button.connect_clicked(move |_| {
            win_pri_bm.set_last_focused_secondary(false);
            win_pri_bm.bookmark_passage_for_pane(false);
        });
        self.attach_bookmark_button_context_menu(&imp.primary_bookmark_button, false);

        let win_sec_bm = self.clone();
        imp.secondary_bookmark_button.connect_clicked(move |_| {
            win_sec_bm.set_last_focused_secondary(true);
            win_sec_bm.bookmark_passage_for_pane(true);
        });
        self.attach_bookmark_button_context_menu(&imp.secondary_bookmark_button, true);

        // Bookmarks Sort Controls
        let win_bm_color = self.clone();
        imp.bookmarks_sort_color_btn.connect_clicked(move |_| {
            let imp = win_bm_color.imp();
            if imp.is_updating_bookmarks_sort.get() {
                return;
            }
            imp.is_updating_bookmarks_sort.set(true);
            imp.bookmarks_sort_by_date.set(false);
            imp.bookmarks_sort_color_btn.set_active(true);
            imp.bookmarks_sort_date_btn.set_active(false);
            imp.is_updating_bookmarks_sort.set(false);
            win_bm_color.populate_bookmarks();
        });

        let win_bm_date = self.clone();
        imp.bookmarks_sort_date_btn.connect_clicked(move |_| {
            let imp = win_bm_date.imp();
            if imp.is_updating_bookmarks_sort.get() {
                return;
            }
            imp.is_updating_bookmarks_sort.set(true);
            if !imp.bookmarks_sort_by_date.get() {
                // First click: switch to date sort (defaults to reverse chronological: newest first)
                imp.bookmarks_sort_by_date.set(true);
                imp.bookmarks_date_ascending.set(false);
            } else {
                // Subsequent click: toggle between chronological and reverse chronological
                let asc = !imp.bookmarks_date_ascending.get();
                imp.bookmarks_date_ascending.set(asc);
            }
            let label = if imp.bookmarks_date_ascending.get() {
                tr("Date ↑")
            } else {
                tr("Date ↓")
            };
            imp.bookmarks_sort_date_btn.set_label(&label);
            imp.bookmarks_sort_date_btn.set_active(true);
            imp.bookmarks_sort_color_btn.set_active(false);
            imp.is_updating_bookmarks_sort.set(false);
            win_bm_date.populate_bookmarks();
        });
    }

    pub fn set_active_bible(&self, name: &str) {
        let imp = self.imp();
        if *imp.active_bible.borrow() == name {
            return;
        }
        *imp.active_bible.borrow_mut() = name.to_string();
        let _ = imp.settings.set_string("active-bible", name);
        info!("Active Bible translation changed to: {}", name);

        self.ensure_bible_search_index(name);
        self.populate_library();
        self.sync_unified_pill_label();
        self.update_passage_picker_books();
        self.show_toast(&tr_fmt("Translation changed to {}", &[name]));
        self.refresh_passage_display();
        if imp.split_view_enabled.get() && !imp.split_view_linked.get() {
            self.set_last_focused_secondary(false);
        }
        self.mark_state_changed();
    }

    pub fn set_secondary_bible(&self, name: &str) {
        let imp = self.imp();
        if *imp.secondary_bible.borrow() == name {
            return;
        }
        *imp.secondary_bible.borrow_mut() = name.to_string();
        let _ = imp.settings.set_string("secondary-bible", name);
        info!("Secondary Bible translation changed to: {}", name);

        self.ensure_bible_search_index(name);
        self.populate_library();
        self.update_passage_picker_books();
        self.show_toast(&tr_fmt("Right pane translation changed to {}", &[name]));
        self.refresh_secondary_passage_display();
        if imp.split_view_enabled.get() && !imp.split_view_linked.get() {
            self.set_last_focused_secondary(true);
        }
        self.mark_state_changed();
    }

    pub fn update_passage_picker_books(&self) {
        let imp = self.imp();
        let active = imp.active_bible.borrow().clone();
        let secondary = imp.secondary_bible.borrow().clone();
        if let Some(p) = imp.passage_button.popover().and_then(|p| p.downcast::<SpathaPassagePicker>().ok()) {
            p.update_books_for_translation(&active);
        }
        if let Some(p) = imp.compact_pill_button.popover().and_then(|p| p.downcast::<SpathaPassagePicker>().ok()) {
            p.update_books_for_translation(&active);
        }
        if let Some(p) = imp.primary_passage_button.popover().and_then(|p| p.downcast::<SpathaPassagePicker>().ok()) {
            p.update_books_for_translation(&active);
        }
        if let Some(p) = imp.secondary_passage_button.popover().and_then(|p| p.downcast::<SpathaPassagePicker>().ok()) {
            p.update_books_for_translation(&secondary);
        }
    }

    fn ensure_bible_search_index(&self, name: &str) {
        self.check_search_button_sensitivity();
        if self.imp().sword_mgr.borrow().is_module_locked(name) {
            return;
        }
        if !crate::backend::bible_db::BibleDb::is_module_ready(name) {
            let win_weak = self.downgrade();
            let target = name.to_string();
            let data_paths = self.imp().sword_mgr.borrow().data_paths().to_vec();
            glib::spawn_future_local(async move {
                let target_clone = target.clone();
                let _ = gio::spawn_blocking(move || {
                    crate::backend::bible_db::BibleDb::ensure_search_index(&target_clone, &data_paths)
                }).await;

                if let Some(win) = win_weak.upgrade() {
                    win.check_search_button_sensitivity();
                    win.update_passage_picker_books();
                    if win.imp().active_bible.borrow().eq_ignore_ascii_case(&target) {
                        win.refresh_passage_display();
                        win.show_toast(&tr_fmt("Search database ready for {}", &[&target]));
                    }
                    if win.imp().split_view_enabled.get()
                        && win.imp().secondary_bible.borrow().eq_ignore_ascii_case(&target)
                    {
                        win.refresh_secondary_passage_display();
                    }
                }
            });
        }
    }

    pub fn check_search_button_sensitivity(&self) {
        let imp = self.imp();
        let active = imp.active_bible.borrow().clone();
        let is_locked = imp.sword_mgr.borrow().is_module_locked(&active);
        let ready = !is_locked && crate::backend::bible_db::BibleDb::is_module_ready(&active);
        imp.search_button.set_sensitive(ready);
        imp.dock_search_button.set_sensitive(ready);
        let tooltip = if ready {
            tr("Search Scripture (Ctrl+F)")
        } else if is_locked {
            tr_fmt(
                "\"{}\" is locked — open Module Manager to unlock",
                &[&active],
            )
        } else {
            tr_fmt("Indexing search database for {}…", &[&active])
        };
        imp.search_button.set_tooltip_text(Some(&tooltip));
        imp.dock_search_button.set_tooltip_text(Some(&tooltip));
    }

    pub fn start_background_bible_indexing(&self) {
        let bibles: Vec<String> = {
            let mgr = self.imp().sword_mgr.borrow();
            mgr.list_modules(Some(crate::backend::module::ModuleType::Bible))
                .into_iter()
                .filter(|m| !m.is_locked)
                .map(|m| m.name)
                .collect()
        };
        let active = self.imp().active_bible.borrow().clone();
        let active_locked = self.imp().sword_mgr.borrow().is_module_locked(&active);
        let data_paths = self.imp().sword_mgr.borrow().data_paths().to_vec();

        let win_weak = self.downgrade();
        glib::spawn_future_local(async move {
            let mut queue = std::collections::VecDeque::new();
            if !active_locked {
                queue.push_back(active.clone());
            }
            for b in bibles {
                if !queue.contains(&b) {
                    queue.push_back(b);
                }
            }

            while let Some(target) = queue.pop_front() {
                let needed_indexing = !crate::backend::bible_db::BibleDb::is_module_ready(&target);
                if needed_indexing {
                    let target_clone = target.clone();
                    let data_paths_clone = data_paths.clone();
                    let _ = gio::spawn_blocking(move || {
                        crate::backend::bible_db::BibleDb::ensure_search_index(&target_clone, &data_paths_clone)
                    }).await;
                }

                if let Some(win) = win_weak.upgrade() {
                    win.check_search_button_sensitivity();
                    if needed_indexing {
                        win.update_passage_picker_books();
                        if win.imp().active_bible.borrow().eq_ignore_ascii_case(&target) {
                            win.refresh_passage_display();
                            win.show_toast(&tr_fmt("Search database ready for {}", &[&target]));
                        }
                        if win.imp().split_view_enabled.get()
                            && win.imp().secondary_bible.borrow().eq_ignore_ascii_case(&target)
                        {
                            win.refresh_secondary_passage_display();
                        }
                    }
                }
            }
        });
    }

    pub fn set_active_passage(&self, vk: VerseKey) {
        self.set_active_passage_internal(vk, 0, false, HistoryRecording::Record(NavigationKind::Jump));
    }

    pub fn set_secondary_passage(&self, vk: VerseKey) {
        self.set_secondary_passage_internal(vk, 0, false, HistoryRecording::Record(NavigationKind::Jump));
    }

    pub fn set_active_passage_with_slide(&self, vk: VerseKey, slide_dir: i32, scroll_to_bottom: bool) {
        let kind = if slide_dir != 0 {
            NavigationKind::SequentialStep
        } else {
            NavigationKind::Jump
        };
        self.set_active_passage_internal(vk, slide_dir, scroll_to_bottom, HistoryRecording::Record(kind));
    }

    fn set_active_passage_internal(
        &self,
        vk: VerseKey,
        slide_dir: i32,
        scroll_to_bottom: bool,
        history_mode: HistoryRecording,
    ) {
        let imp = self.imp();
        let label = vk.to_string();
        *imp.active_verse.borrow_mut() = vk.clone();
        self.sync_unified_pill_label();
        set_passage_button_label(&imp.primary_passage_button, &label);
        let _ = imp.settings.set_string("active-verse-key", &label);
        info!("Active passage changed to: {}", label);

        if let HistoryRecording::Record(kind) = history_mode {
            self.record_pane_history(false, &vk, kind);
            if self.is_history_persistence_enabled() {
                imp.user_data.borrow().add_history(&vk);
            }
        }

        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.set_active_verse(&vk);
        }

        self.refresh_passage_display_full(slide_dir, scroll_to_bottom);

        if imp.split_view_linked.get() {
            *imp.secondary_verse.borrow_mut() = vk;
            set_passage_button_label(&imp.secondary_passage_button, &label);
            let _ = imp.settings.set_string("secondary-verse-key", &label);
            if imp.split_view_enabled.get() {
                self.refresh_secondary_passage_display_full(slide_dir, scroll_to_bottom);
            }
        }
        self.refresh_commentary_display();
        self.update_bookmark_buttons_state();
        if imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && (self.width() > 0 || imp.last_allocated_width.get() > 0)
        {
            self.clamp_sidebar_and_paned_for_width();
        }
        self.mark_state_changed();
    }

    pub fn set_secondary_passage_with_slide(&self, vk: VerseKey, slide_dir: i32, scroll_to_bottom: bool) {
        let kind = if slide_dir != 0 {
            NavigationKind::SequentialStep
        } else {
            NavigationKind::Jump
        };
        self.set_secondary_passage_internal(vk, slide_dir, scroll_to_bottom, HistoryRecording::Record(kind));
    }

    fn set_secondary_passage_internal(
        &self,
        vk: VerseKey,
        slide_dir: i32,
        scroll_to_bottom: bool,
        history_mode: HistoryRecording,
    ) {
        let imp = self.imp();
        if imp.split_view_linked.get() {
            self.set_active_passage_internal(vk, slide_dir, scroll_to_bottom, history_mode);
            return;
        }

        let label = vk.to_string();
        *imp.secondary_verse.borrow_mut() = vk.clone();
        set_passage_button_label(&imp.secondary_passage_button, &label);
        let _ = imp.settings.set_string("secondary-verse-key", &label);
        info!("Secondary passage changed to: {}", label);

        if let HistoryRecording::Record(kind) = history_mode {
            self.record_pane_history(true, &vk, kind);
            if self.is_history_persistence_enabled() {
                imp.user_data.borrow().add_history(&vk);
            }
        }

        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.set_active_verse(&vk);
        }

        self.refresh_secondary_passage_display_full(slide_dir, scroll_to_bottom);
        self.refresh_commentary_display();
        self.update_bookmark_buttons_state();
        if imp.split_view_enabled.get() && (self.width() > 0 || imp.last_allocated_width.get() > 0) {
            self.clamp_sidebar_and_paned_for_width();
        }
        self.mark_state_changed();
    }

    pub fn refresh_passage_display(&self) {
        self.refresh_passage_display_full(0, false);
    }

    pub fn refresh_secondary_passage_display(&self) {
        self.refresh_secondary_passage_display_full(0, false);
    }

    pub fn refresh_passage_display_full(&self, slide_dir: i32, scroll_to_bottom: bool) {
        let imp = self.imp();
        let vk = imp.active_verse.borrow().clone();
        let bible = imp.active_bible.borrow().clone();

        let books = crate::backend::bible_db::BibleDb::get_books_for_module(&bible);
        let mut prev_vk = vk.clone();
        let has_prev = prev_vk.prev_chapter_in_books(&books);
        let mut next_vk = vk.clone();
        let has_next = next_vk.next_chapter_in_books(&books);

        let mgr = imp.sword_mgr.borrow();
        let passage_html = mgr.get_rendered_passage(&bible, &vk);
        let module_lang = mgr.module_language(&bible);
        if passage_html.contains("passage-error-card") {
            if mgr.is_module_locked(&bible) {
                self.show_toast(&tr_fmt(
                    "\"{}\" is locked — open Module Manager to unlock",
                    &[&bible],
                ));
            } else {
                let is_missing = !crate::backend::bible_db::BibleDb::module_contains_book(&bible, &vk.book);
                if is_missing {
                    self.show_toast(&tr_fmt(
                        "The book of {} is not available in {}",
                        &[&book_name(&vk.book), &bible],
                    ));
                } else {
                    self.show_toast(&tr_fmt(
                        "Passage {} {} unavailable in {}",
                        &[&book_name(&vk.book), &vk.chapter.to_string(), &bible],
                    ));
                }
            }
        }

        let (bookmarked_verses, verses_with_notes) = {
            let ud = imp.user_data.borrow();
            (
                ud.get_bookmarked_verses_with_colors(&vk.book, vk.chapter),
                ud.get_verses_with_notes(&vk.book, vk.chapter),
            )
        };

        let (prev_data, next_data) = {
            let prev = if has_prev {
                Some(self.build_adjacent_chapter_data(&bible, &prev_vk))
            } else {
                None
            };
            let next = if has_next {
                Some(self.build_adjacent_chapter_data(&bible, &next_vk))
            } else {
                None
            };
            (prev, next)
        };

        if let Some(ref reader) = *imp.reader_view.borrow() {
            let title = format!("{} {}", book_name(&vk.book), vk.chapter);
            reader.display_passage(
                &title,
                &bible,
                &passage_html,
                vk.verse,
                has_prev,
                has_next,
                slide_dir,
                scroll_to_bottom,
                &bookmarked_verses,
                &verses_with_notes,
                &module_lang,
            );
            reader.set_adjacent_chapters(prev_data, next_data);
        }
        self.refresh_history_swipe_targets(true);
    }

    pub fn refresh_secondary_passage_display_full(&self, slide_dir: i32, scroll_to_bottom: bool) {
        let imp = self.imp();
        let vk = imp.secondary_verse.borrow().clone();
        let bible = imp.secondary_bible.borrow().clone();

        let sec_books = crate::backend::bible_db::BibleDb::get_books_for_module(&bible);
        let mut prev_vk = vk.clone();
        let has_prev = prev_vk.prev_chapter_in_books(&sec_books);
        let mut next_vk = vk.clone();
        let has_next = next_vk.next_chapter_in_books(&sec_books);

        let mgr = imp.sword_mgr.borrow();
        let passage_html = mgr.get_rendered_passage(&bible, &vk);
        let sec_module_lang = mgr.module_language(&bible);
        if passage_html.contains("passage-error-card") {
            if mgr.is_module_locked(&bible) {
                self.show_toast(&tr_fmt(
                    "\"{}\" is locked — open Module Manager to unlock",
                    &[&bible],
                ));
            } else {
                let is_missing = !crate::backend::bible_db::BibleDb::module_contains_book(&bible, &vk.book);
                if is_missing {
                    self.show_toast(&tr_fmt(
                        "The book of {} is not available in {}",
                        &[&book_name(&vk.book), &bible],
                    ));
                } else {
                    self.show_toast(&tr_fmt(
                        "Passage {} {} unavailable in {}",
                        &[&book_name(&vk.book), &vk.chapter.to_string(), &bible],
                    ));
                }
            }
        }

        let (bookmarked_verses, verses_with_notes) = {
            let ud = imp.user_data.borrow();
            (
                ud.get_bookmarked_verses_with_colors(&vk.book, vk.chapter),
                ud.get_verses_with_notes(&vk.book, vk.chapter),
            )
        };

        let (prev_data, next_data) = {
            let prev = if has_prev {
                Some(self.build_adjacent_chapter_data(&bible, &prev_vk))
            } else {
                None
            };
            let next = if has_next {
                Some(self.build_adjacent_chapter_data(&bible, &next_vk))
            } else {
                None
            };
            (prev, next)
        };

        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            let title = format!("{} {}", book_name(&vk.book), vk.chapter);
            sec_reader.display_passage(
                &title,
                &bible,
                &passage_html,
                vk.verse,
                has_prev,
                has_next,
                slide_dir,
                scroll_to_bottom,
                &bookmarked_verses,
                &verses_with_notes,
                &sec_module_lang,
            );
            sec_reader.set_adjacent_chapters(prev_data, next_data);
        }
        self.refresh_history_swipe_targets(true);
    }

    fn build_adjacent_chapter_data(&self, bible: &str, vk: &VerseKey) -> AdjacentChapterData {
        let imp = self.imp();
        let (html, module_lang) = {
            let mgr = imp.sword_mgr.borrow();
            (
                mgr.get_rendered_passage(bible, vk),
                mgr.module_language(bible),
            )
        };
        let (bookmarks, notes) = {
            let ud = imp.user_data.borrow();
            (
                ud.get_bookmarked_verses_with_colors(&vk.book, vk.chapter),
                ud.get_verses_with_notes(&vk.book, vk.chapter),
            )
        };
        let lang = crate::backend::repository::normalize_bcp47_lang(&module_lang);
        let dir = if crate::backend::repository::is_rtl_language(&module_lang) {
            "rtl".to_string()
        } else {
            "ltr".to_string()
        };
        AdjacentChapterData {
            title: format!("{} {}", book_name(&vk.book), vk.chapter),
            translation: bible.to_string(),
            html,
            bookmarks,
            notes,
            lang,
            dir,
            verse: 1,
        }
    }

    fn compute_adjacent_chapter_data(
        &self,
        bible: &str,
        vk: &VerseKey,
    ) -> (Option<AdjacentChapterData>, Option<AdjacentChapterData>) {
        let books = crate::backend::bible_db::BibleDb::get_books_for_module(bible);
        let mut prev_vk = vk.clone();
        let prev = if prev_vk.prev_chapter_in_books(&books) {
            Some(self.build_adjacent_chapter_data(bible, &prev_vk))
        } else {
            None
        };
        let mut next_vk = vk.clone();
        let next = if next_vk.next_chapter_in_books(&books) {
            Some(self.build_adjacent_chapter_data(bible, &next_vk))
        } else {
            None
        };
        (prev, next)
    }

    fn refresh_primary_adjacent_chapters(&self) {
        let imp = self.imp();
        let vk = imp.active_verse.borrow().clone();
        let bible = imp.active_bible.borrow().clone();
        let (prev, next) = self.compute_adjacent_chapter_data(&bible, &vk);
        if let Some(ref reader) = *imp.reader_view.borrow() {
            reader.set_adjacent_chapters(prev, next);
        }
    }

    fn refresh_secondary_adjacent_chapters(&self) {
        let imp = self.imp();
        let vk = imp.secondary_verse.borrow().clone();
        let bible = imp.secondary_bible.borrow().clone();
        let (prev, next) = self.compute_adjacent_chapter_data(&bible, &vk);
        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
            sec_reader.set_adjacent_chapters(prev, next);
        }
    }

    fn compute_stepped_verse_key(cur: &VerseKey, delta: i32, module: &str) -> Option<VerseKey> {
        let books = crate::backend::bible_db::BibleDb::get_books_for_module(module);
        let mut vk = cur.clone();
        if delta > 0 {
            if vk.next_chapter_in_books(&books) {
                Some(vk)
            } else {
                None
            }
        } else if delta < 0 {
            if vk.prev_chapter_in_books(&books) {
                Some(vk)
            } else {
                None
            }
        } else {
            Some(vk)
        }
    }

    /// Steps to the previous (-1) or next (+1) chapter from a top header/pane button,
    /// using the sliding-sheet swipe animation when reduced motion is disabled. Falls back
    /// to `step_chapter` / `step_secondary_chapter` when animating isn't possible.
    pub fn request_chapter_step(&self, delta: i32, is_secondary: bool) {
        if delta != 1 && delta != -1 {
            return;
        }
        let imp = self.imp();
        let (cur, bible) = if is_secondary {
            (
                imp.secondary_verse.borrow().clone(),
                imp.secondary_bible.borrow().clone(),
            )
        } else {
            (
                imp.active_verse.borrow().clone(),
                imp.active_bible.borrow().clone(),
            )
        };
        let Some(target_vk) = Self::compute_stepped_verse_key(&cur, delta, &bible) else {
            return;
        };

        let split = imp.split_view_enabled.get();
        let linked = imp.split_view_linked.get();
        let animated = if is_secondary {
            if split && !linked {
                imp.secondary_reader_view
                    .borrow()
                    .as_ref()
                    .is_some_and(|r| r.animate_chapter_step(delta, true))
            } else {
                false
            }
        } else {
            let ok = imp
                .reader_view
                .borrow()
                .as_ref()
                .is_some_and(|r| r.animate_chapter_step(delta, true));
            if ok && split && linked {
                let sec_bible = imp.secondary_bible.borrow().clone();
                let sec_cur = imp.secondary_verse.borrow().clone();
                if Self::compute_stepped_verse_key(&sec_cur, delta, &sec_bible).as_ref()
                    == Some(&target_vk)
                {
                    if let Some(ref sec) = *imp.secondary_reader_view.borrow() {
                        sec.animate_chapter_step(delta, false);
                    }
                }
            }
            ok
        };

        if !animated {
            if is_secondary {
                self.step_secondary_chapter(delta);
            } else {
                self.step_chapter(delta);
            }
        }
    }

    pub fn step_chapter(&self, delta: i32) {
        let cur = self.imp().active_verse.borrow().clone();
        let bible = self.imp().active_bible.borrow().clone();
        if let Some(vk) = Self::compute_stepped_verse_key(&cur, delta, &bible) {
            self.set_active_passage_internal(
                vk,
                delta,
                false,
                HistoryRecording::Record(NavigationKind::SequentialStep),
            );
        }
    }

    pub fn step_secondary_chapter(&self, delta: i32) {
        let cur = self.imp().secondary_verse.borrow().clone();
        let bible = self.imp().secondary_bible.borrow().clone();
        if let Some(vk) = Self::compute_stepped_verse_key(&cur, delta, &bible) {
            self.set_secondary_passage_internal(
                vk,
                delta,
                false,
                HistoryRecording::Record(NavigationKind::SequentialStep),
            );
        }
    }

    pub fn commit_chapter_from_swipe(&self, delta: i32, from_secondary: bool) {
        if delta != 1 && delta != -1 {
            return;
        }
        let imp = self.imp();

        if from_secondary && !imp.split_view_linked.get() {
            let cur = imp.secondary_verse.borrow().clone();
            let bible = imp.secondary_bible.borrow().clone();
            let Some(vk) = Self::compute_stepped_verse_key(&cur, delta, &bible) else {
                return;
            };
            let label = vk.to_string();
            *imp.secondary_verse.borrow_mut() = vk.clone();
            set_passage_button_label(&imp.secondary_passage_button, &label);
            let _ = imp.settings.set_string("secondary-verse-key", &label);
            info!("Secondary passage swiped to: {}", label);

            self.record_pane_history(true, &vk, NavigationKind::SequentialStep);
            if self.is_history_persistence_enabled() {
                imp.user_data.borrow().add_history(&vk);
            }
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_active_verse(&vk);
            }

            let (bookmarks, notes) = {
                let ud = imp.user_data.borrow();
                (
                    ud.get_bookmarked_verses_with_colors(&vk.book, vk.chapter),
                    ud.get_verses_with_notes(&vk.book, vk.chapter),
                )
            };
            if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                sec_reader.sync_current_annotations(&bookmarks, &notes);
            }
            self.refresh_secondary_adjacent_chapters();
            self.refresh_commentary_display();
            self.update_bookmark_buttons_state();
            if imp.split_view_enabled.get() && (self.width() > 0 || imp.last_allocated_width.get() > 0) {
                self.clamp_sidebar_and_paned_for_width();
            }
            self.mark_state_changed();
            return;
        }

        let cur = if from_secondary {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        };
        let source_bible = if from_secondary {
            imp.secondary_bible.borrow().clone()
        } else {
            imp.active_bible.borrow().clone()
        };
        let Some(vk) = Self::compute_stepped_verse_key(&cur, delta, &source_bible) else {
            return;
        };

        let label = vk.to_string();
        *imp.active_verse.borrow_mut() = vk.clone();
        self.sync_unified_pill_label();
        set_passage_button_label(&imp.primary_passage_button, &label);
        let _ = imp.settings.set_string("active-verse-key", &label);
        info!("Active passage swiped to: {}", label);

        self.record_pane_history(false, &vk, NavigationKind::SequentialStep);
        if self.is_history_persistence_enabled() {
            imp.user_data.borrow().add_history(&vk);
        }
        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.set_active_verse(&vk);
        }

        let (bookmarks, notes) = {
            let ud = imp.user_data.borrow();
            (
                ud.get_bookmarked_verses_with_colors(&vk.book, vk.chapter),
                ud.get_verses_with_notes(&vk.book, vk.chapter),
            )
        };

        if !from_secondary {
            if let Some(ref reader) = *imp.reader_view.borrow() {
                reader.sync_current_annotations(&bookmarks, &notes);
            }
            self.refresh_primary_adjacent_chapters();

            if imp.split_view_linked.get() {
                *imp.secondary_verse.borrow_mut() = vk.clone();
                set_passage_button_label(&imp.secondary_passage_button, &label);
                let _ = imp.settings.set_string("secondary-verse-key", &label);
                if imp.split_view_enabled.get() {
                    let sec_bible = imp.secondary_bible.borrow().clone();
                    let mirrored_ok = imp
                        .secondary_reader_view
                        .borrow()
                        .as_ref()
                        .is_some_and(|r| r.take_mirrored_swipe_promoted());
                    let sec_expected = Self::compute_stepped_verse_key(&cur, delta, &sec_bible);
                    if mirrored_ok && sec_expected.as_ref() == Some(&vk) {
                        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                            sec_reader.sync_current_annotations(&bookmarks, &notes);
                        }
                        self.refresh_secondary_adjacent_chapters();
                    } else {
                        self.refresh_secondary_passage_display_full(0, false);
                    }
                }
            }
        } else {
            *imp.secondary_verse.borrow_mut() = vk.clone();
            set_passage_button_label(&imp.secondary_passage_button, &label);
            let _ = imp.settings.set_string("secondary-verse-key", &label);
            if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                sec_reader.sync_current_annotations(&bookmarks, &notes);
            }
            self.refresh_secondary_adjacent_chapters();

            let pri_bible = imp.active_bible.borrow().clone();
            let mirrored_ok = imp
                .reader_view
                .borrow()
                .as_ref()
                .is_some_and(|r| r.take_mirrored_swipe_promoted());
            let pri_expected = Self::compute_stepped_verse_key(&cur, delta, &pri_bible);
            if mirrored_ok && pri_expected.as_ref() == Some(&vk) {
                if let Some(ref reader) = *imp.reader_view.borrow() {
                    reader.sync_current_annotations(&bookmarks, &notes);
                }
                self.refresh_primary_adjacent_chapters();
            } else {
                self.refresh_passage_display_full(0, false);
            }
        }

        self.refresh_commentary_display();
        self.update_bookmark_buttons_state();
        if imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && (self.width() > 0 || imp.last_allocated_width.get() > 0)
        {
            self.clamp_sidebar_and_paned_for_width();
        }
        self.mark_state_changed();
    }

    fn build_bible_selector_popover(
        &self,
        bibles: &[crate::backend::ModuleInfo],
        selected_bible: &str,
        is_secondary: bool,
    ) -> gtk::Popover {
        let popover = gtk::Popover::new();

        let outer_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(280)
            .min_content_width(240)
            .build();

        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.add_css_class("navigation-sidebar");

        for bible in bibles {
            let is_active = bible.name == selected_bible;
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&bible.name))
                .subtitle(glib::markup_escape_text(&bible.description))
                .activatable(true)
                .build();

            if bible.is_locked {
                let lock_icon = gtk::Image::from_icon_name("changes-prevent-symbolic");
                lock_icon.set_pixel_size(14);
                lock_icon.add_css_class("module-lock-icon");
                lock_icon.add_css_class("locked");
                lock_icon.set_tooltip_text(Some(&tr("Locked — open Module Manager to unlock")));
                row.add_suffix(&lock_icon);
            }

            if is_active {
                let check = gtk::Image::from_icon_name("object-select-symbolic");
                check.add_css_class("accent");
                row.add_suffix(&check);
            }

            let win = self.clone();
            let name = bible.name.clone();
            let pop_clone = popover.clone();
            row.connect_activated(move |_| {
                pop_clone.popdown();
                if is_secondary {
                    win.set_secondary_bible(&name);
                } else {
                    win.set_active_bible(&name);
                }
            });

            list.append(&row);
        }

        scrolled.set_child(Some(&list));
        outer_box.append(&scrolled);

        let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
        outer_box.append(&separator);

        let download_btn = gtk::Button::builder()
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
        let dl_icon = gtk::Image::from_icon_name("folder-download-symbolic");
        let dl_label = gtk::Label::new(Some(&tr("Download More Translations…")));
        dl_box.append(&dl_icon);
        dl_box.append(&dl_label);
        download_btn.set_child(Some(&dl_box));

        let win_dl = self.clone();
        let pop_dl = popover.clone();
        download_btn.connect_clicked(move |_| {
            pop_dl.popdown();
            win_dl.open_module_manager_tab(Some("catalog"));
        });
        outer_box.append(&download_btn);

        popover.set_child(Some(&outer_box));
        popover
    }

    fn populate_library(&self) {
        let imp = self.imp();
        let bibles = {
            let mgr = imp.sword_mgr.borrow();
            mgr.list_modules(Some(ModuleType::Bible))
        };

        let current_bible = imp.active_bible.borrow().clone();
        let secondary_bible = imp.secondary_bible.borrow().clone();

        let mut pri_desc = current_bible.clone();
        let mut sec_desc = secondary_bible.clone();

        for bible in &bibles {
            if bible.name == current_bible {
                pri_desc = format!("{} — {}", bible.name, bible.description);
            }
            if bible.name == secondary_bible {
                sec_desc = format!("{} — {}", bible.name, bible.description);
            }
        }

        // Update labels & tooltips on wide header + compact pill + pane translation selector buttons
        self.sync_unified_pill_label();
        if !imp.is_compact_layout.get() {
            self.update_header_bible_button_label();
        }
        imp.header_bible_button
            .set_tooltip_text(Some(&tr_fmt("Select Translation: {}", &[&pri_desc])));

        imp.primary_bible_button.set_label(&current_bible);
        imp.primary_bible_button
            .set_tooltip_text(Some(&tr_fmt("Left Pane Translation: {}", &[&pri_desc])));

        imp.secondary_bible_button.set_label(&secondary_bible);
        imp.secondary_bible_button
            .set_tooltip_text(Some(&tr_fmt("Right Pane Translation: {}", &[&sec_desc])));

        // Rebuild wide headerbar translation popover
        let header_pop = self.build_bible_selector_popover(&bibles, &current_bible, false);
        imp.header_bible_button.set_popover(Some(&header_pop));

        // Update compact unified pill picker translation strip
        if let Some(p) = imp
            .compact_pill_button
            .popover()
            .and_then(|p| p.downcast::<SpathaPassagePicker>().ok())
        {
            p.set_translations(&bibles, &current_bible);
            p.set_translation_strip_visible(!imp.split_view_enabled.get());
        }

        let pri_pop = self.build_bible_selector_popover(&bibles, &current_bible, false);
        imp.primary_bible_button.set_popover(Some(&pri_pop));

        let sec_pop = self.build_bible_selector_popover(&bibles, &secondary_bible, true);
        imp.secondary_bible_button.set_popover(Some(&sec_pop));

        self.refresh_commentary_modules(None);
    }

    pub fn clean_bible_full_name(desc: &str) -> String {
        let trimmed = desc.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("SWORD Module") {
            return String::new();
        }
        let lower = trimmed.to_lowercase();
        let has_apocrypha = lower.contains("apocrypha");

        let mut base = trimmed;
        if let Some(pos) = lower.find(" with strong") {
            base = &trimmed[..pos];
        } else if let Some(pos) = lower.find(" con número") {
            base = &trimmed[..pos];
        }

        let mut clean = base.trim().to_string();
        if let Some(pos) = clean.to_lowercase().find(", including apocrypha") {
            clean = clean[..pos].trim().to_string();
        }
        if let Some(pos) = clean.to_lowercase().find("(without glosses)") {
            clean = clean[..pos].trim().to_string();
        }

        if clean.is_empty() {
            clean = trimmed.to_string();
        }

        if has_apocrypha && !clean.to_lowercase().contains("apocrypha") {
            format!("{} with Apocrypha", clean)
        } else {
            clean
        }
    }

    pub fn current_window_width(&self) -> i32 {
        let cur_w = self.width();
        if cur_w > 0 {
            cur_w
        } else {
            let last_w = self.imp().last_allocated_width.get();
            if last_w > 0 {
                last_w
            } else {
                self.default_size().0.max(self.min_window_width())
            }
        }
    }

    pub fn sync_unified_pill_label(&self) {
        let imp = self.imp();
        let split = imp.split_view_enabled.get();
        let reference = imp.active_verse.borrow().to_string();
        let current_bible = imp.active_bible.borrow().clone();
        set_passage_button_label(&imp.passage_button, &reference);
        let trans_opt = if split {
            None
        } else {
            Some(current_bible.as_str())
        };
        set_unified_pill_label(&imp.compact_pill_button, &reference, trans_opt);

        if split {
            imp.compact_pill_button
                .set_tooltip_text(Some(&tr("Select Scripture Passage (Ctrl+J)")));
        } else {
            let mut full_name = {
                let mgr = imp.sword_mgr.borrow();
                let bibles = mgr.list_modules(Some(crate::backend::module::ModuleType::Bible));
                bibles
                    .into_iter()
                    .find(|b| b.name == current_bible)
                    .map(|b| Self::clean_bible_full_name(&b.description))
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| current_bible.clone())
            };
            if current_bible.eq_ignore_ascii_case("KJVA")
                && !full_name.to_lowercase().contains("apocrypha")
            {
                full_name = format!("{} with Apocrypha", full_name);
            }
            imp.compact_pill_button.set_tooltip_text(Some(&format!(
                "{} · {full_name} ({})",
                tr_reference(&reference),
                tr("Ctrl+J")
            )));
        }
    }

    fn header_font_box_natural_width(&self) -> i32 {
        let imp = self.imp();
        if imp.header_font_box.property::<bool>("visible") {
            let (_, w, _, _) = imp.header_font_box.measure(gtk::Orientation::Horizontal, -1);
            if w > 0 {
                imp.header_font_box_width.set(w);
                return w;
            }
        }
        let cached = imp.header_font_box_width.get();
        if cached > 0 {
            cached
        } else {
            // Fallback before first visible measurement
            128
        }
    }

    fn header_end_width_with_font_box(&self) -> i32 {
        let imp = self.imp();
        let mut end_w = self.header_font_box_natural_width() + 6;
        for w in [
            imp.search_button.upcast_ref::<gtk::Widget>(),
            imp.split_reader_toggle.upcast_ref::<gtk::Widget>(),
            imp.commentary_toggle.upcast_ref::<gtk::Widget>(),
            imp.primary_menu_button.upcast_ref::<gtk::Widget>(),
        ] {
            if w.property::<bool>("visible") {
                let (_, w_w, _, _) = w.measure(gtk::Orientation::Horizontal, -1);
                end_w += w_w + 6;
            }
        }
        // Account for window control buttons (close/maximize/minimize) on the right
        end_w + 40
    }

    pub fn has_room_for_header_font_box(&self, window_width: i32) -> bool {
        let imp = self.imp();
        let current_bible = imp.active_bible.borrow().clone();
        let test_content = adw::ButtonContent::builder()
            .icon_name("accessories-dictionary-symbolic")
            .label(&current_bible)
            .build();
        let test_btn = gtk::MenuButton::builder()
            .always_show_arrow(true)
            .child(&test_content)
            .build();
        let (_, btn_w, _, _) = test_btn.measure(gtk::Orientation::Horizontal, -1);

        let (_, sidebar_w, _, _) = imp.sidebar_toggle.measure(gtk::Orientation::Horizontal, -1);
        let history_extra = if imp.history_nav_box.property::<bool>("visible") {
            let (_, hw, _, _) = imp.history_nav_box.measure(gtk::Orientation::Horizontal, -1);
            hw + 6
        } else {
            0
        };
        let (_, nav_w, _, _) = imp.header_nav_box.measure(gtk::Orientation::Horizontal, -1);

        let end_w = self.header_end_width_with_font_box();
        let start_w = sidebar_w + history_extra + btn_w + 12;

        let max_side = start_w.max(end_w);
        let needed_width = max_side * 2 + nav_w + 24;

        window_width >= needed_width
    }

    pub fn has_room_for_header_bible_label(&self, full_name: &str, window_width: i32) -> bool {
        let imp = self.imp();
        if full_name.is_empty() {
            return false;
        }

        let test_content = adw::ButtonContent::builder()
            .icon_name("accessories-dictionary-symbolic")
            .label(full_name)
            .build();
        let test_btn = gtk::MenuButton::builder()
            .always_show_arrow(true)
            .child(&test_content)
            .build();
        let (_, btn_w, _, _) = test_btn.measure(gtk::Orientation::Horizontal, -1);

        let (_, sidebar_w, _, _) = imp.sidebar_toggle.measure(gtk::Orientation::Horizontal, -1);
        let history_extra = if imp.history_nav_box.property::<bool>("visible") {
            let (_, hw, _, _) = imp.history_nav_box.measure(gtk::Orientation::Horizontal, -1);
            hw + 6
        } else {
            0
        };
        let (_, nav_w, _, _) = imp.header_nav_box.measure(gtk::Orientation::Horizontal, -1);

        let end_w = self.header_end_width_with_font_box();
        let start_w = sidebar_w + history_extra + btn_w + 12;

        let max_side = start_w.max(end_w);
        let needed_width = max_side * 2 + nav_w + 24;

        window_width >= needed_width
    }

    pub fn header_bible_button_label(&self) -> String {
        self.imp().header_bible_button_content.label().to_string()
    }

    pub fn update_header_bible_button_label_for_width(&self, width: i32) {
        let imp = self.imp();
        if imp.is_compact_layout.get() {
            return;
        }
        if imp.split_view_enabled.get() {
            if imp.header_font_box.property::<bool>("visible") {
                imp.header_font_box.set_visible(false);
            }
            self.set_primary_menu_font_mode(PrimaryMenuFontMode::FontOnly);
            return;
        }

        let w = width.max(700);
        let font_fits = self.has_room_for_header_font_box(w);
        if imp.header_font_box.property::<bool>("visible") != font_fits {
            imp.header_font_box.set_visible(font_fits);
        }
        let target_menu_mode = if font_fits {
            PrimaryMenuFontMode::None
        } else {
            PrimaryMenuFontMode::FontAndSize
        };
        self.set_primary_menu_font_mode(target_menu_mode);

        let current_bible = imp.active_bible.borrow().clone();
        let mut full_name = {
            let mgr = imp.sword_mgr.borrow();
            let bibles = mgr.list_modules(Some(crate::backend::module::ModuleType::Bible));
            bibles
                .into_iter()
                .find(|b| b.name == current_bible)
                .map(|b| Self::clean_bible_full_name(&b.description))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| current_bible.clone())
        };

        if current_bible.eq_ignore_ascii_case("KJVA")
            && !full_name.to_lowercase().contains("apocrypha")
        {
            full_name = format!("{} with Apocrypha", full_name);
        }

        let has_room = font_fits && self.has_room_for_header_bible_label(&full_name, w);

        let target_label = if has_room {
            full_name.as_str()
        } else {
            current_bible.as_str()
        };

        if imp.header_bible_button_content.label().as_str() != target_label {
            imp.header_bible_button_content.set_label(target_label);
        }
    }

    pub fn update_header_bible_button_label(&self) {
        let w = self.current_window_width();
        self.update_header_bible_button_label_for_width(w);
    }

    fn show_bookmark_color_popover(
        &self,
        parent: &gtk::Widget,
        bm_id: i64,
        bm_vk: &VerseKey,
        current_color: &str,
        pointing_to: Option<gtk::gdk::Rectangle>,
    ) {
        let popover = gtk::Popover::new();
        popover.set_parent(parent);
        if let Some(rect) = pointing_to {
            popover.set_pointing_to(Some(&rect));
            popover.set_has_arrow(false);
        }
        popover.connect_closed(|p| {
            p.unparent();
        });

        let colors_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        let norm_current = normalize_bookmark_color(current_color);

        for &(color_id, color_name) in BOOKMARK_COLORS {
            let color_btn = gtk::Button::builder()
                .has_frame(false)
                .build();
            let color_row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .build();
            let swatch = gtk::Box::builder()
                .valign(gtk::Align::Center)
                .build();
            swatch.add_css_class("bookmark-color-swatch");
            swatch.add_css_class(&format!("swatch-{}", color_id));

            let lbl = gtk::Label::new(Some(&tr(color_name)));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);

            color_row.append(&swatch);
            color_row.append(&lbl);

            if norm_current == color_id {
                let check = gtk::Image::from_icon_name("object-select-symbolic");
                color_row.append(&check);
            }

            color_btn.set_child(Some(&color_row));

            let win_color = self.clone();
            let popover_color = popover.clone();
            let vk_color = bm_vk.clone();
            color_btn.connect_clicked(move |_| {
                win_color
                    .imp()
                    .user_data
                    .borrow()
                    .update_bookmark_color(bm_id, color_id);
                win_color.populate_bookmarks();
                win_color.update_verse_bookmark_indicator(&vk_color, Some(color_id));
                popover_color.popdown();
            });
            colors_box.append(&color_btn);
        }

        colors_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let del_btn = gtk::Button::builder().has_frame(false).build();
        del_btn.add_css_class("destructive-action");
        let del_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        del_row.append(&gtk::Image::from_icon_name("user-trash-symbolic"));
        let del_lbl = gtk::Label::new(Some(&tr("Delete Bookmark")));
        del_lbl.set_xalign(0.0);
        del_lbl.set_hexpand(true);
        del_row.append(&del_lbl);
        del_btn.set_child(Some(&del_row));

        let win_del = self.clone();
        let popover_del = popover.clone();
        let vk_del = bm_vk.clone();
        del_btn.connect_clicked(move |_| {
            let bm_title = vk_del.display_label();
            win_del.imp().user_data.borrow().delete_bookmark(bm_id);
            win_del.populate_bookmarks();
            win_del.update_verse_bookmark_indicator(&vk_del, None);
            win_del.show_toast(&tr_fmt("Removed bookmark for {}", &[&bm_title]));
            popover_del.popdown();
        });
        colors_box.append(&del_btn);

        popover.set_child(Some(&colors_box));
        popover.popup();
    }

    fn build_bookmark_row(&self, bm: &Bookmark, verse_excerpt: Option<&str>) -> adw::ActionRow {
        let short_date = crate::backend::user_data::format_bookmark_short_date(&bm.created_at);
        let subtitle_text = verse_excerpt.unwrap_or(&short_date);
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&tr_reference(&bm.name)))
            .subtitle(glib::markup_escape_text(subtitle_text))
            .title_lines(1)
            .subtitle_lines(1)
            .activatable(true)
            .build();
        row.add_css_class("spatha-bm-row");

        let win = self.clone();
        let vk = bm.verse_key.clone();
        row.connect_activated(move |_| {
            win.set_active_passage(vk.clone());
        });

        let color_id = normalize_bookmark_color(&bm.color);
        let color_bar = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .build();
        color_bar.add_css_class("spatha-bm-color-bar");
        color_bar.add_css_class(&format!("swatch-{}", color_id));
        row.add_prefix(&color_bar);

        if verse_excerpt.is_some() {
            let date_lbl = gtk::Label::builder()
                .label(&short_date)
                .valign(gtk::Align::Center)
                .build();
            date_lbl.add_css_class("spatha-bm-date-label");
            row.add_suffix(&date_lbl);
        }

        let bm_id = bm.id;
        let more_btn = gtk::Button::builder()
            .icon_name("view-more-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text(tr("Bookmark options"))
            .build();
        more_btn.add_css_class("flat");
        more_btn.add_css_class("circular");

        let win_more = self.clone();
        let bm_vk_more = bm.verse_key.clone();
        more_btn.connect_clicked(move |btn| {
            win_more.show_bookmark_color_popover(
                btn.upcast_ref::<gtk::Widget>(),
                bm_id,
                &bm_vk_more,
                color_id,
                None,
            );
        });
        row.add_suffix(&more_btn);

        let right_click = gtk::GestureClick::builder().button(3).build();
        let win_rc = self.clone();
        let row_rc = row.clone();
        let bm_vk_rc = bm.verse_key.clone();
        right_click.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            win_rc.show_bookmark_color_popover(
                row_rc.upcast_ref::<gtk::Widget>(),
                bm_id,
                &bm_vk_rc,
                color_id,
                Some(gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)),
            );
        });
        row.add_controller(right_click);

        row
    }

    pub fn set_bookmarks_sort_by_date(&self, by_date: bool, ascending: bool) {
        let imp = self.imp();
        imp.bookmarks_sort_by_date.set(by_date);
        imp.bookmarks_date_ascending.set(ascending);
        let label = if ascending {
            tr("Date ↑")
        } else {
            tr("Date ↓")
        };
        imp.bookmarks_sort_date_btn.set_label(&label);
        imp.bookmarks_sort_color_btn.set_active(!by_date);
        imp.bookmarks_sort_date_btn.set_active(by_date);
        self.populate_bookmarks();
    }

    pub fn populate_bookmarks(&self) {
        let imp = self.imp();
        let bookmarks = imp.user_data.borrow().get_bookmarks();
        self.update_bookmark_buttons_state();

        while let Some(child) = imp.bookmarks_container.first_child() {
            imp.bookmarks_container.remove(&child);
        }

        if !imp.is_updating_bookmarks_sort.get() {
            imp.is_updating_bookmarks_sort.set(true);
            let by_date = imp.bookmarks_sort_by_date.get();
            imp.bookmarks_sort_color_btn.set_active(!by_date);
            imp.bookmarks_sort_date_btn.set_active(by_date);
            let label = if imp.bookmarks_date_ascending.get() {
                tr("Date ↑")
            } else {
                tr("Date ↓")
            };
            imp.bookmarks_sort_date_btn.set_label(&label);
            imp.is_updating_bookmarks_sort.set(false);
        }

        if bookmarks.is_empty() {
            let group = adw::PreferencesGroup::new();
            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .build();
            list.add_css_class("boxed-list");

            let row = adw::ActionRow::builder()
                .title(tr("No Bookmarks Yet"))
                .subtitle(tr("Use Ctrl+D to bookmark scripture"))
                .build();
            list.append(&row);
            group.add(&list);
            imp.bookmarks_container.append(&group);
            return;
        }

        let active_bible = imp.active_bible.borrow().clone();
        let can_load_excerpts = !active_bible.is_empty()
            && !imp.sword_mgr.borrow().is_module_locked(&active_bible);
        let mut chapter_cache: std::collections::HashMap<(String, u32), Vec<(u32, String)>> =
            std::collections::HashMap::new();
        let mut lookup_excerpt = |vk: &VerseKey| -> Option<String> {
            if !can_load_excerpts {
                return None;
            }
            let verses = chapter_cache
                .entry((vk.book.clone(), vk.chapter))
                .or_insert_with(|| {
                    crate::backend::sample_data::get_chapter_verses(
                        &active_bible,
                        &vk.book,
                        vk.chapter,
                    )
                });
            let (_, raw) = verses.iter().find(|(num, _)| *num == vk.verse)?;
            let cleaned = crate::backend::bible_db::clean_verse_text(raw);
            let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
            (!collapsed.is_empty()).then_some(collapsed)
        };

        if imp.bookmarks_sort_by_date.get() {
            let ascending = imp.bookmarks_date_ascending.get();
            let mut sorted_bookmarks = bookmarks;
            if ascending {
                sorted_bookmarks.sort_by(|a, b| {
                    a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id))
                });
            } else {
                sorted_bookmarks.sort_by(|a, b| {
                    b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id))
                });
            }

            let mut groups: Vec<(String, Vec<Bookmark>)> = Vec::new();
            for bm in sorted_bookmarks {
                let (_, _, label) = parse_bookmark_year_month(&bm.created_at);
                if let Some((cur_label, list)) = groups.last_mut() {
                    if *cur_label == label {
                        list.push(bm);
                        continue;
                    }
                }
                groups.push((label, vec![bm]));
            }

            for (month_name, group_bookmarks) in groups {
                if group_bookmarks.is_empty() {
                    continue;
                }

                let date_section = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(6)
                    .build();
                date_section.add_css_class("book-notes-chapter-section");
                date_section.add_css_class("bookmark-date-section");

                let divider_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Center)
                    .margin_top(4)
                    .margin_bottom(2)
                    .build();
                divider_box.add_css_class("book-notes-chapter-divider");

                let date_label = gtk::Label::builder()
                    .label(&month_name)
                    .xalign(0.0)
                    .build();
                date_label.add_css_class("heading");
                date_label.add_css_class("book-notes-chapter-heading");

                let count_label = gtk::Label::builder()
                    .label(&group_bookmarks.len().to_string())
                    .valign(gtk::Align::Center)
                    .build();
                count_label.add_css_class("spatha-section-count");

                let sep = gtk::Separator::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .hexpand(true)
                    .valign(gtk::Align::Center)
                    .build();

                divider_box.append(&date_label);
                divider_box.append(&count_label);
                divider_box.append(&sep);
                date_section.append(&divider_box);

                let list = gtk::ListBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .build();
                list.add_css_class("boxed-list");

                for bm in group_bookmarks {
                    let excerpt = lookup_excerpt(&bm.verse_key);
                    let row = self.build_bookmark_row(&bm, excerpt.as_deref());
                    list.append(&row);
                }

                date_section.append(&list);
                imp.bookmarks_container.append(&date_section);
            }
        } else {
            for &(color_id, color_name) in BOOKMARK_COLORS {
                let group_bookmarks: Vec<_> = bookmarks
                    .iter()
                    .filter(|bm| normalize_bookmark_color(&bm.color) == color_id)
                    .collect();
                if group_bookmarks.is_empty() {
                    continue;
                }

                let color_section = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(6)
                    .build();
                color_section.add_css_class("book-notes-chapter-section");
                color_section.add_css_class("bookmark-color-section");

                let divider_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .valign(gtk::Align::Center)
                    .margin_top(4)
                    .margin_bottom(2)
                    .build();
                divider_box.add_css_class("book-notes-chapter-divider");

                let color_label = gtk::Label::builder()
                    .label(tr(color_name))
                    .xalign(0.0)
                    .build();
                color_label.add_css_class("heading");
                color_label.add_css_class("book-notes-chapter-heading");

                let count_label = gtk::Label::builder()
                    .label(&group_bookmarks.len().to_string())
                    .valign(gtk::Align::Center)
                    .build();
                count_label.add_css_class("spatha-section-count");

                let sep = gtk::Separator::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .hexpand(true)
                    .valign(gtk::Align::Center)
                    .build();

                divider_box.append(&color_label);
                divider_box.append(&count_label);
                divider_box.append(&sep);
                color_section.append(&divider_box);

                let list = gtk::ListBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .build();
                list.add_css_class("boxed-list");

                for bm in group_bookmarks {
                    let excerpt = lookup_excerpt(&bm.verse_key);
                    let row = self.build_bookmark_row(bm, excerpt.as_deref());
                    list.append(&row);
                }

                color_section.append(&list);
                imp.bookmarks_container.append(&color_section);
            }
        }
    }

    fn restore_window_state(&self) {
        let imp = self.imp();
        let width = imp.settings.int("window-width").max(380);
        let height = imp.settings.int("window-height").max(400);
        let is_maximized = imp.settings.boolean("is-maximized");

        self.set_default_size(width, height);
        if is_maximized {
            self.maximize();
        }

        let split_linked = imp.settings.boolean("split-view-linked");
        self.set_split_view_linked(split_linked);

        let split_enabled = imp.settings.boolean("split-view-enabled");
        self.set_split_view_enabled(split_enabled);

        let saved_scheme = if imp.settings.user_value("color-scheme").is_none() {
            "system".to_string()
        } else {
            imp.settings.string("color-scheme").to_string()
        };
        self.apply_color_scheme(&saved_scheme);

        let saved_font = imp.settings.string("font-family");
        self.apply_font_family(&saved_font);

        let saved_com_font = imp.settings.string("commentary-font-family");
        self.apply_commentary_font_family(&saved_com_font);

        let red_letter_enabled = imp.settings.boolean("show-red-letter-words");
        self.apply_red_letter_enabled(red_letter_enabled);

        let saved_accent = imp.settings.string("accent-color");
        self.apply_accent_color(&saved_accent);

        let use_desktop_accent = imp.settings.boolean("use-desktop-accent-color");
        self.apply_desktop_accent_enabled(use_desktop_accent);

        let saved_commentary = imp.settings.string("active-commentary").to_string();
        *imp.active_commentary.borrow_mut() = saved_commentary;

        let commentary_visible = imp.settings.boolean("commentary-sidebar-visible");
        set_sidebar_shown(&imp.commentary_split_view, commentary_visible);
        imp.commentary_toggle.set_active(commentary_visible);

        if let Some(ref panel) = *imp.commentary_panel.borrow() {
            let scale = imp.commentary_font_size.get() as f64 / 18.0;
            panel.set_font_scale(scale);
        }
        self.update_font_buttons_sensitivity();

        self.clamp_sidebar_for_allocated_width(width);
        self.initialize_navigation_history();
    }

    fn now_history_ms(&self) -> u64 {
        if let Some(override_ms) = self.imp().history_clock_override_ms.get() {
            override_ms
        } else {
            (glib::monotonic_time().max(0) / 1000) as u64
        }
    }

    #[cfg(test)]
    pub fn set_history_clock_ms(&self, ms: Option<u64>) {
        self.imp().history_clock_override_ms.set(ms);
    }

    pub fn is_history_persistence_enabled(&self) -> bool {
        self.imp().settings.boolean("persist-navigation-history")
    }

    pub fn initialize_navigation_history(&self) {
        let imp = self.imp();
        let now_ms = self.now_history_ms();
        let pri_vk = imp.active_verse.borrow().clone();
        let sec_vk = imp.secondary_verse.borrow().clone();

        if self.is_history_persistence_enabled() {
            let ud = imp.user_data.borrow();
            let pri_hist = match ud.load_navigation_history("primary") {
                Some((entries, cursor)) => {
                    NavigationHistory::from_persisted(entries, cursor, pri_vk, now_ms)
                }
                None => NavigationHistory::new(pri_vk, now_ms),
            };
            let sec_hist = match ud.load_navigation_history("secondary") {
                Some((entries, cursor)) => {
                    NavigationHistory::from_persisted(entries, cursor, sec_vk, now_ms)
                }
                None => NavigationHistory::new(sec_vk, now_ms),
            };
            *imp.primary_history.borrow_mut() = pri_hist;
            *imp.secondary_history.borrow_mut() = sec_hist;
        } else {
            *imp.primary_history.borrow_mut() = NavigationHistory::new(pri_vk, now_ms);
            *imp.secondary_history.borrow_mut() = NavigationHistory::new(sec_vk, now_ms);
        }
        self.update_history_buttons_state();
    }

    pub fn persist_navigation_history_if_enabled(&self) {
        if !self.is_history_persistence_enabled() {
            return;
        }
        let imp = self.imp();
        let ud = imp.user_data.borrow();
        let pri = imp.primary_history.borrow();
        ud.save_navigation_history("primary", pri.entries(), pri.cursor());
        let sec = imp.secondary_history.borrow();
        ud.save_navigation_history("secondary", sec.entries(), sec.cursor());
    }

    fn history_targets_secondary(&self) -> bool {
        let imp = self.imp();
        imp.split_view_enabled.get()
            && !imp.split_view_linked.get()
            && imp.last_focused_secondary.get()
    }

    fn record_pane_history(&self, is_secondary: bool, vk: &VerseKey, kind: NavigationKind) {
        let now_ms = self.now_history_ms();
        {
            let mut hist = if is_secondary {
                self.imp().secondary_history.borrow_mut()
            } else {
                self.imp().primary_history.borrow_mut()
            };
            hist.record_navigation(vk.clone(), kind, now_ms);
        }
        self.update_history_buttons_state();
        self.persist_navigation_history_if_enabled();
    }

    fn update_current_history_verse(&self, is_secondary: bool, verse: u32) {
        {
            let mut hist = if is_secondary {
                self.imp().secondary_history.borrow_mut()
            } else {
                self.imp().primary_history.borrow_mut()
            };
            hist.update_current_verse(verse);
        }
        self.update_history_buttons_state();
    }

    fn mark_current_history_interacted_for_verse(&self, vk: &VerseKey) {
        let imp = self.imp();
        let pri_cur = imp.active_verse.borrow().clone();
        if pri_cur.book == vk.book && pri_cur.chapter == vk.chapter {
            imp.primary_history.borrow_mut().mark_interacted();
        }
        if imp.split_view_enabled.get() && !imp.split_view_linked.get() {
            let sec_cur = imp.secondary_verse.borrow().clone();
            if sec_cur.book == vk.book && sec_cur.chapter == vk.chapter {
                imp.secondary_history.borrow_mut().mark_interacted();
            }
        }
    }

    pub fn navigate_history_back(&self) -> bool {
        let is_sec = self.history_targets_secondary();
        let now_ms = self.now_history_ms();
        let target = if is_sec {
            self.imp().secondary_history.borrow_mut().go_back(now_ms)
        } else {
            self.imp().primary_history.borrow_mut().go_back(now_ms)
        };
        if let Some(vk) = target {
            self.apply_history_target(is_sec, vk);
            self.update_history_buttons_state();
            self.persist_navigation_history_if_enabled();
            true
        } else {
            false
        }
    }

    pub fn navigate_history_forward(&self) -> bool {
        let is_sec = self.history_targets_secondary();
        let now_ms = self.now_history_ms();
        let target = if is_sec {
            self.imp().secondary_history.borrow_mut().go_forward(now_ms)
        } else {
            self.imp().primary_history.borrow_mut().go_forward(now_ms)
        };
        if let Some(vk) = target {
            self.apply_history_target(is_sec, vk);
            self.update_history_buttons_state();
            self.persist_navigation_history_if_enabled();
            true
        } else {
            false
        }
    }

    pub fn navigate_history_to_index(&self, target_idx: usize, is_secondary: bool) -> bool {
        let now_ms = self.now_history_ms();
        let target = if is_secondary {
            self.imp()
                .secondary_history
                .borrow_mut()
                .go_to_index(target_idx, now_ms)
        } else {
            self.imp()
                .primary_history
                .borrow_mut()
                .go_to_index(target_idx, now_ms)
        };
        if let Some(vk) = target {
            self.apply_history_target(is_secondary, vk);
            self.update_history_buttons_state();
            self.persist_navigation_history_if_enabled();
            true
        } else {
            false
        }
    }

    fn apply_history_target(&self, is_secondary: bool, vk: VerseKey) {
        let imp = self.imp();
        if is_secondary {
            let cur = imp.secondary_verse.borrow().clone();
            if cur.book == vk.book && cur.chapter == vk.chapter {
                let label = vk.to_string();
                *imp.secondary_verse.borrow_mut() = vk.clone();
                set_passage_button_label(&imp.secondary_passage_button, &label);
                let _ = imp.settings.set_string("secondary-verse-key", &label);
                if let Some(ref panel) = *imp.study_panel.borrow() {
                    panel.set_active_verse(&vk);
                }
                if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                    sec_reader.scroll_to_verse(vk.verse);
                }
                self.refresh_commentary_display();
                self.update_bookmark_buttons_state();
                self.mark_state_changed();
            } else {
                self.set_secondary_passage_internal(vk, 0, false, HistoryRecording::Skip);
            }
        } else {
            let cur = imp.active_verse.borrow().clone();
            if cur.book == vk.book && cur.chapter == vk.chapter {
                let label = vk.to_string();
                *imp.active_verse.borrow_mut() = vk.clone();
                self.sync_unified_pill_label();
                set_passage_button_label(&imp.primary_passage_button, &label);
                let _ = imp.settings.set_string("active-verse-key", &label);
                if let Some(ref panel) = *imp.study_panel.borrow() {
                    panel.set_active_verse(&vk);
                }
                if let Some(ref reader) = *imp.reader_view.borrow() {
                    reader.scroll_to_verse(vk.verse);
                }
                if imp.split_view_linked.get() {
                    *imp.secondary_verse.borrow_mut() = vk.clone();
                    set_passage_button_label(&imp.secondary_passage_button, &label);
                    let _ = imp.settings.set_string("secondary-verse-key", &label);
                    if imp.split_view_enabled.get() {
                        if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                            sec_reader.scroll_to_verse(vk.verse);
                        }
                    }
                }
                self.refresh_commentary_display();
                self.update_bookmark_buttons_state();
                self.mark_state_changed();
            } else {
                self.set_active_passage_internal(vk, 0, false, HistoryRecording::Skip);
            }
        }
    }

    pub fn update_history_buttons_state(&self) {
        let imp = self.imp();
        let targets_secondary = self.history_targets_secondary();
        let (can_back, back_vk, can_fwd, fwd_vk) = {
            let hist = if targets_secondary {
                imp.secondary_history.borrow()
            } else {
                imp.primary_history.borrow()
            };
            (
                hist.can_go_back(),
                hist.peek_back().cloned(),
                hist.can_go_forward(),
                hist.peek_forward().cloned(),
            )
        };

        imp.history_back_button.set_sensitive(can_back);
        imp.history_forward_button.set_sensitive(can_fwd);
        if let Some(ref btn) = *imp.menu_history_back_button.borrow() {
            btn.set_sensitive(can_back);
        }
        if let Some(ref btn) = *imp.menu_history_forward_button.borrow() {
            btn.set_sensitive(can_fwd);
        }

        let unlinked_split = imp.split_view_enabled.get() && !imp.split_view_linked.get();
        let pane_label = if targets_secondary {
            tr("Right Pane")
        } else {
            tr("Left Pane")
        };

        let back_tooltip = match back_vk {
            Some(vk) => {
                let ref_str = vk.display_label();
                if unlinked_split {
                    tr_fmt("Back to {} — {} (Hold for history)", &[&ref_str, &pane_label])
                } else {
                    tr_fmt("Back to {} (Hold for history)", &[&ref_str])
                }
            }
            None => tr("No Back History"),
        };
        imp.history_back_button.set_tooltip_text(Some(&back_tooltip));

        let fwd_tooltip = match fwd_vk {
            Some(vk) => {
                let ref_str = vk.display_label();
                if unlinked_split {
                    tr_fmt("Forward to {} — {} (Hold for history)", &[&ref_str, &pane_label])
                } else {
                    tr_fmt("Forward to {} (Hold for history)", &[&ref_str])
                }
            }
            None => tr("No Forward History"),
        };
        imp.history_forward_button.set_tooltip_text(Some(&fwd_tooltip));
        self.refresh_history_swipe_targets(false);
    }

    pub fn swipe_navigates_history(&self) -> bool {
        self.imp().settings.string("swipe-gesture").as_str() == "history"
    }

    /// Sends each reader the pages a two-finger swipe should reveal in history mode:
    /// the Back entry (swipe right) and the Forward entry (swipe left). In chapter mode
    /// this just tells the readers to use their previous/next chapters.
    /// Rendering is skipped when nothing changed, unless `force` is set.
    pub fn refresh_history_swipe_targets(&self, force: bool) {
        let imp = self.imp();
        let history_mode = self.swipe_navigates_history();
        let linked = imp.split_view_linked.get();

        let readers = [
            (0usize, imp.reader_view.borrow().clone(), false),
            (1usize, imp.secondary_reader_view.borrow().clone(), true),
        ];
        for (slot, reader, is_secondary_reader) in readers {
            let Some(reader) = reader else { continue };
            let bible = if is_secondary_reader {
                imp.secondary_bible.borrow().clone()
            } else {
                imp.active_bible.borrow().clone()
            };
            // Back/Forward pages are always sent: the header buttons animate with them
            // even when two-finger swipes change chapters.
            let (back_vk, fwd_vk) = {
                // A linked secondary pane follows the primary pane's history.
                let hist = if is_secondary_reader && !linked {
                    imp.secondary_history.borrow()
                } else {
                    imp.primary_history.borrow()
                };
                (hist.peek_back().cloned(), hist.peek_forward().cloned())
            };
            let key = HistorySwipeTargetsKey {
                history_mode,
                bible: bible.clone(),
                back: back_vk.clone(),
                forward: fwd_vk.clone(),
            };
            if !force && imp.history_swipe_targets_sent.borrow()[slot].as_ref() == Some(&key) {
                continue;
            }
            let build = |vk: &VerseKey| {
                let mut data = self.build_adjacent_chapter_data(&bible, vk);
                data.verse = vk.verse.max(1);
                data
            };
            let back = back_vk.as_ref().map(build);
            let forward = fwd_vk.as_ref().map(build);
            reader.set_history_swipe_targets(history_mode, back, forward);
            imp.history_swipe_targets_sent.borrow_mut()[slot] = Some(key);
        }
    }

    /// Goes Back or Forward from a button, shortcut or mouse button, sliding the page
    /// like a swipe when the reader can. The navigation itself happens once the slide
    /// lands (via `history-swipe-committed`); otherwise it happens right away.
    pub fn request_history_step(&self, forward: bool) {
        let imp = self.imp();
        let is_sec = self.history_targets_secondary();
        let can_step = {
            let hist = if is_sec {
                imp.secondary_history.borrow()
            } else {
                imp.primary_history.borrow()
            };
            if forward {
                hist.can_go_forward()
            } else {
                hist.can_go_back()
            }
        };
        if !can_step {
            return;
        }

        let delta = if forward { 1 } else { -1 };
        let split = imp.split_view_enabled.get();
        let primary = imp.reader_view.borrow().clone();
        let secondary = if split {
            imp.secondary_reader_view.borrow().clone()
        } else {
            None
        };

        let animated = if is_sec {
            secondary.as_ref().is_some_and(|r| r.animate_history_step(delta, true))
        } else {
            let ok = primary.as_ref().is_some_and(|r| r.animate_history_step(delta, true));
            if ok && imp.split_view_linked.get() {
                // A linked right pane slides along; the left pane reports the commit.
                if let Some(ref sec) = secondary {
                    sec.animate_history_step(delta, false);
                }
            }
            ok
        };

        if !animated {
            if forward {
                self.navigate_history_forward();
            } else {
                self.navigate_history_back();
            }
        }
    }

    /// Handles a committed history slide (swipe or button): delta -1 goes Back, +1 goes Forward.
    pub fn commit_history_from_swipe(&self, delta: i32, from_secondary: bool) {
        if delta != 1 && delta != -1 {
            return;
        }
        let imp = self.imp();
        let is_sec = from_secondary && imp.split_view_enabled.get() && !imp.split_view_linked.get();
        let now_ms = self.now_history_ms();
        let target = {
            let mut hist = if is_sec {
                imp.secondary_history.borrow_mut()
            } else {
                imp.primary_history.borrow_mut()
            };
            if delta > 0 {
                hist.go_forward(now_ms)
            } else {
                hist.go_back(now_ms)
            }
        };
        let Some(vk) = target else {
            return;
        };

        let cur = if is_sec {
            imp.secondary_verse.borrow().clone()
        } else {
            imp.active_verse.borrow().clone()
        };
        let same_chapter = cur.book == vk.book && cur.chapter == vk.chapter;

        self.apply_history_target(is_sec, vk);

        if same_chapter {
            // The reader already shows the promoted page; restore the chapter neighbors
            // used by the overscroll buttons, which the history swipe cleared.
            if is_sec {
                self.refresh_secondary_adjacent_chapters();
            } else {
                self.refresh_primary_adjacent_chapters();
                if imp.split_view_enabled.get() && imp.split_view_linked.get() {
                    self.refresh_secondary_adjacent_chapters();
                }
            }
        }
        self.update_history_buttons_state();
        self.persist_navigation_history_if_enabled();
    }

    pub fn build_history_popover(&self, is_forward: bool) -> Option<gtk::Popover> {
        let imp = self.imp();
        let target_secondary = self.history_targets_secondary();
        let items = {
            let hist_ref = if target_secondary {
                imp.secondary_history.borrow()
            } else {
                imp.primary_history.borrow()
            };
            if is_forward {
                hist_ref.forward_items(HISTORY_DROPDOWN_LIMIT)
            } else {
                hist_ref.back_items(HISTORY_DROPDOWN_LIMIT)
            }
        };

        if items.is_empty() {
            return None;
        }

        let parent_btn: &gtk::Button = if is_forward {
            &imp.history_forward_button
        } else {
            &imp.history_back_button
        };

        let popover = gtk::Popover::new();
        popover.set_parent(parent_btn.upcast_ref::<gtk::Widget>());
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_has_arrow(true);
        popover.add_css_class("spatha-history-popover");
        popover.connect_closed(|p| {
            p.unparent();
        });

        let container = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        let base_title = if is_forward {
            tr("Forward History")
        } else {
            tr("Recent Passages")
        };
        let header_text = if imp.split_view_enabled.get() && !imp.split_view_linked.get() {
            let pane_name = if target_secondary {
                tr("Right Pane")
            } else {
                tr("Left Pane")
            };
            format!("{} · {}", base_title, pane_name)
        } else {
            base_title
        };
        let header_label = gtk::Label::new(Some(&header_text));
        header_label.set_xalign(0.0);
        header_label.add_css_class("spatha-history-popover-header");
        container.append(&header_label);

        for (idx, vk) in items {
            let row_btn = gtk::Button::new();
            row_btn.add_css_class("flat");
            row_btn.add_css_class("spatha-history-item-btn");

            let label = gtk::Label::new(Some(&vk.display_label()));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            row_btn.set_child(Some(&label));

            let win_item = self.clone();
            let popover_item = popover.clone();
            row_btn.connect_clicked(move |_| {
                popover_item.popdown();
                win_item.navigate_history_to_index(idx, target_secondary);
            });
            container.append(&row_btn);
        }

        popover.set_child(Some(&container));
        Some(popover)
    }

    pub fn show_history_popover(&self, is_forward: bool) {
        if let Some(popover) = self.build_history_popover(is_forward) {
            popover.popup();
        }
    }

    fn attach_history_button_handlers(&self, button: &gtk::Button, is_forward: bool) {
        let suppress_next_click = Rc::new(Cell::new(false));

        let primary_press = gtk::GestureClick::builder()
            .button(gdk::BUTTON_PRIMARY)
            .build();
        primary_press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let suppress_reset = suppress_next_click.clone();
        primary_press.connect_pressed(move |_, _, _, _| {
            suppress_reset.set(false);
        });
        button.add_controller(primary_press);

        let long_press = gtk::GestureLongPress::new();
        long_press.set_delay_factor(0.75);
        long_press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_lp = self.clone();
        let btn_lp = button.clone();
        let suppress_lp = suppress_next_click.clone();
        long_press.connect_pressed(move |gesture, _, _| {
            if !btn_lp.is_sensitive() {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            suppress_lp.set(true);
            win_lp.show_history_popover(is_forward);
        });
        button.add_controller(long_press);

        let right_click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let win_rc = self.clone();
        let btn_rc = button.clone();
        right_click.connect_pressed(move |gesture, _, _, _| {
            if !btn_rc.is_sensitive() {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            win_rc.show_history_popover(is_forward);
        });
        button.add_controller(right_click);

        let win_click = self.clone();
        let suppress_click = suppress_next_click;
        button.connect_clicked(move |_| {
            if suppress_click.replace(false) {
                return;
            }
            win_click.request_history_step(is_forward);
        });
    }

    pub fn capture_state_snapshot(&self) -> AppStateSnapshot {
        let imp = self.imp();
        let (width, height) = if self.is_maximized() {
            self.default_size()
        } else {
            let (w, h) = self.default_size();
            let cur_w = self.width();
            let cur_h = self.height();
            (
                if cur_w > 0 { cur_w.max(700) } else { w.max(700) },
                if cur_h > 0 { cur_h.max(400) } else { h.max(400) },
            )
        };
        let font_scale_bits = (imp.current_font_size.get() as f64 / 18.0 * 1000.0).round() as u64;
        let sec_font_scale_bits = (imp.secondary_font_size.get() as f64 / 18.0 * 1000.0).round() as u64;
        let com_font_scale_bits = (imp.commentary_font_size.get() as f64 / 18.0 * 1000.0).round() as u64;
        let sidebar_frac_bits = (imp.split_view.sidebar_width_fraction() * 1000.0).round() as u64;

        AppStateSnapshot {
            window_width: width,
            window_height: height,
            is_maximized: self.is_maximized(),
            active_bible: imp.active_bible.borrow().clone(),
            active_verse_key: imp.active_verse.borrow().to_string(),
            secondary_bible: imp.secondary_bible.borrow().clone(),
            secondary_verse_key: imp.secondary_verse.borrow().to_string(),
            split_view_enabled: imp.split_view_enabled.get(),
            split_view_linked: imp.split_view_linked.get(),
            font_scale_bits,
            secondary_font_scale_bits: sec_font_scale_bits,
            commentary_font_scale_bits: com_font_scale_bits,
            color_scheme: imp.current_color_scheme.borrow().to_str().to_string(),
            font_family: imp.current_font_family.borrow().clone(),
            commentary_font_family: imp.commentary_font_family.borrow().clone(),
            sidebar_width_fraction_bits: sidebar_frac_bits,
        }
    }

    pub fn mark_state_changed(&self) {
        let imp = self.imp();
        let snap = self.capture_state_snapshot();
        if imp.last_saved_state.borrow().as_ref() == Some(&snap) {
            return;
        }

        imp.state_dirty.set(true);

        if let Some(source) = imp.idle_save_source.borrow_mut().take() {
            source.remove();
        }

        let duration = imp.idle_timeout_duration.get();
        let obj_weak = self.downgrade();
        let source_id = glib::timeout_add_local(duration, move || {
            if let Some(win) = obj_weak.upgrade() {
                win.imp().idle_save_source.borrow_mut().take();
                win.save_app_state();
            }
            glib::ControlFlow::Break
        });
        *imp.idle_save_source.borrow_mut() = Some(source_id);
    }

    pub fn reset_idle_timer_if_dirty(&self) {
        let imp = self.imp();
        if imp.state_dirty.get() {
            if let Some(source) = imp.idle_save_source.borrow_mut().take() {
                source.remove();
            }
            let duration = imp.idle_timeout_duration.get();
            let obj_weak = self.downgrade();
            let source_id = glib::timeout_add_local(duration, move || {
                if let Some(win) = obj_weak.upgrade() {
                    win.imp().idle_save_source.borrow_mut().take();
                    win.save_app_state();
                }
                glib::ControlFlow::Break
            });
            *imp.idle_save_source.borrow_mut() = Some(source_id);
        }
    }

    pub fn is_state_dirty(&self) -> bool {
        self.imp().state_dirty.get()
    }

    pub fn set_idle_timeout_duration(&self, duration: std::time::Duration) {
        self.imp().idle_timeout_duration.set(duration);
    }

    pub fn save_app_state(&self) {
        let imp = self.imp();

        if let Some(source) = imp.idle_save_source.borrow_mut().take() {
            source.remove();
        }

        let snap = self.capture_state_snapshot();

        let is_state_same = imp.last_saved_state.borrow().as_ref() == Some(&snap);
        if is_state_same && !imp.state_dirty.get() {
            return;
        }

        if let Some(ref panel) = *imp.study_panel.borrow() {
            panel.save_current_note();
        }

        let _ = imp.settings.set_int("window-width", snap.window_width);
        let _ = imp.settings.set_int("window-height", snap.window_height);
        let _ = imp.settings.set_boolean("is-maximized", snap.is_maximized);
        let _ = imp.settings.set_string("active-bible", &snap.active_bible);
        let _ = imp.settings.set_string("active-verse-key", &snap.active_verse_key);
        let _ = imp.settings.set_string("secondary-bible", &snap.secondary_bible);
        let _ = imp.settings.set_string("secondary-verse-key", &snap.secondary_verse_key);
        let _ = imp.settings.set_boolean("split-view-enabled", snap.split_view_enabled);
        let _ = imp.settings.set_boolean("split-view-linked", snap.split_view_linked);
        let _ = imp.settings.set_double("font-scale", imp.current_font_size.get() as f64 / 18.0);
        let _ = imp.settings.set_double("secondary-font-scale", imp.secondary_font_size.get() as f64 / 18.0);
        let _ = imp.settings.set_double("commentary-font-scale", imp.commentary_font_size.get() as f64 / 18.0);
        let _ = imp.settings.set_string("color-scheme", &snap.color_scheme);
        let _ = imp.settings.set_string("font-family", &snap.font_family);
        let _ = imp.settings.set_string("commentary-font-family", &snap.commentary_font_family);
        self.persist_navigation_history_if_enabled();

        gio::Settings::sync();

        *imp.last_saved_state.borrow_mut() = Some(snap);
        imp.state_dirty.set(false);
        info!("Saved Spatha app state");
    }

    pub fn save_window_state(&self) {
        self.save_app_state();
    }

    fn setup_idle_state_saver(&self) {
        let initial_snap = self.capture_state_snapshot();
        *self.imp().last_saved_state.borrow_mut() = Some(initial_snap);
        self.imp().state_dirty.set(false);
        if let Some(source) = self.imp().idle_save_source.borrow_mut().take() {
            source.remove();
        }

        let obj_weak = self.downgrade();
        self.connect_notify_local(Some("default-width"), move |_, _| {
            if let Some(win) = obj_weak.upgrade() {
                win.clamp_sidebar_and_paned_for_width();
                win.mark_state_changed();
            }
        });

        let obj_weak = self.downgrade();
        self.connect_notify_local(Some("default-height"), move |_, _| {
            if let Some(win) = obj_weak.upgrade() {
                win.mark_state_changed();
            }
        });

        let obj_weak = self.downgrade();
        self.connect_notify_local(Some("maximized"), move |_, _| {
            if let Some(win) = obj_weak.upgrade() {
                win.mark_state_changed();
            }
        });

        let key_ctrl = gtk::EventControllerKey::new();
        let obj_weak = self.downgrade();
        key_ctrl.connect_key_pressed(move |_, _, _, _| {
            if let Some(win) = obj_weak.upgrade() {
                win.reset_idle_timer_if_dirty();
            }
            glib::Propagation::Proceed
        });
        self.add_controller(key_ctrl);

        let motion_ctrl = gtk::EventControllerMotion::new();
        let obj_weak = self.downgrade();
        motion_ctrl.connect_motion(move |_, _, _| {
            if let Some(win) = obj_weak.upgrade() {
                win.reset_idle_timer_if_dirty();
            }
        });
        self.add_controller(motion_ctrl);
    }

    fn setup_sidebar_resizing(&self) {
        let imp = self.imp();
        self.setup_split_view_resizing(
            &imp.split_view,
            &imp.sidebar_resize_handle,
            260.0,
            510.0,
            false,
        );
    }

    fn setup_commentary_resizing(&self) {
        let imp = self.imp();
        self.setup_split_view_resizing(
            &imp.commentary_split_view,
            &imp.commentary_resize_handle,
            280.0,
            540.0,
            true,
        );
    }

    fn setup_split_view_resizing(
        &self,
        split_view: &adw::OverlaySplitView,
        handle: &gtk::Separator,
        min_sidebar_w: f64,
        max_sidebar_w: f64,
        is_right_sidebar: bool,
    ) {
        handle.set_cursor_from_name(Some("col-resize"));

        let handle_clone = handle.clone();
        split_view.connect_collapsed_notify(move |sv| {
            handle_clone.set_visible(!sv.is_collapsed());
        });
        handle.set_visible(!split_view.is_collapsed());

        let drag = gtk::GestureDrag::new();
        let start_width = Rc::new(Cell::new(0.0f64));
        let start_win_x = Rc::new(Cell::new(0.0f64));
        let last_target_w = Rc::new(Cell::new(-1.0f64));

        let start_w_begin = start_width.clone();
        let start_x_begin = start_win_x.clone();
        let last_w_begin = last_target_w.clone();
        let handle_begin = handle.clone();
        let sv_begin = split_view.clone();
        let obj_weak = self.downgrade();

        drag.connect_drag_begin(move |_, start_x, start_y| {
            if let Some(win) = obj_weak.upgrade() {
                let cur_w = sv_begin
                    .sidebar()
                    .map(|s| s.width() as f64)
                    .unwrap_or(min_sidebar_w + 10.0);
                start_w_begin.set(cur_w);
                last_w_begin.set(cur_w);

                let win_x = handle_begin
                    .compute_point(&win, &gtk::graphene::Point::new(start_x as f32, start_y as f32))
                    .map(|p| p.x() as f64)
                    .unwrap_or(cur_w);
                start_x_begin.set(win_x);
            }
        });

        let start_w_update = start_width.clone();
        let start_x_update = start_win_x.clone();
        let last_w_update = last_target_w.clone();
        let handle_update = handle.clone();
        let sv_update = split_view.clone();
        let obj_weak = self.downgrade();
        drag.connect_drag_update(move |gesture, offset_x, offset_y| {
            if let Some(win) = obj_weak.upgrade() {
                let (start_x, start_y) = gesture.start_point().unwrap_or((0.0, 0.0));
                let cur_local_x = (start_x + offset_x) as f32;
                let cur_local_y = (start_y + offset_y) as f32;

                let cur_win_x = handle_update
                    .compute_point(&win, &gtk::graphene::Point::new(cur_local_x, cur_local_y))
                    .map(|p| p.x() as f64)
                    .unwrap_or_else(|| start_x_update.get() + offset_x);

                let delta_x = cur_win_x - start_x_update.get();
                let win_w = win.width().max(sv_update.width()).max(700) as f64;
                let min_content_w = win.effective_min_content_width();
                let other_sv = if is_right_sidebar {
                    &win.imp().split_view
                } else {
                    &win.imp().commentary_split_view
                };
                let other_docked_w = if other_sv.shows_sidebar() && !other_sv.is_collapsed() {
                    let (other_min, other_max, other_ref_w) = if is_right_sidebar {
                        (Self::MIN_LEFT_SIDEBAR_W, Self::MAX_LEFT_SIDEBAR_W, win_w)
                    } else {
                        let ref_w = {
                            let w = other_sv.width() as f64;
                            if w > 0.0 {
                                w
                            } else {
                                (win_w - start_w_update.get()).max(Self::MIN_RIGHT_SIDEBAR_W)
                            }
                        };
                        (
                            Self::MIN_RIGHT_SIDEBAR_W,
                            Self::effective_max_right_sidebar_width(ref_w),
                            ref_w,
                        )
                    };
                    Self::current_sidebar_width(other_sv, other_min, other_max, other_ref_w)
                } else {
                    0.0
                };

                let own_sv_w = {
                    let w = sv_update.width() as f64;
                    if w > 0.0 {
                        w
                    } else if is_right_sidebar {
                        (win_w - other_docked_w).max(min_sidebar_w)
                    } else {
                        win_w
                    }
                };

                let (target_w, fraction) = Self::compute_drag_resize_target(
                    start_w_update.get(),
                    delta_x,
                    win_w,
                    own_sv_w,
                    min_content_w,
                    other_docked_w,
                    min_sidebar_w,
                    max_sidebar_w,
                    is_right_sidebar,
                );

                if (target_w - last_w_update.get()).abs() >= 1.0 {
                    last_w_update.set(target_w);
                    sv_update.set_sidebar_width_fraction(fraction);
                    win.clamp_sidebar_for_allocated_width(win_w as i32);
                    win.mark_state_changed();
                }
            }
        });

        let obj_weak = self.downgrade();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(win) = obj_weak.upgrade() {
                win.mark_state_changed();
            }
        });

        handle.add_controller(drag);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests share the real GSettings store with the app. This puts a key back the way
    /// it was (an explicit value, or "unset" so the schema default applies) when the
    /// guard is dropped, including when an assertion panics part-way through a test.
    struct RestoreSettingOnDrop {
        settings: gio::Settings,
        key: &'static str,
        previous: Option<glib::Variant>,
    }

    impl RestoreSettingOnDrop {
        fn new(settings: &gio::Settings, key: &'static str) -> Self {
            Self {
                settings: settings.clone(),
                key,
                previous: settings.user_value(key),
            }
        }
    }

    impl Drop for RestoreSettingOnDrop {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => {
                    let _ = self.settings.set_value(self.key, value);
                }
                None => self.settings.reset(self.key),
            }
        }
    }

    #[test]
    fn test_split_view_same_translation_and_linking() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!("spatha_win_test_{}.db", glib::random_int()));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }
            win.populate_bookmarks();

            // 0. In single view at wide width, original topbar translation selector and topbar font box are visible,
            // while compact unified pill and floating reader dock are hidden.
            win.set_split_view_enabled(false);
            assert!(imp.header_bible_button.property::<bool>("visible"));
            assert!(imp.header_font_box.property::<bool>("visible"));
            assert!(imp.header_nav_box.property::<bool>("visible"));
            assert!(imp.split_reader_toggle.property::<bool>("visible"));
            assert!(!imp.compact_pill_button.property::<bool>("visible"));
            assert!(!imp.reader_dock.property::<bool>("visible"));
            assert!(!imp.toast_overlay.has_css_class("spatha-compact-toast"));
            assert_eq!(
                imp.header_font_box.next_sibling().as_ref(),
                Some(imp.search_button.upcast_ref::<gtk::Widget>()),
                "header_font_box should be immediately to the left of search_button"
            );
            assert_eq!(
                imp.search_button.next_sibling().as_ref(),
                Some(imp.split_reader_toggle.upcast_ref::<gtk::Widget>()),
                "search_button should be immediately to the left of split_reader_toggle"
            );
            assert!(imp.font_decrease_button.has_css_class("font-size-btn"));
            assert!(imp.font_increase_button.has_css_class("font-size-btn"));
            assert!(imp.font_increase_button.has_css_class("font-increase-btn"));
            assert!(imp.primary_font_increase_button.has_css_class("font-increase-btn"));
            assert!(imp.secondary_font_increase_button.has_css_class("font-increase-btn"));
            assert!(!imp.primary_pane_bar.property::<bool>("visible"));
            assert!(!imp.secondary_pane_box.property::<bool>("visible"));

            // 1. Enable split view and verify UI visibility
            win.set_split_view_enabled(true);
            win.set_split_view_linked(true);
            assert!(imp.split_view_enabled.get());
            assert!(imp.split_view_linked.get());
            // Topbar translation selector and topbar font box are hidden when split view is active
            assert!(!imp.header_bible_button.property::<bool>("visible"));
            assert!(!imp.header_font_box.property::<bool>("visible"));
            assert!(imp.primary_pane_bar.property::<bool>("visible"));
            assert!(imp.secondary_pane_box.property::<bool>("visible"));
            // Link panes button is in the secondary pane bar in wide mode
            assert!(imp
                .link_panes_toggle
                .is_ancestor(imp.secondary_pane_bar.upcast_ref::<gtk::Widget>()));
            assert!(imp.link_panes_toggle.property::<bool>("visible"));
            assert!(!imp.dock_link_toggle.property::<bool>("visible"));
            // Passage selectors are centered in each pane's sub-bar
            assert_eq!(
                imp.primary_pane_bar.center_widget().as_ref(),
                Some(imp.primary_pane_nav_box.upcast_ref::<gtk::Widget>())
            );
            assert_eq!(
                imp.secondary_pane_bar.center_widget().as_ref(),
                Some(imp.secondary_pane_nav_box.upcast_ref::<gtk::Widget>())
            );
            assert!(imp.header_nav_box.property::<bool>("visible"));
            assert!(!imp.compact_pill_button.property::<bool>("visible"));
            assert!(!imp.primary_pane_nav_box.property::<bool>("visible"));
            assert!(!imp.secondary_pane_nav_box.property::<bool>("visible"));

            // 2. Select the SAME translation ("KJV") in both panes
            win.set_active_bible("KJV");
            win.set_secondary_bible("KJV");
            assert_eq!(imp.active_bible.borrow().as_str(), "KJV");
            assert_eq!(imp.secondary_bible.borrow().as_str(), "KJV");
            assert_eq!(imp.primary_bible_button.label().as_deref(), Some("KJV"));
            assert_eq!(imp.secondary_bible_button.label().as_deref(), Some("KJV"));

            // 3. Independent font size selectors per pane
            let initial_pri_font = imp.current_font_size.get();
            let initial_sec_font = imp.secondary_font_size.get();
            win.step_font_size(2);
            win.step_secondary_font_size(-2);
            assert_eq!(imp.current_font_size.get(), (initial_pri_font as i32 + 2).clamp(9, 36) as u32);
            assert_eq!(imp.secondary_font_size.get(), (initial_sec_font as i32 - 2).clamp(9, 36) as u32);
            assert_ne!(imp.current_font_size.get(), imp.secondary_font_size.get());

            // 3b. Commentary text size is independent of both reader panes
            let pri_before = imp.current_font_size.get();
            let sec_before = imp.secondary_font_size.get();
            imp.commentary_font_size.set(18);
            win.step_commentary_font_size(3);
            assert_eq!(imp.commentary_font_size.get(), 21);
            assert_eq!(imp.current_font_size.get(), pri_before);
            assert_eq!(imp.secondary_font_size.get(), sec_before);
            win.step_font_size(-1);
            assert_eq!(imp.commentary_font_size.get(), 21);
            if let Some(ref panel) = *imp.commentary_panel.borrow() {
                assert!((panel.imp().font_scale.get() - 21.0 / 18.0).abs() < 1e-9);
            }

            // 4. When Linked, changing active passage updates both panes
            let john_3_16 = VerseKey::new("John", 3, 16);
            win.set_active_passage(john_3_16.clone());
            assert_eq!(*imp.active_verse.borrow(), john_3_16);
            assert_eq!(*imp.secondary_verse.borrow(), john_3_16);

            // 5. Unlink panes and navigate to two different passages of the same translation ("KJV")
            win.set_split_view_linked(false);
            assert!(!imp.split_view_linked.get());
            assert!(!imp.header_nav_box.property::<bool>("visible"));
            assert!(imp.primary_pane_nav_box.property::<bool>("visible"));
            assert!(imp.secondary_pane_nav_box.property::<bool>("visible"));

            let gen_1_1 = VerseKey::new("Genesis", 1, 1);
            let rom_8_28 = VerseKey::new("Romans", 8, 28);
            win.set_active_passage(gen_1_1.clone());
            win.set_secondary_passage(rom_8_28.clone());
            assert_eq!(*imp.active_verse.borrow(), gen_1_1);
            assert_eq!(*imp.secondary_verse.borrow(), rom_8_28);
            assert_eq!(passage_button_label(&imp.primary_passage_button).as_deref(), Some("Genesis 1:1"));
            assert_eq!(passage_button_label(&imp.secondary_passage_button).as_deref(), Some("Romans 8:28"));

            // 6. Re-linking panes synchronizes the right pane back to the left pane's passage
            win.set_split_view_linked(true);
            assert_eq!(*imp.secondary_verse.borrow(), gen_1_1);
            assert_eq!(passage_button_label(&imp.secondary_passage_button).as_deref(), Some("Genesis 1:1"));

            // 6b. Clicking a verse in one pane highlights the same verse in the other pane and vice versa
            let pri_reader = imp.reader_view.borrow().as_ref().unwrap().clone();
            let sec_reader = imp.secondary_reader_view.borrow().as_ref().unwrap().clone();

            // When primary pane activates verse 5:
            pri_reader.emit_by_name::<()>("verse-activated", &[&5u32]);
            assert_eq!(imp.active_verse.borrow().verse, 5);
            assert_eq!(imp.secondary_verse.borrow().verse, 5);
            assert_eq!(passage_button_label(&imp.primary_passage_button).as_deref(), Some("Genesis 1:5"));
            assert_eq!(passage_button_label(&imp.secondary_passage_button).as_deref(), Some("Genesis 1:5"));

            // When secondary pane activates verse 12:
            sec_reader.emit_by_name::<()>("verse-activated", &[&12u32]);
            assert_eq!(imp.secondary_verse.borrow().verse, 12);
            assert_eq!(imp.active_verse.borrow().verse, 12);
            assert_eq!(passage_button_label(&imp.primary_passage_button).as_deref(), Some("Genesis 1:12"));
            assert_eq!(passage_button_label(&imp.secondary_passage_button).as_deref(), Some("Genesis 1:12"));

            // When a book is NOT available in the other translation, it does not update the other pane
            win.set_secondary_bible("ESV");
            pri_reader.emit_by_name::<()>("verse-activated", &[&20u32]);
            assert_eq!(imp.active_verse.borrow().verse, 20);
            assert_ne!(imp.secondary_verse.borrow().verse, 20);

            // Restore KJV for subsequent test steps
            win.set_secondary_bible("KJV");
            win.set_active_passage(gen_1_1.clone());

            // 7. Study Notes is a tab inside the left panel (active verse card + live feed)
            win.open_verse_notes(1);
            assert!(imp.split_view.shows_sidebar());
            assert_eq!(imp.sidebar_stack.visible_child_name().as_deref(), Some("notes"));
            if let Some(ref panel) = *imp.study_panel.borrow() {
                assert!(panel.is_showing_chapter_notes());
                assert_eq!(
                    panel.imp().notes_verse_chip.label().as_str(),
                    "Genesis 1:1"
                );
            }

            // 7b. Chapter Study Notes view and selecting a note from the chapter list
            let matt_28_1 = VerseKey::new("Matthew", 28, 1);
            let matt_28_19 = VerseKey::new("Matthew", 28, 19);
            // Clear any pre-existing notes in Matthew 28 before testing
            for (v, _) in imp.user_data.borrow().get_chapter_notes("Matthew", 28) {
                imp.user_data.borrow().save_note(&VerseKey::new("Matthew", 28, v), "");
            }
            imp.user_data.borrow().save_note(&matt_28_1, "At the dawn of the first day");
            imp.user_data.borrow().save_note(&matt_28_19, "Go ye therefore, and teach all nations");
            win.set_active_passage(matt_28_1.clone());
            imp.split_view.set_show_sidebar(false);
            imp.sidebar_stack.set_visible_child_name("bookmarks");

            // Clicking the chapter note indicator opens the sidebar, switches to Study Notes tab, and shows chapter notes
            win.open_chapter_notes();
            assert!(imp.split_view.shows_sidebar());
            assert_eq!(imp.sidebar_stack.visible_child_name().as_deref(), Some("notes"));
            if let Some(ref panel) = *imp.study_panel.borrow() {
                assert!(panel.is_showing_chapter_notes());
                assert_eq!(
                    panel.imp().notes_feed_heading.label().as_str(),
                    "Notes in Matthew 28"
                );
                // Verify two rows exist in chapter_notes_list (verses 1 and 19)
                let row1 = panel.imp().chapter_notes_list.row_at_index(0);
                let row2 = panel.imp().chapter_notes_list.row_at_index(1);
                assert!(row1.is_some());
                assert!(row2.is_some());
                assert!(panel.imp().chapter_notes_list.row_at_index(2).is_none());

                // Activate the second note row (verse 19)
                row2.unwrap().emit_activate();
            }

            // Selecting a note takes us to that verse and loads it in the active card while keeping the live chapter feed visible
            assert_eq!(*imp.active_verse.borrow(), matt_28_19);
            if let Some(ref panel) = *imp.study_panel.borrow() {
                assert!(panel.is_showing_chapter_notes());
                assert_eq!(
                    panel.imp().notes_verse_chip.label().as_str(),
                    "Matthew 28:19"
                );
                let buf = panel.imp().notes_textview.buffer();
                let (s, e) = buf.bounds();
                assert_eq!(
                    buf.text(&s, &e, false).as_str(),
                    "Go ye therefore, and teach all nations"
                );
                let active_row = panel.imp().chapter_notes_list.row_at_index(1).unwrap();
                assert!(active_row.has_css_class("active-note"));
            }
            // Clean up test notes
            imp.user_data.borrow().save_note(&matt_28_1, "");
            imp.user_data.borrow().save_note(&matt_28_19, "");

            // 7c. Top Chapter/Book scope toggle + unified bottom "All Study Notes" row
            if let Some(ref panel) = *imp.study_panel.borrow() {
                // Verify the unified bottom bar holds All Study Notes outside the scrolled area
                assert!(panel.imp().notes_bottom_bar.property::<bool>("visible"));
                assert!(!panel.imp().notes_bottom_bar.property::<bool>("vexpand"));
                assert!(panel.imp().all_study_notes_button.property::<bool>("visible"));
                assert_eq!(
                    panel.imp().chapter_scope_button.label().as_deref(),
                    Some("Chapter")
                );
                assert_eq!(
                    panel.imp().book_scope_button.label().as_deref(),
                    Some("Book")
                );

                // Ensure no pre-existing notes in Malachi for book test
                for (_, ch, v) in imp
                    .user_data
                    .borrow()
                    .get_book_notes("Malachi")
                    .into_iter()
                    .map(|(c, v, n)| (n, c, v))
                {
                    imp.user_data.borrow().save_note(&VerseKey::new("Malachi", ch, v), "");
                }

                let mal_2_1 = VerseKey::new("Malachi", 2, 1);
                win.set_active_passage(mal_2_1.clone());

                // Clicking "Chapter" scope when there are no notes displays empty message
                panel.imp().chapter_scope_button.emit_clicked();
                assert!(panel.is_showing_chapter_notes());
                let empty_row = panel
                    .imp()
                    .chapter_notes_list
                    .row_at_index(0)
                    .expect("expected empty row");
                let empty_label = empty_row
                    .child()
                    .and_downcast::<gtk::Label>()
                    .expect("expected empty label");
                assert_eq!(
                    empty_label.label().as_str(),
                    "No notes in this chapter yet"
                );
                assert!(panel.imp().chapter_notes_list.row_at_index(1).is_none());

                // Add notes in Malachi 1:2 and Malachi 4:2 (leaving chapters 2 and 3 empty)
                let mal_1_2 = VerseKey::new("Malachi", 1, 2);
                let mal_4_2 = VerseKey::new("Malachi", 4, 2);
                imp.user_data.borrow().save_note(&mal_1_2, "I have loved you, saith the Lord");
                imp.user_data.borrow().save_note(&mal_4_2, "The Sun of righteousness arise");

                // Click "Book" scope: should show only chapters 1 and 4 (no stacked dividers for chapters 2 & 3)
                panel.imp().book_scope_button.emit_clicked();
                assert!(panel.is_showing_book_notes());
                assert_eq!(
                    panel.imp().notes_feed_heading.label().as_str(),
                    "Notes in Malachi"
                );

                let mut section_count = 0;
                let mut headings = Vec::new();
                let mut second_section_first_row: Option<gtk::ListBoxRow> = None;
                let mut child_opt = panel.imp().book_notes_container.first_child();
                while let Some(child) = child_opt {
                    section_count += 1;
                    if let Some(divider_box) = child.first_child() {
                        if let Some(lbl) = divider_box
                            .first_child()
                            .and_then(|w| w.downcast::<gtk::Label>().ok())
                        {
                            headings.push(lbl.label().to_string());
                        }
                        if section_count == 2 {
                            if let Some(list) = divider_box
                                .next_sibling()
                                .and_then(|w| w.downcast::<gtk::ListBox>().ok())
                            {
                                second_section_first_row = list.row_at_index(0);
                            }
                        }
                    }
                    child_opt = child.next_sibling();
                }
                assert_eq!(section_count, 2);
                assert_eq!(headings, vec!["Malachi 1".to_string(), "Malachi 4".to_string()]);

                // Clicking the note row in Malachi 4 jumps to Malachi 4:2 and loads it in the active card while keeping book feed active
                second_section_first_row
                    .expect("expected note row in Malachi 4")
                    .emit_activate();
                assert_eq!(*imp.active_verse.borrow(), mal_4_2);
                assert!(panel.is_showing_book_notes());
                assert_eq!(
                    panel.imp().notes_verse_chip.label().as_str(),
                    "Malachi 4:2"
                );

                // Clean up Malachi test notes
                imp.user_data.borrow().save_note(&mal_1_2, "");
                imp.user_data.borrow().save_note(&mal_4_2, "");
            }

            // 8. Ptyxis-style 3-circle theme selector (Light, Dark, AMOLED)
            assert_eq!(imp.theme_selector_items.borrow().len(), 3);
            win.apply_color_scheme("amoled");
            assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::Amoled);
            assert!(win.has_css_class("amoled-mode"));
            {
                let items = imp.theme_selector_items.borrow();
                assert!(!items[0].1.has_css_class("selected"));
                assert!(!items[0].2.property::<bool>("visible"));
                assert!(!items[1].1.has_css_class("selected"));
                assert!(!items[1].2.property::<bool>("visible"));
                assert!(items[2].1.has_css_class("selected"));
                assert!(items[2].2.property::<bool>("visible"));
            }

            win.apply_color_scheme("light");
            assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::Light);
            assert!(!win.has_css_class("amoled-mode"));
            {
                let items = imp.theme_selector_items.borrow();
                assert!(items[0].1.has_css_class("selected"));
                assert!(items[0].2.property::<bool>("visible"));
                assert!(!items[1].1.has_css_class("selected"));
                assert!(!items[2].1.has_css_class("selected"));
            }

            win.apply_color_scheme("system");
            assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::System);
            assert_eq!(adw::StyleManager::default().color_scheme(), adw::ColorScheme::Default);
            assert!(!win.has_css_class("amoled-mode"));
            {
                let items = imp.theme_selector_items.borrow();
                assert!(!items[0].1.has_css_class("selected"));
                assert!(!items[0].2.property::<bool>("visible"));
                assert!(!items[1].1.has_css_class("selected"));
                assert!(!items[1].2.property::<bool>("visible"));
                assert!(!items[2].1.has_css_class("selected"));
                assert!(!items[2].2.property::<bool>("visible"));
            }

            // 9. Focused font size stepping (Ctrl+ / Ctrl-)
            // When single view: always steps primary font size
            win.set_split_view_enabled(false);
            win.set_last_focused_secondary(true);
            imp.current_font_size.set(18);
            imp.secondary_font_size.set(18);
            let pri_font_before = imp.current_font_size.get();
            let sec_font_before = imp.secondary_font_size.get();
            win.step_focused_font_size(1);
            assert_eq!(imp.current_font_size.get(), pri_font_before + 1);
            assert_eq!(imp.secondary_font_size.get(), sec_font_before);

            // When split view enabled: steps font size of the last focused pane
            win.set_split_view_enabled(true);
            win.set_last_focused_secondary(false);
            let pri_font_before = imp.current_font_size.get();
            let sec_font_before = imp.secondary_font_size.get();
            win.step_focused_font_size(-1);
            assert_eq!(imp.current_font_size.get(), pri_font_before - 1);
            assert_eq!(imp.secondary_font_size.get(), sec_font_before);

            win.set_last_focused_secondary(true);
            let pri_font_before = imp.current_font_size.get();
            let sec_font_before = imp.secondary_font_size.get();
            win.step_focused_font_size(2);
            assert_eq!(imp.current_font_size.get(), pri_font_before);
            assert_eq!(imp.secondary_font_size.get(), sec_font_before + 2);

            // 10. Dedicated bookmark buttons visibility and operation
            // In single view: header bookmark button is visible inside header_nav_box
            win.set_split_view_enabled(false);
            assert!(imp.header_nav_box.property::<bool>("visible"));
            assert!(!imp.primary_pane_nav_box.property::<bool>("visible"));
            assert!(!imp.secondary_pane_nav_box.property::<bool>("visible"));

            // In split linked view: header bookmark button is visible, per-pane buttons hidden
            win.set_split_view_enabled(true);
            win.set_split_view_linked(true);
            assert!(imp.header_nav_box.property::<bool>("visible"));
            assert!(!imp.primary_pane_nav_box.property::<bool>("visible"));
            assert!(!imp.secondary_pane_nav_box.property::<bool>("visible"));

            // In split unlinked view: header nav box hidden, per-pane nav boxes and bookmark buttons visible
            win.set_split_view_linked(false);
            assert!(!imp.header_nav_box.property::<bool>("visible"));
            assert!(imp.primary_pane_nav_box.property::<bool>("visible"));
            assert!(imp.secondary_pane_nav_box.property::<bool>("visible"));

            let exodus_20 = VerseKey::new("Exodus", 20, 1);
            let psalms_23 = VerseKey::new("Psalms", 23, 1);
            win.set_active_passage(exodus_20.clone());
            win.set_secondary_passage(psalms_23.clone());

            // Click primary bookmark button
            imp.primary_bookmark_button.emit_clicked();
            // Click secondary bookmark button
            imp.secondary_bookmark_button.emit_clicked();

            let bookmarks = imp.user_data.borrow().get_bookmarks();
            assert!(bookmarks.iter().any(|b| b.name == "Exodus 20:1"));
            assert!(bookmarks.iter().any(|b| b.name == "Psalms 23:1"));

            // 10b. Multi-color bookmarks and non-stacking color group dividers in Bookmarks sidebar
            let ps_bm = bookmarks.iter().find(|b| b.name == "Psalms 23:1").unwrap();
            imp.user_data.borrow().update_bookmark_color(ps_bm.id, "purple");
            win.populate_bookmarks();

            let mut color_headings = Vec::new();
            let mut bm_child_opt = imp.bookmarks_container.first_child();
            while let Some(section) = bm_child_opt {
                if let Some(div_box) = section.first_child() {
                    if let Some(lbl) = div_box
                        .first_child()
                        .and_then(|w| w.downcast::<gtk::Label>().ok())
                    {
                        color_headings.push(lbl.label().to_string());
                    }
                }
                bm_child_opt = section.next_sibling();
            }
            assert!(color_headings.contains(&"Yellow".to_string()));
            assert!(color_headings.contains(&"Purple".to_string()));
            // Ensure Yellow appears before Purple
            let yellow_pos = color_headings.iter().position(|h| h == "Yellow").unwrap();
            let purple_pos = color_headings.iter().position(|h| h == "Purple").unwrap();
            assert!(yellow_pos < purple_pos);

            // 10c. Bookmarks sort by date with month dividers and chronological toggling
            assert!(imp.bookmarks_sort_color_btn.is_active());
            assert!(!imp.bookmarks_sort_date_btn.is_active());

            let ud = imp.user_data.borrow();
            ud.add_bookmark_with_date("Exodus 20:1", &exodus_20, "yellow", "2026-01-15 10:00:00");
            ud.add_bookmark_with_date("Psalms 23:1", &psalms_23, "purple", "2026-03-20 12:00:00");
            let john_1 = VerseKey::new("John", 1, 1);
            let prov_3 = VerseKey::new("Proverbs", 3, 5);
            ud.add_bookmark_with_date("John 1:1", &john_1, "cyan", "2026-03-22 15:00:00");
            ud.add_bookmark_with_date("Proverbs 3:5", &prov_3, "green", "2025-11-10 09:00:00");
            drop(ud);

            // 1. Switch to Date sort (Click 1: Reverse Chronological / Date ↓)
            imp.bookmarks_sort_date_btn.emit_clicked();
            assert!(imp.bookmarks_sort_date_btn.is_active());
            assert!(!imp.bookmarks_sort_color_btn.is_active());
            assert_eq!(imp.bookmarks_sort_date_btn.label().as_deref(), Some("Date ↓"));

            let get_headings = || -> Vec<String> {
                let mut headings = Vec::new();
                let mut opt = imp.bookmarks_container.first_child();
                while let Some(section) = opt {
                    if let Some(div_box) = section.first_child() {
                        if let Some(lbl) = div_box
                            .first_child()
                            .and_then(|w| w.downcast::<gtk::Label>().ok())
                        {
                            headings.push(lbl.label().to_string());
                        }
                    }
                    opt = section.next_sibling();
                }
                headings
            };

            let date_headings_desc = get_headings();
            // Month dividers should be formatted as "Month Year", newest first; empty months (Feb 2026, Dec 2025) do NOT stack
            assert!(date_headings_desc.contains(&"March 2026".to_string()));
            assert!(date_headings_desc.contains(&"January 2026".to_string()));
            assert!(date_headings_desc.contains(&"November 2025".to_string()));
            assert!(!date_headings_desc.contains(&"February 2026".to_string()));
            assert!(!date_headings_desc.contains(&"December 2025".to_string()));

            let mar_pos = date_headings_desc.iter().position(|h| h == "March 2026").unwrap();
            let jan_pos = date_headings_desc.iter().position(|h| h == "January 2026").unwrap();
            let nov_pos = date_headings_desc.iter().position(|h| h == "November 2025").unwrap();
            assert!(mar_pos < jan_pos);
            assert!(jan_pos < nov_pos);

            // Check items in March 2026 section: John 1:1 (Mar 22) then Psalms 23:1 (Mar 20)
            let find_section = |name: &str| -> gtk::Box {
                let mut opt = imp.bookmarks_container.first_child();
                while let Some(section) = opt {
                    if let Some(div_box) = section.first_child() {
                        if let Some(lbl) = div_box.first_child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                            if lbl.label() == name {
                                return section.downcast::<gtk::Box>().unwrap();
                            }
                        }
                    }
                    opt = section.next_sibling();
                }
                panic!("section {} not found", name);
            };

            let mar_sec_desc = find_section("March 2026");
            let mar_list_desc = mar_sec_desc.last_child().and_then(|w| w.downcast::<gtk::ListBox>().ok()).unwrap();
            let row0 = mar_list_desc.row_at_index(0).and_then(|r| r.downcast::<adw::ActionRow>().ok()).unwrap();
            let row1 = mar_list_desc.row_at_index(1).and_then(|r| r.downcast::<adw::ActionRow>().ok()).unwrap();
            assert_eq!(row0.title().as_str(), "John 1:1");
            assert_eq!(row1.title().as_str(), "Psalms 23:1");

            // 2. Click Date button again -> Toggles to Chronological / Date ↑ (oldest first)
            imp.bookmarks_sort_date_btn.emit_clicked();
            assert!(imp.bookmarks_sort_date_btn.is_active());
            assert_eq!(imp.bookmarks_sort_date_btn.label().as_deref(), Some("Date ↑"));

            let date_headings_asc = get_headings();
            assert!(date_headings_asc.contains(&"November 2025".to_string()));
            assert!(date_headings_asc.contains(&"January 2026".to_string()));
            assert!(date_headings_asc.contains(&"March 2026".to_string()));
            assert!(!date_headings_asc.contains(&"February 2026".to_string()));
            assert!(!date_headings_asc.contains(&"December 2025".to_string()));

            let nov_pos_asc = date_headings_asc.iter().position(|h| h == "November 2025").unwrap();
            let jan_pos_asc = date_headings_asc.iter().position(|h| h == "January 2026").unwrap();
            let mar_pos_asc = date_headings_asc.iter().position(|h| h == "March 2026").unwrap();
            assert!(nov_pos_asc < jan_pos_asc);
            assert!(jan_pos_asc < mar_pos_asc);

            // In March 2026 section (chronological): Psalms 23:1 (Mar 20) then John 1:1 (Mar 22)
            let mar_sec_asc = find_section("March 2026");
            let mar_list_asc = mar_sec_asc.last_child().and_then(|w| w.downcast::<gtk::ListBox>().ok()).unwrap();
            let asc_row0 = mar_list_asc.row_at_index(0).and_then(|r| r.downcast::<adw::ActionRow>().ok()).unwrap();
            let asc_row1 = mar_list_asc.row_at_index(1).and_then(|r| r.downcast::<adw::ActionRow>().ok()).unwrap();
            assert_eq!(asc_row0.title().as_str(), "Psalms 23:1");
            assert_eq!(asc_row1.title().as_str(), "John 1:1");

            // 3. Click Date button a third time -> Toggles back to Reverse Chronological / Date ↓
            imp.bookmarks_sort_date_btn.emit_clicked();
            assert_eq!(imp.bookmarks_sort_date_btn.label().as_deref(), Some("Date ↓"));
            assert_eq!(get_headings(), date_headings_desc);

            // 4. Click Color sort button -> Restores color groupings
            imp.bookmarks_sort_color_btn.emit_clicked();
            assert!(imp.bookmarks_sort_color_btn.is_active());
            assert!(!imp.bookmarks_sort_date_btn.is_active());
            let color_headings_restored = get_headings();
            assert!(color_headings_restored.contains(&"Yellow".to_string()));
            assert!(color_headings_restored.contains(&"Purple".to_string()));
            assert!(color_headings_restored.contains(&"Cyan".to_string()));
            assert!(color_headings_restored.contains(&"Green".to_string()));

            // 11. Unavailable passage error handling: never silently substitute KJV
            win.set_secondary_bible("ESV");
            win.set_secondary_passage(VerseKey::new("Romans", 8, 28));
            let mgr = imp.sword_mgr.borrow();
            let sec_html = mgr.get_rendered_passage("ESV", &imp.secondary_verse.borrow());
            assert!(sec_html.contains("passage-error-card"));
            assert!(sec_html.contains("Passage Unavailable"));
            assert!(!sec_html.contains("all things work together"));

            // 12. Focus-First window minimum width across all modes (enables GNOME/Mutter edge snapping):
            win.set_split_view_enabled(false);
            assert!(win.width_request() < 480);
            let (min_single, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                min_single <= win.width_request(),
                "single-view content ({min_single}) must not exceed the requested minimum"
            );

            win.set_split_view_enabled(true);
            win.set_split_view_linked(true);
            assert!(win.width_request() < 480);
            let (min_linked, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                min_linked <= win.width_request(),
                "linked split content ({min_linked}) must not exceed the requested minimum"
            );

            win.set_split_view_linked(false);
            assert!(win.width_request() < 480);
            let (min_unlinked, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                min_unlinked <= win.width_request(),
                "unlinked split content ({min_unlinked}) must not exceed the requested minimum"
            );

            // 13. Font family options (system, serif, classic-serif, sans, atkinson_hyperlegible, dyslexic)
            win.apply_font_family("atkinson_hyperlegible");
            assert_eq!(*imp.current_font_family.borrow(), "atkinson_hyperlegible");
            assert_eq!(imp.settings.string("font-family").as_str(), "atkinson_hyperlegible");
            if let Some(ref reader) = *imp.reader_view.borrow() {
                assert_eq!(reader.current_font_family(), "atkinson_hyperlegible");
            }
            if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                assert_eq!(sec_reader.current_font_family(), "atkinson_hyperlegible");
            }

            let raw_html = include_str!("../data/resources/reader/template.html");
            assert!(raw_html.contains("'atkinson_hyperlegible': \"'Atkinson Hyperlegible', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif\""));
            let resolved_html = SpathaReaderView::resolve_font_assets_in_html(raw_html);
            assert!(resolved_html.contains("data:font/woff2;base64,"));

            win.apply_font_family("dyslexic");
            assert_eq!(*imp.current_font_family.borrow(), "dyslexic");
            assert_eq!(imp.settings.string("font-family").as_str(), "dyslexic");
            if let Some(ref reader) = *imp.reader_view.borrow() {
                assert_eq!(reader.current_font_family(), "dyslexic");
            }
            if let Some(ref sec_reader) = *imp.secondary_reader_view.borrow() {
                assert_eq!(sec_reader.current_font_family(), "dyslexic");
            }

            win.apply_font_family("serif");
            assert_eq!(*imp.current_font_family.borrow(), "serif");
            assert_eq!(imp.settings.string("font-family").as_str(), "serif");

            // Test fallback to system for invalid string
            win.apply_font_family("unknown-family");
            assert_eq!(*imp.current_font_family.borrow(), "system");
            let _ = std::fs::remove_file(temp_db);
        });
    }

    #[test]
    fn test_sidebar_resizing_up_to_50_percent_and_shrinking() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();

            win.set_split_view_enabled(false);
            win.set_default_size(1200, 700);
            win.clamp_sidebar_for_allocated_width(1200);

            // 1. Min sidebar width is 260, Max sidebar width is 510 (50% wider than original 340)
            assert_eq!(imp.split_view.min_sidebar_width(), 260.0);
            assert_eq!(imp.split_view.max_sidebar_width(), 510.0);

            // 2. Resize handle exists and has the expected CSS class
            assert!(imp.sidebar_resize_handle.has_css_class("sidebar-resize-handle"));

            // 3. Test setting preferred fraction within limits
            imp.split_view.set_sidebar_width_fraction(450.0 / 1200.0);
            assert!((imp.split_view.sidebar_width_fraction() - 0.375).abs() < 0.001);

            // 4. Test shrinking window size ensures reader pane always has room
            // and min sidebar width 260 is respected
            win.set_default_size(700, 400);
            win.clamp_sidebar_for_allocated_width(700);
            assert!(imp.split_view.min_sidebar_width() <= 260.0);
            assert_eq!(imp.split_view.max_sidebar_width(), 320.0);

            // 5. In Dual Pane unlinked mode, reader_paned allows shrinking children so it never
            // forces the window/headerbar wider, and max_sidebar_width respects the measured
            // pane-bar budget (collapsing at 1160px if bars need >900px, and giving 300px+ once
            // wide enough for content + sidebar).
            assert!(imp.reader_paned.shrinks_start_child());
            assert!(imp.reader_paned.shrinks_end_child());
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            // At 700px the unlinked pane bars don't fit side by side, so the panes stack
            assert_eq!(imp.reader_paned.orientation(), gtk::Orientation::Vertical);
            assert_eq!(win.effective_min_content_width(), win.min_window_width() as f64);
            // Widening restores the side-by-side layout and its larger minimum
            win.clamp_sidebar_for_allocated_width(1200);
            assert_eq!(imp.reader_paned.orientation(), gtk::Orientation::Horizontal);
            let min_unlinked = win.effective_min_content_width();
            assert!(min_unlinked >= 860.0);
            let fit_one_300 = (min_unlinked + 300.0).ceil() as i32;
            win.clamp_sidebar_for_allocated_width(fit_one_300);
            assert!(!imp.split_view.is_collapsed());
            assert!(imp.split_view.max_sidebar_width() >= 300.0);
        });
    }

    #[test]
    fn test_app_state_idle_auto_save_and_clean_state() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!("spatha_idle_test_{}.db", glib::random_int()));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db);
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            // Initially after creation, state is clean and not dirty
            assert!(!win.is_state_dirty());

            // Saving when no changes are made should not re-save or dirty state
            win.save_app_state();
            assert!(!win.is_state_dirty());

            // 1. Changing active passage marks state dirty
            let cur_vk = imp.active_verse.borrow().clone();
            let new_vk = if cur_vk.book == "Genesis" {
                VerseKey::new("Exodus", 1, 1)
            } else {
                VerseKey::new("Genesis", 1, 1)
            };
            let expected_label = new_vk.to_string();
            win.set_active_passage(new_vk);
            assert!(win.is_state_dirty());

            // Saving resets the dirty state and updates GSettings
            win.save_app_state();
            assert!(!win.is_state_dirty());
            assert_eq!(imp.settings.string("active-verse-key").as_str(), expected_label);

            // 2. Changing color scheme marks state dirty
            let cur_scheme = imp.current_color_scheme.borrow().to_str().to_string();
            let new_scheme = if cur_scheme == "amoled" { "light" } else { "amoled" };
            win.apply_color_scheme(new_scheme);
            assert!(win.is_state_dirty());
            win.save_app_state();
            assert!(!win.is_state_dirty());
            assert_eq!(imp.settings.string("color-scheme").as_str(), new_scheme);

            // 3. Changing font size marks state dirty
            win.step_font_size(1);
            assert!(win.is_state_dirty());
            win.save_app_state();
            assert!(!win.is_state_dirty());

            // 4. Changing split view marks state dirty
            let cur_split = imp.split_view_enabled.get();
            win.set_split_view_enabled(!cur_split);
            assert!(win.is_state_dirty());
            win.save_app_state();
            assert!(!win.is_state_dirty());
            assert_eq!(imp.settings.boolean("split-view-enabled"), !cur_split);

            // 5. Changing bible translation marks state dirty
            let new_bible = if imp.active_bible.borrow().as_str() == "KJV" { "NETfree" } else { "KJV" };
            win.set_active_bible(new_bible);
            assert!(win.is_state_dirty());
            win.save_app_state();
            assert!(!win.is_state_dirty());
            assert_eq!(imp.settings.string("active-bible").as_str(), new_bible);

            // 6. Test automated idle timeout execution
            win.set_idle_timeout_duration(std::time::Duration::from_millis(50));
            let cur_scheme = imp.current_color_scheme.borrow().to_str().to_string();
            let idle_scheme = if cur_scheme == "dark" { "amoled" } else { "dark" };
            win.apply_color_scheme(idle_scheme);
            assert!(win.is_state_dirty());

            // Run main context iterations to allow idle timeout to fire
            let ctx = glib::MainContext::default();
            for _ in 0..20 {
                ctx.iteration(true);
                std::thread::sleep(std::time::Duration::from_millis(10));
                if !win.is_state_dirty() {
                    break;
                }
            }
            assert!(!win.is_state_dirty());
            assert_eq!(imp.settings.string("color-scheme").as_str(), idle_scheme);
        });
    }

    #[test]
    fn test_first_launch_honors_system_color_scheme_preference() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();

            // When no user override is present, first launch honors system light/dark mode preference
            let saved_scheme = if imp.settings.user_value("color-scheme").is_none() {
                "system".to_string()
            } else {
                imp.settings.string("color-scheme").to_string()
            };

            win.apply_color_scheme(&saved_scheme);
            if saved_scheme == "system" {
                assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::System);
                assert_eq!(
                    adw::StyleManager::default().color_scheme(),
                    adw::ColorScheme::Default
                );
            }

            // User override: Dark mode
            win.apply_color_scheme("dark");
            assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::Dark);
            assert_eq!(
                adw::StyleManager::default().color_scheme(),
                adw::ColorScheme::ForceDark
            );
            assert_eq!(imp.settings.string("color-scheme").as_str(), "dark");

            // User override: Light mode
            win.apply_color_scheme("light");
            assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::Light);
            assert_eq!(
                adw::StyleManager::default().color_scheme(),
                adw::ColorScheme::ForceLight
            );
            assert_eq!(imp.settings.string("color-scheme").as_str(), "light");

            // User override: AMOLED mode
            win.apply_color_scheme("amoled");
            assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::Amoled);
            assert_eq!(
                adw::StyleManager::default().color_scheme(),
                adw::ColorScheme::ForceDark
            );
            assert!(win.has_css_class("amoled-mode"));
            assert_eq!(imp.settings.string("color-scheme").as_str(), "amoled");

            // Reverting to System preference
            win.apply_color_scheme("system");
            assert_eq!(*imp.current_color_scheme.borrow(), ReaderColorScheme::System);
            assert_eq!(
                adw::StyleManager::default().color_scheme(),
                adw::ColorScheme::Default
            );
            assert!(!win.has_css_class("amoled-mode"));
            assert_eq!(imp.settings.string("color-scheme").as_str(), "system");
        });
    }

    #[test]
    fn test_header_bible_button_full_name_adaptive() {
        crate::ui::run_gtk_test(|| {
            // 1. Verify clean_bible_full_name
            assert_eq!(
                SpathaWindow::clean_bible_full_name(
                    "King James Version (1769) with Strongs Numbers and Morphology  and CatchWords"
                ),
                "King James Version (1769)"
            );
            assert_eq!(
                SpathaWindow::clean_bible_full_name(
                    "King James Version (1769) with Strongs Numbers and Morphology and CatchWords, including Apocrypha (without glosses)"
                ),
                "King James Version (1769) with Apocrypha"
            );
            assert_eq!(
                SpathaWindow::clean_bible_full_name("Reina-Valera 1909 con números de Strong"),
                "Reina-Valera 1909"
            );
            assert_eq!(
                SpathaWindow::clean_bible_full_name("American Standard Version (1901)"),
                "American Standard Version (1901)"
            );
            assert_eq!(SpathaWindow::clean_bible_full_name("SWORD Module"), "");

            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let kjva_module = crate::backend::module::ModuleInfo::new(
                "KJVA",
                "King James Version (1769) with Strongs Numbers and Morphology and CatchWords, including Apocrypha (without glosses)",
                crate::backend::module::ModuleType::Bible,
                "en",
            );
            imp.sword_mgr
                .borrow_mut()
                .insert_module_for_test(kjva_module.clone());
            win.set_split_view_enabled(false);
            win.set_active_bible("KJV");

            assert_eq!(
                imp.header_bible_button_content.icon_name().as_str(),
                "accessories-dictionary-symbolic"
            );

            win.update_header_bible_button_label_for_width(1080);
            assert_eq!(
                win.header_bible_button_label().as_str(),
                "King James Version (1769)"
            );

            win.update_header_bible_button_label_for_width(700);
            assert_eq!(win.header_bible_button_label().as_str(), "KJV");

            win.update_header_bible_button_label_for_width(1080);
            assert_eq!(
                win.header_bible_button_label().as_str(),
                "King James Version (1769)"
            );

            win.set_active_bible("KJVA");
            win.update_header_bible_button_label_for_width(1300);
            assert_eq!(
                win.header_bible_button_label().as_str(),
                "King James Version (1769) with Apocrypha"
            );

            win.update_header_bible_button_label_for_width(850);
            assert_eq!(win.header_bible_button_label().as_str(), "KJVA");

            win.set_active_bible("KJV");
            win.update_header_bible_button_label_for_width(950);
            assert_eq!(win.header_bible_button_label().as_str(), "KJV");
            assert!(imp.header_font_box.property::<bool>("visible"));

            win.update_header_bible_button_label_for_width(1080);
            assert_eq!(
                win.header_bible_button_label().as_str(),
                "King James Version (1769)"
            );

            {
                let settings = imp.settings.clone();
                let _restore = RestoreSettingOnDrop::new(&settings, "window-width");

                settings.set_int("window-width", 700).expect("set window-width");
                let narrow: SpathaWindow = glib::Object::builder().build();
                narrow.set_split_view_enabled(false);
                narrow.set_active_bible("KJV");
                assert!(narrow.width() <= 0, "startup case: window not yet shown");
                narrow.update_header_bible_button_label();
                assert_eq!(narrow.header_bible_button_label().as_str(), "KJV");

                settings.set_int("window-width", 1300).expect("set window-width");
                let wide: SpathaWindow = glib::Object::builder().build();
                wide.imp()
                    .sword_mgr
                    .borrow_mut()
                    .insert_module_for_test(kjva_module.clone());
                wide.set_split_view_enabled(false);
                wide.set_active_bible("KJVA");
                wide.update_header_bible_button_label();
                assert_eq!(
                    wide.header_bible_button_label().as_str(),
                    "King James Version (1769) with Apocrypha"
                );
            }
            win.set_active_bible("KJVA");

            win.set_split_view_enabled(true);
            assert!(!imp.header_bible_button.property::<bool>("visible"));

            win.set_split_view_enabled(false);
            win.update_header_bible_button_label_for_width(1300);
            assert_eq!(
                win.header_bible_button_label().as_str(),
                "King James Version (1769) with Apocrypha"
            );
        });
    }

    #[test]
    fn test_header_font_button_adaptive_overflow() {
        crate::ui::run_gtk_test(|| {
            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();

            let menu_has_font_submenu = |win: &SpathaWindow| -> bool {
                let Some(pop) = win
                    .imp()
                    .primary_menu_button
                    .popover()
                    .and_downcast::<gtk::PopoverMenu>()
                else {
                    return false;
                };
                let Some(model) = pop.menu_model() else {
                    return false;
                };
                for sec_idx in 0..model.n_items() {
                    if let Some(sec) = model.item_link(sec_idx, gio::MENU_LINK_SECTION) {
                        for item_idx in 0..sec.n_items() {
                            if let Some(label) = sec
                                .item_attribute_value(item_idx, gio::MENU_ATTRIBUTE_LABEL, None)
                                .and_then(|v| v.get::<String>())
                            {
                                if label == tr("Font") {
                                    return true;
                                }
                            }
                        }
                    }
                }
                false
            };

            assert!(imp
                .header_font_button
                .is_ancestor(imp.header_font_box.upcast_ref::<gtk::Widget>()));
            let header_font_pop = imp
                .header_font_button
                .popover()
                .expect("header_font_button should have a popover");
            let font_list = header_font_pop
                .child()
                .and_downcast::<gtk::Box>()
                .expect("header font popover child should be a GtkBox");
            assert!(font_list.has_css_class("spatha-font-picker-list"));
            assert_eq!(imp.header_font_picker_items.borrow().len(), 6);

            let expected_classes = [
                "font-opt-system",
                "font-opt-serif",
                "font-opt-classic-serif",
                "font-opt-sans",
                "font-opt-atkinson",
                "font-opt-dyslexic",
            ];
            let mut opt_child = font_list.first_child();
            let mut found_classes = Vec::new();
            while let Some(w) = opt_child {
                if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                    if let Some(row) = btn.child().and_downcast::<gtk::Box>() {
                        if let Some(lbl) = row.last_child().and_downcast::<gtk::Label>() {
                            for cls in expected_classes {
                                if lbl.has_css_class(cls) {
                                    found_classes.push(cls);
                                }
                            }
                        }
                    }
                }
                opt_child = w.next_sibling();
            }
            assert_eq!(found_classes, expected_classes);

            win.apply_font_family("dyslexic");
            for (key, check) in imp.header_font_picker_items.borrow().iter() {
                assert_eq!(check.opacity(), if *key == "dyslexic" { 1.0 } else { 0.0 });
            }
            win.apply_font_family("system");

            win.set_split_view_enabled(false);
            win.set_active_bible("KJV");

            let font_threshold = (700..=1400)
                .find(|&w| win.has_room_for_header_font_box(w))
                .expect("header_font_box should fit within 1400px");
            let bible_full_name = "King James Version (1769)";
            let bible_threshold = (700..=1400)
                .find(|&w| win.has_room_for_header_bible_label(bible_full_name, w))
                .expect("full Bible name should fit within 1400px");
            assert!(
                font_threshold <= bible_threshold,
                "Bible full name ({bible_threshold}px) should collapse before header font controls ({font_threshold}px)"
            );

            win.update_header_bible_button_label_for_width(1080);
            assert!(imp.header_font_box.property::<bool>("visible"));
            assert_eq!(win.primary_menu_font_mode(), PrimaryMenuFontMode::None);
            assert!(!menu_has_font_submenu(&win));
            assert!(imp.menu_font_decrease_button.borrow().is_none());
            assert!(imp.menu_font_increase_button.borrow().is_none());

            win.update_header_bible_button_label_for_width(font_threshold - 1);
            assert!(!imp.header_font_box.property::<bool>("visible"));
            assert_eq!(
                win.primary_menu_font_mode(),
                PrimaryMenuFontMode::FontAndSize
            );
            assert!(menu_has_font_submenu(&win));
            assert!(imp.menu_font_decrease_button.borrow().is_some());
            assert!(imp.menu_font_increase_button.borrow().is_some());

            assert_eq!(imp.menu_font_picker_items.borrow().len(), 6);
            win.apply_font_family("atkinson_hyperlegible");
            for (key, check) in imp.menu_font_picker_items.borrow().iter() {
                assert_eq!(
                    check.opacity(),
                    if *key == "atkinson_hyperlegible" { 1.0 } else { 0.0 }
                );
            }
            win.apply_font_family("system");

            imp.current_font_size.set(18);
            win.update_font_buttons_sensitivity();
            let menu_inc = imp
                .menu_font_increase_button
                .borrow()
                .clone()
                .expect("menu inc");
            let menu_dec = imp
                .menu_font_decrease_button
                .borrow()
                .clone()
                .expect("menu dec");
            let menu_lbl = imp.menu_font_size_label.borrow().clone().expect("menu lbl");
            assert_eq!(menu_lbl.label().as_str(), "18pt");
            menu_inc.emit_clicked();
            assert_eq!(imp.current_font_size.get(), 19);
            assert_eq!(menu_lbl.label().as_str(), "19pt");
            menu_dec.emit_clicked();
            assert_eq!(imp.current_font_size.get(), 18);
            assert_eq!(menu_lbl.label().as_str(), "18pt");

            {
                let settings = imp.settings.clone();
                let _restore = RestoreSettingOnDrop::new(&settings, "window-width");
                settings.set_int("window-width", 700).expect("set window-width");
                let narrow: SpathaWindow = glib::Object::builder().build();
                narrow.set_split_view_enabled(false);
                narrow.set_active_bible("KJV");
                narrow.update_header_bible_button_label();
                assert!(!narrow.imp().header_font_box.property::<bool>("visible"));
                assert_eq!(
                    narrow.primary_menu_font_mode(),
                    PrimaryMenuFontMode::FontAndSize
                );
                assert!(menu_has_font_submenu(&narrow));
            }

            win.update_header_bible_button_label_for_width(1080);
            assert!(imp.header_font_box.property::<bool>("visible"));
            assert_eq!(win.primary_menu_font_mode(), PrimaryMenuFontMode::None);
            assert!(!menu_has_font_submenu(&win));

            win.set_split_view_enabled(true);
            assert!(!imp.header_font_box.property::<bool>("visible"));
            assert_eq!(win.primary_menu_font_mode(), PrimaryMenuFontMode::FontOnly);
            assert!(menu_has_font_submenu(&win));
            assert!(imp.menu_font_decrease_button.borrow().is_none());
            assert!(imp.menu_font_increase_button.borrow().is_none());

            win.set_split_view_enabled(false);
            win.update_header_bible_button_label_for_width(1080);
            assert!(imp.header_font_box.property::<bool>("visible"));
            assert_eq!(win.primary_menu_font_mode(), PrimaryMenuFontMode::None);
            assert!(!menu_has_font_submenu(&win));
        });
    }

    #[test]
    fn test_compact_unified_pill_and_dock_transitions() {
        crate::ui::run_gtk_test(|| {
            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let kjva_module = crate::backend::module::ModuleInfo::new(
                "KJVA",
                "King James Version (1769) with Strongs Numbers and Morphology and CatchWords, including Apocrypha (without glosses)",
                crate::backend::module::ModuleType::Bible,
                "en",
            );
            imp.sword_mgr
                .borrow_mut()
                .insert_module_for_test(kjva_module);
            win.populate_library();

            // Wide mode starts with original headerbar and no floating bottom dock
            win.set_split_view_enabled(false);
            win.set_active_bible("KJV");
            win.set_active_passage(VerseKey::new("1 Thessalonians", 5, 16));
            assert!(imp.header_bible_button.property::<bool>("visible"));
            assert!(imp.header_nav_box.property::<bool>("visible"));
            assert!(imp.split_reader_toggle.property::<bool>("visible"));
            assert!(imp.search_button.property::<bool>("visible"));
            assert!(imp.commentary_toggle.property::<bool>("visible"));
            assert!(!imp.compact_pill_button.property::<bool>("visible"));
            assert!(!imp.reader_dock.property::<bool>("visible"));
            assert!(!imp.toast_overlay.has_css_class("spatha-compact-toast"));
            assert!(!imp
                .reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .floating_dock_active());

            // Switching to compact mode shows unified pill + floating dock and enables reader clearance
            win.set_responsive_layout_state(true, false);
            assert!(!imp.header_bible_button.property::<bool>("visible"));
            assert!(!imp.header_font_box.property::<bool>("visible"));
            assert!(!imp.header_nav_box.property::<bool>("visible"));
            assert!(!imp.split_reader_toggle.property::<bool>("visible"));
            assert!(!imp.search_button.property::<bool>("visible"));
            assert!(!imp.commentary_toggle.property::<bool>("visible"));
            assert!(imp.compact_pill_button.property::<bool>("visible"));
            assert!(imp.reader_dock.property::<bool>("visible"));
            assert!(imp.toast_overlay.has_css_class("spatha-compact-toast"));
            assert!(imp
                .dock_search_button
                .is_ancestor(imp.reader_dock.upcast_ref::<gtk::Widget>()));
            assert!(imp
                .dock_commentary_toggle
                .is_ancestor(imp.reader_dock.upcast_ref::<gtk::Widget>()));
            assert_eq!(
                imp.dock_search_button.is_sensitive(),
                imp.search_button.is_sensitive()
            );
            assert!(imp
                .reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .floating_dock_active());

            assert_eq!(
                passage_button_label(&imp.compact_pill_button).as_deref(),
                Some("1 Thessalonians 5:16")
            );
            assert_eq!(
                unified_pill_translation(&imp.compact_pill_button).as_deref(),
                Some("KJV")
            );
            let tooltip = imp.compact_pill_button.tooltip_text().unwrap_or_default();
            assert!(
                tooltip.contains("King James Version (1769)"),
                "pill tooltip should include full translation name, got: {tooltip}"
            );

            let (min_w, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                min_w <= win.min_window_width(),
                "long book title raised window min width to {min_w}"
            );

            // Unified pill popover switches translation in compact single view
            let picker = imp
                .compact_pill_button
                .popover()
                .and_downcast::<SpathaPassagePicker>()
                .expect("compact pill should use SpathaPassagePicker");
            assert!(picker.imp().translation_strip_container.property::<bool>("visible"));
            let mut switched = false;
            let mut chip = picker.imp().translation_chips_box.first_child();
            while let Some(w) = chip {
                if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                    if btn.label().as_deref() == Some("KJVA") {
                        btn.emit_clicked();
                        switched = true;
                        break;
                    }
                }
                chip = w.next_sibling();
            }
            assert!(switched, "expected KJVA translation chip in compact pill popover");
            assert_eq!(imp.active_bible.borrow().as_str(), "KJVA");
            assert_eq!(
                unified_pill_translation(&imp.compact_pill_button).as_deref(),
                Some("KJVA")
            );

            // dock_split_toggle and dock_link_toggle drive split view cleanly
            imp.dock_split_toggle.set_active(true);
            assert!(imp.split_view_enabled.get());
            assert!(imp.split_reader_toggle.is_active());
            assert!(imp.dock_link_toggle.property::<bool>("visible"));
            assert!(!imp.link_panes_toggle.property::<bool>("visible"));
            assert_eq!(unified_pill_translation(&imp.compact_pill_button), None);
            assert!(!picker.imp().translation_strip_container.property::<bool>("visible"));

            imp.dock_link_toggle.set_active(false);
            assert!(!imp.split_view_linked.get());
            assert!(!imp.link_panes_toggle.is_active());
            imp.dock_link_toggle.set_active(true);
            assert!(imp.split_view_linked.get());
            assert!(imp.link_panes_toggle.is_active());

            imp.dock_commentary_toggle.set_active(true);
            assert!(imp.commentary_split_view.shows_sidebar());
            assert!(imp.commentary_toggle.is_active());
            imp.dock_commentary_toggle.set_active(false);
            assert!(!imp.commentary_split_view.shows_sidebar());
            assert!(!imp.commentary_toggle.is_active());

            // Transitioning back to wide mode while in split view restores wide split chrome cleanly
            win.set_responsive_layout_state(false, false);
            assert!(!imp.reader_dock.property::<bool>("visible"));
            assert!(!imp.toast_overlay.has_css_class("spatha-compact-toast"));
            assert!(!imp.compact_pill_button.property::<bool>("visible"));
            assert!(!imp.dock_link_toggle.property::<bool>("visible"));
            assert!(imp.link_panes_toggle.property::<bool>("visible"));
            assert!(imp.split_reader_toggle.property::<bool>("visible"));
            assert!(imp.search_button.property::<bool>("visible"));
            assert!(imp.commentary_toggle.property::<bool>("visible"));
            assert!(!imp.header_bible_button.property::<bool>("visible"));
            assert!(!imp
                .reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .floating_dock_active());

            // Returning to single view in wide mode restores original headerbar
            win.set_split_view_enabled(false);
            assert!(imp.header_bible_button.property::<bool>("visible"));
            assert!(imp.header_nav_box.property::<bool>("visible"));
        });
    }

    #[test]
    fn test_compact_toast_clears_floating_dock() {
        crate::ui::run_gtk_test(|| {
            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }

            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_toast_dock_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }
            win.set_default_size(500, 480);
            win.set_split_view_enabled(false);
            imp.split_view.set_show_sidebar(false);
            imp.commentary_split_view.set_show_sidebar(false);
            win.set_responsive_layout_state(true, false);
            win.present();
            win.show_toast("Copied John 2:1 (KJV) to clipboard");

            let ctx = glib::MainContext::default();
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_millis(450) {
                while ctx.pending() {
                    ctx.iteration(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            let toast_ov = imp.toast_overlay.get();
            let mut toast_widget: Option<gtk::Widget> = None;
            let mut child = toast_ov.first_child();
            while let Some(w) = child {
                if w.css_name() == "toast" {
                    toast_widget = Some(w);
                    break;
                }
                child = w.next_sibling();
            }
            let toast_widget = toast_widget.expect("expected AdwToastWidget child");
            let toast_bounds = toast_widget
                .compute_bounds(toast_ov.upcast_ref::<gtk::Widget>())
                .expect("toast bounds");
            let dock_bounds = imp
                .reader_dock
                .compute_bounds(toast_ov.upcast_ref::<gtk::Widget>())
                .expect("dock bounds");

            let toast_bottom = toast_bounds.y() + toast_bounds.height();
            let dock_top = dock_bounds.y();
            assert!(
                toast_bottom < dock_top,
                "toast bottom ({toast_bottom}) should sit above reader_dock top ({dock_top})"
            );

            let dock_cx = dock_bounds.x() + dock_bounds.width() / 2.0;
            let dock_cy = dock_bounds.y() + dock_bounds.height() / 2.0;
            let picked = toast_ov
                .pick(dock_cx.into(), dock_cy.into(), gtk::PickFlags::DEFAULT)
                .expect("expected widget at dock center");
            assert!(
                picked == *imp.reader_dock || picked.is_ancestor(imp.reader_dock.upcast_ref::<gtk::Widget>()),
                "dock center should not be blocked by toast (picked {:?})",
                picked.css_name()
            );
            win.close();
            let _ = std::fs::remove_file(temp_db);
        });
    }

    #[test]
    fn test_unlinked_split_stacks_before_pane_bars_clip() {
        crate::ui::run_gtk_test(|| {
            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }

            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_split_stack_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }
            imp.split_view.set_show_sidebar(false);
            imp.commentary_split_view.set_show_sidebar(false);
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            set_passage_button_label(&imp.primary_passage_button, "1 Thessalonians 5:16");
            set_passage_button_label(&imp.secondary_passage_button, "1 Thessalonians 5:16");

            let needed_unlinked = win.required_horizontal_split_width();
            assert!(
                needed_unlinked > 720,
                "unlinked split pane bars should require > 720px, got {needed_unlinked}"
            );

            // Narrower than the pane bars need (yet still > 720sp): stacks vertically so nothing clips
            win.clamp_sidebar_for_allocated_width(needed_unlinked - 1);
            assert_eq!(imp.reader_paned.orientation(), gtk::Orientation::Vertical);

            // Wide enough for both pane bars side-by-side: stays horizontal
            win.clamp_sidebar_for_allocated_width(needed_unlinked);
            assert_eq!(imp.reader_paned.orientation(), gtk::Orientation::Horizontal);

            // Linked split has much narrower pane bars, so it stays side-by-side at 760px
            win.set_split_view_linked(true);
            win.clamp_sidebar_for_allocated_width(760);
            assert_eq!(imp.reader_paned.orientation(), gtk::Orientation::Horizontal);

            // Compact mode always stacks vertically regardless of width
            win.set_responsive_layout_state(true, false);
            assert_eq!(imp.reader_paned.orientation(), gtk::Orientation::Vertical);

            win.close();
            let _ = std::fs::remove_file(temp_db);
        });
    }

    #[test]
    fn test_floating_dock_typography_popover_and_controls() {
        crate::ui::run_gtk_test(|| {
            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();

            assert!(imp
                .dock_font_button
                .is_ancestor(imp.reader_dock.upcast_ref::<gtk::Widget>()));
            let font_pop = imp
                .dock_font_button
                .popover()
                .expect("dock_font_button should have a popover");
            assert_eq!(font_pop.position(), gtk::PositionType::Top);

            let outer = font_pop
                .child()
                .and_downcast::<gtk::Box>()
                .expect("typography popover child should be a GtkBox");
            let mut font_list_opt: Option<gtk::Box> = None;
            let mut child = outer.first_child();
            while let Some(w) = child {
                if w.has_css_class("spatha-font-picker-list") {
                    font_list_opt = w.clone().downcast::<gtk::Box>().ok();
                }
                child = w.next_sibling();
            }
            let font_list = font_list_opt.expect("spatha-font-picker-list inside dock popover");
            assert_eq!(imp.dock_font_picker_items.borrow().len(), 6);

            let expected_classes = [
                "font-opt-system",
                "font-opt-serif",
                "font-opt-classic-serif",
                "font-opt-sans",
                "font-opt-atkinson",
                "font-opt-dyslexic",
            ];
            let mut opt_child = font_list.first_child();
            let mut found_classes = Vec::new();
            while let Some(w) = opt_child {
                if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                    if let Some(row) = btn.child().and_downcast::<gtk::Box>() {
                        if let Some(lbl) = row.last_child().and_downcast::<gtk::Label>() {
                            for cls in expected_classes {
                                if lbl.has_css_class(cls) {
                                    found_classes.push(cls);
                                }
                            }
                        }
                    }
                }
                opt_child = w.next_sibling();
            }
            assert_eq!(found_classes, expected_classes);

            win.apply_font_family("dyslexic");
            for (key, check) in imp.dock_font_picker_items.borrow().iter() {
                assert_eq!(check.opacity(), if *key == "dyslexic" { 1.0 } else { 0.0 });
            }
            for (key, check) in imp.header_font_picker_items.borrow().iter() {
                assert_eq!(check.opacity(), if *key == "dyslexic" { 1.0 } else { 0.0 });
            }
            win.apply_font_family("system");

            let inc = imp.dock_font_increase_button.borrow().clone().expect("dock inc");
            let dec = imp.dock_font_decrease_button.borrow().clone().expect("dock dec");
            let lbl = imp.dock_font_size_label.borrow().clone().expect("dock lbl");
            imp.current_font_size.set(18);
            imp.secondary_font_size.set(22);
            win.set_split_view_enabled(false);
            win.update_font_buttons_sensitivity();
            assert_eq!(lbl.label().as_str(), "18pt");
            inc.emit_clicked();
            assert_eq!(imp.current_font_size.get(), 19);
            assert_eq!(lbl.label().as_str(), "19pt");
            dec.emit_clicked();
            assert_eq!(imp.current_font_size.get(), 18);
            assert_eq!(lbl.label().as_str(), "18pt");

            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            win.set_last_focused_secondary(true);
            assert_eq!(lbl.label().as_str(), "22pt");
            inc.emit_clicked();
            assert_eq!(imp.secondary_font_size.get(), 23);
            assert_eq!(imp.current_font_size.get(), 18);
            assert_eq!(lbl.label().as_str(), "23pt");
        });
    }

    #[test]
    fn test_backdrop_blur_follows_renderer() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let dock = win.imp().reader_dock.get();
            assert!(!win.has_css_class("spatha-popover-blur"));
            assert!(!dock.has_css_class("spatha-dock-blur"));
            win.present();
            let renderer = win.renderer().expect("realized window has a renderer");
            let on_gpu = !renderer.is::<gtk::gsk::CairoRenderer>();
            let allow_blur = on_gpu && !crate::ui::prefers_high_contrast();
            assert_eq!(
                win.has_css_class("spatha-popover-blur"),
                allow_blur && crate::ui::popovers_can_blur(&WidgetExt::display(&win))
            );
            assert_eq!(dock.has_css_class("spatha-dock-blur"), allow_blur);
            assert_eq!(
                win.has_css_class("spatha-high-contrast"),
                crate::ui::prefers_high_contrast()
            );

            let passage_popover = win
                .imp()
                .passage_button
                .popover()
                .expect("passage_button should have a popover");
            let menu_popover = win
                .imp()
                .primary_menu_button
                .popover()
                .expect("primary_menu_button should have a popover");
            assert!(passage_popover.is_ancestor(&win));
            assert!(menu_popover.is_ancestor(&win));
            win.destroy();
        });
    }

    #[test]
    fn test_window_min_width_fits_floating_dock() {
        crate::ui::run_gtk_test(|| {
            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            for (split, linked) in [(false, true), (true, true), (true, false)] {
                win.set_split_view_enabled(split);
                win.set_split_view_linked(linked);
                win.set_responsive_layout_state(false, false);
                let wide_request = win.width_request();
                assert!(!imp.reader_dock.is_visible());
                win.set_responsive_layout_state(true, true);
                let (_, dock_w, _, _) = imp.reader_dock.measure(gtk::Orientation::Horizontal, -1);
                assert!(
                    win.width_request() >= dock_w + 2 * SpathaWindow::DOCK_SIDE_GAP,
                    "split={split} linked={linked}: dock needs {dock_w}px, window allows {}px",
                    win.width_request()
                );
                // Known before the dock appears, so the window never grows on going compact
                assert_eq!(wide_request, win.width_request());
            }
        });
    }

    #[test]
    fn test_focus_first_breakpoints_and_narrow_layout() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_bp_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            // Content never forces the window past its requested minimum in BOTH wide and compact modes across all split/sidebar states
            imp.split_view.set_show_sidebar(true);
            imp.commentary_split_view.set_show_sidebar(true);
            for compact in [false, true] {
                win.set_responsive_layout_state(compact, false);
                for (split, linked) in [(false, true), (true, true), (true, false)] {
                    win.set_split_view_enabled(split);
                    win.set_split_view_linked(linked);
                    let (min_w, _, _, _) = win.measure(gtk::Orientation::Horizontal, -1);
                    assert!(
                        min_w <= win.min_window_width(),
                        "compact={compact} split={split} linked={linked}: min_w={min_w} exceeded the window minimum"
                    );
                }
            }

            // Vertical split orientation lowers effective_min_content_width() to the window minimum
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            imp.reader_paned.set_orientation(gtk::Orientation::Vertical);
            assert_eq!(win.effective_min_content_width(), win.min_window_width() as f64);

            // Narrow layout adds Back/Forward buttons to the primary menu and syncs sensitivity
            win.set_responsive_layout_state(false, false);
            assert!(imp.menu_history_back_button.borrow().is_none());
            assert!(imp.menu_history_forward_button.borrow().is_none());
            win.set_responsive_layout_state(true, true);
            // Toggling split view rebuilds the primary menu, so look the buttons up afterwards
            win.set_split_view_enabled(false);
            let back_btn = imp
                .menu_history_back_button
                .borrow()
                .clone()
                .expect("menu history back button in narrow mode");
            let fwd_btn = imp
                .menu_history_forward_button
                .borrow()
                .clone()
                .expect("menu history forward button in narrow mode");

            win.set_active_passage(VerseKey::new("Genesis", 1, 1));
            win.set_active_passage(VerseKey::new("Psalms", 23, 1));
            win.update_history_buttons_state();
            assert!(back_btn.is_sensitive());
            assert!(!fwd_btn.is_sensitive());

            // Toggling a sidebar rebuilds the menu too; the new buttons must keep the same state
            for sidebar in [&*imp.split_view, &*imp.commentary_split_view] {
                sidebar.set_show_sidebar(!sidebar.shows_sidebar());
                let back = imp.menu_history_back_button.borrow().clone().unwrap();
                let fwd = imp.menu_history_forward_button.borrow().clone().unwrap();
                assert!(back.is_sensitive());
                assert!(!fwd.is_sensitive(), "Forward enabled without forward history");
            }

            win.set_responsive_layout_state(false, false);
            assert!(imp.menu_history_back_button.borrow().is_none());
            assert!(imp.menu_history_forward_button.borrow().is_none());

            win.close();
            let _ = std::fs::remove_file(temp_db);
        });
    }

    #[test]
    fn test_commentary_font_dropdown_independent_from_reader() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let panel = imp.commentary_panel.borrow().clone().expect("commentary panel");
            let com_imp = panel.imp();

            // Commentary font dropdown lives inside font_box with the same style class as headerbar
            assert!(com_imp
                .font_menu_button
                .is_ancestor(com_imp.font_box.upcast_ref::<gtk::Widget>()));
            assert!(com_imp.font_menu_button.has_css_class("spatha-font-menu-btn"));
            assert_eq!(com_imp.font_picker_items.borrow().len(), 6);

            // Reader and commentary start independent at system
            win.apply_font_family("system");
            win.apply_commentary_font_family("system");
            assert_eq!(*imp.current_font_family.borrow(), "system");
            assert_eq!(*imp.commentary_font_family.borrow(), "system");
            assert_eq!(panel.current_font_family(), "system");

            // Changing reader font does not affect commentary font
            win.apply_font_family("serif");
            assert_eq!(*imp.current_font_family.borrow(), "serif");
            assert_eq!(imp.settings.string("font-family").as_str(), "serif");
            assert_eq!(*imp.commentary_font_family.borrow(), "system");
            assert_eq!(panel.current_font_family(), "system");
            assert_eq!(
                imp.settings.string("commentary-font-family").as_str(),
                "system"
            );

            // Changing commentary font via its dropdown emits font-family-selected and leaves reader untouched
            let pop = com_imp
                .font_menu_button
                .popover()
                .expect("commentary font popover");
            let list = pop
                .child()
                .and_downcast::<gtk::Box>()
                .expect("commentary font list");
            let mut dyslexic_btn = None;
            let mut child = list.first_child();
            while let Some(w) = child {
                if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                    if let Some(row) = btn.child().and_downcast::<gtk::Box>() {
                        if let Some(lbl) = row.last_child().and_downcast::<gtk::Label>() {
                            if lbl.has_css_class("font-opt-dyslexic") {
                                dyslexic_btn = Some(btn);
                                break;
                            }
                        }
                    }
                }
                child = w.next_sibling();
            }
            dyslexic_btn
                .expect("dyslexic option button in commentary font dropdown")
                .emit_clicked();

            assert_eq!(*imp.commentary_font_family.borrow(), "dyslexic");
            assert_eq!(panel.current_font_family(), "dyslexic");
            assert_eq!(
                imp.settings.string("commentary-font-family").as_str(),
                "dyslexic"
            );
            for (key, check) in com_imp.font_picker_items.borrow().iter() {
                assert_eq!(check.opacity(), if *key == "dyslexic" { 1.0 } else { 0.0 });
            }
            // Reader font stayed serif!
            assert_eq!(*imp.current_font_family.borrow(), "serif");
            assert_eq!(imp.settings.string("font-family").as_str(), "serif");

            // Switching reader font again still leaves commentary font as dyslexic
            win.apply_font_family("atkinson_hyperlegible");
            assert_eq!(*imp.current_font_family.borrow(), "atkinson_hyperlegible");
            assert_eq!(panel.current_font_family(), "dyslexic");
            assert_eq!(
                imp.settings.string("commentary-font-family").as_str(),
                "dyslexic"
            );

            // Unknown font normalizes to system
            win.apply_commentary_font_family("unknown-font");
            assert_eq!(panel.current_font_family(), "system");
            assert_eq!(
                imp.settings.string("commentary-font-family").as_str(),
                "system"
            );
        });
    }

    #[test]
    fn test_verse_context_menu_single_vs_multi_selection() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!("spatha_ctx_test_{}.db", glib::random_int()));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            win.set_active_bible("KJV");
            win.set_active_passage(VerseKey::new("John", 2, 1));

            let reader = imp.reader_view.borrow().clone().expect("reader view");

            // Single-verse right click has Stack with Copy Verse, Bookmark, and Study Notes
            let single_pop = win.build_verse_context_menu_popover(&reader, false, 1, 1, 10, 10);
            let single_stack = single_pop
                .child()
                .and_downcast::<gtk::Stack>()
                .expect("single-verse menu uses GtkStack");
            let single_box = single_stack
                .child_by_name("main")
                .and_downcast::<gtk::Box>()
                .expect("main menu box");
            let mut single_buttons = Vec::new();
            let mut child = single_box.first_child();
            while let Some(w) = child {
                if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                    single_buttons.push(btn);
                }
                child = w.next_sibling();
            }
            assert_eq!(single_buttons.len(), 3);
            single_pop.unparent();

            // Multi-verse right click ONLY shows the Copy Verses option
            let multi_pop = win.build_verse_context_menu_popover(&reader, false, 1, 4, 10, 10);
            let multi_box = multi_pop
                .child()
                .and_downcast::<gtk::Box>()
                .expect("multi-verse menu only shows direct GtkBox");
            let mut multi_buttons = Vec::new();
            let mut mchild = multi_box.first_child();
            while let Some(w) = mchild {
                if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                    multi_buttons.push(btn);
                }
                mchild = w.next_sibling();
            }
            assert_eq!(multi_buttons.len(), 1);
            let btn_box = multi_buttons[0]
                .child()
                .and_downcast::<gtk::Box>()
                .expect("copy button box");
            let lbl = btn_box
                .last_child()
                .and_downcast::<gtk::Label>()
                .expect("copy label");
            assert_eq!(lbl.text().as_str(), "Copy Verses");

            // Clicking Copy Verses copies the exact range formatted as John 2:1-4 KJV
            multi_buttons[0].emit_clicked();
            multi_pop.unparent();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_ctrl_c_copies_only_when_reader_focused() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!("spatha_ctrl_c_test_{}.db", glib::random_int()));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }
            win.set_split_view_enabled(false);
            win.set_active_bible("KJV");
            win.set_active_passage(VerseKey::new("John", 2, 1));
            win.present();

            let reader = imp.reader_view.borrow().clone().expect("reader view");
            let mut key_ctrl: Option<gtk::EventControllerKey> = None;
            let ctrls = reader.observe_controllers();
            for i in 0..ctrls.n_items() {
                if let Some(item) = ctrls.item(i) {
                    if let Ok(kc) = item.downcast::<gtk::EventControllerKey>() {
                        key_ctrl = Some(kc);
                        break;
                    }
                }
            }
            let kc = key_ctrl.expect("SpathaReaderView should have EventControllerKey");
            assert_eq!(kc.propagation_phase(), gtk::PropagationPhase::Capture);

            // 1. Focus inside study notes -> reader does NOT have focus, Ctrl+C must NOT be intercepted
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.focus_notes();
            }
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            assert!(!reader.has_reader_focus(), "reader must not report focus when notes has focus");
            let handled_when_notes_focused: bool = kc.emit_by_name(
                "key-pressed",
                &[&gdk::Key::c, &0u32, &gdk::ModifierType::CONTROL_MASK],
            );
            assert!(!handled_when_notes_focused, "Ctrl+C should proceed when Bible text is not focused");

            // 2. Focus inside Bible reader -> single verse Ctrl+C is handled and shows toast for John 2:1
            reader.web_view().grab_focus();
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
            assert!(reader.has_reader_focus(), "reader should report focus after web_view.grab_focus()");

            let handled_single: bool = kc.emit_by_name(
                "key-pressed",
                &[&gdk::Key::c, &0u32, &gdk::ModifierType::CONTROL_MASK],
            );
            assert!(handled_single, "Ctrl+C should be handled when Bible text has focus");
            let single_toast = imp
                .current_toast
                .borrow()
                .as_ref()
                .and_then(|t| t.title())
                .map(|s| s.to_string());
            assert_eq!(single_toast.as_deref(), Some("Copied John 2:1 (KJV) to clipboard"));

            // 3. With multi-verse selection (John 2:1-4), Ctrl+C copies the full range
            reader.set_selected_verse_range(Some((1, 4)));
            let handled_multi: bool = kc.emit_by_name(
                "key-pressed",
                &[&gdk::Key::c, &0u32, &gdk::ModifierType::CONTROL_MASK],
            );
            assert!(handled_multi, "Ctrl+C should copy multi-verse selection when focused");
            let multi_toast = imp
                .current_toast
                .borrow()
                .as_ref()
                .and_then(|t| t.title())
                .map(|s| s.to_string());
            assert_eq!(multi_toast.as_deref(), Some("Copied John 2:1-4 (KJV) to clipboard"));

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_commentary_sidebar_empty_state_and_split_view_tracking() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!("spatha_com_test_{}.db", glib::random_int()));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            // 0. Right commentary sidebar defaults to wider 0.42 fraction within [280, 540]
            assert!((imp.commentary_split_view.sidebar_width_fraction() - 0.42).abs() < 0.001);
            assert_eq!(imp.commentary_split_view.min_sidebar_width(), 280.0);
            assert!(imp.commentary_split_view.max_sidebar_width() <= 540.0);

            // 1. Toggle commentary sidebar on & check empty state if no local commentaries
            imp.commentary_toggle.set_active(true);
            assert!(imp.commentary_split_view.shows_sidebar());

            let panel = imp.commentary_panel.borrow().clone().expect("commentary panel");
            if imp.sword_mgr.borrow().commentary_count() == 0 {
                assert_eq!(panel.visible_page_name().as_deref(), Some("empty"));
                assert_eq!(panel.empty_message_text(), "No commentaries are installed.");
            }

            // 2. Unlocked split view tracks whichever Bible pane was last interacted with
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);

            let gen_1_3 = VerseKey::new("Genesis", 1, 3);
            let rom_8_28 = VerseKey::new("Romans", 8, 28);
            win.set_active_passage(gen_1_3.clone());
            win.set_secondary_passage(rom_8_28.clone());

            win.set_last_focused_secondary(false);
            assert_eq!(win.target_commentary_verse_key(), gen_1_3);

            win.set_last_focused_secondary(true);
            assert_eq!(win.target_commentary_verse_key(), rom_8_28);

            // Clicking secondary pane navigation switches focus back to secondary, primary switches to primary
            imp.primary_prev_button.emit_clicked();
            assert!(!win.last_focused_secondary());
            imp.secondary_next_button.emit_clicked();
            assert!(win.last_focused_secondary());

            // Simulate commentary module state and verse-click scrolling
            let test_mod = crate::backend::ModuleInfo::new(
                "TestCom",
                "Test Commentary",
                ModuleType::Commentary,
                "en",
            );
            panel.set_installed_commentaries(&[test_mod], Some("TestCom"));
            *imp.active_commentary.borrow_mut() = "TestCom".to_string();
            let current_target = win.target_commentary_verse_key();
            *imp.last_commentary_chapter.borrow_mut() = Some((
                current_target.book.clone(),
                current_target.chapter,
                "TestCom".to_string(),
            ));
            win.sync_commentary_after_verse_click(true, 14);
            assert_eq!(panel.last_scrolled_verse(), 14);

            // When panes are linked, target always tracks active_verse
            win.set_split_view_linked(true);
            win.set_last_focused_secondary(true);
            assert_eq!(win.target_commentary_verse_key(), *imp.active_verse.borrow());

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_narrow_width_collapses_both_sidebars_to_overlay() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!("spatha_collapse_test_{}.db", glib::random_int()));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            // Wide dual-pane unlinked width keeps both sidebars uncollapsed
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            let min_unlinked = win.effective_min_content_width();
            let wide_w = (min_unlinked + 600.0).ceil() as i32;
            let narrow_w = (min_unlinked + 100.0).ceil() as i32;
            win.clamp_sidebar_for_allocated_width(wide_w);
            imp.split_view.set_show_sidebar(true);
            imp.commentary_split_view.set_show_sidebar(true);
            assert!(!imp.split_view.is_collapsed());
            assert!(!imp.commentary_split_view.is_collapsed());
            assert!(imp.split_view.shows_sidebar());
            assert!(imp.commentary_split_view.shows_sidebar());

            // Narrow width (min unlinked + 100px: available < 260px) collapses both
            // sidebars into overlay mode and hides them
            win.clamp_sidebar_for_allocated_width(narrow_w);
            assert!(imp.split_view.is_collapsed());
            assert!(imp.commentary_split_view.is_collapsed());
            assert!(!imp.split_view.shows_sidebar());
            assert!(!imp.commentary_split_view.shows_sidebar());

            // Opening one overlay sidebar shows it without uncollapsing; opening the other closes the first
            imp.sidebar_toggle.set_active(true);
            assert!(imp.split_view.is_collapsed());
            assert!(imp.split_view.shows_sidebar());

            imp.commentary_toggle.set_active(true);
            assert!(imp.commentary_split_view.is_collapsed());
            assert!(imp.commentary_split_view.shows_sidebar());
            assert!(!imp.split_view.shows_sidebar());

            // Widening back uncollapses both
            win.clamp_sidebar_for_allocated_width(wide_w);
            assert!(!imp.split_view.is_collapsed());
            assert!(!imp.commentary_split_view.is_collapsed());

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_flexible_sidebar_collapse_option_a() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_flex_collapse_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            // Dual pane unlinked mode
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            let min_unlinked = win.effective_min_content_width();
            assert!(min_unlinked >= 860.0);

            // Tier 1 width: enough for 1 docked sidebar (e.g. +350px), not 2 (+540px)
            let tier1_w = (min_unlinked + 350.0).ceil() as i32;
            win.clamp_sidebar_for_allocated_width(tier1_w);

            // 1. With only left sidebar open, left stays docked and commentary is collapsed as overlay-ready
            imp.sidebar_toggle.set_active(true);
            imp.commentary_toggle.set_active(false);
            assert!(!imp.split_view.is_collapsed());
            assert!(imp.split_view.shows_sidebar());
            assert!(imp.commentary_split_view.is_collapsed());
            assert!(!imp.commentary_split_view.shows_sidebar());

            // 2. Opening commentary in Tier 1 opens it as an overlay WITHOUT closing docked left sidebar
            imp.commentary_toggle.set_active(true);
            assert!(!imp.split_view.is_collapsed());
            assert!(imp.split_view.shows_sidebar());
            assert!(imp.commentary_split_view.is_collapsed());
            assert!(imp.commentary_split_view.shows_sidebar());

            // 3. Closing docked left sidebar promotes open commentary overlay to docked
            imp.sidebar_toggle.set_active(false);
            assert!(!imp.split_view.shows_sidebar());
            assert!(imp.split_view.is_collapsed());
            assert!(!imp.commentary_split_view.is_collapsed());
            assert!(imp.commentary_split_view.shows_sidebar());

            // 3b. Closing the remaining docked right sidebar closes both without reopening left
            imp.commentary_toggle.set_active(false);
            assert!(!imp.split_view.shows_sidebar());
            assert!(!imp.commentary_split_view.shows_sidebar());

            // 3c. Opening left docks it and collapses right; closing left closes both without reopening right
            imp.sidebar_toggle.set_active(true);
            assert!(!imp.split_view.is_collapsed());
            assert!(imp.split_view.shows_sidebar());
            assert!(imp.commentary_split_view.is_collapsed());
            assert!(!imp.commentary_split_view.shows_sidebar());
            imp.sidebar_toggle.set_active(false);
            assert!(!imp.split_view.shows_sidebar());
            assert!(!imp.commentary_split_view.shows_sidebar());

            // 4. Tier 2 width: enough for both sidebars docked simultaneously (+650px)
            let tier2_w = (min_unlinked + 650.0).ceil() as i32;
            win.clamp_sidebar_for_allocated_width(tier2_w);
            imp.sidebar_toggle.set_active(true);
            imp.commentary_toggle.set_active(true);
            assert!(!imp.split_view.is_collapsed());
            assert!(!imp.commentary_split_view.is_collapsed());
            assert!(imp.split_view.shows_sidebar());
            assert!(imp.commentary_split_view.shows_sidebar());

            // Mutual clamping: widening left sidebar reduces right max_sidebar_width so center keeps >= min_unlinked
            imp.split_view.set_sidebar_width_fraction(450.0 / tier2_w as f64);
            win.clamp_sidebar_for_allocated_width(tier2_w);
            assert!(imp.commentary_split_view.max_sidebar_width() <= 650.0 - 260.0 + 1.0);

            // 5. Shrinking from Tier 2 -> Tier 1 with both open collapses commentary while keeping left docked,
            // and preserves commentary-sidebar-visible in settings
            assert!(imp.settings.boolean("commentary-sidebar-visible"));
            win.clamp_sidebar_for_allocated_width(tier1_w);
            assert!(!imp.split_view.is_collapsed());
            assert!(imp.split_view.shows_sidebar());
            assert!(imp.commentary_split_view.is_collapsed());
            assert!(!imp.commentary_split_view.shows_sidebar());
            assert!(imp.settings.boolean("commentary-sidebar-visible"));

            // 6. Long book title increases effective_min_content_width() to prevent pane bar button overlap
            set_passage_button_label(&imp.primary_passage_button, "1 Thessalonians 5:16");
            set_passage_button_label(&imp.secondary_passage_button, "1 Thessalonians 5:16");
            let long_min = win.effective_min_content_width();
            assert!(long_min > min_unlinked);

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_verse_of_the_day_dialog_settings_sync_and_open_in_reader() {
        crate::ui::run_gtk_test(|| {
            use crate::backend::verse_of_the_day::SimpleDate;

            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_votd_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            let prev_startup_pref = imp.settings.boolean("show-verse-of-the-day-on-startup");

            // 1. Actions registered on main window
            assert!(win.lookup_action("show-verse-of-the-day").is_some());
            assert!(win.lookup_action("preferences").is_some());

            // 2. Ordinary day dialog (2026-12-12 -> Ecclesiastes 12:13)
            let dialog = SpathaVerseOfTheDayDialog::new_for_date(
                imp.sword_mgr.clone(),
                SimpleDate::new(2026, 12, 12),
                "KJV",
                None,
                ReaderColorScheme::Light,
                "serif",
            );
            assert_eq!(dialog.reference_text(), "Ecclesiastes 12:13");
            assert!(!dialog.has_css_class("votd-is-holiday"));
            assert_eq!(dialog.badge_text(), "Wisdom");
            assert!(!dialog.fallback_banner_visible());

            // Translation menu contains ONLY installed Bibles (never Manage Modules / Download)
            let menu_model = dialog
                .translation_menu_model()
                .expect("Translation popover must have a menu model");
            assert!(menu_model.n_items() >= 1);
            for i in 0..menu_model.n_items() {
                if let Some(lbl) = menu_model
                    .item_attribute_value(i, "label", Some(&String::static_variant_type()))
                    .and_then(|v| v.get::<String>())
                {
                    let lower = lbl.to_lowercase();
                    assert!(!lower.contains("manage modules"), "Unexpected Manage Modules item: {}", lbl);
                    assert!(!lower.contains("download"), "Unexpected Download item: {}", lbl);
                }
            }

            // 3. Holiday dialog (2026-12-25 -> Isaiah 9:6, Christmas Day)
            dialog.load_for_date(SimpleDate::new(2026, 12, 25), "KJV");
            assert!(dialog.has_css_class("votd-is-holiday"));
            assert_eq!(dialog.badge_text(), "Christmas Day");
            assert_eq!(dialog.reference_text(), "Isaiah 9:6");

            // 4. Fallback banner when requested translation lacks the book
            dialog.select_translation("MISSING_MOD");
            assert!(dialog.fallback_banner_visible());
            assert!(dialog
                .fallback_banner_text()
                .contains("Isaiah is not available in MISSING_MOD — showing KJV instead."));

            // 5. Live two-way sync between Preferences SwitchRow, GSettings, and dialog CheckButton
            let (_prefs_dialog, switch_row) = win.create_preferences_dialog();
            let check = dialog.dont_show_checkbox();

            let _ = imp.settings.set_boolean("show-verse-of-the-day-on-startup", true);
            assert!(switch_row.is_active());
            assert!(!check.is_active());

            check.set_active(true);
            assert!(!imp.settings.boolean("show-verse-of-the-day-on-startup"));
            assert!(!switch_row.is_active());

            switch_row.set_active(true);
            assert!(imp.settings.boolean("show-verse-of-the-day-on-startup"));
            assert!(!check.is_active());

            // 6. Open in Reader navigates primary window to the selected verse
            let opened = win.show_verse_of_the_day_for_date(SimpleDate::new(2026, 4, 7));
            assert_eq!(opened.reference_text(), "John 20:27–28");
            opened.trigger_open_in_reader();
            let active_vk = imp.active_verse.borrow().clone();
            assert_eq!(active_vk.book, "John");
            assert_eq!(active_vk.chapter, 20);
            assert_eq!(active_vk.verse, 27);

            // 7. Startup guard: disabled preference does not schedule startup dialog
            imp.has_shown_startup_votd.set(false);
            let _ = imp.settings.set_boolean("show-verse-of-the-day-on-startup", false);
            win.maybe_show_startup_verse_of_the_day();
            assert!(imp.has_shown_startup_votd.get());

            let _ = imp
                .settings
                .set_boolean("show-verse-of-the-day-on-startup", prev_startup_pref);
            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_chapter_swipe_and_overscroll_button_navigation() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_swipe_nav_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            // 1. Single view swipe commit advances and retreats chapters cleanly
            win.set_split_view_enabled(false);
            win.set_active_bible("KJV");
            win.set_active_passage(VerseKey::new("John", 1, 5));

            win.commit_chapter_from_swipe(1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 2, 1));
            assert_eq!(passage_button_label(&imp.passage_button).as_deref(), Some("John 2:1"));
            assert_eq!(passage_button_label(&imp.primary_passage_button).as_deref(), Some("John 2:1"));
            assert_eq!(imp.settings.string("active-verse-key").as_str(), "John 2:1");

            win.commit_chapter_from_swipe(-1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 1, 1));
            assert_eq!(passage_button_label(&imp.passage_button).as_deref(), Some("John 1:1"));

            // 2. Boundaries (Genesis 1 and Revelation 22) do not wrap or advance past bounds
            win.set_active_passage(VerseKey::new("Genesis", 1, 1));
            win.commit_chapter_from_swipe(-1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 1, 1));

            win.set_active_passage(VerseKey::new("Revelation", 22, 1));
            win.commit_chapter_from_swipe(1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Revelation", 22, 1));

            // 3. Linked split view synchronizes both panes on swipe from either pane
            win.set_split_view_enabled(true);
            win.set_split_view_linked(true);
            win.set_secondary_bible("KJV");
            win.set_active_passage(VerseKey::new("John", 3, 1));

            win.commit_chapter_from_swipe(1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 4, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("John", 4, 1));
            assert_eq!(passage_button_label(&imp.secondary_passage_button).as_deref(), Some("John 4:1"));

            win.commit_chapter_from_swipe(1, true);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 5, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("John", 5, 1));

            // 4. Unlinked split view advances only the swiped pane
            win.set_split_view_linked(false);
            win.commit_chapter_from_swipe(1, true);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 5, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("John", 6, 1));

            // 5. Revealed overscroll button (chapter-step-requested signal) lands at verse 1
            let reader = imp.reader_view.borrow().clone().expect("primary reader");
            let sec_reader = imp.secondary_reader_view.borrow().clone().expect("secondary reader");

            reader.emit_by_name::<()>("chapter-step-requested", &[&-1i32]);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 4, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("John", 6, 1));

            sec_reader.emit_by_name::<()>("chapter-step-requested", &[&1i32]);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 4, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("John", 7, 1));

            win.set_split_view_linked(true);
            sec_reader.emit_by_name::<()>("chapter-step-requested", &[&1i32]);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 5, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("John", 5, 1));

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_preferences_swipe_gesture_toggle_buttons_follow_setting() {
        fn collect(widget: &gtk::Widget, out: &mut Vec<gtk::ToggleButton>) {
            if let Some(btn) = widget.downcast_ref::<gtk::ToggleButton>() {
                let label = btn.label();
                if matches!(label.as_deref(), Some("History") | Some("Chapters")) {
                    out.push(btn.clone());
                }
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                collect(&c, out);
                child = c.next_sibling();
            }
        }

        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let prev_setting = imp.settings.string("swipe-gesture");
            let _ = imp.settings.set_string("swipe-gesture", "history");

            let (dialog, ..) = win.create_preferences_dialog_all_rows();
            let mut buttons = Vec::new();
            collect(dialog.preferences_page().upcast_ref::<gtk::Widget>(), &mut buttons);
            assert_eq!(buttons.len(), 2, "expected History and Chapters buttons");
            let (history_btn, chapters_btn) = (&buttons[0], &buttons[1]);
            assert!(history_btn.is_active());
            assert!(!chapters_btn.is_active());

            // Choosing "Chapters" updates the setting and the other button.
            chapters_btn.set_active(true);
            assert_eq!(imp.settings.string("swipe-gesture").as_str(), "chapters");
            assert!(!win.swipe_navigates_history());
            assert!(chapters_btn.is_active());
            assert!(!history_btn.is_active());

            // Changing the setting elsewhere updates the buttons.
            let _ = imp.settings.set_string("swipe-gesture", "history");
            assert!(history_btn.is_active());
            assert!(!chapters_btn.is_active());

            let _ = imp.settings.set_string("swipe-gesture", &prev_setting);
            win.close();
        });
    }

    #[test]
    fn test_history_swipe_mode_navigates_back_and_forward() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_history_swipe_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }
            let prev_setting = imp.settings.string("swipe-gesture");
            let _ = imp.settings.set_string("swipe-gesture", "history");
            assert!(win.swipe_navigates_history());

            win.set_split_view_enabled(false);
            win.set_active_bible("KJV");
            win.set_history_clock_ms(Some(1_000));
            win.set_active_passage(VerseKey::new("John", 3, 16));
            win.set_history_clock_ms(Some(20_000));
            win.set_active_passage(VerseKey::new("Romans", 8, 28));

            let reader = imp.reader_view.borrow().clone().expect("primary reader");
            assert!(reader.history_swipe_mode());
            assert_eq!(reader.imp().history_bounds.get(), (true, false));
            {
                let st = reader.imp().swipe_state.borrow();
                assert!(st.has_prev && !st.has_next);
            }

            // Swipe right (delta -1) goes Back, landing on the remembered verse.
            win.set_history_clock_ms(Some(40_000));
            win.commit_history_from_swipe(-1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 3, 16));
            assert_eq!(reader.imp().history_bounds.get(), (true, true));

            // Swipe left (delta +1) goes Forward again.
            win.commit_history_from_swipe(1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 28));
            assert!(!imp.primary_history.borrow().can_go_forward());

            // No forward history: committing does nothing.
            win.commit_history_from_swipe(1, false);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 28));

            // Turning the setting off restores chapter swipes and chapter bounds.
            let _ = imp.settings.set_string("swipe-gesture", "chapters");
            assert!(!reader.history_swipe_mode());
            {
                let st = reader.imp().swipe_state.borrow();
                assert!(st.has_prev && st.has_next);
            }

            let _ = imp.settings.set_string("swipe-gesture", &prev_setting);
            win.set_history_clock_ms(None);
            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_bookmark_button_cycles_colors_and_removes() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_bm_cycle_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }
            win.populate_bookmarks();

            let assert_button_state = |btn: &gtk::Button, expected_color: Option<&str>| {
                if let Some(color) = expected_color {
                    assert_eq!(
                        btn.icon_name().as_deref(),
                        Some("user-bookmarks-symbolic"),
                        "expected active bookmark icon for color {}",
                        color
                    );
                    assert!(btn.has_css_class("bookmark-btn-active"));
                    for &(id, _) in BOOKMARK_COLORS {
                        let cls = format!("bookmark-btn-{}", id);
                        if id == color {
                            assert!(btn.has_css_class(&cls), "missing css class {}", cls);
                        } else {
                            assert!(!btn.has_css_class(&cls), "unexpected css class {}", cls);
                        }
                    }
                } else {
                    assert_eq!(btn.icon_name().as_deref(), Some("bookmark-new-symbolic"));
                    assert!(!btn.has_css_class("bookmark-btn-active"));
                    for &(id, _) in BOOKMARK_COLORS {
                        assert!(!btn.has_css_class(&format!("bookmark-btn-{}", id)));
                    }
                }
            };

            // 1. Single view: 7 clicks cycle yellow -> cyan -> purple -> red -> green -> None -> yellow
            win.set_split_view_enabled(false);
            win.set_active_bible("KJV");
            let john_3_16 = VerseKey::new("John", 3, 16);
            win.set_active_passage(john_3_16.clone());
            assert_button_state(&imp.bookmark_button, None);

            let expected_cycle: [Option<&str>; 7] = [
                Some("yellow"),
                Some("cyan"),
                Some("purple"),
                Some("red"),
                Some("green"),
                None,
                Some("yellow"),
            ];
            for expected in expected_cycle {
                imp.bookmark_button.emit_clicked();
                let db_color = imp
                    .user_data
                    .borrow()
                    .get_bookmark_for_verse(&john_3_16)
                    .map(|b| b.color);
                assert_eq!(db_color.as_deref(), expected);
                assert_button_state(&imp.bookmark_button, expected);
            }

            // Navigating away from bookmarked verse resets button, navigating back restores it
            let rom_8_28 = VerseKey::new("Romans", 8, 28);
            win.set_active_passage(rom_8_28.clone());
            assert_button_state(&imp.bookmark_button, None);
            win.set_active_passage(john_3_16.clone());
            assert_button_state(&imp.bookmark_button, Some("yellow"));

            // 2. Split unlinked view: primary and secondary buttons cycle independently
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            let exodus_20 = VerseKey::new("Exodus", 20, 1);
            let psalms_23 = VerseKey::new("Psalms", 23, 1);
            win.set_active_passage(exodus_20.clone());
            win.set_secondary_passage(psalms_23.clone());
            assert_button_state(&imp.primary_bookmark_button, None);
            assert_button_state(&imp.secondary_bookmark_button, None);

            // Cycle primary through all 5 colors + removal while secondary stays untouched
            let pane_cycle: [Option<&str>; 6] = [
                Some("yellow"),
                Some("cyan"),
                Some("purple"),
                Some("red"),
                Some("green"),
                None,
            ];
            for expected in pane_cycle {
                imp.primary_bookmark_button.emit_clicked();
                let pri_db = imp
                    .user_data
                    .borrow()
                    .get_bookmark_for_verse(&exodus_20)
                    .map(|b| b.color);
                let sec_db = imp
                    .user_data
                    .borrow()
                    .get_bookmark_for_verse(&psalms_23)
                    .map(|b| b.color);
                assert_eq!(pri_db.as_deref(), expected);
                assert_eq!(sec_db, None);
                assert_button_state(&imp.primary_bookmark_button, expected);
                assert_button_state(&imp.secondary_bookmark_button, None);
            }

            // Cycle secondary through all 5 colors + removal while primary stays untouched
            for expected in pane_cycle {
                imp.secondary_bookmark_button.emit_clicked();
                let pri_db = imp
                    .user_data
                    .borrow()
                    .get_bookmark_for_verse(&exodus_20)
                    .map(|b| b.color);
                let sec_db = imp
                    .user_data
                    .borrow()
                    .get_bookmark_for_verse(&psalms_23)
                    .map(|b| b.color);
                assert_eq!(pri_db, None);
                assert_eq!(sec_db.as_deref(), expected);
                assert_button_state(&imp.primary_bookmark_button, None);
                assert_button_state(&imp.secondary_bookmark_button, expected);
            }

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_bookmark_button_right_click_options_popover() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_bm_popover_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }
            win.populate_bookmarks();

            // 1. All 3 bookmark buttons have a secondary (right-click) GestureClick controller
            let has_secondary_gesture = |btn: &gtk::Button| -> bool {
                let model = btn.observe_controllers();
                for i in 0..model.n_items() {
                    if let Some(obj) = model.item(i) {
                        if let Ok(gesture) = obj.downcast::<gtk::GestureClick>() {
                            if gesture.button() == gdk::BUTTON_SECONDARY {
                                return true;
                            }
                        }
                    }
                }
                false
            };
            assert!(has_secondary_gesture(&imp.bookmark_button));
            assert!(has_secondary_gesture(&imp.primary_bookmark_button));
            assert!(has_secondary_gesture(&imp.secondary_bookmark_button));

            let collect_popover_buttons = |popover: &gtk::Popover| -> (Vec<(String, bool, gtk::Button)>, gtk::Button) {
                let options_box = popover
                    .child()
                    .and_downcast::<gtk::Box>()
                    .expect("popover options box");
                let mut color_items = Vec::new();
                let mut seen_separator = false;
                let mut remove_btn = None;

                let mut child_opt = options_box.first_child();
                while let Some(child) = child_opt {
                    let next = child.next_sibling();
                    if child.is::<gtk::Separator>() {
                        seen_separator = true;
                    } else if let Ok(btn) = child.downcast::<gtk::Button>() {
                        let row = btn.child().and_downcast::<gtk::Box>().expect("button row");
                        if !seen_separator {
                            let mut row_label = String::new();
                            let mut has_check = false;
                            let mut rc = row.first_child();
                            while let Some(item) = rc {
                                if let Ok(lbl) = item.clone().downcast::<gtk::Label>() {
                                    row_label = lbl.text().to_string();
                                } else if let Ok(img) = item.clone().downcast::<gtk::Image>() {
                                    if img.icon_name().as_deref() == Some("object-select-symbolic") {
                                        has_check = true;
                                    }
                                }
                                rc = item.next_sibling();
                            }
                            color_items.push((row_label, has_check, btn));
                        } else {
                            let lbl = row
                                .last_child()
                                .and_downcast::<gtk::Label>()
                                .expect("remove label");
                            assert_eq!(lbl.text().as_str(), "Remove Bookmark");
                            remove_btn = Some(btn);
                        }
                    }
                    child_opt = next;
                }

                assert!(seen_separator, "expected separator before Remove Bookmark");
                (color_items, remove_btn.expect("Remove Bookmark button"))
            };

            // 2. Popover on unbookmarked verse: 5 colors (no checkmarks) + disabled Remove Bookmark
            win.set_split_view_enabled(false);
            let john_1_1 = VerseKey::new("John", 1, 1);
            win.set_active_passage(john_1_1.clone());

            let pop1 = win.build_bookmark_options_popover(
                imp.bookmark_button.upcast_ref::<gtk::Widget>(),
                false,
            );
            let (colors1, rm1) = collect_popover_buttons(&pop1);
            assert_eq!(colors1.len(), BOOKMARK_COLORS.len());
            for (idx, &(_, color_name)) in BOOKMARK_COLORS.iter().enumerate() {
                assert_eq!(colors1[idx].0, color_name);
                assert!(!colors1[idx].1, "no checkmark expected when unbookmarked");
            }
            assert!(!rm1.is_sensitive());

            // Select "Purple"
            let purple_btn = colors1
                .iter()
                .find(|(name, _, _)| name == "Purple")
                .map(|(_, _, b)| b.clone())
                .expect("Purple button");
            purple_btn.emit_clicked();
            pop1.unparent();

            assert_eq!(
                imp.user_data
                    .borrow()
                    .get_bookmark_for_verse(&john_1_1)
                    .map(|b| b.color)
                    .as_deref(),
                Some("purple")
            );
            assert_eq!(
                imp.bookmark_button.icon_name().as_deref(),
                Some("user-bookmarks-symbolic")
            );
            assert!(imp.bookmark_button.has_css_class("bookmark-btn-purple"));

            // 3. Reopen popover: Purple is checked and Remove Bookmark is enabled
            // Also verify rebuilding without manual unparent replaces any previous popover cleanly
            let pop_stale = win.build_bookmark_options_popover(
                imp.bookmark_button.upcast_ref::<gtk::Widget>(),
                false,
            );
            assert!(pop_stale.parent().is_some());
            let pop2 = win.build_bookmark_options_popover(
                imp.bookmark_button.upcast_ref::<gtk::Widget>(),
                false,
            );
            assert!(pop_stale.parent().is_none());
            assert!(pop2.parent().is_some());
            let (colors2, rm2) = collect_popover_buttons(&pop2);
            for (name, checked, _) in &colors2 {
                assert_eq!(*checked, name == "Purple");
            }
            assert!(rm2.is_sensitive());
            rm2.emit_clicked();
            pop2.unparent();

            assert!(imp.user_data.borrow().get_bookmark_for_verse(&john_1_1).is_none());
            assert_eq!(
                imp.bookmark_button.icon_name().as_deref(),
                Some("bookmark-new-symbolic")
            );
            assert!(!imp.bookmark_button.has_css_class("bookmark-btn-active"));
            for &(id, _) in BOOKMARK_COLORS {
                assert!(!imp.bookmark_button.has_css_class(&format!("bookmark-btn-{}", id)));
            }

            // 4. Split unlinked view: primary and secondary popovers target their respective panes
            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            let gen_1_1 = VerseKey::new("Genesis", 1, 1);
            let psa_23_1 = VerseKey::new("Psalms", 23, 1);
            win.set_active_passage(gen_1_1.clone());
            win.set_secondary_passage(psa_23_1.clone());

            let pop_pri = win.build_bookmark_options_popover(
                imp.primary_bookmark_button.upcast_ref::<gtk::Widget>(),
                false,
            );
            let (pri_colors, _) = collect_popover_buttons(&pop_pri);
            pri_colors
                .iter()
                .find(|(name, _, _)| name == "Cyan")
                .map(|(_, _, b)| b.clone())
                .unwrap()
                .emit_clicked();
            pop_pri.unparent();

            let pop_sec = win.build_bookmark_options_popover(
                imp.secondary_bookmark_button.upcast_ref::<gtk::Widget>(),
                true,
            );
            let (sec_colors, _) = collect_popover_buttons(&pop_sec);
            sec_colors
                .iter()
                .find(|(name, _, _)| name == "Red")
                .map(|(_, _, b)| b.clone())
                .unwrap()
                .emit_clicked();
            pop_sec.unparent();

            assert_eq!(
                imp.user_data
                    .borrow()
                    .get_bookmark_for_verse(&gen_1_1)
                    .map(|b| b.color)
                    .as_deref(),
                Some("cyan")
            );
            assert_eq!(
                imp.user_data
                    .borrow()
                    .get_bookmark_for_verse(&psa_23_1)
                    .map(|b| b.color)
                    .as_deref(),
                Some("red")
            );
            assert!(imp.primary_bookmark_button.has_css_class("bookmark-btn-cyan"));
            assert!(imp.secondary_bookmark_button.has_css_class("bookmark-btn-red"));

            // Left-clicking secondary button from Red cycles to Green
            imp.secondary_bookmark_button.emit_clicked();
            assert_eq!(
                imp.user_data
                    .borrow()
                    .get_bookmark_for_verse(&psa_23_1)
                    .map(|b| b.color)
                    .as_deref(),
                Some("green")
            );
            assert!(imp.secondary_bookmark_button.has_css_class("bookmark-btn-green"));

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_commentary_verse_reference_navigation() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_com_nav_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            let prev_active_key = imp.settings.string("active-verse-key").to_string();
            let prev_sec_key = imp.settings.string("secondary-verse-key").to_string();
            let prev_split_enabled = imp.settings.boolean("split-view-enabled");
            let prev_split_linked = imp.settings.boolean("split-view-linked");
            let prev_com_visible = imp.settings.boolean("commentary-sidebar-visible");

            let panel = imp.commentary_panel.borrow().clone().expect("commentary panel");
            let test_mod = crate::backend::ModuleInfo::new(
                "TestCom",
                "Test Commentary",
                ModuleType::Commentary,
                "en",
            );
            panel.set_installed_commentaries(&[test_mod], Some("TestCom"));
            *imp.active_commentary.borrow_mut() = "TestCom".to_string();

            // 1. Single-pane docked commentary: cross-chapter click updates active_verse and keeps docked sidebar open
            win.set_split_view_enabled(false);
            win.clamp_sidebar_for_allocated_width(1400);
            imp.commentary_split_view.set_show_sidebar(true);
            assert!(!imp.commentary_split_view.is_collapsed());
            assert!(imp.commentary_split_view.shows_sidebar());

            win.set_active_passage(VerseKey::new("Genesis", 1, 1));
            panel.display_chapter("Genesis", 1, "TestCom", &[], "en", 1);

            assert!(panel.handle_scripture_ref_click("John 3:16"));
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 3, 16));
            assert_eq!(passage_button_label(&imp.passage_button).as_deref(), Some("John 3:16"));
            assert!(imp.commentary_split_view.shows_sidebar());

            // 2. Same-chapter reference & relative reference ("v. 1")
            panel.display_chapter("John", 3, "TestCom", &[], "en", 16);
            assert!(panel.handle_scripture_ref_click("John 3:18"));
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 3, 18));
            assert_eq!(passage_button_label(&imp.passage_button).as_deref(), Some("John 3:18"));

            assert!(panel.handle_scripture_ref_click("v. 1"));
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 3, 1));
            assert_eq!(passage_button_label(&imp.passage_button).as_deref(), Some("John 3:1"));

            // 3. Linked split view updates both active_verse and secondary_verse
            win.set_split_view_enabled(true);
            win.set_split_view_linked(true);
            assert!(panel.handle_scripture_ref_click("Romans 8:28"));
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 28));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("Romans", 8, 28));

            // 4. Unlinked split view with secondary focused updates secondary_verse while preserving active_verse
            win.set_split_view_linked(false);
            win.set_last_focused_secondary(true);
            assert!(panel.handle_scripture_ref_click("Genesis 1:3"));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("Genesis", 1, 3));
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 28));

            // 5. Collapsed overlay commentary sidebar dismisses overlay on click while preserving commentary-sidebar-visible
            win.set_last_focused_secondary(false);
            win.set_split_view_enabled(false);
            win.clamp_sidebar_for_allocated_width(600);
            imp.commentary_split_view.set_show_sidebar(true);
            assert!(imp.commentary_split_view.is_collapsed());
            assert!(imp.commentary_split_view.shows_sidebar());
            assert!(imp.settings.boolean("commentary-sidebar-visible"));

            assert!(panel.handle_scripture_ref_click("Psalms 23:1"));
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Psalms", 23, 1));
            assert!(!imp.commentary_split_view.shows_sidebar());
            assert!(imp.settings.boolean("commentary-sidebar-visible"));

            // Restore initial state and GSettings before closing window
            let _ = imp.settings.set_string("active-verse-key", &prev_active_key);
            let _ = imp.settings.set_string("secondary-verse-key", &prev_sec_key);
            let _ = imp.settings.set_boolean("split-view-enabled", prev_split_enabled);
            let _ = imp.settings.set_boolean("split-view-linked", prev_split_linked);
            let _ = imp.settings.set_boolean("commentary-sidebar-visible", prev_com_visible);
            if let Some(vk) = VerseKey::parse(&prev_active_key) {
                *imp.active_verse.borrow_mut() = vk;
            }
            if let Some(vk) = VerseKey::parse(&prev_sec_key) {
                *imp.secondary_verse.borrow_mut() = vk;
            }
            imp.split_view_enabled.set(prev_split_enabled);
            imp.split_view_linked.set(prev_split_linked);
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_history_buttons_navigation_and_same_chapter_verse_updates() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_hist_btn_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            let prev_active_key = imp.settings.string("active-verse-key").to_string();
            let prev_sec_key = imp.settings.string("secondary-verse-key").to_string();
            let prev_split_enabled = imp.settings.boolean("split-view-enabled");
            let prev_split_linked = imp.settings.boolean("split-view-linked");

            assert_eq!(
                imp.history_back_button.icon_name().as_deref(),
                Some("spatha-history-back-symbolic")
            );
            assert_eq!(
                imp.history_forward_button.icon_name().as_deref(),
                Some("spatha-history-forward-symbolic")
            );
            assert!(win.lookup_action("history-back").is_some());
            assert!(win.lookup_action("history-forward").is_some());

            win.set_split_view_enabled(false);
            win.set_split_view_linked(true);
            *imp.active_verse.borrow_mut() = VerseKey::new("John", 1, 1);
            win.initialize_navigation_history();

            assert!(!imp.history_back_button.is_sensitive());
            assert!(!imp.history_forward_button.is_sensitive());
            assert_eq!(
                imp.history_back_button.tooltip_text().as_deref(),
                Some("No Back History")
            );
            assert_eq!(
                imp.history_forward_button.tooltip_text().as_deref(),
                Some("No Forward History")
            );

            win.set_active_passage(VerseKey::new("Romans", 8, 1));
            win.set_active_passage(VerseKey::new("Psalms", 23, 1));
            assert!(imp.history_back_button.is_sensitive());
            assert!(!imp.history_forward_button.is_sensitive());
            assert!(imp
                .history_back_button
                .tooltip_text()
                .as_deref()
                .unwrap_or("")
                .contains("Back to Romans 8:1"));

            imp.history_back_button.emit_clicked();
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 1));
            assert!(imp.history_forward_button.is_sensitive());
            assert!(imp
                .history_forward_button
                .tooltip_text()
                .as_deref()
                .unwrap_or("")
                .contains("Forward to Psalms 23:1"));

            // Clicking verses in the same chapter updates current entry in place without
            // adding extra entries or clearing Forward history.
            let reader = imp.reader_view.borrow().clone().expect("primary reader");
            reader.emit_by_name::<()>("verse-activated", &[&28u32]);
            reader.emit_by_name::<()>("verse-activated", &[&38u32]);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 38));
            assert_eq!(imp.primary_history.borrow().entries().len(), 3);
            assert!(imp.history_forward_button.is_sensitive());

            imp.history_forward_button.emit_clicked();
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Psalms", 23, 1));

            imp.history_back_button.emit_clicked();
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 38));

            let _ = imp.settings.set_string("active-verse-key", &prev_active_key);
            let _ = imp.settings.set_string("secondary-verse-key", &prev_sec_key);
            let _ = imp.settings.set_boolean("split-view-enabled", prev_split_enabled);
            let _ = imp.settings.set_boolean("split-view-linked", prev_split_linked);
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_history_sequential_chapter_dwell_coalescing() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_hist_dwell_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            let prev_active_key = imp.settings.string("active-verse-key").to_string();
            let prev_sec_key = imp.settings.string("secondary-verse-key").to_string();
            let prev_active_bible = imp.settings.string("active-bible").to_string();
            let prev_split_enabled = imp.settings.boolean("split-view-enabled");
            let prev_split_linked = imp.settings.boolean("split-view-linked");

            win.set_split_view_enabled(false);
            win.set_split_view_linked(true);
            win.set_active_bible("KJV");
            win.set_history_clock_ms(Some(9_000));
            *imp.active_verse.borrow_mut() = VerseKey::new("John", 1, 1);
            win.initialize_navigation_history();

            win.set_history_clock_ms(Some(10_000));
            win.set_active_passage(VerseKey::new("Genesis", 1, 1));

            // Rapid sequential flips (< 5s) coalesce intermediate chapters (Gen 2, Gen 3 -> Gen 4)
            win.set_history_clock_ms(Some(11_000));
            win.step_chapter(1);
            win.set_history_clock_ms(Some(12_000));
            win.step_chapter(1);
            win.set_history_clock_ms(Some(13_000));
            win.step_chapter(1);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 4, 1));

            assert!(win.navigate_history_back());
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 1, 1));
            assert!(win.navigate_history_forward());
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 4, 1));

            // Dwelling >= 5s preserves Gen 4 when stepping to Gen 5
            win.set_history_clock_ms(Some(20_000));
            win.step_chapter(1);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 5, 1));
            assert_eq!(
                imp.primary_history.borrow().peek_back(),
                Some(&VerseKey::new("Genesis", 4, 1))
            );

            // Step back to Gen 4 then re-enter Gen 5 via sequential step at t=21_000,
            // interact on verse 10, then step < 5s -> Gen 5:10 is preserved!
            assert!(win.navigate_history_back());
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 4, 1));
            win.set_history_clock_ms(Some(21_000));
            win.step_chapter(1);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 5, 1));

            let reader = imp.reader_view.borrow().clone().expect("primary reader");
            reader.emit_by_name::<()>("verse-activated", &[&10u32]);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 5, 10));

            win.set_history_clock_ms(Some(22_000));
            win.step_chapter(1);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 6, 1));
            assert_eq!(
                imp.primary_history.borrow().peek_back(),
                Some(&VerseKey::new("Genesis", 5, 10))
            );

            // Rapid 1-chapter bounce-back (< 5s, no interaction) collapses cleanly back to Gen 5:10
            win.set_history_clock_ms(Some(23_000));
            win.step_chapter(-1);
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 5, 1));
            assert_eq!(
                imp.primary_history.borrow().current(),
                Some(&VerseKey::new("Genesis", 5, 10))
            );
            assert_eq!(
                imp.primary_history.borrow().peek_back(),
                Some(&VerseKey::new("Genesis", 4, 1))
            );

            win.set_history_clock_ms(None);
            let _ = imp.settings.set_string("active-verse-key", &prev_active_key);
            let _ = imp.settings.set_string("secondary-verse-key", &prev_sec_key);
            let _ = imp.settings.set_string("active-bible", &prev_active_bible);
            let _ = imp.settings.set_boolean("split-view-enabled", prev_split_enabled);
            let _ = imp.settings.set_boolean("split-view-linked", prev_split_linked);
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_history_hold_popover_last_ten_and_direct_jump() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_hist_popover_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            let prev_active_key = imp.settings.string("active-verse-key").to_string();
            let prev_sec_key = imp.settings.string("secondary-verse-key").to_string();
            let prev_split_enabled = imp.settings.boolean("split-view-enabled");
            let prev_split_linked = imp.settings.boolean("split-view-linked");

            win.set_split_view_enabled(false);
            win.set_split_view_linked(true);
            *imp.active_verse.borrow_mut() = VerseKey::new("Genesis", 1, 1);
            win.initialize_navigation_history();

            for ch in 2..=13 {
                win.set_active_passage(VerseKey::new("Genesis", ch, 1));
            }
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 13, 1));

            let extract_popover_buttons = |popover: &gtk::Popover| -> Vec<gtk::Button> {
                let mut btns = Vec::new();
                if let Some(container) = popover.child() {
                    let mut child = container.first_child();
                    while let Some(w) = child {
                        if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                            btns.push(btn);
                        }
                        child = w.next_sibling();
                    }
                }
                btns
            };

            let back_popover = win
                .build_history_popover(false)
                .expect("back history popover must exist");
            let back_btns = extract_popover_buttons(&back_popover);
            assert_eq!(back_btns.len(), 10);
            let back_labels: Vec<String> = back_btns
                .iter()
                .filter_map(|b| b.child().and_then(|c| c.downcast::<gtk::Label>().ok()))
                .map(|l| l.text().to_string())
                .collect();
            assert_eq!(back_labels.first().map(String::as_str), Some("Genesis 12:1"));
            assert_eq!(back_labels.last().map(String::as_str), Some("Genesis 3:1"));

            // Click the 4th item ("Genesis 9:1")
            assert_eq!(back_labels[3], "Genesis 9:1");
            back_btns[3].emit_clicked();
            back_popover.unparent();

            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 9, 1));
            assert!(imp.history_forward_button.is_sensitive());

            let fwd_popover = win
                .build_history_popover(true)
                .expect("forward history popover must exist");
            let fwd_btns = extract_popover_buttons(&fwd_popover);
            let fwd_labels: Vec<String> = fwd_btns
                .iter()
                .filter_map(|b| b.child().and_then(|c| c.downcast::<gtk::Label>().ok()))
                .map(|l| l.text().to_string())
                .collect();
            assert_eq!(
                fwd_labels,
                vec![
                    "Genesis 10:1",
                    "Genesis 11:1",
                    "Genesis 12:1",
                    "Genesis 13:1"
                ]
            );
            fwd_popover.unparent();

            let _ = imp.settings.set_string("active-verse-key", &prev_active_key);
            let _ = imp.settings.set_string("secondary-verse-key", &prev_sec_key);
            let _ = imp.settings.set_boolean("split-view-enabled", prev_split_enabled);
            let _ = imp.settings.set_boolean("split-view-linked", prev_split_linked);
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_history_split_view_follows_last_focused_pane() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_hist_split_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            let prev_active_key = imp.settings.string("active-verse-key").to_string();
            let prev_sec_key = imp.settings.string("secondary-verse-key").to_string();
            let prev_split_enabled = imp.settings.boolean("split-view-enabled");
            let prev_split_linked = imp.settings.boolean("split-view-linked");

            win.set_split_view_enabled(true);
            win.set_split_view_linked(false);
            *imp.active_verse.borrow_mut() = VerseKey::new("Genesis", 1, 1);
            *imp.secondary_verse.borrow_mut() = VerseKey::new("Matthew", 5, 1);
            win.initialize_navigation_history();

            win.set_active_passage(VerseKey::new("Exodus", 20, 1));
            win.set_secondary_passage(VerseKey::new("John", 3, 16));

            // Focus left pane -> Back operates on left pane only
            win.set_last_focused_secondary(false);
            let left_tip = imp
                .history_back_button
                .tooltip_text()
                .unwrap_or_default()
                .to_string();
            assert!(left_tip.contains("Genesis 1:1"));
            assert!(left_tip.contains("Left Pane"));

            imp.history_back_button.emit_clicked();
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 1, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("John", 3, 16));

            // Focus right pane -> Back operates on right pane only
            win.set_last_focused_secondary(true);
            let right_tip = imp
                .history_back_button
                .tooltip_text()
                .unwrap_or_default()
                .to_string();
            assert!(right_tip.contains("Matthew 5:1"));
            assert!(right_tip.contains("Right Pane"));

            let right_popover = win
                .build_history_popover(false)
                .expect("right pane popover must exist");
            let mut found_matthew = false;
            if let Some(container) = right_popover.child() {
                let mut child = container.first_child();
                while let Some(w) = child {
                    if let Ok(btn) = w.clone().downcast::<gtk::Button>() {
                        if let Some(lbl) = btn.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                            if lbl.text() == "Matthew 5:1" {
                                found_matthew = true;
                            }
                        }
                    }
                    child = w.next_sibling();
                }
            }
            right_popover.unparent();
            assert!(found_matthew);

            imp.history_back_button.emit_clicked();
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("Matthew", 5, 1));
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Genesis", 1, 1));

            // Re-link -> Back/Forward act on shared primary history and move both panes in sync
            win.set_split_view_linked(true);
            assert!(imp.history_forward_button.is_sensitive());
            imp.history_forward_button.emit_clicked();
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Exodus", 20, 1));
            assert_eq!(*imp.secondary_verse.borrow(), VerseKey::new("Exodus", 20, 1));

            let _ = imp.settings.set_string("active-verse-key", &prev_active_key);
            let _ = imp.settings.set_string("secondary-verse-key", &prev_sec_key);
            let _ = imp.settings.set_boolean("split-view-enabled", prev_split_enabled);
            let _ = imp.settings.set_boolean("split-view-linked", prev_split_linked);
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    fn collect_descendants<T: IsA<gtk::Widget>>(root: &gtk::Widget, out: &mut Vec<T>) {
        let mut child = root.first_child();
        while let Some(c) = child {
            if let Ok(t) = c.clone().downcast::<T>() {
                out.push(t);
            }
            collect_descendants(&c, out);
            child = c.next_sibling();
        }
    }

    #[test]
    fn test_preferences_has_backup_group() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let (dialog, _, _, _, _, _) = win.create_preferences_dialog_all_rows();

            assert_eq!(dialog.visible_tab_name().as_deref(), Some("preferences"));
            let page = dialog.preferences_page();
            let mut groups: Vec<adw::PreferencesGroup> = Vec::new();
            collect_descendants(page.upcast_ref(), &mut groups);
            let group = groups
                .into_iter()
                .find(|g| g.title() == tr("Backup"))
                .expect("Preferences must contain a Backup group");

            let mut rows: Vec<adw::ActionRow> = Vec::new();
            collect_descendants(group.upcast_ref(), &mut rows);
            let titles: Vec<String> = rows.iter().map(|r| r.title().to_string()).collect();
            assert_eq!(
                titles,
                vec![tr("Export Bookmarks & Notes…"), tr("Import Bookmarks & Notes…")]
            );
            assert!(rows.iter().all(|r| r.is_activatable()));
            // Titles contain "&", which would be an invalid Pango markup entity
            assert!(rows.iter().all(|r| !r.uses_markup()));

            win.close();
        });
    }

    #[test]
    fn test_backup_import_keeps_panel_chapter_notes_for_other_pane() {
        use crate::backend::backup::{BackupBookmark, BackupFile, BACKUP_FORMAT, BACKUP_VERSION};

        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir()
                .join(format!("spatha_backup_chapter_test_{}.db", glib::random_int()));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            let panel = imp.study_panel.borrow().clone().expect("study panel");
            panel.set_user_data(imp.user_data.clone());

            let romans = VerseKey::new("Romans", 8, 28);
            let john_one = VerseKey::new("John", 3, 1);
            imp.user_data.borrow().save_note(&romans, "sec note");
            imp.user_data.borrow().save_note(&john_one, "verse one");

            // Main pane is on John 3, but the notes panel shows the other pane's chapter (Romans 8)
            *imp.active_verse.borrow_mut() = VerseKey::new("John", 3, 16);
            panel.set_active_verse(&romans);
            panel.show_chapter_notes("Romans", 8);

            let backup = BackupFile {
                format: BACKUP_FORMAT.to_string(),
                version: BACKUP_VERSION,
                app_version: String::new(),
                exported_at: String::new(),
                bookmarks: vec![BackupBookmark {
                    book: "Psalms".into(),
                    chapter: 23,
                    verse: 1,
                    name: "Psalms 23:1".into(),
                    color: "green".into(),
                    created_at: String::new(),
                }],
                notes: vec![],
            };
            win.apply_backup_import(&backup, false).expect("import");

            assert!(panel.is_showing_chapter_notes());
            panel.save_current_note();
            assert_eq!(imp.user_data.borrow().get_note(&john_one).as_deref(), Some("verse one"));
            assert_eq!(imp.user_data.borrow().get_note(&romans).as_deref(), Some("sec note"));

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_backup_export_import_refreshes_ui() {
        use crate::backend::backup::{
            BackupBookmark, BackupError, BackupFile, BackupNote, BACKUP_FORMAT, BACKUP_VERSION,
        };
        use crate::backend::user_data::ImportSummary;

        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let id = glib::random_int();
            let temp_db = std::env::temp_dir().join(format!("spatha_backup_ui_test_{}.db", id));
            let export_path =
                std::env::temp_dir().join(format!("spatha_backup_ui_test_{}.json", id));
            let bogus_path =
                std::env::temp_dir().join(format!("spatha_backup_ui_bogus_{}.json", id));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            let john = VerseKey::new("John", 3, 16);
            imp.user_data.borrow().save_note(&john, "old");
            let panel = imp.study_panel.borrow().clone().expect("study panel");
            panel.set_active_verse(&john);

            // Export writes a versioned backup file
            let export_file = gio::File::for_path(&export_path);
            assert_eq!(win.export_backup_to_file(&export_file), Ok((0, 1)));
            let text = std::fs::read_to_string(&export_path).unwrap();
            assert!(text.contains("\"format\": \"spatha-backup\""));
            let reread = win.read_backup_file(&export_file).expect("re-read export");
            assert_eq!(reread.notes.len(), 1);

            // Import replacing the note and adding a bookmark on the open verse
            let backup = BackupFile {
                format: BACKUP_FORMAT.to_string(),
                version: BACKUP_VERSION,
                app_version: String::new(),
                exported_at: String::new(),
                bookmarks: vec![BackupBookmark {
                    book: "John".into(),
                    chapter: 3,
                    verse: 16,
                    name: "J".into(),
                    color: "red".into(),
                    created_at: String::new(),
                }],
                notes: vec![BackupNote {
                    book: "John".into(),
                    chapter: 3,
                    verse: 16,
                    content: "imported".into(),
                    updated_at: String::new(),
                }],
            };
            assert_eq!(
                win.apply_backup_import(&backup, true),
                Ok(ImportSummary { bookmarks: 1, notes: 1 })
            );
            assert_eq!(imp.user_data.borrow().get_note(&john).as_deref(), Some("imported"));

            // The notes editor was reloaded: saving it again must not restore the stale text
            panel.save_current_note();
            assert_eq!(imp.user_data.borrow().get_note(&john).as_deref(), Some("imported"));
            assert_eq!(
                imp.user_data.borrow().get_bookmark_for_verse(&john).unwrap().color,
                "red"
            );

            // A JSON file that is not a backup is rejected
            std::fs::write(&bogus_path, "{}").unwrap();
            assert_eq!(
                win.read_backup_file(&gio::File::for_path(&bogus_path)).err(),
                Some(BackupError::NotABackup)
            );

            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            win.close();
            let _ = std::fs::remove_file(&temp_db);
            let _ = std::fs::remove_file(&export_path);
            let _ = std::fs::remove_file(&bogus_path);
        });
    }

    #[test]
    fn test_history_persistence_and_preferences_toggle() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let temp_db = std::env::temp_dir().join(format!(
                "spatha_hist_prefs_test_{}.db",
                glib::random_int()
            ));
            *imp.user_data.borrow_mut() = UserDataManager::new_with_path(temp_db.clone());
            if let Some(ref panel) = *imp.study_panel.borrow() {
                panel.set_user_data(imp.user_data.clone());
            }

            let prev_active_key = imp.settings.string("active-verse-key").to_string();
            let prev_sec_key = imp.settings.string("secondary-verse-key").to_string();
            let prev_split_enabled = imp.settings.boolean("split-view-enabled");
            let prev_split_linked = imp.settings.boolean("split-view-linked");
            let prev_persist_hist = imp.settings.boolean("persist-navigation-history");

            let _ = imp.settings.set_boolean("persist-navigation-history", true);
            win.set_split_view_enabled(false);
            win.set_split_view_linked(true);
            imp.user_data.borrow().clear_navigation_history();
            *imp.active_verse.borrow_mut() = VerseKey::new("John", 1, 1);
            win.initialize_navigation_history();

            win.set_active_passage(VerseKey::new("Romans", 8, 28));
            win.set_active_passage(VerseKey::new("Psalms", 23, 1));

            let (loaded, cursor) = imp
                .user_data
                .borrow()
                .load_navigation_history("primary")
                .expect("persisted primary history must exist");
            assert_eq!(
                loaded,
                vec![
                    VerseKey::new("John", 1, 1),
                    VerseKey::new("Romans", 8, 28),
                    VerseKey::new("Psalms", 23, 1),
                ]
            );
            assert_eq!(cursor, 2);

            // Simulate restart: reset in-memory history and re-initialize from SQLite
            imp.primary_history
                .borrow_mut()
                .reset_to(VerseKey::new("Psalms", 23, 1), 5_000);
            win.initialize_navigation_history();
            assert!(imp.history_back_button.is_sensitive());
            assert!(win.navigate_history_back());
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 28));

            // Preferences SwitchRow binds to persist-navigation-history and clears DB when turned off
            let (_prefs_dialog, _votd_row, history_row) = win.create_preferences_dialog_rows();
            assert!(history_row.is_active());

            history_row.set_active(false);
            assert!(!imp.settings.boolean("persist-navigation-history"));
            assert!(imp
                .user_data
                .borrow()
                .load_navigation_history("primary")
                .is_none());

            // In-session Back/Forward still works while persistence is turned off
            assert!(win.navigate_history_back());
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("John", 1, 1));
            assert!(win.navigate_history_forward());
            assert_eq!(*imp.active_verse.borrow(), VerseKey::new("Romans", 8, 28));

            // Re-initializing while persistence is off starts fresh with Back insensitive
            win.initialize_navigation_history();
            assert!(!imp.history_back_button.is_sensitive());

            let _ = imp
                .settings
                .set_boolean("persist-navigation-history", prev_persist_hist);
            let _ = imp.settings.set_string("active-verse-key", &prev_active_key);
            let _ = imp.settings.set_string("secondary-verse-key", &prev_sec_key);
            let _ = imp.settings.set_boolean("split-view-enabled", prev_split_enabled);
            let _ = imp.settings.set_boolean("split-view-linked", prev_split_linked);
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
            let _ = std::fs::remove_file(&temp_db);
        });
    }

    #[test]
    fn test_red_letter_preference_syncs_readers_and_gsettings() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let prev_red_letter = imp.settings.boolean("show-red-letter-words");

            let (_dialog, _votd_row, _history_row, red_letter_row, _copy_poetry_row, _) =
                win.create_preferences_dialog_all_rows();

            // Enabling activates both GSettings and primary/secondary readers
            red_letter_row.set_active(true);
            glib::MainContext::default().iteration(false);
            assert!(imp.settings.boolean("show-red-letter-words"));
            assert!(imp.reader_view.borrow().as_ref().unwrap().red_letter_enabled());
            assert!(imp
                .secondary_reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .red_letter_enabled());

            // Disabling turns off GSettings and propagates to both readers
            red_letter_row.set_active(false);
            glib::MainContext::default().iteration(false);
            assert!(!imp.settings.boolean("show-red-letter-words"));
            assert!(!imp.reader_view.borrow().as_ref().unwrap().red_letter_enabled());
            assert!(!imp
                .secondary_reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .red_letter_enabled());

            // Re-enabling restores enabled state on both readers
            red_letter_row.set_active(true);
            glib::MainContext::default().iteration(false);
            assert!(imp.settings.boolean("show-red-letter-words"));
            assert!(imp.reader_view.borrow().as_ref().unwrap().red_letter_enabled());
            assert!(imp
                .secondary_reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .red_letter_enabled());

            // Restore prior user GSettings cleanly
            let _ = imp
                .settings
                .set_boolean("show-red-letter-words", prev_red_letter);
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
        });
    }

    #[test]
    fn test_desktop_accent_preference_syncs_views_and_gsettings() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let prev_accent_enabled = imp.settings.user_value("use-desktop-accent-color");
            let prev_accent_choice = imp.settings.user_value("accent-color");

            // Schema defaults: enabled by default and Follow Desktop ("system")
            assert_eq!(
                imp.settings
                    .default_value("use-desktop-accent-color")
                    .and_then(|v| v.get::<bool>()),
                Some(true)
            );
            assert_eq!(
                imp.settings
                    .default_value("accent-color")
                    .and_then(|v| v.get::<String>())
                    .as_deref(),
                Some("system")
            );

            let (dialog, _, _, _, _, desktop_accent_row) =
                win.create_preferences_dialog_all_rows();

            assert_eq!(dialog.visible_tab_name().as_deref(), Some("preferences"));
            let page = dialog.preferences_page();
            let mut groups: Vec<adw::PreferencesGroup> = Vec::new();
            collect_descendants(page.upcast_ref(), &mut groups);
            let accent_group = groups
                .into_iter()
                .find(|g| g.title() == tr("Accent Color"))
                .expect("Preferences must contain an Accent Color group");

            let mut rows: Vec<adw::SwitchRow> = Vec::new();
            collect_descendants(accent_group.upcast_ref(), &mut rows);
            assert!(
                rows.iter().any(|r| r.title() == tr("Use in reader and commentary")),
                "Accent Color group must contain 'Use in reader and commentary' switch row"
            );

            let mut swatches: Vec<gtk::ToggleButton> = Vec::new();
            collect_descendants(accent_group.upcast_ref(), &mut swatches);
            assert_eq!(swatches.len(), 10, "Accent Color picker must have 10 circular swatches");
            for &choice in ALL_ACCENT_CHOICES {
                let expected_tooltip = tr(choice.display_name());
                assert!(
                    swatches
                        .iter()
                        .any(|b| b.tooltip_text().as_deref() == Some(expected_tooltip.as_str())),
                    "Missing swatch for {}",
                    expected_tooltip
                );
            }

            // Selecting Purple swatch updates GSettings and propagates to reader/commentary views
            let purple_btn = swatches
                .iter()
                .find(|b| b.tooltip_text().as_deref() == Some(tr("Purple").as_str()))
                .expect("Purple swatch");
            purple_btn.set_active(true);
            glib::MainContext::default().iteration(false);
            assert_eq!(imp.settings.string("accent-color").as_str(), "purple");
            assert_eq!(
                imp.reader_view.borrow().as_ref().unwrap().accent_choice(),
                AccentChoice::Purple
            );
            assert_eq!(
                imp.secondary_reader_view
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .accent_choice(),
                AccentChoice::Purple
            );
            assert_eq!(
                imp.commentary_panel.borrow().as_ref().unwrap().accent_choice(),
                AccentChoice::Purple
            );

            // Selecting Follow Desktop reverts accent-color to "system" across views
            let system_btn = swatches
                .iter()
                .find(|b| b.tooltip_text().as_deref() == Some(tr("Follow Desktop").as_str()))
                .expect("Follow Desktop swatch");
            system_btn.set_active(true);
            glib::MainContext::default().iteration(false);
            assert_eq!(imp.settings.string("accent-color").as_str(), "system");
            assert_eq!(
                imp.reader_view.borrow().as_ref().unwrap().accent_choice(),
                AccentChoice::System
            );
            assert_eq!(
                imp.secondary_reader_view
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .accent_choice(),
                AccentChoice::System
            );
            assert_eq!(
                imp.commentary_panel.borrow().as_ref().unwrap().accent_choice(),
                AccentChoice::System
            );

            // Disabling switch turns off GSettings, window CSS class, and all three views
            desktop_accent_row.set_active(false);
            glib::MainContext::default().iteration(false);
            assert!(!imp.settings.boolean("use-desktop-accent-color"));
            assert!(!win.has_css_class("use-desktop-accent"));
            assert!(!imp.reader_view.borrow().as_ref().unwrap().use_desktop_accent());
            assert!(!imp
                .secondary_reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .use_desktop_accent());
            assert!(!imp
                .commentary_panel
                .borrow()
                .as_ref()
                .unwrap()
                .use_desktop_accent());

            // Re-enabling switch turns on GSettings, window CSS class, and all three views
            desktop_accent_row.set_active(true);
            glib::MainContext::default().iteration(false);
            assert!(imp.settings.boolean("use-desktop-accent-color"));
            assert!(win.has_css_class("use-desktop-accent"));
            assert!(imp.reader_view.borrow().as_ref().unwrap().use_desktop_accent());
            assert!(imp
                .secondary_reader_view
                .borrow()
                .as_ref()
                .unwrap()
                .use_desktop_accent());
            assert!(imp
                .commentary_panel
                .borrow()
                .as_ref()
                .unwrap()
                .use_desktop_accent());

            // Restore prior user GSettings cleanly (resetting if previously unset)
            match prev_accent_enabled {
                Some(v) => {
                    let _ = imp.settings.set_value("use-desktop-accent-color", &v);
                }
                None => imp.settings.reset("use-desktop-accent-color"),
            }
            match prev_accent_choice {
                Some(v) => {
                    let _ = imp.settings.set_value("accent-color", &v);
                }
                None => imp.settings.reset("accent-color"),
            }
            if let Some(src) = imp.idle_save_source.borrow_mut().take() {
                src.remove();
            }
            *imp.last_saved_state.borrow_mut() = Some(win.capture_state_snapshot());
            imp.state_dirty.set(false);
            gio::Settings::sync();

            win.close();
        });
    }

    #[test]
    fn test_module_manager_includes_preferences_tab_and_download_categories() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();

            let (default_dialog, ..) = win.create_module_manager_dialog(None);
            let test_cache = std::env::temp_dir().join(format!(
                "spatha-win-prefs-cache-{}-{}.json",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            default_dialog.set_catalog_cache_path(test_cache);
            assert_eq!(
                default_dialog.visible_tab_name().as_deref(),
                Some("installed")
            );
            let mut groups: Vec<adw::PreferencesGroup> = Vec::new();
            collect_descendants(
                default_dialog.preferences_page().upcast_ref(),
                &mut groups,
            );
            assert!(
                groups.iter().any(|g| g.title() == tr("Startup")),
                "Module Manager Preferences tab must contain Startup group"
            );
            assert!(
                groups.iter().any(|g| g.title() == tr("Network Safety")),
                "Module Manager Preferences tab must contain Network Safety group"
            );
            assert!(
                groups.iter().any(|g| g.title() == tr("Backup")),
                "Module Manager Preferences tab must contain Backup group"
            );

            // Network Safety "Show Again" button is disabled while unapproved, enables after
            // approval, and resets network-access-approved back to false when clicked.
            let mut buttons: Vec<gtk::Button> = Vec::new();
            collect_descendants(
                default_dialog.preferences_page().upcast_ref(),
                &mut buttons,
            );
            let show_again_btn = buttons
                .into_iter()
                .find(|b| b.label().as_deref() == Some(tr("Show Again").as_str()))
                .expect("Preferences tab must contain 'Show Again' button");
            assert!(!show_again_btn.is_sensitive());

            default_dialog.set_network_access_approved(true);
            assert!(show_again_btn.is_sensitive());

            show_again_btn.emit_clicked();
            assert!(!default_dialog.is_network_access_approved());
            assert!(!show_again_btn.is_sensitive());

            let (com_dialog, ..) = win.create_module_manager_dialog(Some("commentaries_catalog"));
            assert_eq!(com_dialog.visible_tab_name().as_deref(), Some("catalog"));
            assert_eq!(com_dialog.active_download_type(), ModuleType::Commentary);

            // Narrow mode caps accent_flow to 5 columns (5x2 grid) and fits within 360dp.
            let mut flow_boxes: Vec<gtk::FlowBox> = Vec::new();
            collect_descendants(
                default_dialog.preferences_page().upcast_ref(),
                &mut flow_boxes,
            );
            let accent_flow = flow_boxes
                .into_iter()
                .find(|f| f.has_css_class("accent-color-flowbox"))
                .expect("Preferences tab must contain accent-color-flowbox");
            assert_eq!(accent_flow.max_children_per_line(), 9);
            default_dialog.apply_narrow_mode(true);
            assert_eq!(accent_flow.max_children_per_line(), 5);
            let (prefs_min, _, _, _) = default_dialog
                .preferences_page()
                .measure(gtk::Orientation::Horizontal, -1);
            assert!(
                prefs_min <= 360,
                "preferences_page min width {prefs_min}px exceeds 360dp"
            );
            default_dialog.apply_narrow_mode(false);
            assert_eq!(accent_flow.max_children_per_line(), 9);

            win.close();
        });
    }

    #[test]
    fn test_sidebar_tabs_fit_minimum_width_and_sync_with_stack() {
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let _restore_split = RestoreSettingOnDrop::new(&imp.settings, "split-view-enabled");
            let _restore_sec = RestoreSettingOnDrop::new(&imp.settings, "secondary-verse-key");
            win.set_split_view_enabled(false);
            imp.split_view.set_show_sidebar(true);

            let (tabs_min_w, _, _, _) = imp.sidebar_tabs.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                tabs_min_w <= 236,
                "sidebar_tabs min width {tabs_min_w}px should fit within 260px sidebar with margins"
            );

            imp.sidebar_notes_tab.emit_clicked();
            assert_eq!(imp.sidebar_stack.visible_child_name().as_deref(), Some("notes"));
            assert!(imp.sidebar_notes_tab.is_active());
            assert!(!imp.sidebar_bookmarks_tab.is_active());

            imp.sidebar_bookmarks_tab.emit_clicked();
            assert_eq!(imp.sidebar_stack.visible_child_name().as_deref(), Some("bookmarks"));
            assert!(imp.sidebar_bookmarks_tab.is_active());
            assert!(!imp.sidebar_notes_tab.is_active());

            win.toggle_study_panel();
            assert_eq!(imp.sidebar_stack.visible_child_name().as_deref(), Some("notes"));
            assert!(imp.sidebar_notes_tab.is_active());
            assert!(!imp.sidebar_bookmarks_tab.is_active());

            win.close();
        });
    }

    #[test]
    fn test_right_sidebar_resize_uses_nested_width_and_caps_at_default_proportion() {
        // 1. Nested right sidebar on 1080px window with 270px left sidebar (own_sv_w = 810px, default = 340px)
        let (target_narrower, frac_narrower) = SpathaWindow::compute_drag_resize_target(
            340.0,
            10.0,
            1080.0,
            810.0,
            380.0,
            270.0,
            280.0,
            540.0,
            true,
        );
        assert_eq!(target_narrower, 330.0);
        assert_eq!((frac_narrower * 810.0).round(), 330.0);

        let (target_wider_capped, frac_wider_capped) = SpathaWindow::compute_drag_resize_target(
            340.0,
            -40.0,
            1080.0,
            810.0,
            380.0,
            270.0,
            280.0,
            540.0,
            true,
        );
        assert_eq!(target_wider_capped, 340.0);
        assert_eq!((frac_wider_capped * 810.0).round(), 340.0);

        let (target_min_clamped, _) = SpathaWindow::compute_drag_resize_target(
            340.0,
            120.0,
            1080.0,
            810.0,
            380.0,
            270.0,
            280.0,
            540.0,
            true,
        );
        assert_eq!(target_min_clamped, 280.0);

        // 2. Wide window (1920px, left = 480px, own_sv_w = 1440px): still capped at 540px
        let (wide_narrower, wide_frac) = SpathaWindow::compute_drag_resize_target(
            540.0,
            10.0,
            1920.0,
            1440.0,
            380.0,
            480.0,
            280.0,
            540.0,
            true,
        );
        assert_eq!(wide_narrower, 530.0);
        assert_eq!((wide_frac * 1440.0).round(), 530.0);

        let (wide_capped, _) = SpathaWindow::compute_drag_resize_target(
            540.0,
            -40.0,
            1920.0,
            1440.0,
            380.0,
            480.0,
            280.0,
            540.0,
            true,
        );
        assert_eq!(wide_capped, 540.0);

        // 3. Clamping sets max_sidebar_width to 0.42 of nested commentary_split_view width (capped at 540)
        crate::ui::run_gtk_test(|| {
            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let _restore_split = RestoreSettingOnDrop::new(&imp.settings, "split-view-enabled");
            let _restore_sec = RestoreSettingOnDrop::new(&imp.settings, "secondary-verse-key");
            let _restore_com = RestoreSettingOnDrop::new(&imp.settings, "commentary-sidebar-visible");

            win.set_split_view_enabled(false);
            imp.split_view.set_show_sidebar(true);
            imp.split_view.set_sidebar_width_fraction(270.0 / 1080.0);
            imp.commentary_split_view.set_show_sidebar(true);
            win.clamp_sidebar_for_allocated_width(1080);
            assert_eq!(imp.commentary_split_view.max_sidebar_width(), 340.0);

            imp.split_view.set_show_sidebar(false);
            win.clamp_sidebar_for_allocated_width(1080);
            assert_eq!(imp.commentary_split_view.max_sidebar_width(), 454.0);

            win.close();
        });
    }

    #[test]
    fn test_sidebars_disable_slide_animation_under_reduced_motion() {
        crate::ui::run_gtk_test(|| {
            let settings = gtk::Settings::default().expect("gtk settings");
            if settings.find_property("gtk-interface-reduced-motion").is_none() {
                return;
            }

            let original_motion = settings.property_value("gtk-interface-reduced-motion");
            let original_enable = settings.is_gtk_enable_animations();
            struct RestoreGtkSettings {
                settings: gtk::Settings,
                motion: glib::Value,
                enable: bool,
            }
            impl Drop for RestoreGtkSettings {
                fn drop(&mut self) {
                    self.settings
                        .set_property_from_value("gtk-interface-reduced-motion", &self.motion);
                    self.settings.set_gtk_enable_animations(self.enable);
                }
            }
            let _restore_settings = RestoreGtkSettings {
                settings: settings.clone(),
                motion: original_motion,
                enable: original_enable,
            };

            let (_, reduce_val) = glib::EnumClass::with_type(
                settings
                    .find_property("gtk-interface-reduced-motion")
                    .unwrap()
                    .value_type(),
            )
            .and_then(|cls| cls.value_by_nick("reduce").map(|v| (cls.clone(), v.to_value(&cls))))
            .expect("GtkReducedMotion::reduce enum value");
            let no_pref_val = glib::EnumClass::with_type(
                settings
                    .find_property("gtk-interface-reduced-motion")
                    .unwrap()
                    .value_type(),
            )
            .and_then(|cls| cls.value_by_nick("no-preference").map(|v| v.to_value(&cls)))
            .expect("GtkReducedMotion::no-preference enum value");

            settings.set_gtk_enable_animations(true);
            settings.set_property_from_value("gtk-interface-reduced-motion", &no_pref_val);

            let win: SpathaWindow = glib::Object::builder().build();
            let imp = win.imp();
            let _restore_com = RestoreSettingOnDrop::new(&imp.settings, "commentary-sidebar-visible");
            win.set_default_size(1280, 720);
            win.present();
            let ctx = glib::MainContext::default();
            while ctx.iteration(false) {}

            // With no-preference, gestures remain enabled and readers are not in reduced motion.
            assert!(!crate::ui::prefers_reduced_motion());
            assert!(imp.split_view.enables_show_gesture());
            assert!(imp.split_view.enables_hide_gesture());
            assert!(imp.commentary_split_view.enables_show_gesture());
            assert!(imp.commentary_split_view.enables_hide_gesture());
            assert!(!imp.reader_view.borrow().as_ref().unwrap().reduced_motion());
            assert!(!imp.secondary_reader_view.borrow().as_ref().unwrap().reduced_motion());

            // Switching to reduced motion disables swipe gestures and enables reduced motion on readers.
            settings.set_property_from_value("gtk-interface-reduced-motion", &reduce_val);
            assert!(crate::ui::prefers_reduced_motion());
            assert!(!imp.split_view.enables_show_gesture());
            assert!(!imp.split_view.enables_hide_gesture());
            assert!(!imp.commentary_split_view.enables_show_gesture());
            assert!(!imp.commentary_split_view.enables_hide_gesture());
            assert!(imp.reader_view.borrow().as_ref().unwrap().reduced_motion());
            assert!(imp.secondary_reader_view.borrow().as_ref().unwrap().reduced_motion());

            // Toggling left sidebar off skips animation immediately while preserving global enable-animations.
            assert!(imp.split_view.shows_sidebar());
            win.toggle_sidebar();
            assert!(settings.is_gtk_enable_animations());
            let left_sidebar = imp.split_view.sidebar().expect("left sidebar");
            assert!(!left_sidebar.is_mapped(), "left sidebar should unmap immediately when hiding under reduced motion");

            // Toggling right sidebar on & off skips animation immediately while preserving global enable-animations.
            assert!(!imp.commentary_split_view.shows_sidebar());
            win.toggle_commentary_sidebar();
            assert!(settings.is_gtk_enable_animations());
            while ctx.iteration(false) {}
            let right_sidebar = imp.commentary_split_view.sidebar().expect("right sidebar");
            assert!(right_sidebar.is_mapped());
            win.toggle_commentary_sidebar();
            assert!(settings.is_gtk_enable_animations());
            assert!(!right_sidebar.is_mapped(), "right sidebar should unmap immediately when hiding under reduced motion");

            // Turning reduced motion off restores gestures, reader animations, and normal sidebar animations.
            settings.set_property_from_value("gtk-interface-reduced-motion", &no_pref_val);
            assert!(!crate::ui::prefers_reduced_motion());
            assert!(imp.split_view.enables_show_gesture());
            assert!(imp.split_view.enables_hide_gesture());
            assert!(imp.commentary_split_view.enables_show_gesture());
            assert!(imp.commentary_split_view.enables_hide_gesture());
            assert!(!imp.reader_view.borrow().as_ref().unwrap().reduced_motion());
            assert!(!imp.secondary_reader_view.borrow().as_ref().unwrap().reduced_motion());

            win.toggle_sidebar();
            while ctx.iteration(false) {}
            assert!(left_sidebar.is_mapped());
            win.toggle_sidebar();
            assert!(
                left_sidebar.is_mapped(),
                "left sidebar should still animate (remain mapped initially) when reduced motion is off"
            );

            // If gtk-enable-animations was already false, toggling a sidebar must leave it false.
            settings.set_property_from_value("gtk-interface-reduced-motion", &reduce_val);
            settings.set_gtk_enable_animations(false);
            win.toggle_sidebar();
            assert!(!settings.is_gtk_enable_animations());

            win.destroy();
        });
    }

    #[test]
    fn test_high_contrast_disables_transparency_effects() {
        crate::ui::run_gtk_test(|| {
            let settings = gtk::Settings::default().expect("gtk settings");
            if settings.find_property("gtk-interface-contrast").is_none() {
                return;
            }
            if adw::StyleManager::default().is_high_contrast() {
                return;
            }

            let original = settings.property_value("gtk-interface-contrast");
            struct RestoreContrast {
                settings: gtk::Settings,
                value: glib::Value,
            }
            impl Drop for RestoreContrast {
                fn drop(&mut self) {
                    self.settings
                        .set_property_from_value("gtk-interface-contrast", &self.value);
                }
            }
            let _restore = RestoreContrast {
                settings: settings.clone(),
                value: original,
            };

            let contrast_type = settings
                .find_property("gtk-interface-contrast")
                .unwrap()
                .value_type();
            let more_val = glib::EnumClass::with_type(contrast_type)
                .and_then(|cls| cls.value_by_nick("more").map(|v| v.to_value(&cls)))
                .expect("GtkInterfaceContrast::more");
            let no_pref_val = glib::EnumClass::with_type(contrast_type)
                .and_then(|cls| cls.value_by_nick("no-preference").map(|v| v.to_value(&cls)))
                .expect("GtkInterfaceContrast::no-preference");

            settings.set_property_from_value("gtk-interface-contrast", &no_pref_val);

            let win: SpathaWindow = glib::Object::builder().build();
            let dock = win.imp().reader_dock.get();
            win.present();
            let renderer = win.renderer().expect("realized window has a renderer");
            let on_gpu = !renderer.is::<gtk::gsk::CairoRenderer>();
            let popover_blur = on_gpu && crate::ui::popovers_can_blur(&WidgetExt::display(&win));

            assert!(!crate::ui::prefers_high_contrast());
            assert!(!win.has_css_class("spatha-high-contrast"));
            assert_eq!(win.has_css_class("spatha-popover-blur"), popover_blur);
            assert_eq!(dock.has_css_class("spatha-dock-blur"), on_gpu);

            // Enabling high contrast immediately removes blur/translucency classes and adds spatha-high-contrast.
            settings.set_property_from_value("gtk-interface-contrast", &more_val);
            assert!(crate::ui::prefers_high_contrast());
            assert!(win.has_css_class("spatha-high-contrast"));
            assert!(!win.has_css_class("spatha-popover-blur"));
            assert!(!dock.has_css_class("spatha-dock-blur"));

            // Turning high contrast back off restores GPU blur state.
            settings.set_property_from_value("gtk-interface-contrast", &no_pref_val);
            assert!(!crate::ui::prefers_high_contrast());
            assert!(!win.has_css_class("spatha-high-contrast"));
            assert_eq!(win.has_css_class("spatha-popover-blur"), popover_blur);
            assert_eq!(dock.has_css_class("spatha-dock-blur"), on_gpu);

            win.destroy();
        });
    }

    #[test]
    fn test_primary_menu_popover_keeps_size_when_switching_to_amoled() {
        crate::ui::run_gtk_test(|| {
            let display = gdk::Display::default().expect("display");
            let style_mgr = adw::StyleManager::default();
            let original_scheme = style_mgr.color_scheme();

            let mut providers = Vec::new();
            let style_provider = gtk::CssProvider::new();
            style_provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
            gtk::style_context_add_provider_for_display(
                &display,
                &style_provider,
                gtk::STYLE_PROVIDER_PRIORITY_USER,
            );
            providers.push(style_provider);

            if let Some(blur_provider) = crate::application::backdrop_blur_provider() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &blur_provider,
                    gtk::STYLE_PROVIDER_PRIORITY_USER,
                );
                providers.push(blur_provider);
            }

            struct RestoreStyle {
                display: gdk::Display,
                providers: Vec<gtk::CssProvider>,
                original_scheme: adw::ColorScheme,
            }
            impl Drop for RestoreStyle {
                fn drop(&mut self) {
                    for provider in self.providers.drain(..) {
                        gtk::style_context_remove_provider_for_display(&self.display, &provider);
                    }
                    adw::StyleManager::default().set_color_scheme(self.original_scheme);
                }
            }
            let _restore = RestoreStyle {
                display,
                providers,
                original_scheme,
            };

            let pump_frames = |widget: &gtk::Widget, frames: u32| {
                let ctx = glib::MainContext::default();
                let remaining = std::rc::Rc::new(std::cell::Cell::new(frames));
                let timed_out = std::rc::Rc::new(std::cell::Cell::new(false));
                let timer_id = std::rc::Rc::new(std::cell::RefCell::new(None::<glib::SourceId>));

                let rem_cb = remaining.clone();
                let tick_id = widget.add_tick_callback(move |_, _| {
                    let left = rem_cb.get().saturating_sub(1);
                    rem_cb.set(left);
                    if left == 0 {
                        glib::ControlFlow::Break
                    } else {
                        glib::ControlFlow::Continue
                    }
                });

                let timed_out_cb = timed_out.clone();
                let timer_id_cb = timer_id.clone();
                let sid = glib::timeout_add_local_once(
                    std::time::Duration::from_millis(500),
                    move || {
                        timer_id_cb.borrow_mut().take();
                        timed_out_cb.set(true);
                    },
                );
                *timer_id.borrow_mut() = Some(sid);

                while remaining.get() > 0 && !timed_out.get() {
                    ctx.iteration(true);
                }
                if remaining.get() > 0 {
                    tick_id.remove();
                }
                let pending_sid = timer_id.borrow_mut().take();
                if let Some(sid) = pending_sid {
                    sid.remove();
                }
            };

            let win: SpathaWindow = glib::Object::builder().build();
            win.set_default_size(900, 700);
            win.apply_color_scheme("dark");
            win.present();

            let popover = win
                .imp()
                .primary_menu_button
                .popover()
                .expect("primary_menu_button should have a popover");
            popover.popup();
            pump_frames(popover.upcast_ref(), 2);

            let mut scrolled_windows: Vec<gtk::ScrolledWindow> = Vec::new();
            collect_descendants(popover.upcast_ref(), &mut scrolled_windows);
            let scrolled = scrolled_windows
                .into_iter()
                .next()
                .expect("primary menu popover should contain a ScrolledWindow");

            let dark_w = popover.measure(gtk::Orientation::Horizontal, -1);
            let dark_h = popover.measure(gtk::Orientation::Vertical, -1);
            let dark_sw_h = scrolled.height();
            if dark_sw_h > 0 {
                let adj = scrolled.vadjustment();
                assert!(
                    adj.upper() <= adj.page_size() + 0.5,
                    "dark menu should not overflow vertically: upper={}, page_size={}",
                    adj.upper(),
                    adj.page_size()
                );
            }

            for scheme in ["amoled", "light", "dark"] {
                win.apply_color_scheme(scheme);
                pump_frames(popover.upcast_ref(), 2);

                let (min_w, nat_w, _, _) = popover.measure(gtk::Orientation::Horizontal, -1);
                let (min_h, nat_h, _, _) = popover.measure(gtk::Orientation::Vertical, -1);
                assert_eq!(
                    (min_w, nat_w),
                    (dark_w.0, dark_w.1),
                    "popover width changed when switching to {scheme}"
                );
                assert_eq!(
                    (min_h, nat_h),
                    (dark_h.0, dark_h.1),
                    "popover height changed when switching to {scheme}"
                );
                if dark_sw_h > 0 {
                    assert_eq!(
                        scrolled.height(),
                        dark_sw_h,
                        "popover scrolled content height changed when switching to {scheme}"
                    );
                    let adj = scrolled.vadjustment();
                    assert!(
                        adj.upper() <= adj.page_size() + 0.5,
                        "{scheme} menu should not overflow vertically: upper={}, page_size={}",
                        adj.upper(),
                        adj.page_size()
                    );
                }
            }

            popover.popdown();
            win.destroy();
        });
    }
}
