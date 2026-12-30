use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::gdk;
use gtk::gdk::prelude::DeviceExt;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use tracing::{debug, info};
use webkit6::prelude::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct AdjacentChapterData {
    pub title: String,
    pub translation: String,
    pub html: String,
    pub bookmarks: Vec<(u32, String)>,
    pub notes: Vec<u32>,
    pub lang: String,
    pub dir: String,
    /// Verse the sheet should be scrolled to when shown (1 = top of chapter).
    pub verse: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwipeAxisLock {
    Undecided,
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwipeFinishDecision {
    pub target_delta: i32,
    pub duration_ms: u32,
}

#[derive(Debug)]
pub struct ChapterSwipeState {
    pub in_gesture: bool,
    pub is_fallback_touchpad: bool,
    pub axis: SwipeAxisLock,
    pub accum_x: f64,
    pub accum_y: f64,
    pub raw_offset_px: f64,
    pub visual_offset_px: f64,
    pub samples: VecDeque<(i64, f64)>,
    pub has_prev: bool,
    pub has_next: bool,
    pub is_settling: bool,
}

impl Default for ChapterSwipeState {
    fn default() -> Self {
        Self {
            in_gesture: false,
            is_fallback_touchpad: false,
            axis: SwipeAxisLock::Undecided,
            accum_x: 0.0,
            accum_y: 0.0,
            raw_offset_px: 0.0,
            visual_offset_px: 0.0,
            samples: VecDeque::new(),
            has_prev: true,
            has_next: true,
            is_settling: false,
        }
    }
}

impl ChapterSwipeState {
    pub fn rubber_band(dist: f64, max_pull: f64) -> f64 {
        const COEFF: f64 = 0.35;
        let abs_d = dist.abs();
        if abs_d <= 0.0 || max_pull <= 0.0 {
            return 0.0;
        }
        (abs_d * COEFF * max_pull) / (abs_d * COEFF + max_pull)
    }

    pub fn set_bounds(&mut self, has_prev: bool, has_next: bool) {
        self.has_prev = has_prev;
        self.has_next = has_next;
    }

    pub fn begin_gesture(&mut self, is_fallback: bool) {
        self.in_gesture = true;
        self.is_fallback_touchpad = is_fallback;
        self.axis = SwipeAxisLock::Undecided;
        self.accum_x = 0.0;
        self.accum_y = 0.0;
        self.raw_offset_px = 0.0;
        self.visual_offset_px = 0.0;
        self.samples.clear();
    }

    fn apply_horizontal_delta(&mut self, delta_px: f64, width: f64, now_us: i64) -> f64 {
        let w = width.max(1.0);
        let new_raw = self.raw_offset_px + delta_px;

        if new_raw > 0.0 {
            if self.has_next {
                self.raw_offset_px = new_raw.min(w);
                self.visual_offset_px = self.raw_offset_px;
            } else {
                self.raw_offset_px = new_raw.min(180.0);
                self.visual_offset_px = Self::rubber_band(self.raw_offset_px, 56.0);
            }
        } else if new_raw < 0.0 {
            if self.has_prev {
                self.raw_offset_px = new_raw.max(-w);
                self.visual_offset_px = self.raw_offset_px;
            } else {
                self.raw_offset_px = new_raw.max(-180.0);
                self.visual_offset_px = -Self::rubber_band(-self.raw_offset_px, 56.0);
            }
        } else {
            self.raw_offset_px = 0.0;
            self.visual_offset_px = 0.0;
        }

        self.samples.push_back((now_us, delta_px));
        let cutoff = now_us.saturating_sub(110_000);
        while let Some(&(t, _)) = self.samples.front() {
            if t < cutoff {
                self.samples.pop_front();
            } else {
                break;
            }
        }

        self.visual_offset_px
    }

    pub fn handle_delta(
        &mut self,
        dx: f64,
        dy: f64,
        is_surface_unit: bool,
        width: f64,
        now_us: i64,
    ) -> Option<f64> {
        let scale = if is_surface_unit { 1.0 } else { 48.0 };
        let px_x = dx * scale;
        let px_y = dy * scale;

        match self.axis {
            SwipeAxisLock::Vertical => None,
            SwipeAxisLock::Undecided => {
                self.accum_x += px_x;
                self.accum_y += px_y;
                if self.accum_x.abs() < 4.0 && self.accum_y.abs() < 4.0 {
                    return None;
                }
                if self.accum_x.abs() > self.accum_y.abs() * 1.15 {
                    self.axis = SwipeAxisLock::Horizontal;
                    let initial_dx = self.accum_x;
                    Some(self.apply_horizontal_delta(initial_dx, width, now_us))
                } else {
                    self.axis = SwipeAxisLock::Vertical;
                    None
                }
            }
            SwipeAxisLock::Horizontal => Some(self.apply_horizontal_delta(px_x, width, now_us)),
        }
    }

    pub fn compute_velocity(&self, now_us: i64) -> f64 {
        let Some(&(last_t, _)) = self.samples.back() else {
            return 0.0;
        };
        if now_us.saturating_sub(last_t) > 65_000 {
            return 0.0;
        }
        let sum_dx: f64 = self.samples.iter().map(|(_, dx)| *dx).sum();
        let first_t = self.samples.front().map(|(t, _)| *t).unwrap_or(last_t);
        let span_us = (last_t - first_t).max(16_000) as f64;
        let vel = sum_dx / (span_us / 1_000_000.0);
        vel.clamp(-4000.0, 4000.0)
    }

    pub fn finish_gesture(&mut self, width: f64, now_us: i64) -> Option<SwipeFinishDecision> {
        if self.axis != SwipeAxisLock::Horizontal {
            self.in_gesture = false;
            self.is_fallback_touchpad = false;
            self.axis = SwipeAxisLock::Undecided;
            self.accum_x = 0.0;
            self.accum_y = 0.0;
            self.samples.clear();
            return None;
        }

        let w = width.max(1.0);
        let offset = self.raw_offset_px;
        let visual = self.visual_offset_px;
        let vel = self.compute_velocity(now_us);
        let threshold = (w * 0.32).clamp(110.0, 220.0);
        let projected = offset + vel * 0.20;

        let target_delta = if offset > 0.0 && self.has_next {
            if vel < -300.0 && projected < threshold {
                0
            } else if offset >= threshold || (offset >= 20.0 && vel > 180.0 && projected >= threshold) {
                1
            } else {
                0
            }
        } else if offset < 0.0 && self.has_prev {
            let abs_offset = -offset;
            let abs_vel = -vel;
            let projected_abs = abs_offset + abs_vel * 0.20;
            if vel > 300.0 && projected_abs < threshold {
                0
            } else if abs_offset >= threshold
                || (abs_offset >= 20.0 && abs_vel > 180.0 && projected_abs >= threshold)
            {
                -1
            } else {
                0
            }
        } else {
            0
        };

        let rem = match target_delta {
            1 => (w - offset.max(0.0)).max(0.0),
            -1 => (w - (-offset).max(0.0)).max(0.0),
            _ => visual.abs(),
        };
        let speed = vel.abs().max(700.0);
        let duration_ms = ((rem / speed) * 1000.0).round().clamp(140.0, 320.0) as u32;

        self.in_gesture = false;
        self.is_fallback_touchpad = false;
        self.axis = SwipeAxisLock::Undecided;
        self.accum_x = 0.0;
        self.accum_y = 0.0;
        self.raw_offset_px = 0.0;
        self.visual_offset_px = 0.0;
        self.samples.clear();
        self.is_settling = true;

        Some(SwipeFinishDecision {
            target_delta,
            duration_ms,
        })
    }

    pub fn finish_settling(&mut self) {
        self.is_settling = false;
    }

    pub fn reset(&mut self) {
        let has_prev = self.has_prev;
        let has_next = self.has_next;
        *self = Self::default();
        self.has_prev = has_prev;
        self.has_next = has_next;
    }
}

pub fn is_touchpad_scroll_gesture(
    in_gesture: bool,
    unit: gdk::ScrollUnit,
    direction: gdk::ScrollDirection,
    device_source: Option<gdk::InputSource>,
) -> bool {
    if in_gesture {
        return true;
    }
    if unit == gdk::ScrollUnit::Surface {
        return true;
    }
    direction == gdk::ScrollDirection::Smooth
        && device_source == Some(gdk::InputSource::Touchpad)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderColorScheme {
    System,
    Light,
    Dark,
    Amoled,
}

impl ReaderColorScheme {
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            "amoled" => Self::Amoled,
            _ => Self::System,
        }
    }

    pub fn to_str(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Amoled => "amoled",
        }
    }

    pub fn theme_script_arg(&self) -> &'static str {
        match self {
            Self::Amoled => "amoled",
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => {
                if adw::StyleManager::default().is_dark() {
                    "dark"
                } else {
                    "light"
                }
            }
        }
    }
}

mod imp {
    use super::*;

    #[derive(Debug)]
    pub struct SpathaReaderView {
        pub web_view: webkit6::WebView,
        pub current_color_scheme: RefCell<ReaderColorScheme>,
        pub font_scale: RefCell<f64>,
        pub current_font_family: RefCell<String>,
        pub red_letter_enabled: Cell<bool>,
        pub floating_dock_active: Cell<bool>,
        pub reduced_motion: Cell<bool>,
        pub use_desktop_accent: Cell<bool>,
        pub accent_choice: Cell<crate::ui::accent::AccentChoice>,
        pub template_loaded: RefCell<bool>,
        pub pending_passage: RefCell<Option<(String, String, String, u32, bool, bool, i32, bool, Vec<(u32, String)>, Vec<u32>, String)>>,
        pub pending_adjacent: RefCell<Option<(Option<AdjacentChapterData>, Option<AdjacentChapterData>)>>,
        pub selected_range: RefCell<Option<(u32, u32)>>,
        pub swipe_state: RefCell<ChapterSwipeState>,
        pub pending_swipe_px: Cell<Option<f64>>,
        pub swipe_tick_scheduled: Cell<bool>,
        pub swipe_dispatched_in_gesture: Cell<bool>,
        pub swipe_fallback_timer: RefCell<Option<glib::SourceId>>,
        pub swipe_settle_timer: RefCell<Option<glib::SourceId>>,
        pub mirrored_swipe_promoted: Cell<bool>,
        /// When true, two-finger swipes move through Back/Forward history instead of chapters.
        pub history_swipe_mode: Cell<bool>,
        /// Whether the previous/next chapter exist (used by swipes in chapter mode).
        pub chapter_bounds: Cell<(bool, bool)>,
        /// Whether Back/Forward history entries exist (used by swipes in history mode).
        pub history_bounds: Cell<(bool, bool)>,
        pub pending_history_targets:
            RefCell<Option<(bool, Option<AdjacentChapterData>, Option<AdjacentChapterData>)>>,
    }

    impl Default for SpathaReaderView {
        fn default() -> Self {
            let web_view = webkit6::WebView::new();
            web_view.set_hexpand(true);
            web_view.set_vexpand(true);

            Self {
                web_view,
                current_color_scheme: RefCell::new(ReaderColorScheme::System),
                font_scale: RefCell::new(1.0),
                current_font_family: RefCell::new("system".to_string()),
                red_letter_enabled: Cell::new(true),
                floating_dock_active: Cell::new(false),
                reduced_motion: Cell::new(crate::ui::prefers_reduced_motion()),
                use_desktop_accent: Cell::new(true),
                accent_choice: Cell::new(crate::ui::accent::AccentChoice::System),
                template_loaded: RefCell::new(false),
                pending_passage: RefCell::new(None),
                pending_adjacent: RefCell::new(None),
                selected_range: RefCell::new(None),
                swipe_state: RefCell::new(ChapterSwipeState::default()),
                pending_swipe_px: Cell::new(None),
                swipe_tick_scheduled: Cell::new(false),
                swipe_dispatched_in_gesture: Cell::new(false),
                swipe_fallback_timer: RefCell::new(None),
                swipe_settle_timer: RefCell::new(None),
                mirrored_swipe_promoted: Cell::new(false),
                history_swipe_mode: Cell::new(false),
                chapter_bounds: Cell::new((true, true)),
                history_bounds: Cell::new((false, false)),
                pending_history_targets: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaReaderView {
        const NAME: &'static str = "SpathaReaderView";
        type Type = super::SpathaReaderView;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for SpathaReaderView {
        fn signals() -> &'static [glib::subclass::Signal] {
            use once_cell::sync::Lazy;
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![
                    glib::subclass::Signal::builder("verse-activated")
                        .param_types([u32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("verse-scrolled")
                        .param_types([u32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("chapter-step-requested")
                        .param_types([i32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("verse-context-menu")
                        .param_types([u32::static_type(), u32::static_type(), i32::static_type(), i32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("open-verse-notes")
                        .param_types([u32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("open-chapter-notes")
                        .build(),
                    glib::subclass::Signal::builder("copy-requested")
                        .build(),
                    glib::subclass::Signal::builder("chapter-swipe-progress")
                        .param_types([f64::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("chapter-swipe-ended")
                        .param_types([i32::static_type(), u32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("chapter-swipe-committed")
                        .param_types([i32::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("history-swipe-committed")
                        .param_types([i32::static_type()])
                        .build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.setup_view();
        }
    }

    impl WidgetImpl for SpathaReaderView {}
    impl BoxImpl for SpathaReaderView {}
}

glib::wrapper! {
    pub struct SpathaReaderView(ObjectSubclass<imp::SpathaReaderView>)
        @extends gtk::Widget, gtk::Box,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Default for SpathaReaderView {
    fn default() -> Self {
        Self::new()
    }
}

impl SpathaReaderView {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("orientation", gtk::Orientation::Vertical)
            .build()
    }

    fn setup_view(&self) {
        let imp = self.imp();
        self.append(&imp.web_view);

        // Security hardening for WebKit WebView:
        // Prevent access to local filesystem files or cross-origin URLs from loaded HTML
        // and disable built-in browser back/forward swipe gestures so chapter swipe owns them.
        if let Some(settings) = webkit6::prelude::WebViewExt::settings(&imp.web_view) {
            settings.set_allow_file_access_from_file_urls(false);
            settings.set_allow_universal_access_from_file_urls(false);
            settings.set_enable_back_forward_navigation_gestures(false);
        }

        // Load the HTML reader template from GResource
        if let Ok(bytes) = gio::resources_lookup_data(
            "/io/github/noremacam/Spatha/reader/template.html",
            gio::ResourceLookupFlags::NONE,
        ) {
            let initial_class = if adw::StyleManager::default().is_dark() {
                "theme-dark"
            } else {
                "theme-light"
            };
            let raw_html = String::from_utf8_lossy(&bytes);
            let localized_html = crate::i18n::localize_html_template(&raw_html);
            let html_with_theme = localized_html.replace("class=\"theme-light\"", &format!("class=\"{}\"", initial_class));
            let html_str = Self::resolve_font_assets_in_html(&html_with_theme);
            imp.web_view.load_html(&html_str, Some("sword://reader/"));
        }

        // When load finishes, flush pending passage and apply color scheme
        let view_clone = self.clone();
        imp.web_view.connect_load_changed(move |_, event| {
            if event == webkit6::LoadEvent::Finished {
                view_clone.imp().template_loaded.replace(true);
                let scale = *view_clone.imp().font_scale.borrow();
                view_clone.set_font_scale(scale);
                let family = view_clone.imp().current_font_family.borrow().clone();
                view_clone.set_font_family(&family);
                view_clone.set_red_letter_enabled(view_clone.imp().red_letter_enabled.get());
                view_clone.set_floating_dock_active(view_clone.imp().floating_dock_active.get());
                view_clone.set_reduced_motion(view_clone.imp().reduced_motion.get());
                view_clone.apply_current_theme();
                view_clone.apply_current_accent();
                view_clone.flush_pending_passage();
            }
        });

        // Register script message handlers
        let ucm = imp.web_view.user_content_manager().unwrap();
        ucm.register_script_message_handler("verseClick", None);
        ucm.register_script_message_handler("verseScroll", None);
        ucm.register_script_message_handler("requestChapterStep", None);
        ucm.register_script_message_handler("verseContextMenu", None);
        ucm.register_script_message_handler("verseSelectionChanged", None);
        ucm.register_script_message_handler("openVerseNotes", None);
        ucm.register_script_message_handler("openChapterNotes", None);
        ucm.register_script_message_handler("chapterSwipeCommitted", None);
        ucm.register_script_message_handler("historySwipeCommitted", None);
        ucm.register_script_message_handler("chapterSwipeFinished", None);

        let view_verse = self.clone();
        ucm.connect_script_message_received(Some("verseClick"), move |_, js_val| {
            debug!("WebKit verseClick received");
            *view_verse.imp().selected_range.borrow_mut() = None;
            let v = js_val.to_int32().max(1) as u32;
            view_verse.emit_by_name::<()>("verse-activated", &[&v]);
        });

        let view_scroll = self.clone();
        ucm.connect_script_message_received(Some("verseScroll"), move |_, js_val| {
            let v = js_val.to_int32().max(1) as u32;
            view_scroll.emit_by_name::<()>("verse-scrolled", &[&v]);
        });

        let view_step = self.clone();
        ucm.connect_script_message_received(Some("requestChapterStep"), move |_, js_val| {
            debug!("WebKit requestChapterStep received");
            let step = js_val.to_int32();
            view_step.emit_by_name::<()>("chapter-step-requested", &[&step]);
        });

        let view_context = self.clone();
        ucm.connect_script_message_received(Some("verseContextMenu"), move |_, js_val| {
            debug!("WebKit verseContextMenu received");
            let json_str = js_val.to_str().to_string();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&json_str) {
                let verse = val["verse"].as_u64().unwrap_or(1).max(1) as u32;
                let start_verse = val["startVerse"].as_u64().unwrap_or(verse as u64).max(1) as u32;
                let end_verse = val["endVerse"].as_u64().unwrap_or(verse as u64).max(1) as u32;
                let (start_verse, end_verse) = (start_verse.min(end_verse), start_verse.max(end_verse));
                let x = val["x"].as_i64().unwrap_or(0) as i32;
                let y = val["y"].as_i64().unwrap_or(0) as i32;
                view_context.emit_by_name::<()>("verse-context-menu", &[&start_verse, &end_verse, &x, &y]);
            }
        });

        let view_sel = self.clone();
        ucm.connect_script_message_received(Some("verseSelectionChanged"), move |_, js_val| {
            let json_str = js_val.to_str().to_string();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&json_str) {
                let start = val["startVerse"].as_u64().unwrap_or(0) as u32;
                let end = val["endVerse"].as_u64().unwrap_or(0) as u32;
                let range = if start > 0 && end > start {
                    Some((start, end))
                } else {
                    None
                };
                *view_sel.imp().selected_range.borrow_mut() = range;
            }
        });

        let view_open_notes = self.clone();
        ucm.connect_script_message_received(Some("openVerseNotes"), move |_, js_val| {
            debug!("WebKit openVerseNotes received");
            let v = js_val.to_int32().max(1) as u32;
            view_open_notes.emit_by_name::<()>("open-verse-notes", &[&v]);
        });

        let view_open_chap_notes = self.clone();
        ucm.connect_script_message_received(Some("openChapterNotes"), move |_, _| {
            debug!("WebKit openChapterNotes received");
            view_open_chap_notes.emit_by_name::<()>("open-chapter-notes", &[]);
        });

        let view_swipe_commit = self.clone();
        ucm.connect_script_message_received(Some("chapterSwipeCommitted"), move |_, js_val| {
            let step = js_val.to_int32();
            debug!("WebKit chapterSwipeCommitted received: {}", step);
            if step == 1 || step == -1 {
                view_swipe_commit.emit_by_name::<()>("chapter-swipe-committed", &[&step]);
            }
        });

        let view_hist_commit = self.clone();
        ucm.connect_script_message_received(Some("historySwipeCommitted"), move |_, js_val| {
            let step = js_val.to_int32();
            debug!("WebKit historySwipeCommitted received: {}", step);
            if step == 1 || step == -1 {
                view_hist_commit.emit_by_name::<()>("history-swipe-committed", &[&step]);
            }
        });

        let view_swipe_done = self.clone();
        ucm.connect_script_message_received(Some("chapterSwipeFinished"), move |_, _| {
            debug!("WebKit chapterSwipeFinished received");
            view_swipe_done.cancel_swipe_settle_timer();
            view_swipe_done.imp().swipe_state.borrow_mut().finish_settling();
        });

        // Two-finger touchpad horizontal swipe capture controller (1-to-1 sheet stack)
        let swipe_scroll_ctrl = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        swipe_scroll_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);

        let view_begin = self.clone();
        swipe_scroll_ctrl.connect_scroll_begin(move |_| {
            view_begin.cancel_swipe_fallback_timer();
            let mut state = view_begin.imp().swipe_state.borrow_mut();
            if !state.is_settling {
                state.begin_gesture(false);
                view_begin.imp().swipe_dispatched_in_gesture.set(false);
            }
        });

        let view_swipe = self.clone();
        swipe_scroll_ctrl.connect_scroll(move |controller, dx, dy| {
            if controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                return glib::Propagation::Proceed;
            }

            let scroll_event = controller
                .current_event()
                .and_then(|ev| ev.downcast::<gdk::ScrollEvent>().ok());

            if let Some(ref ev) = scroll_event {
                if ev.is_stop() {
                    let is_horizontal =
                        view_swipe.imp().swipe_state.borrow().axis == SwipeAxisLock::Horizontal;
                    if is_horizontal {
                        view_swipe.finish_active_swipe();
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
            }

            let in_gesture = view_swipe.imp().swipe_state.borrow().in_gesture;
            let unit = controller.unit();
            let is_touchpad = if let Some(ref ev) = scroll_event {
                let device_source = ev.device().map(|d| d.source());
                is_touchpad_scroll_gesture(in_gesture, unit, ev.direction(), device_source)
            } else {
                in_gesture
            };

            if !is_touchpad {
                return glib::Propagation::Proceed;
            }

            let is_settling = view_swipe.imp().swipe_state.borrow().is_settling;
            if is_settling {
                if dx.abs() > dy.abs() {
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }

            if !in_gesture {
                view_swipe.imp().swipe_state.borrow_mut().begin_gesture(true);
                view_swipe.imp().swipe_dispatched_in_gesture.set(false);
            }

            let is_surface = unit == gdk::ScrollUnit::Surface;
            let width = (view_swipe.width() as f64).max(1.0);
            let now_us = glib::monotonic_time();

            let (axis, visual_px, is_fallback) = {
                let mut state = view_swipe.imp().swipe_state.borrow_mut();
                let visual = state.handle_delta(dx, dy, is_surface, width, now_us);
                (state.axis, visual, state.is_fallback_touchpad)
            };

            if is_fallback && axis != SwipeAxisLock::Vertical {
                view_swipe.reschedule_swipe_fallback_timer();
            }

            match axis {
                SwipeAxisLock::Horizontal => {
                    if let Some(px) = visual_px {
                        view_swipe.schedule_swipe_visual_update(px);
                        let progress = (px / width).clamp(-1.0, 1.0);
                        view_swipe.emit_by_name::<()>("chapter-swipe-progress", &[&progress]);
                    }
                    glib::Propagation::Stop
                }
                SwipeAxisLock::Undecided => glib::Propagation::Stop,
                SwipeAxisLock::Vertical => glib::Propagation::Proceed,
            }
        });

        let view_end = self.clone();
        swipe_scroll_ctrl.connect_scroll_end(move |_| {
            view_end.finish_active_swipe();
        });

        self.add_controller(swipe_scroll_ctrl);

        // Monitor system dark/light changes from AdwStyleManager
        let style_mgr = adw::StyleManager::default();
        let view_theme = self.clone();
        style_mgr.connect_dark_notify(move |_| {
            view_theme.apply_current_theme();
        });

        let view_accent = self.downgrade();
        style_mgr.connect_accent_color_rgba_notify(move |_| {
            if let Some(view) = view_accent.upgrade() {
                if view.imp().use_desktop_accent.get()
                    && view.imp().accent_choice.get() == crate::ui::accent::AccentChoice::System
                {
                    view.apply_current_accent();
                }
            }
        });

        // Handle Ctrl+C only when this reader's Bible text has focus
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view_copy = self.clone();
        key_ctrl.connect_key_pressed(move |_, keyval, _, state| {
            let ctrl = state.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let shift = state.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let alt = state.contains(gtk::gdk::ModifierType::ALT_MASK);
            let super_mod = state.contains(gtk::gdk::ModifierType::SUPER_MASK);
            if ctrl
                && !shift
                && !alt
                && !super_mod
                && (keyval == gtk::gdk::Key::c || keyval == gtk::gdk::Key::C)
                && view_copy.has_reader_focus()
            {
                view_copy.emit_by_name::<()>("copy-requested", &[]);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.add_controller(key_ctrl);
    }

    /// Returns true if the Bible text WebView (or a descendant widget inside this reader) has focus.
    pub fn has_reader_focus(&self) -> bool {
        let web_view = &self.imp().web_view;
        if web_view.has_focus() || self.has_focus() {
            return true;
        }
        if let Some(root) = self.root() {
            if let Some(focus_widget) = gtk::prelude::RootExt::focus(&root) {
                return focus_widget == *web_view
                    || focus_widget == *self
                    || focus_widget.is_ancestor(self);
            }
        }
        false
    }

    pub fn selected_verse_range(&self) -> Option<(u32, u32)> {
        *self.imp().selected_range.borrow()
    }

    #[cfg(test)]
    pub fn set_selected_verse_range(&self, range: Option<(u32, u32)>) {
        *self.imp().selected_range.borrow_mut() = range.map(|(a, b)| (a.min(b), a.max(b)));
    }

    #[cfg(test)]
    pub fn web_view(&self) -> &webkit6::WebView {
        &self.imp().web_view
    }

    pub fn set_color_scheme(&self, scheme: ReaderColorScheme) {
        *self.imp().current_color_scheme.borrow_mut() = scheme;
        self.apply_current_theme();
    }

    pub fn set_font_scale(&self, scale: f64) {
        *self.imp().font_scale.borrow_mut() = scale;
        let script = format!("setFontScale({});", scale);
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn set_font_family(&self, font_family: &str) {
        *self.imp().current_font_family.borrow_mut() = font_family.to_string();
        let escaped = font_family.replace('\\', "\\\\").replace('\'', "\\'");
        let script = format!("setFontFamily('{}');", escaped);
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn current_font_family(&self) -> String {
        self.imp().current_font_family.borrow().clone()
    }

    pub fn set_red_letter_enabled(&self, enabled: bool) {
        self.imp().red_letter_enabled.set(enabled);
        let script = format!(
            "if (typeof setRedLetterEnabled === 'function') {{ setRedLetterEnabled({}); }}",
            enabled
        );
        self.imp()
            .web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    #[cfg(test)]
    pub fn red_letter_enabled(&self) -> bool {
        self.imp().red_letter_enabled.get()
    }

    pub fn set_floating_dock_active(&self, active: bool) {
        self.imp().floating_dock_active.set(active);
        let script = format!(
            "if (typeof setFloatingDockActive === 'function') {{ setFloatingDockActive({}); }}",
            active
        );
        self.imp()
            .web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    #[cfg(test)]
    pub fn floating_dock_active(&self) -> bool {
        self.imp().floating_dock_active.get()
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
        if !*imp.template_loaded.borrow() {
            return;
        }
        let arg = if imp.use_desktop_accent.get() {
            let palette =
                crate::ui::accent::ReaderAccentPalette::for_choice(imp.accent_choice.get());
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

    pub fn resolve_font_assets_in_html(html: &str) -> String {
        const ATKINSON_ASSETS: &[&str] = &[
            "fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Regular.woff2",
            "fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Bold.woff2",
            "fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Italic.woff2",
            "fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-BoldItalic.woff2",
        ];

        let mut resolved = html.to_string();
        for rel_path in ATKINSON_ASSETS {
            let resource_path = format!("/io/github/noremacam/Spatha/{}", rel_path);
            let font_bytes = gio::resources_lookup_data(&resource_path, gio::ResourceLookupFlags::NONE)
                .map(|b| b.to_vec())
                .ok()
                .or_else(|| std::fs::read(format!("data/resources/{}", rel_path)).ok());

            if let Some(bytes) = font_bytes {
                let encoded = glib::base64_encode(&bytes);
                let target_url = format!("url('{}')", rel_path);
                let data_url = format!("url('data:font/woff2;base64,{}')", encoded);
                resolved = resolved.replace(&target_url, &data_url);
            }
        }
        resolved
    }

    pub fn set_reduced_motion(&self, enabled: bool) {
        let imp = self.imp();
        imp.reduced_motion.set(enabled);
        if !*imp.template_loaded.borrow() {
            return;
        }
        let script = format!(
            "if (typeof setReducedMotion === 'function') {{ setReducedMotion({}); }}",
            enabled
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn reduced_motion(&self) -> bool {
        self.imp().reduced_motion.get()
    }

    fn apply_current_theme(&self) {
        let scheme = *self.imp().current_color_scheme.borrow();
        let theme_str = scheme.theme_script_arg();
        let script = format!("setTheme('{}');", theme_str);
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
        debug!("Applied reader theme: {}", theme_str);
    }

    fn cancel_swipe_fallback_timer(&self) {
        if let Some(src) = self.imp().swipe_fallback_timer.borrow_mut().take() {
            src.remove();
        }
    }

    fn reschedule_swipe_fallback_timer(&self) {
        self.cancel_swipe_fallback_timer();
        let view = self.clone();
        let src = glib::timeout_add_local_once(
            std::time::Duration::from_millis(140),
            move || {
                view.imp().swipe_fallback_timer.borrow_mut().take();
                view.finish_active_swipe();
            },
        );
        *self.imp().swipe_fallback_timer.borrow_mut() = Some(src);
    }

    fn cancel_swipe_settle_timer(&self) {
        if let Some(src) = self.imp().swipe_settle_timer.borrow_mut().take() {
            src.remove();
        }
    }

    /// Safety net: stop ignoring new swipes even if the page never reports the settle finished.
    fn start_swipe_settle_timer(&self, duration_ms: u32) {
        self.cancel_swipe_settle_timer();
        let view = self.clone();
        let src = glib::timeout_add_local_once(
            std::time::Duration::from_millis((duration_ms as u64) + 250),
            move || {
                view.imp().swipe_settle_timer.borrow_mut().take();
                view.imp().swipe_state.borrow_mut().finish_settling();
            },
        );
        *self.imp().swipe_settle_timer.borrow_mut() = Some(src);
    }

    /// Plays the swipe animation for a Back (-1) or Forward (+1) button press.
    /// Returns false when it can't (page not loaded yet or no history page in that
    /// direction), so the caller should navigate without animating. When `notify` is
    /// true, the reader emits `history-swipe-committed` once the animation lands.
    pub fn animate_history_step(&self, delta: i32, notify: bool) -> bool {
        let imp = self.imp();
        let duration_ms: u32 = if imp.reduced_motion.get() { 140 } else { 300 };
        if !*imp.template_loaded.borrow() {
            return false;
        }
        let (has_back, has_forward) = imp.history_bounds.get();
        if (delta < 0 && !has_back) || (delta > 0 && !has_forward) {
            return false;
        }
        {
            let mut st = imp.swipe_state.borrow_mut();
            if st.in_gesture || st.is_settling {
                // Another slide is still running; swallow this press rather than skip ahead.
                return true;
            }
            st.is_settling = true;
        }
        self.start_swipe_settle_timer(duration_ms);
        let script = format!(
            "if (typeof animateHistoryStep === 'function') {{ animateHistoryStep({}, {}, {}); }}",
            delta.signum(),
            duration_ms,
            notify
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
        true
    }

    /// Plays the sliding-sheet swipe animation for a Previous (-1) or Next (+1) chapter button
    /// press when reduced motion is disabled. Returns false when it can't (reduced motion is
    /// active, page not loaded yet, or no chapter exists in that direction), so the caller
    /// should fall back to normal navigation. When `notify` is true, the reader emits
    /// `chapter-swipe-committed` once the slide lands.
    pub fn animate_chapter_step(&self, delta: i32, notify: bool) -> bool {
        const DURATION_MS: u32 = 300;
        let imp = self.imp();
        if imp.reduced_motion.get() || !*imp.template_loaded.borrow() {
            return false;
        }
        let (has_prev, has_next) = imp.chapter_bounds.get();
        if (delta < 0 && !has_prev) || (delta > 0 && !has_next) {
            return false;
        }
        {
            let mut st = imp.swipe_state.borrow_mut();
            if st.in_gesture || st.is_settling {
                // Another slide is still running; swallow this press rather than skip ahead.
                return true;
            }
            st.is_settling = true;
        }
        if !notify {
            imp.mirrored_swipe_promoted.set(true);
        }
        self.start_swipe_settle_timer(DURATION_MS);
        let script = format!(
            "if (typeof animateChapterStep === 'function') {{ animateChapterStep({}, {}, {}); }}",
            delta.signum(),
            DURATION_MS,
            notify
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
        true
    }

    fn dispatch_swipe_offset_js(&self, offset_px: f64) {
        let script = format!(
            "if (typeof updateChapterSwipe === 'function') {{ updateChapterSwipe({:.2}); }}",
            offset_px
        );
        self.imp()
            .web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    fn schedule_swipe_visual_update(&self, offset_px: f64) {
        let imp = self.imp();
        if !imp.swipe_dispatched_in_gesture.get() {
            imp.swipe_dispatched_in_gesture.set(true);
            imp.pending_swipe_px.set(None);
            self.dispatch_swipe_offset_js(offset_px);
            return;
        }
        imp.pending_swipe_px.set(Some(offset_px));
        if !imp.swipe_tick_scheduled.get() {
            imp.swipe_tick_scheduled.set(true);
            let view = self.clone();
            self.add_tick_callback(move |_, _| {
                let imp = view.imp();
                imp.swipe_tick_scheduled.set(false);
                if let Some(px) = imp.pending_swipe_px.take() {
                    view.dispatch_swipe_offset_js(px);
                }
                glib::ControlFlow::Break
            });
        }
    }

    fn finish_active_swipe(&self) {
        self.cancel_swipe_fallback_timer();
        let width = (self.width() as f64).max(1.0);
        let now_us = glib::monotonic_time();
        let decision = self
            .imp()
            .swipe_state
            .borrow_mut()
            .finish_gesture(width, now_us);
        self.imp().swipe_dispatched_in_gesture.set(false);
        self.imp().pending_swipe_px.set(None);

        if let Some(dec) = decision {
            let script = format!(
                "if (typeof endChapterSwipe === 'function') {{ endChapterSwipe({}, {}, true); }}",
                dec.target_delta, dec.duration_ms
            );
            self.imp()
                .web_view
                .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});

            self.start_swipe_settle_timer(dec.duration_ms);

            self.emit_by_name::<()>(
                "chapter-swipe-ended",
                &[&dec.target_delta, &dec.duration_ms],
            );
        }
    }

    pub fn set_adjacent_chapters(
        &self,
        prev: Option<AdjacentChapterData>,
        next: Option<AdjacentChapterData>,
    ) {
        let imp = self.imp();
        imp.chapter_bounds.set((prev.is_some(), next.is_some()));
        self.apply_swipe_bounds();

        if !*imp.template_loaded.borrow() {
            *imp.pending_adjacent.borrow_mut() = Some((prev, next));
            return;
        }

        let prev_json = match &prev {
            Some(p) => serde_json::to_string(p).unwrap_or_else(|_| "null".to_string()),
            None => "null".to_string(),
        };
        let next_json = match &next {
            Some(n) => serde_json::to_string(n).unwrap_or_else(|_| "null".to_string()),
            None => "null".to_string(),
        };
        let script = format!(
            "if (typeof setAdjacentChapters === 'function') {{ setAdjacentChapters({}, {}); }}",
            prev_json, next_json
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    /// Sets which pages a two-finger swipe reveals. With `history_mode` on, swiping
    /// right shows `back` and swiping left shows `forward`; otherwise swipes use the
    /// previous/next chapters given to `set_adjacent_chapters`.
    pub fn set_history_swipe_targets(
        &self,
        history_mode: bool,
        back: Option<AdjacentChapterData>,
        forward: Option<AdjacentChapterData>,
    ) {
        let imp = self.imp();
        imp.history_swipe_mode.set(history_mode);
        imp.history_bounds.set((back.is_some(), forward.is_some()));
        self.apply_swipe_bounds();

        if !*imp.template_loaded.borrow() {
            *imp.pending_history_targets.borrow_mut() = Some((history_mode, back, forward));
            return;
        }

        let to_json = |d: &Option<AdjacentChapterData>| match d {
            Some(d) => serde_json::to_string(d).unwrap_or_else(|_| "null".to_string()),
            None => "null".to_string(),
        };
        let script = format!(
            "if (typeof setSwipeTargets === 'function') {{ setSwipeTargets({}, {}, {}); }}",
            history_mode,
            to_json(&back),
            to_json(&forward)
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn history_swipe_mode(&self) -> bool {
        self.imp().history_swipe_mode.get()
    }

    fn apply_swipe_bounds(&self) {
        let imp = self.imp();
        let (has_prev, has_next) = if imp.history_swipe_mode.get() {
            imp.history_bounds.get()
        } else {
            imp.chapter_bounds.get()
        };
        imp.swipe_state.borrow_mut().set_bounds(has_prev, has_next);
    }

    pub fn sync_current_annotations(
        &self,
        bookmarked_verses: &[(u32, String)],
        verses_with_notes: &[u32],
    ) {
        let bookmarks_json =
            serde_json::to_string(bookmarked_verses).unwrap_or_else(|_| "[]".to_string());
        let notes_json = serde_json::to_string(verses_with_notes).unwrap_or_else(|_| "[]".to_string());
        let script = format!(
            "if (typeof syncCurrentAnnotations === 'function') {{ syncCurrentAnnotations({}, {}); }}",
            bookmarks_json, notes_json
        );
        self.imp()
            .web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn mirror_swipe_progress(&self, progress: f64) {
        let imp = self.imp();
        let width = (self.width() as f64).max(1.0);
        let raw_px = progress.clamp(-1.0, 1.0) * width;
        let (has_prev, has_next) = {
            let st = imp.swipe_state.borrow();
            (st.has_prev, st.has_next)
        };
        let visual_px = if raw_px > 0.0 && !has_next {
            ChapterSwipeState::rubber_band(raw_px.min(180.0), 56.0)
        } else if raw_px < 0.0 && !has_prev {
            -ChapterSwipeState::rubber_band((-raw_px).min(180.0), 56.0)
        } else {
            raw_px
        };
        self.schedule_swipe_visual_update(visual_px);
    }

    pub fn mirror_swipe_end(&self, target_delta: i32, duration_ms: u32) {
        let imp = self.imp();
        imp.pending_swipe_px.set(None);
        imp.swipe_dispatched_in_gesture.set(false);

        let (has_prev, has_next) = {
            let st = imp.swipe_state.borrow();
            (st.has_prev, st.has_next)
        };
        let effective_delta = if target_delta == 1 && has_next {
            1
        } else if target_delta == -1 && has_prev {
            -1
        } else {
            0
        };
        imp.mirrored_swipe_promoted.set(effective_delta != 0);

        let script = format!(
            "if (typeof endChapterSwipe === 'function') {{ endChapterSwipe({}, {}, false); }}",
            effective_delta, duration_ms
        );
        imp.web_view
            .evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn take_mirrored_swipe_promoted(&self) -> bool {
        self.imp().mirrored_swipe_promoted.replace(false)
    }

    pub fn display_passage(
        &self,
        title: &str,
        translation: &str,
        html_verses: &str,
        selected_verse: u32,
        has_prev: bool,
        has_next: bool,
        slide_direction: i32,
        scroll_to_bottom: bool,
        bookmarked_verses: &[(u32, String)],
        verses_with_notes: &[u32],
        language: &str,
    ) {
        let imp = self.imp();
        *imp.selected_range.borrow_mut() = None;
        self.cancel_swipe_fallback_timer();
        self.cancel_swipe_settle_timer();
        imp.pending_swipe_px.set(None);
        imp.swipe_dispatched_in_gesture.set(false);
        imp.mirrored_swipe_promoted.set(false);
        imp.swipe_state.borrow_mut().reset();
        imp.chapter_bounds.set((has_prev, has_next));
        self.apply_swipe_bounds();
        if !*imp.template_loaded.borrow() {
            *imp.pending_passage.borrow_mut() = Some((
                title.to_string(),
                translation.to_string(),
                html_verses.to_string(),
                selected_verse,
                has_prev,
                has_next,
                slide_direction,
                scroll_to_bottom,
                bookmarked_verses.to_vec(),
                verses_with_notes.to_vec(),
                language.to_string(),
            ));
            return;
        }

        let bcp47_lang = crate::backend::repository::normalize_bcp47_lang(language);
        let text_dir = if crate::backend::repository::is_rtl_language(language) {
            "rtl"
        } else {
            "ltr"
        };

        let escaped_html = serde_json::to_string(html_verses).unwrap_or_else(|_| "\"\"".to_string());
        let escaped_title = serde_json::to_string(title).unwrap_or_else(|_| "\"\"".to_string());
        let escaped_trans = serde_json::to_string(translation).unwrap_or_else(|_| "\"\"".to_string());
        let bookmarks_json = serde_json::to_string(bookmarked_verses).unwrap_or_else(|_| "[]".to_string());
        let notes_json = serde_json::to_string(verses_with_notes).unwrap_or_else(|_| "[]".to_string());
        let escaped_lang = serde_json::to_string(&bcp47_lang).unwrap_or_else(|_| "\"en\"".to_string());
        let escaped_dir = serde_json::to_string(text_dir).unwrap_or_else(|_| "\"ltr\"".to_string());

        let script = format!(
            "loadPassage({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {});",
            escaped_title,
            escaped_trans,
            escaped_html,
            selected_verse,
            has_prev,
            has_next,
            slide_direction,
            scroll_to_bottom,
            bookmarks_json,
            notes_json,
            escaped_lang,
            escaped_dir
        );

        imp.web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
        info!("Rendered passage in WebKit reader: {} ({}) [lang: {}, dir: {}, verse: {}, slide: {}]", title, translation, bcp47_lang, text_dir, selected_verse, slide_direction);
    }

    pub fn set_verse_bookmarked(&self, verse: u32, color: Option<&str>) {
        let arg = match color {
            Some(c) => serde_json::to_string(c).unwrap_or_else(|_| "\"yellow\"".to_string()),
            None => "null".to_string(),
        };
        let script = format!("setVerseBookmarked({}, {});", verse, arg);
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn set_verse_has_note(&self, verse: u32, has_note: bool) {
        let script = format!("setVerseHasNote({}, {});", verse, has_note);
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn scroll_to_verse(&self, verse: u32) {
        *self.imp().selected_range.borrow_mut() = None;
        let script = format!("scrollToVerse({});", verse);
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn sync_scroll_to_verse(&self, verse: u32) {
        let script = format!("syncScrollToVerse({});", verse);
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn highlight_verse(&self, verse: u32) {
        *self.imp().selected_range.borrow_mut() = None;
        if !*self.imp().template_loaded.borrow() {
            return;
        }
        let script = format!(
            "if (typeof highlightVerseByNumber === 'function') {{ highlightVerseByNumber({}); }}",
            verse
        );
        self.imp().web_view.evaluate_javascript(&script, None, None, gio::Cancellable::NONE, |_| {});
    }

    pub fn clear_verse_highlight(&self) {
        *self.imp().selected_range.borrow_mut() = None;
        let script = "if (typeof clearMultiSelection === 'function') { clearMultiSelection(); } document.querySelectorAll('#passage-content .verse.active-verse').forEach(function(el) { el.classList.remove('active-verse'); });";
        self.imp().web_view.evaluate_javascript(script, None, None, gio::Cancellable::NONE, |_| {});
    }

    fn flush_pending_passage(&self) {
        let imp = self.imp();
        if let Some((title, trans, html, verse, has_prev, has_next, slide_dir, scroll_bottom, bookmarks, notes, lang)) = imp.pending_passage.borrow_mut().take() {
            self.display_passage(&title, &trans, &html, verse, has_prev, has_next, slide_dir, scroll_bottom, &bookmarks, &notes, &lang);
        }
        if let Some((prev, next)) = imp.pending_adjacent.borrow_mut().take() {
            self.set_adjacent_chapters(prev, next);
        }
        let pending_targets = imp.pending_history_targets.borrow_mut().take();
        if let Some((mode, back, forward)) = pending_targets {
            self.set_history_swipe_targets(mode, back, forward);
        }
    }

    pub fn connect_verse_activated<F: Fn(&Self, u32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("verse-activated", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let verse = values[1].get::<u32>().unwrap();
            f(&obj, verse);
            None
        })
    }

    pub fn connect_verse_scrolled<F: Fn(&Self, u32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("verse-scrolled", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let verse = values[1].get::<u32>().unwrap();
            f(&obj, verse);
            None
        })
    }

    pub fn connect_chapter_step_requested<F: Fn(&Self, i32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("chapter-step-requested", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let step = values[1].get::<i32>().unwrap();
            f(&obj, step);
            None
        })
    }

    pub fn connect_verse_context_menu<F: Fn(&Self, u32, u32, i32, i32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("verse-context-menu", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let start_verse = values[1].get::<u32>().unwrap();
            let end_verse = values[2].get::<u32>().unwrap();
            let x = values[3].get::<i32>().unwrap();
            let y = values[4].get::<i32>().unwrap();
            f(&obj, start_verse, end_verse, x, y);
            None
        })
    }

    pub fn connect_open_verse_notes<F: Fn(&Self, u32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("open-verse-notes", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let verse = values[1].get::<u32>().unwrap();
            f(&obj, verse);
            None
        })
    }

    pub fn connect_open_chapter_notes<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("open-chapter-notes", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);
            None
        })
    }

    pub fn connect_copy_requested<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("copy-requested", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);
            None
        })
    }

    pub fn connect_chapter_swipe_progress<F: Fn(&Self, f64) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("chapter-swipe-progress", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let progress = values[1].get::<f64>().unwrap();
            f(&obj, progress);
            None
        })
    }

    pub fn connect_chapter_swipe_ended<F: Fn(&Self, i32, u32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("chapter-swipe-ended", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let target_delta = values[1].get::<i32>().unwrap();
            let duration_ms = values[2].get::<u32>().unwrap();
            f(&obj, target_delta, duration_ms);
            None
        })
    }

    pub fn connect_history_swipe_committed<F: Fn(&Self, i32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("history-swipe-committed", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let step = values[1].get::<i32>().unwrap();
            f(&obj, step);
            None
        })
    }

    pub fn connect_chapter_swipe_committed<F: Fn(&Self, i32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("chapter-swipe-committed", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let step = values[1].get::<i32>().unwrap();
            f(&obj, step);
            None
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_swipe_axis_lock_vertical_vs_horizontal() {
        let mut st = ChapterSwipeState::default();
        st.set_bounds(true, true);

        // Small jitter (<4px) stays undecided
        st.begin_gesture(false);
        assert_eq!(st.handle_delta(1.5, 1.0, true, 800.0, 10_000), None);
        assert_eq!(st.axis, SwipeAxisLock::Undecided);

        // Vertical dominant movement locks Vertical and yields None
        assert_eq!(st.handle_delta(0.5, 5.0, true, 800.0, 20_000), None);
        assert_eq!(st.axis, SwipeAxisLock::Vertical);
        assert_eq!(st.handle_delta(40.0, 0.0, true, 800.0, 30_000), None);
        assert_eq!(st.finish_gesture(800.0, 40_000), None);

        // Horizontal dominant movement locks Horizontal and tracks Surface pixels 1-to-1
        st.begin_gesture(false);
        let first = st.handle_delta(12.0, 2.0, true, 800.0, 50_000);
        assert_eq!(st.axis, SwipeAxisLock::Horizontal);
        assert_eq!(first, Some(12.0));
        let second = st.handle_delta(88.0, 1.0, true, 800.0, 60_000);
        assert_eq!(second, Some(100.0));
    }

    #[test]
    fn test_swipe_wheel_unit_scaling() {
        let mut st = ChapterSwipeState::default();
        st.set_bounds(true, true);
        st.begin_gesture(true);
        // Wheel unit scales delta by 48.0
        let first = st.handle_delta(1.0, 0.0, false, 800.0, 10_000);
        assert_eq!(st.axis, SwipeAxisLock::Horizontal);
        assert_eq!(first, Some(48.0));
    }

    #[test]
    fn test_swipe_cross_zero_mid_gesture() {
        let mut st = ChapterSwipeState::default();
        st.set_bounds(true, true);
        st.begin_gesture(false);
        assert_eq!(st.handle_delta(120.0, 0.0, true, 800.0, 10_000), Some(120.0));
        // Reverse past zero into previous-chapter (negative) direction
        assert_eq!(st.handle_delta(-160.0, 0.0, true, 800.0, 25_000), Some(-40.0));
        // Reverse back past zero into next-chapter (positive) direction
        assert_eq!(st.handle_delta(90.0, 0.0, true, 800.0, 40_000), Some(50.0));
    }

    #[test]
    fn test_swipe_boundary_rubber_band_and_cancel() {
        // Genesis 1: has_prev = false -> negative swipes rubber-band and always cancel
        let mut st = ChapterSwipeState::default();
        st.set_bounds(false, true);
        st.begin_gesture(false);
        let vis = st
            .handle_delta(-120.0, 0.0, true, 800.0, 10_000)
            .expect("horizontal swipe should return visual offset");
        assert!(vis < 0.0 && vis > -56.0, "expected rubber-band offset, got {}", vis);
        let dec = st.finish_gesture(800.0, 20_000).expect("horizontal finish");
        assert_eq!(dec.target_delta, 0);

        // Revelation 22: has_next = false -> positive swipes rubber-band and always cancel
        st.finish_settling();
        st.set_bounds(true, false);
        st.begin_gesture(false);
        let vis_next = st
            .handle_delta(150.0, 0.0, true, 800.0, 30_000)
            .expect("horizontal swipe should return visual offset");
        assert!(
            vis_next > 0.0 && vis_next < 56.0,
            "expected rubber-band offset, got {}",
            vis_next
        );
        let dec_next = st.finish_gesture(800.0, 40_000).expect("horizontal finish");
        assert_eq!(dec_next.target_delta, 0);
    }

    #[test]
    fn test_swipe_velocity_and_threshold_decisions() {
        let mut st = ChapterSwipeState::default();
        st.set_bounds(true, true);

        // 1. Paused finger (>65ms after last sample) zeroes velocity; 150px (<220px threshold) cancels
        st.begin_gesture(false);
        st.handle_delta(150.0, 0.0, true, 800.0, 10_000);
        assert_eq!(st.compute_velocity(90_000), 0.0);
        let dec_cancel = st.finish_gesture(800.0, 90_000).unwrap();
        assert_eq!(dec_cancel.target_delta, 0);
        st.finish_settling();

        // 2. Slow drag above threshold (260px >= 220px) commits even with 0 velocity
        st.begin_gesture(false);
        st.handle_delta(260.0, 0.0, true, 800.0, 100_000);
        let dec_slow_commit = st.finish_gesture(800.0, 200_000).unwrap();
        assert_eq!(dec_slow_commit.target_delta, 1);
        st.finish_settling();

        // 3. Brisk flick (90px over 20ms => ~4500->4000 px/s) commits via velocity projection
        st.begin_gesture(false);
        st.handle_delta(30.0, 0.0, true, 800.0, 300_000);
        st.handle_delta(30.0, 0.0, true, 800.0, 310_000);
        st.handle_delta(30.0, 0.0, true, 800.0, 320_000);
        let dec_flick = st.finish_gesture(800.0, 330_000).unwrap();
        assert_eq!(dec_flick.target_delta, 1);
        assert!((140..=320).contains(&dec_flick.duration_ms));
        st.finish_settling();

        // 4. Negative brisk flick commits to previous chapter (-1)
        st.begin_gesture(false);
        st.handle_delta(-40.0, 0.0, true, 800.0, 400_000);
        st.handle_delta(-50.0, 0.0, true, 800.0, 416_000);
        let dec_prev = st.finish_gesture(800.0, 425_000).unwrap();
        assert_eq!(dec_prev.target_delta, -1);
        st.finish_settling();

        // 5. Flicking back toward zero cancels even when past distance threshold
        st.begin_gesture(false);
        st.handle_delta(300.0, 0.0, true, 800.0, 500_000);
        // Drain old positive sample outside 110ms window and flick back
        st.handle_delta(-50.0, 0.0, true, 800.0, 620_000);
        st.handle_delta(-20.0, 0.0, true, 800.0, 636_000);
        // Raw offset is still 230px (>220px), but negative velocity (-4000 px/s) cancels
        let dec_abort = st.finish_gesture(800.0, 645_000).unwrap();
        assert_eq!(dec_abort.target_delta, 0);
    }

    #[test]
    fn test_reader_template_overscroll_buttons_and_sheet_stack() {
        let html = include_str!("../../data/resources/reader/template.html");

        // Requirement 1: Overscroll reveals buttons, does NOT auto-step inside onWheel
        assert!(html.contains("<button type=\"button\" id=\"overscroll-top-btn\""));
        assert!(html.contains("<button type=\"button\" id=\"overscroll-bottom-btn\""));
        assert!(!html.contains("overscroll-top-hint"));
        assert!(!html.contains("overscroll-bottom-hint"));

        let on_wheel_start = html.find("function onWheel(e)").expect("onWheel function");
        let on_wheel_end = html[on_wheel_start..]
            .find("topBtn.addEventListener")
            .expect("onWheel end");
        let on_wheel_body = &html[on_wheel_start..on_wheel_start + on_wheel_end];
        assert!(
            !on_wheel_body.contains("triggerChapterStep("),
            "onWheel must reveal buttons instead of triggering chapter step"
        );

        // Requirement 2: Sheet-of-paper stack structure & JS API
        assert!(html.contains("id=\"sheet-prev\""));
        assert!(html.contains("id=\"sheet-scrim\""));
        assert!(html.contains("id=\"sheet-current\""));
        assert!(html.contains("id=\"sheet-next\""));
        assert!(html.contains("function updateChapterSwipe("));
        assert!(html.contains("function endChapterSwipe("));
        assert!(html.contains("function setAdjacentChapters("));

        // Stray CSS corruption removed
        assert!(!html.contains("If 0 or 1 sidebar is open"));
    }

    #[test]
    fn test_is_touchpad_scroll_gesture_wayland_and_x11() {
        // Wayland touchpad: scroll-begin sets in_gesture=true, wl_pointer device reports Mouse
        assert!(is_touchpad_scroll_gesture(
            true,
            gdk::ScrollUnit::Surface,
            gdk::ScrollDirection::Smooth,
            Some(gdk::InputSource::Mouse),
        ));

        // Wayland Surface unit without scroll-begin still counts as touchpad continuous scroll
        assert!(is_touchpad_scroll_gesture(
            false,
            gdk::ScrollUnit::Surface,
            gdk::ScrollDirection::Smooth,
            Some(gdk::InputSource::Mouse),
        ));

        // X11 touchpad fallback: Wheel unit + Smooth + InputSource::Touchpad
        assert!(is_touchpad_scroll_gesture(
            false,
            gdk::ScrollUnit::Wheel,
            gdk::ScrollDirection::Smooth,
            Some(gdk::InputSource::Touchpad),
        ));

        // Discrete mouse wheel: Wheel unit + Down + Mouse -> false
        assert!(!is_touchpad_scroll_gesture(
            false,
            gdk::ScrollUnit::Wheel,
            gdk::ScrollDirection::Down,
            Some(gdk::InputSource::Mouse),
        ));

        // High-res smooth mouse wheel: Wheel unit + Smooth + Mouse -> false
        assert!(!is_touchpad_scroll_gesture(
            false,
            gdk::ScrollUnit::Wheel,
            gdk::ScrollDirection::Smooth,
            Some(gdk::InputSource::Mouse),
        ));
    }

    #[test]
    fn test_reader_template_desktop_accent_hooks() {
        let html = include_str!("../../data/resources/reader/template.html");

        assert!(html.contains("function setDesktopAccent(palette)"));
        assert!(html.contains("function applyDesktopAccent()"));
        assert!(html.contains("var(--overscroll-btn-fg, #ffffff)"));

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
    fn test_reader_template_reduced_motion_swipe_arrows() {
        let html = include_str!("../../data/resources/reader/template.html");

        assert!(html.contains("id=\"swipe-indicator-prev\""));
        assert!(html.contains("id=\"swipe-indicator-next\""));
        assert!(html.contains("function setReducedMotion(enabled)"));
        assert!(html.contains("function playReducedPassageFade()"));
        assert!(html.contains("function promoteSwipeTarget("));
        assert!(html.contains("function finishSwipeNavigation("));
        assert!(html.contains(".swipe-arrow-indicator.ready"));
        assert!(html.contains(".swipe-arrow-indicator.disabled"));

        // Reduced-motion fade animates opacity only (no translate/slide).
        let fade_start = html
            .find("function playReducedPassageFade()")
            .expect("playReducedPassageFade");
        let fade_end = html[fade_start..]
            .find("function animateHistoryStep(")
            .expect("end of playReducedPassageFade");
        let fade_body = &html[fade_start..fade_start + fade_end];
        assert!(fade_body.contains("opacity: 0.35"));
        assert!(
            !fade_body.contains("translateY") && !fade_body.contains("translateX"),
            "reduced-motion fade must not translate the passage"
        );
    }

    #[test]
    fn test_reader_template_chapter_step_sheet_animation() {
        let html = include_str!("../../data/resources/reader/template.html");

        assert!(html.contains("var chapterStepOverride = false;"));
        assert!(html.contains("function animateChapterStep("));
        let targets_start = html
            .find("function swipeTargetsAreHistory()")
            .expect("swipeTargetsAreHistory");
        let targets_end = html[targets_start..]
            .find("function swipePrevTarget()")
            .expect("swipeTargetsAreHistory end");
        assert!(
            html[targets_start..targets_start + targets_end].contains("if (chapterStepOverride) return false;"),
            "chapterStepOverride must force chapter targets even in history swipe mode"
        );
    }
}
