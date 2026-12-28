use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use crate::backend::module::ModuleType;
use crate::backend::verse_of_the_day::{
    resolve_verse_text, select_verse_for_date, sf_symbol_to_gnome_icon, ResolvedVotd, SimpleDate,
    VotdSelection,
};
use crate::backend::SwordManager;
use crate::i18n::{tr, tr_fmt};
use crate::ui::ReaderColorScheme;

mod footer_layout_imp {
    use super::*;

    const COL_GAP: i32 = 12;
    const ROW_GAP: i32 = 10;

    #[derive(Debug, Default)]
    pub struct SpathaVotdFooterLayout;

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaVotdFooterLayout {
        const NAME: &'static str = "SpathaVotdFooterLayout";
        type Type = super::SpathaVotdFooterLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for SpathaVotdFooterLayout {}

    fn children(footer: &gtk::Widget) -> Option<(gtk::Widget, gtk::Widget)> {
        Some((footer.first_child()?, footer.last_child()?))
    }

    fn natural(widget: &gtk::Widget, orientation: gtk::Orientation) -> i32 {
        widget.measure(orientation, -1).1
    }

    fn fits_one_row(check: &gtk::Widget, buttons: &gtk::Widget, width: i32) -> bool {
        let horizontal = gtk::Orientation::Horizontal;
        width >= natural(check, horizontal) + COL_GAP + natural(buttons, horizontal)
    }

    impl LayoutManagerImpl for SpathaVotdFooterLayout {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            footer: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some((check, buttons)) = children(footer) else {
                return (0, 0, -1, -1);
            };
            let (check_min, check_nat, _, _) = check.measure(orientation, -1);
            let (btn_min, btn_nat, _, _) = buttons.measure(orientation, -1);
            let (min, nat) = if orientation == gtk::Orientation::Horizontal {
                (check_min.max(btn_min), check_nat + COL_GAP + btn_nat)
            } else if fits_one_row(&check, &buttons, for_size) {
                (check_min.max(btn_min), check_nat.max(btn_nat))
            } else {
                (
                    check_min + ROW_GAP + btn_min,
                    check_nat + ROW_GAP + btn_nat,
                )
            };
            (min, nat, -1, -1)
        }

        fn allocate(&self, footer: &gtk::Widget, width: i32, height: i32, _baseline: i32) {
            let Some((check, buttons)) = children(footer) else {
                return;
            };
            let check_w = natural(&check, gtk::Orientation::Horizontal).min(width);
            let btn_w = natural(&buttons, gtk::Orientation::Horizontal).min(width);
            let (check_h, btn_h) = if fits_one_row(&check, &buttons, width) {
                (height, height)
            } else {
                let btn_h = natural(&buttons, gtk::Orientation::Vertical);
                (height - ROW_GAP - btn_h, btn_h)
            };
            let (check_x, btn_x) = if footer.direction() == gtk::TextDirection::Rtl {
                (width - check_w, 0)
            } else {
                (0, width - btn_w)
            };
            check.size_allocate(&gdk::Rectangle::new(check_x, 0, check_w, check_h), -1);
            buttons.size_allocate(
                &gdk::Rectangle::new(btn_x, height - btn_h, btn_w, btn_h),
                -1,
            );
        }
    }
}

glib::wrapper! {
    /// Puts the footer's checkbox and buttons on one row, or on two when they don't fit, so
    /// the dialog can be as narrow as the main window.
    pub struct SpathaVotdFooterLayout(ObjectSubclass<footer_layout_imp::SpathaVotdFooterLayout>)
        @extends gtk::LayoutManager;
}

mod imp {
    use super::*;
    use once_cell::sync::Lazy;

    #[derive(Debug)]
    pub struct SpathaVerseOfTheDayDialog {
        pub date_label: gtk::Label,
        pub title_label: gtk::Label,
        pub badge_pill: gtk::Box,
        pub badge_icon: gtk::Image,
        pub badge_label: gtk::Label,
        pub translation_button: gtk::MenuButton,
        pub translation_btn_label: gtk::Label,
        pub scripture_card: gtk::Box,
        pub passage_scroller: gtk::ScrolledWindow,
        pub passage_label: gtk::Label,
        pub empty_state_box: gtk::Box,
        pub reference_label: gtk::Label,
        pub translation_tag: gtk::Label,
        pub copy_button: gtk::Button,
        pub copy_icon: gtk::Image,
        pub copy_label: gtk::Label,
        pub fallback_banner: gtk::Box,
        pub fallback_label: gtk::Label,
        pub dont_show_check: gtk::CheckButton,
        pub close_button: gtk::Button,
        pub open_button: gtk::Button,

        pub sword_mgr: RefCell<Option<Rc<RefCell<SwordManager>>>>,
        pub settings: gio::Settings,
        pub selection: RefCell<Option<VotdSelection>>,
        pub resolved: RefCell<Option<ResolvedVotd>>,
        pub requested_translation: RefCell<String>,
        pub secondary_translation: RefCell<Option<String>>,
        pub color_scheme: RefCell<ReaderColorScheme>,
        pub font_family: RefCell<String>,
        pub select_translation_action: RefCell<Option<gio::SimpleAction>>,
        pub copy_reset_source: RefCell<Option<glib::SourceId>>,
    }

    impl Default for SpathaVerseOfTheDayDialog {
        fn default() -> Self {
            Self {
                date_label: gtk::Label::new(None),
                title_label: gtk::Label::new(Some(&tr("Verse of the Day"))),
                badge_pill: gtk::Box::new(gtk::Orientation::Horizontal, 5),
                badge_icon: gtk::Image::new(),
                badge_label: gtk::Label::new(None),
                translation_button: gtk::MenuButton::new(),
                translation_btn_label: gtk::Label::new(Some("KJV")),
                scripture_card: gtk::Box::new(gtk::Orientation::Vertical, 0),
                passage_scroller: gtk::ScrolledWindow::new(),
                passage_label: gtk::Label::new(None),
                empty_state_box: gtk::Box::new(gtk::Orientation::Vertical, 8),
                reference_label: gtk::Label::new(None),
                translation_tag: gtk::Label::new(None),
                copy_button: gtk::Button::new(),
                copy_icon: gtk::Image::from_icon_name("edit-copy-symbolic"),
                copy_label: gtk::Label::new(Some(&tr("Copy"))),
                fallback_banner: gtk::Box::new(gtk::Orientation::Horizontal, 7),
                fallback_label: gtk::Label::new(None),
                dont_show_check: gtk::CheckButton::with_label(&tr("Don't show on startup")),
                close_button: gtk::Button::with_label(&tr("Close")),
                open_button: gtk::Button::new(),
                sword_mgr: RefCell::new(None),
                settings: gio::Settings::new(crate::config::BASE_ID),
                selection: RefCell::new(None),
                resolved: RefCell::new(None),
                requested_translation: RefCell::new("KJV".to_string()),
                secondary_translation: RefCell::new(None),
                color_scheme: RefCell::new(ReaderColorScheme::System),
                font_family: RefCell::new("system".to_string()),
                select_translation_action: RefCell::new(None),
                copy_reset_source: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaVerseOfTheDayDialog {
        const NAME: &'static str = "SpathaVerseOfTheDayDialog";
        type Type = super::SpathaVerseOfTheDayDialog;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for SpathaVerseOfTheDayDialog {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![glib::subclass::Signal::builder("open-in-reader")
                    .param_types([
                        String::static_type(),
                        u32::static_type(),
                        u32::static_type(),
                        String::static_type(),
                    ])
                    .build()]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_title(&tr("Verse of the Day"));
            obj.set_content_width(560);
            obj.set_follows_content_size(true);
            obj.set_can_close(true);
            obj.add_css_class("votd-dialog");
            crate::ui::add_close_shortcut(&*obj);

            obj.build_ui();
            obj.setup_actions_and_signals();
            obj.sync_theme_classes();
        }

        fn dispose(&self) {
            if let Some(source_id) = self.copy_reset_source.borrow_mut().take() {
                source_id.remove();
            }
        }
    }

    impl WidgetImpl for SpathaVerseOfTheDayDialog {}

    impl AdwDialogImpl for SpathaVerseOfTheDayDialog {
        fn closed(&self) {
            if let Some(source_id) = self.copy_reset_source.borrow_mut().take() {
                source_id.remove();
            }
        }
    }
}

glib::wrapper! {
    pub struct SpathaVerseOfTheDayDialog(ObjectSubclass<imp::SpathaVerseOfTheDayDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl SpathaVerseOfTheDayDialog {
    pub fn new(
        sword_mgr: Rc<RefCell<SwordManager>>,
        active_translation: &str,
        secondary_translation: Option<&str>,
        color_scheme: ReaderColorScheme,
        font_family: &str,
    ) -> Self {
        Self::new_for_date(
            sword_mgr,
            SimpleDate::today_local(),
            active_translation,
            secondary_translation,
            color_scheme,
            font_family,
        )
    }

    pub fn new_for_date(
        sword_mgr: Rc<RefCell<SwordManager>>,
        date: SimpleDate,
        active_translation: &str,
        secondary_translation: Option<&str>,
        color_scheme: ReaderColorScheme,
        font_family: &str,
    ) -> Self {
        let dialog: Self = glib::Object::builder().build();
        {
            let imp = dialog.imp();
            *imp.sword_mgr.borrow_mut() = Some(sword_mgr);
            *imp.requested_translation.borrow_mut() = active_translation.to_string();
            *imp.secondary_translation.borrow_mut() = secondary_translation.map(|s| s.to_string());
        }
        dialog.set_color_scheme(color_scheme);
        dialog.set_font_family(font_family);
        dialog.load_for_date(date, active_translation);
        dialog
    }

    fn build_ui(&self) {
        let imp = self.imp();

        let root_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .build();

        // 1. Header bar
        let header_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .margin_top(20)
            .margin_bottom(16)
            .margin_start(24)
            .margin_end(24)
            .build();

        let header_left = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .hexpand(true)
            .build();

        imp.date_label.set_xalign(0.0);
        imp.date_label.set_wrap(true);
        imp.date_label.add_css_class("votd-date");
        header_left.append(&imp.date_label);

        let title_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();

        imp.title_label.set_xalign(0.0);
        imp.title_label.set_wrap(true);
        imp.title_label.add_css_class("votd-title");
        title_row.append(&imp.title_label);

        imp.badge_pill.set_valign(gtk::Align::Center);
        imp.badge_icon.set_pixel_size(12);
        imp.badge_label.set_ellipsize(pango::EllipsizeMode::End);
        imp.badge_pill.append(&imp.badge_icon);
        imp.badge_pill.append(&imp.badge_label);
        title_row.append(&imp.badge_pill);

        header_left.append(&title_row);
        header_bar.append(&header_left);

        // Translation MenuButton (installed Bibles only)
        imp.translation_button.set_valign(gtk::Align::Start);
        imp.translation_button.set_always_show_arrow(true);
        imp.translation_button
            .set_tooltip_text(Some(&tr("Select Bible Translation")));
        imp.translation_button.add_css_class("votd-translation-btn");

        let trans_btn_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .build();
        let trans_icon = gtk::Image::from_icon_name("accessories-dictionary-symbolic");
        trans_btn_box.append(&trans_icon);
        trans_btn_box.append(&imp.translation_btn_label);
        imp.translation_button.set_child(Some(&trans_btn_box));
        header_bar.append(&imp.translation_button);

        root_box.append(&header_bar);

        // 2. Editorial Scripture Card
        imp.scripture_card.set_margin_start(24);
        imp.scripture_card.set_margin_end(24);
        imp.scripture_card.add_css_class("votd-card");

        // Ornament row: opening quote mark + subtle hairline rule
        let ornament_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();

        let quote_mark = gtk::Label::new(Some("“"));
        quote_mark.set_valign(gtk::Align::Start);
        quote_mark.add_css_class("votd-quote-mark");
        ornament_row.append(&quote_mark);

        let ornament_rule = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        ornament_rule.add_css_class("votd-ornament-rule");
        ornament_row.append(&ornament_rule);

        imp.scripture_card.append(&ornament_row);

        // Passage scrolled area (dynamic height up to 280px)
        imp.passage_scroller
            .set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.passage_scroller
            .set_vscrollbar_policy(gtk::PolicyType::Automatic);
        imp.passage_scroller.set_propagate_natural_height(true);
        imp.passage_scroller.set_max_content_height(280);
        // Pulls the scroller over the label's built-in line-height leading so the
        // gap above and below the verse stays compact.
        imp.passage_scroller.add_css_class("votd-passage-scroller");

        imp.passage_label.set_wrap(true);
        imp.passage_label.set_wrap_mode(pango::WrapMode::WordChar);
        imp.passage_label.set_use_markup(true);
        imp.passage_label.set_xalign(0.0);
        imp.passage_label.add_css_class("votd-passage");
        imp.passage_scroller.set_child(Some(&imp.passage_label));
        imp.scripture_card.append(&imp.passage_scroller);

        // Empty state fallback (visible only if no installed translation has the verse)
        imp.empty_state_box.set_halign(gtk::Align::Center);
        imp.empty_state_box.set_valign(gtk::Align::Center);
        imp.empty_state_box.set_margin_top(16);
        imp.empty_state_box.set_margin_bottom(16);
        imp.empty_state_box.set_visible(false);

        let empty_icon = gtk::Image::builder()
            .icon_name("accessories-dictionary-symbolic")
            .pixel_size(28)
            .build();
        empty_icon.add_css_class("dim-label");
        let empty_label = gtk::Label::builder()
            .label(tr(
                "Verse text is unavailable in the currently installed translations.",
            ))
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        empty_label.add_css_class("dim-label");
        imp.empty_state_box.append(&empty_icon);
        imp.empty_state_box.append(&empty_label);
        imp.scripture_card.append(&imp.empty_state_box);

        // Reference row
        let reference_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(4)
            .valign(gtk::Align::Center)
            .build();

        let ref_left = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(7)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();

        let emdash = gtk::Label::new(Some("—"));
        emdash.add_css_class("votd-emdash");
        ref_left.append(&emdash);

        imp.reference_label.set_wrap(true);
        imp.reference_label.set_xalign(0.0);
        imp.reference_label.add_css_class("votd-reference");
        ref_left.append(&imp.reference_label);

        imp.translation_tag.add_css_class("votd-translation-tag");
        ref_left.append(&imp.translation_tag);

        reference_row.append(&ref_left);

        // Copy button
        imp.copy_button.add_css_class("votd-copy-btn");
        imp.copy_button.add_css_class("flat");
        imp.copy_button.set_tooltip_text(Some(&tr("Copy Verse")));
        let copy_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        copy_box.append(&imp.copy_icon);
        copy_box.append(&imp.copy_label);
        imp.copy_button.set_child(Some(&copy_box));
        reference_row.append(&imp.copy_button);

        imp.scripture_card.append(&reference_row);
        root_box.append(&imp.scripture_card);

        // 3. Optional Fallback Info Banner
        imp.fallback_banner.set_margin_top(12);
        imp.fallback_banner.set_margin_start(24);
        imp.fallback_banner.set_margin_end(24);
        imp.fallback_banner.add_css_class("votd-fallback-banner");
        imp.fallback_banner.set_visible(false);

        let info_icon = gtk::Image::builder()
            .icon_name("dialog-information-symbolic")
            .pixel_size(14)
            .valign(gtk::Align::Center)
            .build();
        imp.fallback_label.set_wrap(true);
        imp.fallback_label.set_xalign(0.0);
        imp.fallback_label.set_hexpand(true);
        imp.fallback_banner.append(&info_icon);
        imp.fallback_banner.append(&imp.fallback_label);
        root_box.append(&imp.fallback_banner);

        // 4. Separator
        let separator = gtk::Separator::builder()
            .orientation(gtk::Orientation::Horizontal)
            .margin_top(18)
            .build();
        root_box.append(&separator);

        // 5. Footer bar
        let footer_bar = gtk::Box::builder()
            .margin_top(14)
            .margin_bottom(14)
            .margin_start(24)
            .margin_end(24)
            .build();

        footer_bar.set_layout_manager(Some(glib::Object::new::<SpathaVotdFooterLayout>()));

        imp.dont_show_check.add_css_class("votd-startup-check");
        footer_bar.append(&imp.dont_show_check);

        // Close and Open share a row that drops below the checkbox when they don't fit beside it
        let footer_buttons = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .build();
        footer_buttons.append(&imp.close_button);

        imp.open_button.add_css_class("suggested-action");
        let open_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let open_icon = gtk::Image::from_icon_name("go-jump-symbolic");
        let open_label = gtk::Label::new(Some(&tr("Open in Reader")));
        open_box.append(&open_icon);
        open_box.append(&open_label);
        imp.open_button.set_child(Some(&open_box));
        footer_buttons.append(&imp.open_button);
        footer_bar.append(&footer_buttons);

        root_box.append(&footer_bar);

        self.set_child(Some(&root_box));
        self.set_default_widget(Some(&imp.open_button));
    }

    fn setup_actions_and_signals(&self) {
        let imp = self.imp();

        // Inverse live GSettings binding: active = !show-verse-of-the-day-on-startup
        imp.settings
            .bind(
                "show-verse-of-the-day-on-startup",
                &imp.dont_show_check,
                "active",
            )
            .flags(gio::SettingsBindFlags::DEFAULT | gio::SettingsBindFlags::INVERT_BOOLEAN)
            .build();

        // Action group for installed-only translation PopoverMenu
        let action_group = gio::SimpleActionGroup::new();
        let dialog_weak = self.downgrade();
        let select_action = gio::SimpleAction::new_stateful(
            "select-translation",
            Some(&String::static_variant_type()),
            &"KJV".to_variant(),
        );
        select_action.connect_change_state(move |action, target| {
            if let Some(variant) = target {
                if let Some(module_name) = variant.get::<String>() {
                    action.set_state(variant);
                    if let Some(dialog) = dialog_weak.upgrade() {
                        dialog.select_translation(&module_name);
                    }
                }
            }
        });
        action_group.add_action(&select_action);
        self.insert_action_group("votd", Some(&action_group));
        *imp.select_translation_action.borrow_mut() = Some(select_action);

        // Copy button
        let dialog_copy = self.downgrade();
        imp.copy_button.connect_clicked(move |_| {
            if let Some(dialog) = dialog_copy.upgrade() {
                dialog.copy_verse_to_clipboard();
            }
        });

        // Close button
        let dialog_close = self.downgrade();
        imp.close_button.connect_clicked(move |_| {
            if let Some(dialog) = dialog_close.upgrade() {
                dialog.close();
            }
        });

        // Open in Reader button
        let dialog_open = self.downgrade();
        imp.open_button.connect_clicked(move |_| {
            if let Some(dialog) = dialog_open.upgrade() {
                dialog.trigger_open_in_reader();
            }
        });

        // Style manager dark mode tracking
        let dialog_dark = self.downgrade();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(dialog) = dialog_dark.upgrade() {
                dialog.sync_theme_classes();
            }
        });

        // Keyboard shortcuts: Return/KP_Enter -> Open in Reader, Escape -> Close
        // (without stealing keys from an open translation popover)
        let key_controller = gtk::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let dialog_key = self.downgrade();
        key_controller.connect_key_pressed(move |_, keyval, _keycode, state| {
            let Some(dialog) = dialog_key.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if dialog.is_translation_popover_visible() {
                return glib::Propagation::Proceed;
            }
            let blocked_mods = gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::SHIFT_MASK;
            if state.intersects(blocked_mods) {
                return glib::Propagation::Proceed;
            }
            match keyval {
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    dialog.trigger_open_in_reader();
                    glib::Propagation::Stop
                }
                gdk::Key::Escape => {
                    dialog.close();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.add_controller(key_controller);
    }

    pub fn is_translation_popover_visible(&self) -> bool {
        self.imp()
            .translation_button
            .popover()
            .map_or(false, |p| p.is_visible())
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

        // Re-apply passage markup if resolved so holiday superscript tint matches light/dark mode
        self.update_passage_markup();
    }

    fn is_dark_active(&self) -> bool {
        match *self.imp().color_scheme.borrow() {
            ReaderColorScheme::Light => false,
            ReaderColorScheme::Dark | ReaderColorScheme::Amoled => true,
            ReaderColorScheme::System => adw::StyleManager::default().is_dark(),
        }
    }

    fn update_passage_markup(&self) {
        let imp = self.imp();
        let is_holiday = imp
            .selection
            .borrow()
            .as_ref()
            .map_or(false, |s| s.holiday.is_some());
        if let Some(ref res) = *imp.resolved.borrow() {
            let verse_color = if is_holiday {
                if self.is_dark_active() {
                    Some("#e6b85c")
                } else {
                    Some("#ad731f")
                }
            } else {
                None
            };
            imp.passage_label
                .set_markup(&res.pango_markup_with_verse_color(verse_color));
        }
    }

    pub fn set_font_family(&self, family: &str) {
        let imp = self.imp();
        *imp.font_family.borrow_mut() = family.to_string();

        for cls in [
            "font-sans",
            "font-atkinson",
            "font-dyslexic",
            "font-classic-serif",
        ] {
            imp.passage_label.remove_css_class(cls);
        }

        match family {
            "sans" => imp.passage_label.add_css_class("font-sans"),
            "atkinson_hyperlegible" | "atkinson-hyperlegible" => {
                imp.passage_label.add_css_class("font-atkinson");
            }
            "dyslexic" => imp.passage_label.add_css_class("font-dyslexic"),
            "classic-serif" => imp.passage_label.add_css_class("font-classic-serif"),
            _ => {}
        }
    }

    /// Loads or reloads the Verse of the Day for `date` using `preferred_translation`.
    pub fn load_for_date(&self, date: SimpleDate, preferred_translation: &str) {
        let imp = self.imp();
        let selection = select_verse_for_date(date);
        *imp.requested_translation.borrow_mut() = preferred_translation.to_string();
        *imp.selection.borrow_mut() = Some(selection.clone());

        // Date header
        imp.date_label.set_label(&selection.date.format_header());

        // Holiday vs topic badge
        imp.badge_pill.remove_css_class("votd-holiday-badge");
        imp.badge_pill.remove_css_class("votd-topic-badge");
        if let Some(ref holiday) = selection.holiday {
            self.add_css_class("votd-is-holiday");
            imp.badge_pill.add_css_class("votd-holiday-badge");
            imp.badge_pill.set_tooltip_text(Some(&tr(&holiday.description)));
            imp.badge_icon
                .set_icon_name(Some(sf_symbol_to_gnome_icon(&holiday.symbol)));
            imp.badge_icon.set_visible(true);
            imp.badge_label.set_label(&tr(&holiday.name));
            imp.badge_pill.set_visible(true);
        } else {
            self.remove_css_class("votd-is-holiday");
            imp.badge_pill.set_tooltip_text(None);
            imp.badge_icon.set_visible(false);
            if let Some(topic) = selection.primary_topic() {
                imp.badge_pill.add_css_class("votd-topic-badge");
                imp.badge_label.set_label(&topic);
                imp.badge_pill.set_visible(true);
            } else {
                imp.badge_pill.set_visible(false);
            }
        }

        // Reference label
        imp.reference_label.set_label(&selection.display_reference());

        self.rebuild_translation_menu();
        self.resolve_and_render();
    }

    pub fn select_translation(&self, module_name: &str) {
        *self.imp().requested_translation.borrow_mut() = module_name.to_string();
        self.resolve_and_render();
    }

    fn rebuild_translation_menu(&self) {
        let imp = self.imp();
        let menu = gio::Menu::new();

        if let Some(ref mgr_rc) = *imp.sword_mgr.borrow() {
            let mgr = mgr_rc.borrow();
            let bibles = mgr.list_modules(Some(ModuleType::Bible));
            for bible in bibles {
                let label = if !bible.description.is_empty()
                    && !bible.description.eq_ignore_ascii_case("SWORD Module")
                {
                    let clean = crate::window::SpathaWindow::clean_bible_full_name(&bible.description);
                    if clean.is_empty() || clean.eq_ignore_ascii_case(&bible.name) {
                        bible.name.clone()
                    } else {
                        format!("{} — {}", bible.name, clean)
                    }
                } else {
                    bible.name.clone()
                };
                let item = gio::MenuItem::new(Some(&label), None);
                item.set_action_and_target_value(
                    Some("votd.select-translation"),
                    Some(&bible.name.to_variant()),
                );
                menu.append_item(&item);
            }
        }

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        imp.translation_button.set_popover(Some(&popover));
    }

    fn resolve_and_render(&self) {
        let imp = self.imp();
        let selection = match imp.selection.borrow().clone() {
            Some(sel) => sel,
            None => return,
        };
        let requested = imp.requested_translation.borrow().clone();
        let secondary = imp.secondary_translation.borrow().clone();

        let resolved = imp.sword_mgr.borrow().as_ref().and_then(|mgr_rc| {
            let mgr = mgr_rc.borrow();
            resolve_verse_text(&mgr, &selection, &requested, secondary.as_deref())
        });

        *imp.resolved.borrow_mut() = resolved.clone();

        if let Some(ref res) = resolved {
            imp.translation_btn_label.set_label(&res.translation);
            if let Some(ref action) = *imp.select_translation_action.borrow() {
                action.set_state(&res.translation.to_variant());
            }

            // Directionality for RTL vs LTR
            if res.is_rtl {
                imp.passage_label.set_direction(gtk::TextDirection::Rtl);
                imp.passage_label.set_xalign(1.0);
            } else {
                imp.passage_label.set_direction(gtk::TextDirection::Ltr);
                imp.passage_label.set_xalign(0.0);
            }

            self.update_passage_markup();
            imp.passage_scroller.set_visible(true);
            imp.empty_state_box.set_visible(false);

            imp.translation_tag.set_label(&res.translation);
            imp.translation_tag.set_visible(true);
            imp.copy_button.set_sensitive(true);
            imp.open_button.set_sensitive(true);

            if res.did_fallback {
                imp.fallback_label.set_label(&tr_fmt(
                    "{} is not available in {} — showing {} instead.",
                    &[
                        &crate::i18n::book_name(&selection.book_name),
                        &res.requested_translation,
                        &res.translation,
                    ],
                ));
                imp.fallback_banner.set_visible(true);
            } else {
                imp.fallback_banner.set_visible(false);
            }
        } else {
            imp.translation_btn_label.set_label(&requested);
            if let Some(ref action) = *imp.select_translation_action.borrow() {
                action.set_state(&requested.to_variant());
            }
            imp.passage_scroller.set_visible(false);
            imp.empty_state_box.set_visible(true);
            imp.translation_tag.set_visible(false);
            imp.copy_button.set_sensitive(false);
            imp.open_button.set_sensitive(true);
            imp.fallback_banner.set_visible(false);
        }

        // Re-measure dynamic height whenever text or banner changes
        imp.passage_scroller.queue_resize();
        self.queue_resize();
    }

    pub fn copy_verse_to_clipboard(&self) {
        let imp = self.imp();
        let (selection, resolved) = (imp.selection.borrow().clone(), imp.resolved.borrow().clone());
        let (Some(selection), Some(resolved)) = (selection, resolved) else {
            return;
        };

        let text = resolved.clipboard_text(&selection);
        self.clipboard().set_text(&text);

        if let Some(source_id) = imp.copy_reset_source.borrow_mut().take() {
            source_id.remove();
        }

        imp.copy_icon.set_icon_name(Some("object-select-symbolic"));
        imp.copy_label.set_label(&tr("Copied"));
        imp.copy_button.add_css_class("copied");

        let dialog_weak = self.downgrade();
        let source_id = glib::timeout_add_local_once(Duration::from_millis(1800), move || {
            if let Some(dialog) = dialog_weak.upgrade() {
                let imp = dialog.imp();
                imp.copy_reset_source.borrow_mut().take();
                imp.copy_icon.set_icon_name(Some("edit-copy-symbolic"));
                imp.copy_label.set_label(&tr("Copy"));
                imp.copy_button.remove_css_class("copied");
            }
        });
        *imp.copy_reset_source.borrow_mut() = Some(source_id);
    }

    pub fn trigger_open_in_reader(&self) {
        let imp = self.imp();
        let Some(selection) = imp.selection.borrow().clone() else {
            self.close();
            return;
        };
        let target_translation = imp
            .resolved
            .borrow()
            .as_ref()
            .map(|r| r.translation.clone())
            .unwrap_or_else(|| imp.requested_translation.borrow().clone());

        self.emit_by_name::<()>(
            "open-in-reader",
            &[
                &selection.book_name,
                &selection.chapter,
                &selection.start_verse,
                &target_translation,
            ],
        );
        self.close();
    }

    pub fn connect_open_in_reader<F: Fn(&Self, &str, u32, u32, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("open-in-reader", false, move |values| {
            let dialog = values[0].get::<Self>().unwrap();
            let book = values[1].get::<String>().unwrap();
            let chapter = values[2].get::<u32>().unwrap();
            let verse = values[3].get::<u32>().unwrap();
            let translation = values[4].get::<String>().unwrap();
            f(&dialog, &book, chapter, verse, &translation);
            None
        })
    }

    #[cfg(test)]
    pub fn current_selection(&self) -> Option<VotdSelection> {
        self.imp().selection.borrow().clone()
    }

    #[cfg(test)]
    pub fn current_resolved(&self) -> Option<ResolvedVotd> {
        self.imp().resolved.borrow().clone()
    }

    #[cfg(test)]
    pub fn fallback_banner_visible(&self) -> bool {
        self.imp().fallback_banner.is_visible()
    }

    #[cfg(test)]
    pub fn fallback_banner_text(&self) -> String {
        self.imp().fallback_label.label().to_string()
    }

    #[cfg(test)]
    pub fn dont_show_checkbox(&self) -> gtk::CheckButton {
        self.imp().dont_show_check.clone()
    }

    #[cfg(test)]
    pub fn translation_menu_model(&self) -> Option<gio::MenuModel> {
        self.imp()
            .translation_button
            .popover()
            .and_then(|p| p.downcast::<gtk::PopoverMenu>().ok())
            .and_then(|pm| pm.menu_model())
    }

    #[cfg(test)]
    pub fn badge_text(&self) -> String {
        self.imp().badge_label.label().to_string()
    }

    #[cfg(test)]
    pub fn reference_text(&self) -> String {
        self.imp().reference_label.label().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dialog_fits_narrow_window() {
        crate::ui::run_gtk_test(|| {
            let provider = gtk::CssProvider::new();
            provider.load_from_resource("/io/github/noremacam/Spatha/style.css");
            gtk::style_context_add_provider_for_display(
                &gdk::Display::default().expect("display"),
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            // (window width, footer expected to be stacked)
            for (width, stacked) in [(380, true), (800, false)] {
                let win = adw::Window::builder()
                    .default_width(width)
                    .default_height(600)
                    .content(&gtk::Box::new(gtk::Orientation::Vertical, 0))
                    .build();
                win.set_size_request(360, 300);
                win.present();
                let dialog = SpathaVerseOfTheDayDialog::new(
                    Rc::new(RefCell::new(SwordManager::new())),
                    "KJV",
                    None,
                    ReaderColorScheme::System,
                    "system",
                );
                dialog.present(Some(&win));
                let imp = dialog.imp();
                let buttons = imp.close_button.parent().unwrap();
                let content = dialog.child().unwrap();
                let ctx = glib::MainContext::default();
                let end = std::time::Instant::now() + Duration::from_secs(10);
                while std::time::Instant::now() < end && buttons.width() == 0 {
                    ctx.iteration(false);
                    std::thread::sleep(Duration::from_millis(2));
                }

                let check = imp.dont_show_check.compute_bounds(&content).unwrap();
                let btns = buttons.compute_bounds(&content).unwrap();
                assert_eq!(
                    btns.y() >= check.y() + check.height(),
                    stacked,
                    "window width {width}: check {check:?}, buttons {btns:?}"
                );
                assert!(btns.x() >= 24.0);
                assert!(btns.x() + btns.width() <= content.width() as f32 - 24.0 + 0.5);

                let (min_w, _, _, _) = content.measure(gtk::Orientation::Horizontal, -1);
                assert!(min_w <= 380, "content needs {min_w}px");
                assert!(content.width() <= win.width());
                win.destroy();
            }
        });
    }
}
