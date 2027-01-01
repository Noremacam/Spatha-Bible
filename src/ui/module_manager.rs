use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib, CompositeTemplate};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use tracing::{debug, info, warn};

use crate::backend::repository::{
    self, catalog_languages, is_language_divider, language_display_name, language_matches,
    RemoteModule, LANGUAGE_DIVIDER_LABEL, REPOSITORY_SOURCES,
};
use crate::backend::{ModuleInfo, ModuleType, SwordManager};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockDisplay {
    None,
    Locked,
    Unlocked,
}

mod imp {
    use super::*;

    #[derive(Debug, CompositeTemplate)]
    #[template(resource = "/io/github/noremacam/Spatha/ui/module_manager.ui")]
    pub struct SpathaModuleManager {
        #[template_child]
        pub toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub nav_view: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub hub_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub detail_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub hub_installed_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub hub_download_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub hub_sources_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub hub_preferences_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub header_bar: TemplateChild<adw::HeaderBar>,
        #[template_child]
        pub header_view_switcher: TemplateChild<adw::ViewSwitcher>,
        #[template_child]
        pub mod_stack: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub install_local_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub install_local_spinner: TemplateChild<gtk::Spinner>,
        #[template_child]
        pub install_local_chevron: TemplateChild<gtk::Image>,
        #[template_child]
        pub installed_bibles_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub installed_commentaries_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub catalog_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub network_btns_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub network_allow_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub network_decline_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub download_bibles_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub download_commentaries_btn: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub language_combo_row: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub remote_search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub remote_modules_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub remote_modules_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub sources_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub sources_network_btns_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub sources_network_allow_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub sources_network_decline_btn: TemplateChild<gtk::Button>,
        #[template_child]
        pub repositories_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub preferences_page: TemplateChild<adw::PreferencesPage>,

        pub sword_mgr: RefCell<Option<Rc<RefCell<SwordManager>>>>,
        pub available_modules: RefCell<Vec<RemoteModule>>,
        pub showing_commentaries: Cell<bool>,
        pub updating_language_combo: Cell<bool>,
        pub available_languages: RefCell<Vec<String>>,
        pub selected_bible_language: RefCell<Option<String>>,
        pub selected_commentary_language: RefCell<Option<String>>,
        pub selected_repository: RefCell<Option<String>>,
        pub catalog_rows: RefCell<Vec<(gtk::Widget, String)>>,
        pub catalog_downloaded: RefCell<bool>,
        pub catalog_fetching: RefCell<bool>,
        pub pending_repo_fetches: Cell<usize>,
        pub fetch_generation: Cell<u64>,
        pub installing_local: Cell<bool>,
        pub settings: gio::Settings,
        pub network_settings_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub catalog_cache_path: RefCell<std::path::PathBuf>,
        pub last_network_approved: Cell<bool>,
        pub is_narrow: Cell<bool>,
        pub show_hub_on_first_narrow: Cell<bool>,
    }

    impl Default for SpathaModuleManager {
        fn default() -> Self {
            Self {
                toast_overlay: Default::default(),
                nav_view: Default::default(),
                hub_page: Default::default(),
                detail_page: Default::default(),
                hub_installed_row: Default::default(),
                hub_download_row: Default::default(),
                hub_sources_row: Default::default(),
                hub_preferences_row: Default::default(),
                header_bar: Default::default(),
                header_view_switcher: Default::default(),
                mod_stack: Default::default(),
                install_local_row: Default::default(),
                install_local_spinner: Default::default(),
                install_local_chevron: Default::default(),
                installed_bibles_list: Default::default(),
                installed_commentaries_list: Default::default(),
                catalog_stack: Default::default(),
                network_btns_box: Default::default(),
                network_allow_btn: Default::default(),
                network_decline_btn: Default::default(),
                download_bibles_btn: Default::default(),
                download_commentaries_btn: Default::default(),
                language_combo_row: Default::default(),
                remote_search_entry: Default::default(),
                remote_modules_group: Default::default(),
                remote_modules_list: Default::default(),
                sources_stack: Default::default(),
                sources_network_btns_box: Default::default(),
                sources_network_allow_btn: Default::default(),
                sources_network_decline_btn: Default::default(),
                repositories_list: Default::default(),
                preferences_page: Default::default(),
                sword_mgr: Default::default(),
                available_modules: Default::default(),
                showing_commentaries: Default::default(),
                updating_language_combo: Default::default(),
                available_languages: Default::default(),
                selected_bible_language: Default::default(),
                selected_commentary_language: Default::default(),
                selected_repository: Default::default(),
                catalog_rows: Default::default(),
                catalog_downloaded: Default::default(),
                catalog_fetching: Default::default(),
                pending_repo_fetches: Default::default(),
                fetch_generation: Default::default(),
                installing_local: Default::default(),
                settings: gio::Settings::new(crate::config::BASE_ID),
                network_settings_handler: Default::default(),
                catalog_cache_path: RefCell::new(repository::catalog_cache_path()),
                last_network_approved: Cell::new(false),
                is_narrow: Cell::new(false),
                show_hub_on_first_narrow: Cell::new(true),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpathaModuleManager {
        const NAME: &'static str = "SpathaModuleManager";
        type Type = super::SpathaModuleManager;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for SpathaModuleManager {
        fn signals() -> &'static [glib::subclass::Signal] {
            use once_cell::sync::Lazy;
            static SIGNALS: Lazy<Vec<glib::subclass::Signal>> = Lazy::new(|| {
                vec![
                    glib::subclass::Signal::builder("module-installed")
                        .param_types([String::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("module-uninstalled")
                        .param_types([String::static_type()])
                        .build(),
                    glib::subclass::Signal::builder("narrow-changed")
                        .param_types([bool::static_type()])
                        .build(),
                ]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().add_css_class("module-manager-dialog");
            crate::ui::add_close_shortcut(&*self.obj());
            self.obj().localize_template(crate::i18n::active_language());
            self.obj().setup_navigation_hub();
            self.obj().setup_responsive_breakpoint();
            self.obj().setup_catalog_state();
            self.obj().setup_search();
            self.obj().setup_local_install();
        }
    }

    impl WidgetImpl for SpathaModuleManager {}
    impl AdwDialogImpl for SpathaModuleManager {}
}

glib::wrapper! {
    pub struct SpathaModuleManager(ObjectSubclass<imp::SpathaModuleManager>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for SpathaModuleManager {
    fn default() -> Self {
        Self::new(Rc::new(RefCell::new(SwordManager::new())))
    }
}

impl SpathaModuleManager {
    pub fn new(mgr: Rc<RefCell<SwordManager>>) -> Self {
        let dialog: Self = glib::Object::builder().build();
        *dialog.imp().sword_mgr.borrow_mut() = Some(mgr);
        dialog.refresh_installed_lists();
        dialog.populate_remote_catalog();
        dialog
    }

    pub fn preferences_page(&self) -> adw::PreferencesPage {
        self.imp().preferences_page.clone()
    }

    pub fn is_narrow(&self) -> bool {
        self.imp().is_narrow.get()
    }

    pub fn is_showing_hub(&self) -> bool {
        self.imp()
            .nav_view
            .visible_page()
            .and_then(|p| p.tag())
            .as_deref()
            == Some("hub")
    }

    pub fn connect_narrow_changed<F: Fn(&Self, bool) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("narrow-changed", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let narrow = values[1].get::<bool>().unwrap();
            f(&obj, narrow);
            None
        })
    }

    pub fn visible_tab_name(&self) -> Option<String> {
        self.imp()
            .mod_stack
            .visible_child_name()
            .map(|s| s.to_string())
    }

    pub fn active_download_type(&self) -> ModuleType {
        if self.imp().showing_commentaries.get() {
            ModuleType::Commentary
        } else {
            ModuleType::Bible
        }
    }

    pub fn set_download_category(&self, module_type: ModuleType) {
        let imp = self.imp();
        let target_commentaries = module_type == ModuleType::Commentary;
        let target_btn = if target_commentaries {
            &imp.download_commentaries_btn
        } else {
            &imp.download_bibles_btn
        };
        if !target_btn.is_active() {
            target_btn.set_active(true);
            return;
        }
        if imp.showing_commentaries.get() != target_commentaries {
            self.apply_download_category(module_type);
        }
    }

    pub fn show_tab(&self, tab_name: &str) {
        self.imp().show_hub_on_first_narrow.set(false);
        match tab_name {
            "commentaries_catalog" => {
                self.set_download_category(ModuleType::Commentary);
                self.imp().mod_stack.set_visible_child_name("catalog");
                self.ensure_remote_catalog_fetched();
            }
            "catalog" => {
                self.set_download_category(ModuleType::Bible);
                self.imp().mod_stack.set_visible_child_name("catalog");
                self.ensure_remote_catalog_fetched();
            }
            "sources" => {
                self.imp().mod_stack.set_visible_child_name("sources");
                self.ensure_remote_catalog_fetched();
            }
            other => {
                self.imp().mod_stack.set_visible_child_name(other);
            }
        }
        if self.imp().is_narrow.get() && self.is_showing_hub() {
            self.imp().nav_view.push(&self.imp().detail_page.get());
        }
    }

    pub fn connect_module_installed<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("module-installed", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let name = values[1].get::<String>().unwrap();
            f(&obj, &name);
            None
        })
    }

    pub fn connect_module_uninstalled<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("module-uninstalled", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let name = values[1].get::<String>().unwrap();
            f(&obj, &name);
            None
        })
    }

    /// Translates the dialog. Navigation pages that are not on the visible stack have no
    /// parent, so walking the dialog alone would miss them.
    fn localize_template(&self, lang: &str) {
        let imp = self.imp();
        crate::i18n::localize_widget_tree_for_lang(lang, self);
        crate::i18n::localize_widget_tree_for_lang(lang, &imp.hub_page.get());
        crate::i18n::localize_widget_tree_for_lang(lang, &imp.detail_page.get());
    }

    fn setup_navigation_hub(&self) {
        let imp = self.imp();
        // Default root is detail_page (wide mode shows no back button).
        imp.nav_view.replace(&[imp.detail_page.get()]);

        let wire_row = |row: &adw::ActionRow, tab: &'static str| {
            let dialog_weak = self.downgrade();
            row.connect_activated(move |_| {
                if let Some(dlg) = dialog_weak.upgrade() {
                    dlg.show_tab(tab);
                }
            });
        };

        wire_row(&imp.hub_installed_row, "installed");
        wire_row(&imp.hub_download_row, "catalog");
        wire_row(&imp.hub_sources_row, "sources");
        wire_row(&imp.hub_preferences_row, "preferences");
    }

    fn update_hub_subtitles(&self) {
        let imp = self.imp();

        if let Some(mgr_rc) = imp.sword_mgr.borrow().as_ref() {
            let mgr = mgr_rc.borrow();
            let bible_count = mgr.list_modules(Some(ModuleType::Bible)).len();
            let com_count = mgr.list_modules(Some(ModuleType::Commentary)).len();
            let bibles_label = if bible_count == 1 {
                crate::i18n::tr("1 Bible")
            } else {
                crate::i18n::tr_fmt("{} Bibles", &[&bible_count.to_string()])
            };
            let installed_sub = if com_count == 0 {
                bibles_label
            } else if com_count == 1 {
                format!("{bibles_label} · {}", crate::i18n::tr("1 Commentary"))
            } else {
                format!(
                    "{bibles_label} · {}",
                    crate::i18n::tr_fmt("{} Commentaries", &[&com_count.to_string()])
                )
            };
            imp.hub_installed_row.set_subtitle(&installed_sub);
        }

        if self.is_network_access_approved() {
            imp.hub_download_row
                .set_subtitle(&crate::i18n::tr("Browse online catalog"));
            let repo_sub = imp
                .selected_repository
                .borrow()
                .clone()
                .unwrap_or_else(|| crate::i18n::tr("All Repositories"));
            imp.hub_sources_row.set_subtitle(&repo_sub);
        } else {
            imp.hub_download_row
                .set_subtitle(&crate::i18n::tr("Safety warning required"));
            imp.hub_sources_row
                .set_subtitle(&crate::i18n::tr("Safety warning required"));
        }
    }

    pub fn apply_narrow_mode(&self, narrow: bool) {
        let imp = self.imp();
        let prev = imp.is_narrow.replace(narrow);

        if narrow {
            self.update_hub_subtitles();
            if !prev {
                if imp.show_hub_on_first_narrow.replace(false) {
                    imp.nav_view.replace(&[imp.hub_page.get()]);
                } else {
                    imp.nav_view
                        .replace(&[imp.hub_page.get(), imp.detail_page.get()]);
                }
            }
        } else {
            imp.show_hub_on_first_narrow.set(false);
            if prev {
                imp.nav_view.replace(&[imp.detail_page.get()]);
            }
        }

        if prev != narrow {
            self.emit_by_name::<()>("narrow-changed", &[&narrow]);
        }
    }

    fn setup_responsive_breakpoint(&self) {
        let imp = self.imp();
        let narrow_title = adw::WindowTitle::builder()
            .title(crate::i18n::tr("Module Manager"))
            .build();

        let update_narrow_title = {
            let narrow_title = narrow_title.clone();
            let detail_page = imp.detail_page.clone();
            move |stack: &adw::ViewStack| {
                let title = stack
                    .visible_child()
                    .and_then(|child| stack.page(&child).title())
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| crate::i18n::tr("Module Manager"));
                narrow_title.set_title(&title);
                detail_page.set_title(&title);
            }
        };
        update_narrow_title(&imp.mod_stack);

        imp.mod_stack.connect_visible_child_name_notify(move |stack| {
            update_narrow_title(stack);
        });

        let condition = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            620.0,
            adw::LengthUnit::Sp,
        );
        let breakpoint = adw::Breakpoint::new(condition);
        breakpoint.add_setter(&*imp.header_bar, "title-widget", Some(&narrow_title.to_value()));
        breakpoint.add_setter(
            &*imp.network_btns_box,
            "orientation",
            Some(&gtk::Orientation::Vertical.to_value()),
        );
        breakpoint.add_setter(&*imp.network_btns_box, "spacing", Some(&8i32.to_value()));
        breakpoint.add_setter(
            &*imp.sources_network_btns_box,
            "orientation",
            Some(&gtk::Orientation::Vertical.to_value()),
        );
        breakpoint.add_setter(
            &*imp.sources_network_btns_box,
            "spacing",
            Some(&8i32.to_value()),
        );

        let dialog_weak = self.downgrade();
        breakpoint.connect_apply(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.apply_narrow_mode(true);
            }
        });
        let dialog_weak = self.downgrade();
        breakpoint.connect_unapply(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.apply_narrow_mode(false);
            }
        });

        self.add_breakpoint(breakpoint);
    }

    pub fn is_network_access_approved(&self) -> bool {
        self.imp().settings.boolean("network-access-approved")
    }

    pub fn set_network_access_approved(&self, approved: bool) {
        let current = self.imp().settings.boolean("network-access-approved");
        if current != approved {
            let _ = self
                .imp()
                .settings
                .set_boolean("network-access-approved", approved);
        } else {
            self.apply_network_access_state(approved);
        }
    }

    #[cfg(test)]
    pub fn set_catalog_cache_path(&self, path: std::path::PathBuf) {
        *self.imp().catalog_cache_path.borrow_mut() = path;
    }

    fn apply_network_access_state(&self, approved: bool) {
        repository::set_network_access_approved(approved);
        let imp = self.imp();
        let was_approved = imp.last_network_approved.replace(approved);

        if approved {
            imp.catalog_stack.set_visible_child_name("content");
            imp.sources_stack.set_visible_child_name("content");
            if imp.available_modules.borrow().is_empty() {
                let cache_path = imp.catalog_cache_path.borrow().clone();
                let cached = repository::load_catalog_cache_from(&cache_path);
                if !cached.is_empty() {
                    info!(
                        "Loaded {} cached remote modules from {:?}",
                        cached.len(),
                        cache_path
                    );
                    *imp.available_modules.borrow_mut() = cached;
                }
            }
            self.populate_repositories_list();
            self.recompute_language_lists(true);
            self.populate_remote_catalog();
            if matches!(
                imp.mod_stack.visible_child_name().as_deref(),
                Some("catalog") | Some("sources")
            ) {
                self.ensure_remote_catalog_fetched();
            }
        } else {
            if was_approved {
                let cache_path = imp.catalog_cache_path.borrow().clone();
                repository::delete_catalog_cache_at(&cache_path);
            }
            imp.fetch_generation
                .set(imp.fetch_generation.get().wrapping_add(1));
            *imp.catalog_fetching.borrow_mut() = false;
            *imp.catalog_downloaded.borrow_mut() = false;
            imp.pending_repo_fetches.set(0);
            imp.available_modules.borrow_mut().clear();
            imp.available_languages.borrow_mut().clear();
            *imp.selected_repository.borrow_mut() = None;
            imp.catalog_rows.borrow_mut().clear();
            while let Some(child) = imp.remote_modules_list.first_child() {
                imp.remote_modules_list.remove(&child);
            }
            while let Some(child) = imp.repositories_list.first_child() {
                imp.repositories_list.remove(&child);
            }
            imp.updating_language_combo.set(true);
            imp.language_combo_row
                .set_model(Some(&gtk::StringList::new(&[])));
            imp.updating_language_combo.set(false);
            imp.catalog_stack.set_visible_child_name("permission");
            imp.sources_stack.set_visible_child_name("permission");
        }
        self.update_hub_subtitles();
    }

    fn setup_catalog_state(&self) {
        let imp = self.imp();
        *imp.selected_repository.borrow_mut() = None; // None = All Repositories (default)

        self.attach_language_combo_factory(&imp.language_combo_row);
        self.connect_language_combo(&imp.language_combo_row);

        let dialog_weak = self.downgrade();
        imp.network_allow_btn.connect_clicked(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.set_network_access_approved(true);
            }
        });

        let dialog_weak = self.downgrade();
        imp.network_decline_btn.connect_clicked(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.show_tab("installed");
            }
        });

        let dialog_weak = self.downgrade();
        imp.sources_network_allow_btn.connect_clicked(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.set_network_access_approved(true);
            }
        });

        let dialog_weak = self.downgrade();
        imp.sources_network_decline_btn.connect_clicked(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.show_tab("installed");
            }
        });

        let dialog_weak = self.downgrade();
        let handler_id =
            imp.settings
                .connect_changed(Some("network-access-approved"), move |settings, _| {
                    if let Some(dlg) = dialog_weak.upgrade() {
                        dlg.apply_network_access_state(settings.boolean("network-access-approved"));
                    }
                });
        *imp.network_settings_handler.borrow_mut() = Some(handler_id);

        let settings_for_destroy = imp.settings.clone();
        self.connect_destroy(move |dlg| {
            if let Some(id) = dlg.imp().network_settings_handler.borrow_mut().take() {
                settings_for_destroy.disconnect(id);
            }
        });

        let approved = imp.settings.boolean("network-access-approved");
        self.apply_network_access_state(approved);

        let dialog_weak = self.downgrade();
        imp.download_bibles_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                if let Some(dlg) = dialog_weak.upgrade() {
                    dlg.apply_download_category(ModuleType::Bible);
                }
            }
        });

        let dialog_weak = self.downgrade();
        imp.download_commentaries_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                if let Some(dlg) = dialog_weak.upgrade() {
                    dlg.apply_download_category(ModuleType::Commentary);
                }
            }
        });

        // When switching to download or repository tabs, fetch remote SWORD repository catalogs
        let dialog_weak = self.downgrade();
        imp.mod_stack.connect_visible_child_name_notify(move |stack| {
            let page = stack.visible_child_name();
            if matches!(page.as_deref(), Some("catalog") | Some("sources")) {
                if let Some(dialog) = dialog_weak.upgrade() {
                    dialog.ensure_remote_catalog_fetched();
                }
            }
        });
    }

    fn apply_download_category(&self, module_type: ModuleType) {
        let imp = self.imp();
        let is_commentary = module_type == ModuleType::Commentary;
        imp.showing_commentaries.set(is_commentary);

        if is_commentary {
            imp.language_combo_row.set_subtitle(&crate::i18n::tr(
                "Filter available commentaries by language",
            ));
            imp.remote_search_entry.set_placeholder_text(Some(&crate::i18n::tr(
                "Search available commentaries...",
            )));
            imp.remote_modules_group
                .set_title(&crate::i18n::tr("Available Commentaries"));
            imp.remote_modules_group.set_description(Some(&crate::i18n::tr(
                "SWORD commentary modules ready to download and install (padlock indicates an unlock key is required)",
            )));
        } else {
            imp.language_combo_row.set_subtitle(&crate::i18n::tr(
                "Filter available Bible translations by language",
            ));
            imp.remote_search_entry.set_placeholder_text(Some(&crate::i18n::tr(
                "Search available Bible translations...",
            )));
            imp.remote_modules_group
                .set_title(&crate::i18n::tr("Available Bible Translations"));
            imp.remote_modules_group.set_description(Some(&crate::i18n::tr(
                "SWORD Bible modules ready to download and install (padlock indicates an unlock key is required)",
            )));
        }

        self.recompute_language_lists(true);
        self.populate_remote_catalog();
    }

    fn connect_language_combo(&self, combo: &adw::ComboRow) {
        let dialog_weak = self.downgrade();
        combo.connect_selected_notify(move |combo| {
            let Some(dlg) = dialog_weak.upgrade() else {
                return;
            };
            if dlg.imp().updating_language_combo.get() {
                return;
            }
            let idx = combo.selected() as usize;
            let (is_div, total, selected_code) = {
                let langs = dlg.imp().available_languages.borrow();
                let code = langs.get(idx).cloned();
                (
                    code.as_deref().map_or(false, is_language_divider),
                    langs.len() as u32,
                    code,
                )
            };
            if is_div {
                let next_idx = (idx + 1) as u32;
                if next_idx < total {
                    combo.set_selected(next_idx);
                } else if idx > 0 {
                    combo.set_selected((idx - 1) as u32);
                }
                return;
            }
            if let Some(code) = selected_code {
                let active_type = dlg.active_download_type();
                *dlg.selected_language_cell(active_type).borrow_mut() = Some(code);
            }
            dlg.populate_remote_catalog();
        });
    }

    fn selected_language_cell(&self, module_type: ModuleType) -> &RefCell<Option<String>> {
        let imp = self.imp();
        match module_type {
            ModuleType::Commentary => &imp.selected_commentary_language,
            _ => &imp.selected_bible_language,
        }
    }

    fn attach_language_combo_factory(&self, combo: &adw::ComboRow) {
        let list_factory = gtk::SignalListItemFactory::new();

        list_factory.connect_setup(|_, obj| {
            let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let stack = gtk::Stack::new();
            let label = gtk::Label::builder()
                .xalign(0.0)
                .valign(gtk::Align::Center)
                .build();
            let separator = gtk::Separator::builder()
                .orientation(gtk::Orientation::Horizontal)
                .valign(gtk::Align::Center)
                .margin_top(4)
                .margin_bottom(4)
                .build();
            stack.add_named(&label, Some("label"));
            stack.add_named(&separator, Some("divider"));
            list_item.set_child(Some(&stack));
        });

        list_factory.connect_bind(|_, obj| {
            let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(stack) = list_item.child().and_downcast::<gtk::Stack>() else {
                return;
            };
            let Some(str_obj) = list_item.item().and_downcast::<gtk::StringObject>() else {
                return;
            };
            let text = str_obj.string();
            if text.as_str() == LANGUAGE_DIVIDER_LABEL {
                stack.set_visible_child_name("divider");
                list_item.set_selectable(false);
                list_item.set_activatable(false);
            } else {
                if let Some(label) = stack.child_by_name("label").and_downcast::<gtk::Label>() {
                    label.set_label(&text);
                }
                stack.set_visible_child_name("label");
                list_item.set_selectable(true);
                list_item.set_activatable(true);
            }
        });

        combo.set_list_factory(Some(&list_factory));
    }

    fn modules_matching_selected_repo(&self) -> Vec<RemoteModule> {
        let imp = self.imp();
        let all = imp.available_modules.borrow();
        let sel_repo = imp.selected_repository.borrow();
        match sel_repo.as_deref() {
            None => all.clone(),
            Some(repo_name) => all
                .iter()
                .filter(|m| m.repository.eq_ignore_ascii_case(repo_name))
                .cloned()
                .collect(),
        }
    }

    fn populate_repositories_list(&self) {
        let imp = self.imp();
        while let Some(child) = imp.repositories_list.first_child() {
            imp.repositories_list.remove(&child);
        }

        if !self.is_network_access_approved() {
            return;
        }

        let current_selection = imp.selected_repository.borrow().clone();

        // 1. "All Repositories" default option
        let all_row = adw::ActionRow::builder()
            .title(crate::i18n::tr("All Repositories"))
            .subtitle(crate::i18n::tr(
                "Search and browse modules across all legal SWORD repositories",
            ))
            .activatable(true)
            .build();
        let all_check = gtk::Image::from_icon_name("object-select-symbolic");
        all_check.set_visible(current_selection.is_none());
        all_row.add_suffix(&all_check);

        let dialog_weak = self.downgrade();
        all_row.connect_activated(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.set_selected_repository(None);
            }
        });
        imp.repositories_list.append(&all_row);

        // 2. Individual legal repositories
        for source in REPOSITORY_SOURCES {
            let is_selected = current_selection
                .as_deref()
                .map_or(false, |s| s.eq_ignore_ascii_case(source.name));

            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(source.name))
                .subtitle(glib::markup_escape_text(&source.localized_subtitle()))
                .activatable(true)
                .build();

            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.set_visible(is_selected);
            row.add_suffix(&check);

            let dialog_weak = self.downgrade();
            let repo_name = source.name.to_string();
            row.connect_activated(move |_| {
                if let Some(dlg) = dialog_weak.upgrade() {
                    dlg.set_selected_repository(Some(repo_name.clone()));
                }
            });

            imp.repositories_list.append(&row);
        }
    }

    fn set_selected_repository(&self, repo: Option<String>) {
        if !self.is_network_access_approved() {
            return;
        }
        *self.imp().selected_repository.borrow_mut() = repo;
        self.populate_repositories_list();
        self.recompute_language_lists(true);
        self.populate_remote_catalog();
        self.update_hub_subtitles();
    }

    fn recompute_language_lists(&self, preserve_selection: bool) {
        if !self.is_network_access_approved() {
            return;
        }
        let imp = self.imp();
        let active_type = self.active_download_type();
        let filtered_mods = self.modules_matching_selected_repo();
        let type_mods: Vec<RemoteModule> = filtered_mods
            .into_iter()
            .filter(|m| m.module_type == active_type)
            .collect();
        let langs = catalog_languages(&type_mods);

        let prev_lang = if preserve_selection {
            self.selected_language_cell(active_type).borrow().clone()
        } else {
            None
        };

        imp.updating_language_combo.set(true);
        *imp.available_languages.borrow_mut() = langs.clone();

        let user_lang = repository::user_language_code();
        let string_list = gtk::StringList::new(&[]);
        let mut target_idx = 0u32;

        for (idx, code) in langs.iter().enumerate() {
            let display = language_display_name(code);
            string_list.append(&display);
            if language_matches(code, &user_lang) {
                target_idx = idx as u32;
            }
        }

        imp.language_combo_row.set_model(Some(&string_list));
        if !langs.is_empty() {
            let resolved_idx = prev_lang
                .as_deref()
                .and_then(|prev| langs.iter().position(|c| c.eq_ignore_ascii_case(prev)))
                .map(|pos| pos as u32)
                .unwrap_or(target_idx);
            imp.language_combo_row.set_selected(resolved_idx);
            if let Some(resolved_code) = langs.get(resolved_idx as usize) {
                *self.selected_language_cell(active_type).borrow_mut() = Some(resolved_code.clone());
            }
        }
        imp.updating_language_combo.set(false);
    }

    fn ensure_remote_catalog_fetched(&self) {
        let imp = self.imp();
        if !self.is_network_access_approved() {
            return;
        }
        if *imp.catalog_downloaded.borrow() || *imp.catalog_fetching.borrow() {
            return;
        }
        let generation = imp.fetch_generation.get();
        *imp.catalog_fetching.borrow_mut() = true;
        imp.pending_repo_fetches.set(REPOSITORY_SOURCES.len());
        self.populate_remote_catalog();

        for source in REPOSITORY_SOURCES {
            let dialog_weak = self.downgrade();
            let repo_name = source.name;
            let cat_url = source.catalog_url;

            glib::spawn_future_local(async move {
                info!("Fetching remote SWORD catalog [{}] from {}", repo_name, cat_url);
                let result = repository::download_bytes(cat_url, |_, _| {}).await;

                if let Some(dialog) = dialog_weak.upgrade() {
                    let imp = dialog.imp();
                    if !dialog.is_network_access_approved()
                        || imp.fetch_generation.get() != generation
                    {
                        return;
                    }
                    let remaining = imp.pending_repo_fetches.get().saturating_sub(1);
                    imp.pending_repo_fetches.set(remaining);
                    if remaining == 0 {
                        *imp.catalog_fetching.borrow_mut() = false;
                    }

                    match result {
                        Ok(bytes) => {
                            match repository::parse_catalog_tar_gz_for_repo(&bytes, repo_name) {
                                Ok(remote_mods) => {
                                    info!(
                                        "Successfully parsed {} modules from repository [{}]",
                                        remote_mods.len(),
                                        repo_name
                                    );
                                    *imp.catalog_downloaded.borrow_mut() = true;

                                    let existing = imp.available_modules.borrow().clone();
                                    let combined = repository::replace_repository_modules(
                                        existing,
                                        repo_name,
                                        remote_mods,
                                    );

                                    let cache_path = imp.catalog_cache_path.borrow().clone();
                                    if let Err(e) =
                                        repository::save_catalog_cache_to(&cache_path, &combined)
                                    {
                                        warn!("Failed to save catalog cache {:?}: {}", cache_path, e);
                                    }

                                    *imp.available_modules.borrow_mut() = combined;
                                    dialog.recompute_language_lists(true);
                                    dialog.populate_remote_catalog();
                                }
                                Err(e) => {
                                    warn!("Failed to parse catalog archive for [{}]: {}", repo_name, e);
                                    dialog.populate_remote_catalog();
                                }
                            }
                        }
                        Err(e) => {
                            debug!("Online repository catalog [{}] unavailable: {}", repo_name, e);
                            dialog.populate_remote_catalog();
                        }
                    }
                }
            });
        }
    }

    pub fn refresh_installed_lists(&self) {
        let imp = self.imp();
        let Some(mgr_rc) = imp.sword_mgr.borrow().clone() else {
            return;
        };
        let (bibles, commentaries) = {
            let mgr = mgr_rc.borrow();
            (
                mgr.list_modules(Some(ModuleType::Bible)),
                mgr.list_modules(Some(ModuleType::Commentary)),
            )
        };

        while let Some(child) = imp.installed_bibles_list.first_child() {
            imp.installed_bibles_list.remove(&child);
        }
        while let Some(child) = imp.installed_commentaries_list.first_child() {
            imp.installed_commentaries_list.remove(&child);
        }

        let unlocked_bible_count = bibles.iter().filter(|b| !b.is_locked).count();
        for bible in &bibles {
            let can_uninstall = bible.is_locked || unlocked_bible_count > 1;
            let lock_tip = if !can_uninstall {
                Some(crate::i18n::tr("At least one Bible translation must remain installed"))
            } else {
                None
            };
            let row = self.build_installed_row(bible, &mgr_rc, can_uninstall, lock_tip.as_deref());
            imp.installed_bibles_list.append(&row);
        }

        if commentaries.is_empty() {
            let empty_row = adw::ActionRow::builder()
                .title(crate::i18n::tr("No commentaries installed"))
                .subtitle(crate::i18n::tr(
                    "Browse available commentaries in the Download tab",
                ))
                .build();
            empty_row.add_css_class("dim-label");
            imp.installed_commentaries_list.append(&empty_row);
        } else {
            for commentary in &commentaries {
                let row = self.build_installed_row(commentary, &mgr_rc, true, None);
                imp.installed_commentaries_list.append(&row);
            }
        }
        self.update_hub_subtitles();
    }

    fn build_module_row(
        name: &str,
        subtitle: &str,
        lock_display: LockDisplay,
        suffix: &gtk::Box,
    ) -> adw::PreferencesRow {
        let row = adw::PreferencesRow::builder()
            .title(name)
            .activatable(false)
            .build();

        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row_box.add_css_class("module-row-box");

        let text_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text_box.set_hexpand(true);
        text_box.set_valign(gtk::Align::Center);

        let title_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        title_box.set_halign(gtk::Align::Start);
        title_box.set_valign(gtk::Align::Center);

        let title_label = gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        title_label.add_css_class("module-row-title");
        title_box.append(&title_label);

        match lock_display {
            LockDisplay::Locked => {
                let lock_icon = gtk::Image::from_icon_name("changes-prevent-symbolic");
                lock_icon.set_pixel_size(14);
                lock_icon.set_valign(gtk::Align::Center);
                lock_icon.add_css_class("module-lock-icon");
                lock_icon.add_css_class("locked");
                lock_icon.set_tooltip_text(Some(&crate::i18n::tr(
                    "Encrypted module — requires an unlock key",
                )));
                title_box.append(&lock_icon);
            }
            LockDisplay::Unlocked => {
                let lock_icon = gtk::Image::from_icon_name("changes-allow-symbolic");
                lock_icon.set_pixel_size(14);
                lock_icon.set_valign(gtk::Align::Center);
                lock_icon.add_css_class("module-lock-icon");
                lock_icon.add_css_class("unlocked");
                lock_icon.set_tooltip_text(Some(&crate::i18n::tr(
                    "Encrypted module (unlocked)",
                )));
                title_box.append(&lock_icon);
            }
            LockDisplay::None => {}
        }

        let subtitle_label = gtk::Label::builder()
            .label(subtitle)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .build();
        subtitle_label.add_css_class("module-row-subtitle");

        text_box.append(&title_box);
        text_box.append(&subtitle_label);

        suffix.set_valign(gtk::Align::Center);
        row_box.append(&text_box);
        row_box.append(suffix);
        row.set_child(Some(&row_box));
        row
    }

    fn build_installed_row(
        &self,
        module: &ModuleInfo,
        mgr_rc: &Rc<RefCell<SwordManager>>,
        can_uninstall: bool,
        lock_tooltip: Option<&str>,
    ) -> adw::PreferencesRow {
        let sub_str = crate::i18n::tr_fmt(
            "{} (v{}) • Language: {}",
            &[
                module.description.as_str(),
                module.version.as_str(),
                module.language.as_str(),
            ],
        );
        let lock_display = if module.is_locked {
            LockDisplay::Locked
        } else if module.is_encrypted {
            LockDisplay::Unlocked
        } else {
            LockDisplay::None
        };

        let suffix_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);

        if module.is_locked {
            let unlock_btn = gtk::Button::builder()
                .label(crate::i18n::tr("Unlock"))
                .valign(gtk::Align::Center)
                .tooltip_text(crate::i18n::tr("Enter unlock key"))
                .build();
            unlock_btn.add_css_class("suggested-action");
            let dialog_weak = self.downgrade();
            let mod_name = module.name.clone();
            unlock_btn.connect_clicked(move |_| {
                if let Some(dlg) = dialog_weak.upgrade() {
                    dlg.present_unlock_dialog(mod_name.clone());
                }
            });
            suffix_box.append(&unlock_btn);
        } else if module.is_encrypted {
            let key_btn = gtk::Button::builder()
                .icon_name("dialog-password-symbolic")
                .valign(gtk::Align::Center)
                .tooltip_text(crate::i18n::tr("Update unlock key"))
                .build();
            key_btn.add_css_class("flat");
            let dialog_weak = self.downgrade();
            let mod_name = module.name.clone();
            key_btn.connect_clicked(move |_| {
                if let Some(dlg) = dialog_weak.upgrade() {
                    dlg.present_unlock_dialog(mod_name.clone());
                }
            });
            suffix_box.append(&key_btn);
        }

        let del_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text(crate::i18n::tr("Uninstall module"))
            .build();
        del_btn.add_css_class("flat");

        if !can_uninstall {
            del_btn.set_sensitive(false);
            if let Some(tip) = lock_tooltip {
                del_btn.set_tooltip_text(Some(tip));
            }
        } else {
            let dialog_weak = self.downgrade();
            let mgr_clone = mgr_rc.clone();
            let name = module.name.clone();
            del_btn.connect_clicked(move |_| {
                let result = {
                    let mut mgr = mgr_clone.borrow_mut();
                    mgr.uninstall_module(&name)
                };
                match result {
                    Ok(()) => {
                        if let Some(dlg) = dialog_weak.upgrade() {
                            dlg.refresh_installed_lists();
                            dlg.populate_remote_catalog();
                            dlg.emit_by_name::<()>("module-uninstalled", &[&name]);
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Failed to uninstall module {}: {}", name, e);
                    }
                }
            });
        }

        suffix_box.append(&del_btn);
        Self::build_module_row(&module.name, &sub_str, lock_display, &suffix_box)
    }

    fn selected_language(&self) -> String {
        let imp = self.imp();
        let selected_idx = imp.language_combo_row.selected() as usize;
        let langs = imp.available_languages.borrow();
        langs
            .get(selected_idx)
            .cloned()
            .or_else(|| {
                self.selected_language_cell(self.active_download_type())
                    .borrow()
                    .clone()
            })
            .unwrap_or_else(repository::user_language_code)
    }

    fn populate_remote_catalog(&self) {
        let imp = self.imp();
        let Some(mgr_rc) = imp.sword_mgr.borrow().clone() else {
            return;
        };

        let module_type = self.active_download_type();
        let list_box = &imp.remote_modules_list;
        let rows_cell = &imp.catalog_rows;

        while let Some(child) = list_box.first_child() {
            list_box.remove(&child);
        }
        rows_cell.borrow_mut().clear();

        if !self.is_network_access_approved() {
            return;
        }

        let selected_lang = self.selected_language();
        let repo_modules = self.modules_matching_selected_repo();
        let has_any_for_type = repo_modules.iter().any(|m| m.module_type == module_type);

        let filtered: Vec<RemoteModule> = repo_modules
            .into_iter()
            .filter(|m| {
                m.module_type == module_type && language_matches(&m.language, &selected_lang)
            })
            .collect();

        if filtered.is_empty() {
            let (title, subtitle) = if module_type == ModuleType::Commentary {
                if *imp.catalog_fetching.borrow() && !has_any_for_type {
                    (
                        crate::i18n::tr("Loading commentaries…"),
                        crate::i18n::tr(
                            "Fetching available SWORD commentary catalogs from repositories",
                        ),
                    )
                } else if !has_any_for_type {
                    (
                        crate::i18n::tr("No commentaries available"),
                        crate::i18n::tr(
                            "Connect to the internet or select another repository in the Repositories tab",
                        ),
                    )
                } else {
                    (
                        crate::i18n::tr("No commentaries match the selected language"),
                        crate::i18n::tr(
                            "Choose another language above to browse available commentaries",
                        ),
                    )
                }
            } else if *imp.catalog_fetching.borrow() && !has_any_for_type {
                (
                    crate::i18n::tr("Loading Bible translations…"),
                    crate::i18n::tr("Fetching available SWORD Bible catalogs from repositories"),
                )
            } else if !has_any_for_type {
                (
                    crate::i18n::tr("No Bible translations available"),
                    crate::i18n::tr(
                        "Connect to the internet or select another repository in the Repositories tab",
                    ),
                )
            } else {
                (
                    crate::i18n::tr("No Bible translations match the selected language"),
                    crate::i18n::tr(
                        "Choose another language above to browse available Bible translations",
                    ),
                )
            };
            let status_row = adw::ActionRow::builder()
                .title(title)
                .subtitle(subtitle)
                .build();
            status_row.add_css_class("dim-label");
            list_box.append(&status_row);
            return;
        }

        let installed_map: HashMap<String, bool> = {
            let mgr = mgr_rc.borrow();
            mgr.list_modules(Some(module_type))
                .into_iter()
                .map(|m| (m.name, m.is_locked))
                .collect()
        };

        let type_str = match module_type {
            ModuleType::Commentary => crate::i18n::tr("Commentary"),
            _ => crate::i18n::tr("Bible Translation"),
        };

        for module in filtered {
            let sub_str = crate::i18n::tr_fmt(
                "{} • {} [Repo: {}]",
                &[
                    module.description.as_str(),
                    type_str.as_str(),
                    module.repository.as_str(),
                ],
            );

            let suffix_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            suffix_box.set_valign(gtk::Align::Center);

            let progress_bar = gtk::ProgressBar::builder()
                .show_text(true)
                .valign(gtk::Align::Center)
                .visible(false)
                .build();
            progress_bar.set_size_request(160, -1);

            let installed_lock_state = installed_map.get(&module.name).copied();
            let lock_display = match installed_lock_state {
                Some(true) => LockDisplay::Locked,
                Some(false) if module.is_locked => LockDisplay::Unlocked,
                None if module.is_locked => LockDisplay::Locked,
                _ => LockDisplay::None,
            };

            let install_btn = gtk::Button::builder()
                .valign(gtk::Align::Center)
                .build();

            match installed_lock_state {
                Some(false) => {
                    install_btn.set_label(&crate::i18n::tr("Installed"));
                    install_btn.set_sensitive(false);
                    install_btn.add_css_class("flat");
                }
                Some(true) => {
                    install_btn.set_label(&crate::i18n::tr("Unlock"));
                    install_btn.add_css_class("suggested-action");
                    install_btn.set_tooltip_text(Some(&crate::i18n::tr("Enter unlock key")));

                    let dialog_weak = self.downgrade();
                    let mod_name = module.name.clone();
                    install_btn.connect_clicked(move |_| {
                        if let Some(dlg) = dialog_weak.upgrade() {
                            dlg.present_unlock_dialog(mod_name.clone());
                        }
                    });
                }
                None => {
                    install_btn.set_label(&crate::i18n::tr("Install"));
                    install_btn.add_css_class("suggested-action");
                    if module.is_locked {
                        install_btn.set_tooltip_text(Some(&crate::i18n::tr(
                            "Download and unlock module",
                        )));
                    }

                    let dialog_weak = self.downgrade();
                    let mgr_clone = mgr_rc.clone();
                    let btn_clone = install_btn.clone();
                    let pbar_clone = progress_bar.clone();
                    let mod_clone = module.clone();

                    install_btn.connect_clicked(move |_| {
                        Self::handle_install_click(
                            dialog_weak.clone(),
                            mgr_clone.clone(),
                            btn_clone.clone(),
                            pbar_clone.clone(),
                            mod_clone.clone(),
                        );
                    });
                }
            }

            suffix_box.append(&progress_bar);
            suffix_box.append(&install_btn);

            let row = Self::build_module_row(&module.name, &sub_str, lock_display, &suffix_box);
            let haystack = format!(
                "{} {} {}{}",
                module.name.to_lowercase(),
                sub_str.to_lowercase(),
                module.repository.to_lowercase(),
                if module.is_locked {
                    " locked encrypted"
                } else {
                    ""
                }
            );
            rows_cell
                .borrow_mut()
                .push((row.clone().upcast::<gtk::Widget>(), haystack));
            list_box.append(&row);
        }

        self.apply_search_filter();
    }

    fn set_install_failed(btn: &gtk::Button, pbar: &gtk::ProgressBar, tooltip: Option<&str>) {
        pbar.set_visible(false);
        btn.set_visible(true);
        btn.set_label(&crate::i18n::tr("Failed - Retry"));
        btn.set_tooltip_text(tooltip);
        btn.set_sensitive(true);
        btn.remove_css_class("suggested-action");
        btn.remove_css_class("flat");
        btn.add_css_class("destructive-action");
    }

    fn set_install_succeeded(btn: &gtk::Button, pbar: &gtk::ProgressBar) {
        pbar.set_visible(false);
        btn.set_visible(true);
        btn.set_label(&crate::i18n::tr("Installed"));
        btn.set_sensitive(false);
        btn.remove_css_class("suggested-action");
        btn.remove_css_class("destructive-action");
        btn.add_css_class("flat");
    }

    fn handle_install_click(
        dialog_weak: glib::WeakRef<Self>,
        mgr: Rc<RefCell<SwordManager>>,
        btn: gtk::Button,
        pbar: gtk::ProgressBar,
        target_mod: RemoteModule,
    ) {
        if !repository::is_network_access_approved() {
            let msg = crate::i18n::tr("Network access has not been approved.");
            Self::set_install_failed(&btn, &pbar, Some(&msg));
            return;
        }

        btn.set_visible(false);
        pbar.set_visible(true);
        pbar.set_fraction(0.0);
        pbar.set_text(Some(&crate::i18n::tr("Connecting…")));

        glib::spawn_future_local(async move {
            let pkg_url = target_mod.package_url();
            let pbar_cb = pbar.clone();

            let download_res = repository::download_bytes(&pkg_url, move |received, total| {
                if let Some(tot) = total {
                    if tot > 0 {
                        let frac = (received as f64 / tot as f64).clamp(0.0, 1.0);
                        let rec_mb = received as f64 / 1_048_576.0;
                        let tot_mb = tot as f64 / 1_048_576.0;
                        pbar_cb.set_fraction(frac);
                        pbar_cb.set_text(Some(&format!(
                            "{:.1}/{:.1} MB ({:.0}%)",
                            rec_mb,
                            tot_mb,
                            frac * 100.0
                        )));
                    }
                } else {
                    pbar_cb.pulse();
                    pbar_cb.set_text(Some(&format!("{:.1} MB", received as f64 / 1_048_576.0)));
                }
            })
            .await;

            let user_dir = SwordManager::user_sword_dir();

            let zip_bytes = match download_res {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!("Direct package download failed for {}: {}", target_mod.name, e);
                    let err_str = repository::localize_error(&e);
                    let tip = crate::i18n::tr_fmt("Download failed: {}", &[err_str.as_str()]);
                    Self::set_install_failed(&btn, &pbar, Some(&tip));
                    return;
                }
            };

            pbar.set_fraction(0.95);
            pbar.set_text(Some(&crate::i18n::tr("Extracting…")));

            let conf_path = match repository::extract_module_zip(&zip_bytes, &user_dir) {
                Ok(Some(path)) => path,
                Ok(None) => {
                    let err_msg = crate::i18n::tr("Package archive contains no module configuration (.conf) file in mods.d/.");
                    tracing::warn!("Extraction failed for {}: {}", target_mod.name, err_msg);
                    let tip = crate::i18n::tr_fmt("Installation failed: {}", &[err_msg.as_str()]);
                    Self::set_install_failed(&btn, &pbar, Some(&tip));
                    return;
                }
                Err(e) => {
                    tracing::warn!("Extraction failed for {}: {}", target_mod.name, e);
                    let err_str = repository::localize_error(&e);
                    let tip = crate::i18n::tr_fmt("Installation failed: {}", &[err_str.as_str()]);
                    Self::set_install_failed(&btn, &pbar, Some(&tip));
                    return;
                }
            };

            if let Some(ref ui) = target_mod.unlock_info {
                SwordManager::persist_unlock_info_if_missing(&conf_path, ui);
            }

            let requires_unlock = mgr.borrow().conf_requires_unlock(&conf_path);
            if requires_unlock {
                let registered_name = mgr
                    .borrow_mut()
                    .register_conf(&conf_path)
                    .map(|m| m.name)
                    .unwrap_or_else(|| target_mod.name.clone());
                pbar.set_visible(false);
                if let Some(dialog) = dialog_weak.upgrade() {
                    dialog.refresh_installed_lists();
                    dialog.populate_remote_catalog();
                    dialog.emit_by_name::<()>("module-installed", &[&registered_name]);
                    dialog.present_unlock_dialog(registered_name.clone());
                } else {
                    btn.set_visible(true);
                    btn.set_label(&crate::i18n::tr("Unlock"));
                }
                info!("Downloaded encrypted module {}; awaiting unlock key", registered_name);
                return;
            }

            if matches!(
                target_mod.module_type,
                ModuleType::Bible | ModuleType::Commentary
            ) {
                pbar.set_fraction(1.0);
                pbar.set_text(Some(&crate::i18n::tr("Processing…")));

                let mod_name = target_mod.name.clone();
                let mod_type = target_mod.module_type;
                let mut data_paths = mgr.borrow().data_paths().to_vec();
                if !data_paths.contains(&user_dir) {
                    data_paths.insert(0, user_dir.clone());
                }

                let index_res = gio::spawn_blocking(move || match mod_type {
                    ModuleType::Bible => {
                        crate::backend::bible_db::BibleDb::index_module(&mod_name, &data_paths)
                    }
                    ModuleType::Commentary => {
                        crate::backend::commentary_db::CommentaryDb::index_module(
                            &mod_name,
                            &data_paths,
                        )
                    }
                    _ => Ok(()),
                })
                .await;

                match index_res {
                    Ok(Ok(())) => {
                        mgr.borrow_mut().register_conf(&conf_path);
                    }
                    Ok(Err(e)) => {
                        tracing::warn!("Indexing failed for {}: {}", target_mod.name, e);
                        let _ = std::fs::remove_file(&conf_path);
                        let tip = crate::i18n::tr_fmt("Indexing failed: {}", &[e.as_str()]);
                        Self::set_install_failed(&btn, &pbar, Some(&tip));
                        return;
                    }
                    Err(e) => {
                        tracing::warn!("Task error during indexing for {}: {:?}", target_mod.name, e);
                        let _ = std::fs::remove_file(&conf_path);
                        Self::set_install_failed(&btn, &pbar, None);
                        return;
                    }
                }
            } else {
                mgr.borrow_mut().register_conf(&conf_path);
            }

            Self::set_install_succeeded(&btn, &pbar);
            if let Some(dialog) = dialog_weak.upgrade() {
                dialog.refresh_installed_lists();
                dialog.emit_by_name::<()>("module-installed", &[&target_mod.name]);
            }
            info!("Successfully installed module: {}", target_mod.name);
        });
    }

    fn resolve_unlock_info_for_module(&self, mod_info: &ModuleInfo) -> Option<String> {
        if let Some(ref info) = mod_info.unlock_info {
            if !info.trim().is_empty() {
                return Some(info.clone());
            }
        }
        let avail = self.imp().available_modules.borrow();
        avail
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(&mod_info.name))
            .and_then(|m| m.unlock_info.clone())
    }

    /// Presents an Adwaita dialog allowing the user to purchase/obtain and enter the unlock key
    /// for an encrypted SWORD Bible or Commentary module.
    pub fn present_unlock_dialog(&self, module_name: String) {
        let Some(mgr_rc) = self.imp().sword_mgr.borrow().clone() else {
            return;
        };
        let mod_info = {
            let mgr = mgr_rc.borrow();
            mgr.get_module(&module_name).cloned()
        };
        let Some(mod_info) = mod_info else {
            return;
        };

        let unlock_dialog = adw::Dialog::builder()
            .title(crate::i18n::tr_fmt("Unlock {}", &[&module_name]))
            .content_width(420)
            .follows_content_size(true)
            .build();

        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();

        let cancel_btn = gtk::Button::with_label(&crate::i18n::tr("Cancel"));
        let unlock_btn = gtk::Button::with_label(&crate::i18n::tr("Unlock"));
        unlock_btn.add_css_class("suggested-action");
        unlock_btn.set_sensitive(false);

        header.pack_start(&cancel_btn);
        header.pack_end(&unlock_btn);

        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(20)
            .margin_bottom(20)
            .margin_start(20)
            .margin_end(20)
            .build();

        let lock_icon = gtk::Image::from_icon_name("changes-prevent-symbolic");
        lock_icon.set_pixel_size(32);
        lock_icon.set_halign(gtk::Align::Center);
        lock_icon.add_css_class("module-lock-icon");
        lock_icon.add_css_class("locked");
        body.append(&lock_icon);

        let title_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .halign(gtk::Align::Center)
            .build();

        let title_lbl = gtk::Label::builder()
            .label(&mod_info.name)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(44)
            .justify(gtk::Justification::Center)
            .halign(gtk::Align::Center)
            .build();
        title_lbl.add_css_class("title-3");
        title_box.append(&title_lbl);

        let desc_trimmed = mod_info.description.trim();
        if !desc_trimmed.is_empty() && !desc_trimmed.eq_ignore_ascii_case(&mod_info.name) {
            let desc_lbl = gtk::Label::builder()
                .label(desc_trimmed)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .max_width_chars(44)
                .justify(gtk::Justification::Center)
                .halign(gtk::Align::Center)
                .build();
            desc_lbl.add_css_class("dim-label");
            title_box.append(&desc_lbl);
        }
        body.append(&title_box);

        let resolved_unlock_info = self.resolve_unlock_info_for_module(&mod_info);
        let parsed_info = resolved_unlock_info
            .as_deref()
            .map(crate::backend::cipher::parse_unlock_info);

        let instruction_text = parsed_info
            .as_ref()
            .map(|d| d.text.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| {
                crate::i18n::tr("Enter your unlock key to decrypt and use this module.")
            });

        let info_lbl = gtk::Label::builder()
            .label(&instruction_text)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(44)
            .justify(gtk::Justification::Center)
            .halign(gtk::Align::Center)
            .margin_top(4)
            .build();
        info_lbl.add_css_class("dim-label");
        body.append(&info_lbl);

        if let Some(url) = parsed_info.and_then(|d| d.url) {
            let link_btn = gtk::Button::builder()
                .halign(gtk::Align::Center)
                .tooltip_text(&url)
                .build();
            link_btn.add_css_class("pill");
            let btn_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            btn_box.append(&gtk::Image::from_icon_name("web-browser-symbolic"));
            btn_box.append(&gtk::Label::new(Some(&crate::i18n::tr("Get Unlock Key"))));
            link_btn.set_child(Some(&btn_box));

            let parent_weak = self.downgrade();
            link_btn.connect_clicked(move |_| {
                let parent_win = parent_weak
                    .upgrade()
                    .and_then(|d| d.root())
                    .and_downcast::<gtk::Window>();
                gtk::UriLauncher::new(&url).launch(
                    parent_win.as_ref(),
                    gio::Cancellable::NONE,
                    |_| {},
                );
            });
            body.append(&link_btn);
        }

        let entry_group = adw::PreferencesGroup::new();
        let key_entry = adw::EntryRow::builder()
            .title(crate::i18n::tr("Unlock Key"))
            .show_apply_button(false)
            .build();
        key_entry.add_css_class("unlock-key-entry");
        entry_group.add(&key_entry);
        body.append(&entry_group);

        let status_label = gtk::Label::builder()
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(44)
            .justify(gtk::Justification::Center)
            .halign(gtk::Align::Center)
            .visible(false)
            .build();
        body.append(&status_label);

        let clamp = adw::Clamp::builder()
            .maximum_size(400)
            .tightening_threshold(340)
            .child(&body)
            .build();

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&header);
        toolbar_view.set_content(Some(&clamp));
        unlock_dialog.set_child(Some(&toolbar_view));

        let dlg_cancel = unlock_dialog.downgrade();
        cancel_btn.connect_clicked(move |_| {
            if let Some(d) = dlg_cancel.upgrade() {
                d.close();
            }
        });

        let unlock_btn_chg = unlock_btn.clone();
        let status_chg = status_label.clone();
        key_entry.connect_changed(move |entry| {
            let has_text = !entry.text().trim().is_empty();
            unlock_btn_chg.set_sensitive(has_text);
            entry.remove_css_class("error");
            status_chg.set_visible(false);
        });

        let unlock_btn_act = unlock_btn.clone();
        key_entry.connect_entry_activated(move |_| {
            if unlock_btn_act.is_sensitive() {
                unlock_btn_act.emit_clicked();
            }
        });

        let parent_weak = self.downgrade();
        let unlock_dlg_weak = unlock_dialog.downgrade();
        let mgr_unlock = mgr_rc.clone();
        let key_entry_c = key_entry.clone();
        let cancel_btn_c = cancel_btn.clone();
        let unlock_btn_c = unlock_btn.clone();
        let status_c = status_label.clone();
        let mod_name = mod_info.name.clone();
        let mod_type = mod_info.module_type;
        let was_locked = mod_info.is_locked;

        unlock_btn.connect_clicked(move |_| {
            let entered_key = key_entry_c.text().trim().to_string();
            if entered_key.is_empty() {
                return;
            }

            cancel_btn_c.set_sensitive(false);
            unlock_btn_c.set_sensitive(false);
            key_entry_c.set_sensitive(false);
            key_entry_c.remove_css_class("error");
            status_c.remove_css_class("unlock-error-label");
            status_c.add_css_class("dim-label");
            status_c.set_label(&crate::i18n::tr("Verifying unlock key…"));
            status_c.set_visible(true);

            let data_paths = {
                let mgr = mgr_unlock.borrow();
                let mut paths = mgr.data_paths().to_vec();
                if let Some(conf_root) = mgr
                    .conf_path(&mod_name)
                    .and_then(|p| p.parent())
                    .and_then(|p| p.parent())
                    .map(std::path::Path::to_path_buf)
                {
                    if !paths.contains(&conf_root) {
                        paths.insert(0, conf_root);
                    }
                }
                paths
            };
            let verify_name = mod_name.clone();
            let verify_key = entered_key.clone();
            let verify_paths = data_paths.clone();

            let parent_w = parent_weak.clone();
            let dlg_w = unlock_dlg_weak.clone();
            let mgr_u = mgr_unlock.clone();
            let entry_w = key_entry_c.clone();
            let cancel_w = cancel_btn_c.clone();
            let btn_w = unlock_btn_c.clone();
            let st_w = status_c.clone();
            let mod_n = mod_name.clone();

            glib::spawn_future_local(async move {
                let verify_res = gio::spawn_blocking(move || {
                    let mod_data = crate::backend::bible_db::find_sword_module_data(
                        &verify_name,
                        &verify_paths,
                    )
                    .ok_or_else(|| {
                        format!("SWORD data directory not found for '{}'", verify_name)
                    })?;
                    crate::backend::cipher::verify_module_cipher_key(&mod_data, &verify_key)
                })
                .await;

                let reset_on_error = |msg: String| {
                    cancel_w.set_sensitive(true);
                    btn_w.set_sensitive(!entry_w.text().trim().is_empty());
                    entry_w.set_sensitive(true);
                    entry_w.add_css_class("error");
                    st_w.remove_css_class("dim-label");
                    st_w.add_css_class("unlock-error-label");
                    st_w.set_label(&msg);
                    st_w.set_visible(true);
                    entry_w.grab_focus();
                };

                match verify_res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        debug!("Cipher key verification failed for {}: {}", mod_n, e);
                        reset_on_error(crate::i18n::tr(
                            "Invalid unlock key. Please check your key and try again.",
                        ));
                        return;
                    }
                    Err(e) => {
                        warn!("Verification task failed for {}: {:?}", mod_n, e);
                        reset_on_error(crate::i18n::tr(
                            "Invalid unlock key. Please check your key and try again.",
                        ));
                        return;
                    }
                }

                if let Err(e) = mgr_u.borrow_mut().set_cipher_key(&mod_n, &entered_key) {
                    reset_on_error(crate::i18n::tr_fmt("Failed to save key: {}", &[e.as_str()]));
                    return;
                }

                st_w.set_label(&crate::i18n::tr("Indexing module…"));

                let idx_name = mod_n.clone();
                let idx_paths = data_paths;
                let index_res = gio::spawn_blocking(move || match mod_type {
                    ModuleType::Bible => {
                        crate::backend::bible_db::BibleDb::reindex_module(&idx_name, &idx_paths)
                    }
                    ModuleType::Commentary => {
                        crate::backend::commentary_db::CommentaryDb::reindex_module(
                            &idx_name,
                            &idx_paths,
                        )
                    }
                    _ => Ok(()),
                })
                .await;

                match index_res {
                    Ok(Ok(())) => {
                        if let Some(d) = dlg_w.upgrade() {
                            d.close();
                        }
                        if let Some(parent) = parent_w.upgrade() {
                            parent.refresh_installed_lists();
                            parent.populate_remote_catalog();
                            parent.emit_by_name::<()>("module-installed", &[&mod_n]);
                        }
                        info!("Successfully unlocked and indexed module: {}", mod_n);
                    }
                    Ok(Err(e)) => {
                        if was_locked {
                            let _ = mgr_u.borrow_mut().set_cipher_key(&mod_n, "");
                        }
                        warn!("Indexing unlocked module {} failed: {}", mod_n, e);
                        reset_on_error(crate::i18n::tr_fmt("Indexing failed: {}", &[e.as_str()]));
                    }
                    Err(e) => {
                        if was_locked {
                            let _ = mgr_u.borrow_mut().set_cipher_key(&mod_n, "");
                        }
                        warn!("Indexing task panicked for {}: {:?}", mod_n, e);
                        reset_on_error(crate::i18n::tr(
                            "Invalid unlock key. Please check your key and try again.",
                        ));
                    }
                }
            });
        });

        unlock_dialog.present(Some(self));
    }

    fn setup_local_install(&self) {
        let dialog_weak = self.downgrade();
        self.imp().install_local_row.connect_activated(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.open_local_package_dialog();
            }
        });
    }

    fn local_package_file_filters() -> (gtk::FileFilter, gio::ListStore) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&crate::i18n::tr(
            "SWORD Module Packages (*.zip, *.tar.gz)",
        )));
        filter.add_pattern("*.zip");
        filter.add_pattern("*.tar.gz");
        filter.add_pattern("*.tgz");
        filter.add_mime_type("application/zip");
        filter.add_mime_type("application/x-zip-compressed");
        filter.add_mime_type("application/gzip");
        filter.add_mime_type("application/x-gzip");
        filter.add_mime_type("application/x-compressed-tar");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        (filter, filters)
    }

    fn set_local_install_busy(&self, busy: bool, status: Option<&str>) {
        let imp = self.imp();
        imp.installing_local.set(busy);
        imp.install_local_row.set_sensitive(!busy);
        imp.install_local_spinner.set_visible(busy);
        imp.install_local_spinner.set_spinning(busy);
        imp.install_local_chevron.set_visible(!busy);
        if busy {
            if let Some(msg) = status {
                imp.install_local_row.set_subtitle(msg);
            }
        } else {
            imp.install_local_row.set_subtitle(&crate::i18n::tr(
                "Install a Bible or commentary from a local .zip or .tar.gz archive",
            ));
        }
    }

    fn show_toast(&self, message: &str) {
        let toast = adw::Toast::new(message);
        self.imp().toast_overlay.add_toast(toast);
    }

    fn show_local_install_error(&self, heading: &str, body: &str) {
        let body = repository::localize_error(body);
        let alert = adw::AlertDialog::new(Some(heading), Some(&body));
        alert.add_responses(&[("ok", &crate::i18n::tr("OK"))]);
        alert.set_default_response(Some("ok"));
        alert.set_close_response("ok");
        alert.present(Some(self));
    }

    fn last_local_module_dir(&self) -> Option<std::path::PathBuf> {
        let saved = self.imp().settings.string("last-local-module-dir");
        let trimmed = saved.trim();
        if trimmed.is_empty() {
            return None;
        }
        let path = std::path::PathBuf::from(trimmed);
        path.is_dir().then_some(path)
    }

    fn save_last_local_module_dir(&self, archive_path: &std::path::Path) {
        if let Some(parent) = archive_path.parent().filter(|p| p.is_dir()) {
            if let Some(parent_str) = parent.to_str() {
                let _ = self
                    .imp()
                    .settings
                    .set_string("last-local-module-dir", parent_str);
            }
        }
    }

    pub fn open_local_package_dialog(&self) {
        if self.imp().installing_local.get() {
            return;
        }
        let (filter, filters) = Self::local_package_file_filters();
        let file_dialog = gtk::FileDialog::builder()
            .title(crate::i18n::tr("Install SWORD Module Package"))
            .modal(true)
            .filters(&filters)
            .default_filter(&filter)
            .build();

        if let Some(folder) = self.last_local_module_dir() {
            file_dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }

        let parent_win = self.root().and_downcast::<gtk::Window>();
        let dialog_weak = self.downgrade();
        file_dialog.open(parent_win.as_ref(), gio::Cancellable::NONE, move |result| {
            let Ok(file) = result else {
                return;
            };
            let Some(dlg) = dialog_weak.upgrade() else {
                return;
            };
            let Some(path) = file.path() else {
                dlg.show_local_install_error(
                    &crate::i18n::tr("Could Not Open Package"),
                    &crate::i18n::tr("Please select a local file on your computer."),
                );
                return;
            };
            dlg.save_last_local_module_dir(&path);
            dlg.handle_local_package_selected(path);
        });
    }

    fn handle_local_package_selected(&self, archive_path: std::path::PathBuf) {
        let user_dir = SwordManager::user_sword_dir();
        self.set_local_install_busy(
            true,
            Some(&crate::i18n::tr("Validating package…")),
        );

        let dialog_weak = self.downgrade();
        glib::spawn_future_local(async move {
            let dest = user_dir.clone();
            let stage_res = gio::spawn_blocking(move || {
                if let Err(e) = std::fs::create_dir_all(&dest) {
                    return Err(crate::i18n::tr_fmt("Could not create SWORD directory: {}", &[&e.to_string()]));
                }
                repository::stage_local_module_package(&archive_path, &dest)
            })
            .await;

            let Some(dlg) = dialog_weak.upgrade() else {
                return;
            };

            let staged = match stage_res {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    warn!("Local module validation failed: {}", e);
                    dlg.set_local_install_busy(false, None);
                    dlg.show_local_install_error(
                        &crate::i18n::tr("Invalid Module Package"),
                        &e,
                    );
                    return;
                }
                Err(e) => {
                    warn!("Local module validation task failed: {:?}", e);
                    dlg.set_local_install_busy(false, None);
                    dlg.show_local_install_error(
                        &crate::i18n::tr("Installation Failed"),
                        &crate::i18n::tr("An unexpected error occurred while reading the package."),
                    );
                    return;
                }
            };

            let existing = dlg
                .imp()
                .sword_mgr
                .borrow()
                .as_ref()
                .and_then(|mgr| {
                    mgr.borrow()
                        .get_module_case_insensitive(&staged.module.name)
                        .cloned()
                });

            if let Some(existing_mod) = existing {
                dlg.set_local_install_busy(false, None);
                dlg.confirm_replace_local_module(staged, existing_mod);
            } else {
                dlg.commit_and_index_local_module(staged, None);
            }
        });
    }

    fn module_type_label(module_type: ModuleType) -> String {
        match module_type {
            ModuleType::Commentary => crate::i18n::tr("Commentary"),
            _ => crate::i18n::tr("Bible Translation"),
        }
    }

    fn confirm_replace_local_module(
        &self,
        staged: repository::StagedModulePackage,
        existing: ModuleInfo,
    ) {
        let incoming = &staged.module;
        let type_label = Self::module_type_label(incoming.module_type);
        let heading = crate::i18n::tr_fmt("{} Is Already Installed", &[existing.name.as_str()]);

        let body = if existing.version == incoming.version {
            crate::i18n::tr_fmt(
                "This {} (v{}) is already installed. Do you want to replace it with the selected package?",
                &[type_label.as_str(), existing.version.as_str()],
            )
        } else {
            crate::i18n::tr_fmt(
                "This {} is already installed (v{}). Do you want to replace it with the selected package (v{})?",
                &[
                    type_label.as_str(),
                    existing.version.as_str(),
                    incoming.version.as_str(),
                ],
            )
        };

        let alert = adw::AlertDialog::new(Some(&heading), Some(&body));
        alert.add_responses(&[
            ("cancel", &crate::i18n::tr("Cancel")),
            ("replace", &crate::i18n::tr("Replace")),
        ]);
        alert.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");

        let staged_slot = RefCell::new(Some(staged));
        let dialog_weak = self.downgrade();
        alert.connect_response(None, move |_, response| {
            let staged_opt = staged_slot.borrow_mut().take();
            if response == "replace" {
                if let (Some(dlg), Some(staged)) = (dialog_weak.upgrade(), staged_opt) {
                    dlg.commit_and_index_local_module(staged, Some(existing.clone()));
                }
            }
            // Otherwise `staged_opt` drops here and removes the staging directory automatically.
        });
        alert.present(Some(self));
    }

    fn commit_and_index_local_module(
        &self,
        staged: repository::StagedModulePackage,
        existing: Option<ModuleInfo>,
    ) {
        let Some(mgr_rc) = self.imp().sword_mgr.borrow().clone() else {
            return;
        };

        let user_dir = SwordManager::user_sword_dir();
        let target_mod = staged.module.clone();
        let is_replacement = existing.is_some();
        let existing_name = existing.as_ref().map(|m| m.name.clone());
        let preserved_key = if target_mod.is_locked {
            existing_name
                .as_deref()
                .and_then(|name| mgr_rc.borrow().existing_cipher_key(name))
        } else {
            None
        };

        self.set_local_install_busy(
            true,
            Some(&crate::i18n::tr_fmt(
                "Installing {}…",
                &[target_mod.name.as_str()],
            )),
        );

        let committed = match repository::commit_staged_package(staged, &user_dir) {
            Ok(c) => c,
            Err(e) => {
                warn!("Failed to install local module {}: {}", target_mod.name, e);
                self.set_local_install_busy(false, None);
                self.show_local_install_error(
                    &crate::i18n::tr("Installation Failed"),
                    &e,
                );
                return;
            }
        };

        if let Some(ref key) = preserved_key {
            if let Ok(raw) = std::fs::read(&committed.conf_path) {
                let updated = crate::backend::sword::update_conf_cipher_key_bytes(&raw, key);
                let _ = std::fs::write(&committed.conf_path, &updated);
            }
        }

        let conf_path = committed.conf_path.clone();
        let requires_unlock = mgr_rc.borrow().conf_requires_unlock(&conf_path);
        if requires_unlock {
            let registered_name = {
                let mut mgr = mgr_rc.borrow_mut();
                if let Some(ref old_name) = existing_name {
                    mgr.remove_stale_user_conf(old_name, &target_mod.name, &conf_path);
                }
                mgr.register_conf(&conf_path)
                    .map(|m| m.name)
                    .unwrap_or_else(|| target_mod.name.clone())
            };
            committed.finish();
            self.set_local_install_busy(false, None);
            self.refresh_installed_lists();
            self.populate_remote_catalog();
            self.emit_by_name::<()>("module-installed", &[&registered_name]);
            self.present_unlock_dialog(registered_name.clone());
            info!(
                "Installed local encrypted module {}; awaiting unlock key",
                registered_name
            );
            return;
        }

        let mut data_paths = mgr_rc.borrow().data_paths().to_vec();
        if !data_paths.contains(&user_dir) {
            data_paths.insert(0, user_dir.clone());
        }

        let mod_name = target_mod.name.clone();
        let mod_type = target_mod.module_type;
        let dialog_weak = self.downgrade();

        glib::spawn_future_local(async move {
            let idx_name = mod_name.clone();
            let index_res = gio::spawn_blocking(move || match mod_type {
                ModuleType::Bible => {
                    crate::backend::bible_db::BibleDb::reindex_module(&idx_name, &data_paths)
                }
                ModuleType::Commentary => {
                    crate::backend::commentary_db::CommentaryDb::reindex_module(
                        &idx_name,
                        &data_paths,
                    )
                }
                _ => Ok(()),
            })
            .await;

            let Some(dlg) = dialog_weak.upgrade() else {
                match index_res {
                    Ok(Ok(())) => committed.finish(),
                    _ => committed.rollback(),
                }
                return;
            };

            match index_res {
                Ok(Ok(())) => {
                    {
                        let mut mgr = mgr_rc.borrow_mut();
                        if let Some(ref old_name) = existing_name {
                            mgr.remove_stale_user_conf(old_name, &mod_name, &conf_path);
                        }
                        mgr.register_conf(&conf_path);
                    }
                    committed.finish();
                    dlg.set_local_install_busy(false, None);
                    dlg.refresh_installed_lists();
                    dlg.populate_remote_catalog();
                    dlg.emit_by_name::<()>("module-installed", &[&mod_name]);

                    let type_label = Self::module_type_label(mod_type);
                    let toast_msg = if is_replacement {
                        crate::i18n::tr_fmt(
                            "Updated {} ({})",
                            &[mod_name.as_str(), type_label.as_str()],
                        )
                    } else {
                        crate::i18n::tr_fmt(
                            "Installed {} ({})",
                            &[mod_name.as_str(), type_label.as_str()],
                        )
                    };
                    dlg.show_toast(&toast_msg);
                    info!("Successfully installed local module: {} ({:?})", mod_name, mod_type);
                }
                Ok(Err(e)) => {
                    warn!("Indexing failed for local module {}: {}", mod_name, e);
                    committed.rollback();
                    dlg.set_local_install_busy(false, None);
                    let msg = if is_replacement {
                        crate::i18n::tr_fmt(
                            "Could not index this package ({}). Your previously installed module was kept.",
                            &[e.as_str()],
                        )
                    } else {
                        crate::i18n::tr_fmt("Could not index this package: {}", &[e.as_str()])
                    };
                    dlg.show_local_install_error(&crate::i18n::tr("Installation Failed"), &msg);
                }
                Err(e) => {
                    warn!("Task error during local module indexing for {}: {:?}", mod_name, e);
                    committed.rollback();
                    dlg.set_local_install_busy(false, None);
                    let msg = if is_replacement {
                        crate::i18n::tr(
                            "An unexpected error occurred while indexing. Your previously installed module was kept.",
                        )
                    } else {
                        crate::i18n::tr("An unexpected error occurred while indexing this package.")
                    };
                    dlg.show_local_install_error(&crate::i18n::tr("Installation Failed"), &msg);
                }
            }
        });
    }

    fn setup_search(&self) {
        let imp = self.imp();
        let dialog_weak = self.downgrade();
        imp.remote_search_entry.connect_search_changed(move |_| {
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.apply_search_filter();
            }
        });
    }

    fn apply_search_filter(&self) {
        let imp = self.imp();
        let query = imp.remote_search_entry.text().trim().to_lowercase();
        for (row_widget, haystack) in imp.catalog_rows.borrow().iter() {
            let visible = query.is_empty() || haystack.contains(&query);
            row_widget.set_visible(visible);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_navigation_pages_are_localized() {
        crate::ui::run_gtk_test(|| {
            let dlg = SpathaModuleManager::default();
            dlg.localize_template("es");
            let imp = dlg.imp();
            let es = |s| crate::i18n::tr_for_lang("es", s);

            assert_eq!(imp.hub_installed_row.title().as_str(), es("Installed"));
            assert_eq!(imp.install_local_row.title().as_str(), es("Install from File…"));
            assert_eq!(imp.network_allow_btn.label().unwrap().as_str(), es("Allow Network Access"));
            assert_eq!(imp.sources_network_allow_btn.label().unwrap().as_str(), es("Allow Network Access"));
            assert_eq!(imp.sources_network_decline_btn.label().unwrap().as_str(), es("Stay Offline"));
            let pages = imp.mod_stack.pages();
            let titles: Vec<String> = (0..pages.n_items())
                .filter_map(|i| pages.item(i).and_downcast::<adw::ViewStackPage>())
                .filter_map(|p| p.title().map(|t| t.to_string()))
                .collect();
            assert_eq!(
                titles,
                ["Installed", "Download", "Repositories", "Preferences"].map(es)
            );
        });
    }

    #[test]
    fn test_no_hardcoded_catalog_and_cache_reloads_after_approval() {
        crate::ui::run_gtk_test(|| {
            let temp = std::env::temp_dir().join(format!(
                "spatha-ui-cache-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let cache_path = temp.join("catalog_cache.json");

            let dlg = SpathaModuleManager::default();
            dlg.set_catalog_cache_path(cache_path.clone());

            // Approving with no cache leaves the catalog empty (no hardcoded Bible list)
            dlg.set_network_access_approved(true);
            assert!(dlg.imp().available_modules.borrow().is_empty());

            // Save a cached catalog entry and confirm it loads immediately upon approval
            let cached = vec![RemoteModule {
                name: "CachedBible".to_string(),
                description: "Cached Test Bible".to_string(),
                module_type: ModuleType::Bible,
                language: "en".to_string(),
                version: "1.0".to_string(),
                install_size: None,
                repository: "CrossWire".to_string(),
                is_locked: false,
                unlock_info: None,
            }];
            repository::save_catalog_cache_to(&cache_path, &cached).unwrap();

            // Revoking removes the cache file; recreate it before re-approving to simulate next run
            dlg.set_network_access_approved(false);
            assert!(!cache_path.exists());
            assert!(dlg.imp().available_modules.borrow().is_empty());

            repository::save_catalog_cache_to(&cache_path, &cached).unwrap();
            dlg.set_network_access_approved(true);
            let loaded = dlg.imp().available_modules.borrow();
            assert_eq!(loaded.len(), 1);
            assert_eq!(loaded[0].name, "CachedBible");
            drop(loaded);

            dlg.set_network_access_approved(false);
            assert!(!cache_path.exists());
            let _ = std::fs::remove_dir_all(&temp);
        });
    }

    #[test]
    fn test_module_manager_commentary_tabs_and_installed_layout() {
        crate::ui::run_gtk_test(|| {
            let dlg = SpathaModuleManager::default();
            let imp = dlg.imp();

            let pages = imp.mod_stack.pages();
            let mut page_info: Vec<(Option<String>, Option<String>)> = Vec::new();
            for i in 0..pages.n_items() {
                if let Some(page) = pages.item(i).and_downcast::<adw::ViewStackPage>() {
                    page_info.push((
                        page.name().map(|s| s.to_string()),
                        page.title().map(|s| s.to_string()),
                    ));
                }
            }
            assert_eq!(
                page_info,
                vec![
                    (Some("installed".into()), Some("Installed".into())),
                    (Some("catalog".into()), Some("Download".into())),
                    (Some("sources".into()), Some("Repositories".into())),
                    (Some("preferences".into()), Some("Preferences".into())),
                ]
            );
            assert!(
                imp.mod_stack.child_by_name("commentaries_catalog").is_none(),
                "Download Commentaries must no longer be a separate top-level tab"
            );

            // Installed tab contains commentaries list below Bibles list and a single local install control
            assert!(imp.installed_bibles_list.first_child().is_some());
            assert!(imp.installed_commentaries_list.first_child().is_some());
            assert!(imp.install_local_row.is_activatable());
            assert!(imp.install_local_row.title().contains("Install from File"));
            assert!(imp.install_local_row.subtitle().unwrap_or_default().contains(".zip"));
            assert!(imp.install_local_row.subtitle().unwrap_or_default().contains(".tar.gz"));

            // Switching directly to Commentary Download opens unified Download tab with Commentaries active
            dlg.show_tab("commentaries_catalog");
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("catalog"));
            assert_eq!(dlg.active_download_type(), ModuleType::Commentary);
            assert!(imp.download_commentaries_btn.is_active());
            assert!(!imp.download_bibles_btn.is_active());
            assert_eq!(
                imp.remote_modules_group.title().as_str(),
                "Available Commentaries"
            );

            // Toggling back to Bibles updates category and headings
            imp.download_bibles_btn.set_active(true);
            assert_eq!(dlg.active_download_type(), ModuleType::Bible);
            assert_eq!(
                imp.remote_modules_group.title().as_str(),
                "Available Bible Translations"
            );

            // Switching to Preferences tab works
            dlg.show_tab("preferences");
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("preferences"));
        });
    }

    fn collect_icon_names(widget: &gtk::Widget, out: &mut Vec<String>) {
        if let Some(img) = widget.downcast_ref::<gtk::Image>() {
            if let Some(name) = img.icon_name() {
                out.push(name.to_string());
            }
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            collect_icon_names(&c, out);
            child = c.next_sibling();
        }
    }

    #[test]
    fn test_module_manager_shows_padlock_for_encrypted_bibles_and_commentaries() {
        crate::ui::run_gtk_test(|| {
            let temp = std::env::temp_dir().join(format!(
                "spatha-ui-lock-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
            ));
            let modsd = temp.join("mods.d");
            std::fs::create_dir_all(&modsd).unwrap();
            let locked_bible_conf = modsd.join("lockedbible.conf");
            std::fs::write(
                &locked_bible_conf,
                "[LockedBible]\nModDrv=zText\nDataPath=./modules/texts/ztext/lockedbible/\nLang=en\nCipherKey=\nDescription=Locked Test Bible\n",
            )
            .unwrap();
            let unlocked_com_conf = modsd.join("unlockedcom.conf");
            std::fs::write(
                &unlocked_com_conf,
                "[UnlockedCom]\nModDrv=zCom\nDataPath=./modules/comments/zcom/unlockedcom/\nLang=en\nCipherKey=SecretKey123\nUnlockInfo=https://example.org/buy\nDescription=Unlocked Paywalled Commentary\n",
            )
            .unwrap();

            let mgr = SwordManager::isolated_for_test(temp.join("state"));
            let dlg = SpathaModuleManager::new(Rc::new(RefCell::new(mgr)));
            dlg.set_catalog_cache_path(temp.join("catalog_cache.json"));
            dlg.set_network_access_approved(true);
            let imp = dlg.imp();

            // Register installed encrypted modules into SwordManager
            {
                let mgr_rc = imp.sword_mgr.borrow().clone().unwrap();
                let mut mgr = mgr_rc.borrow_mut();
                mgr.register_conf(&locked_bible_conf);
                mgr.register_conf(&unlocked_com_conf);
            }
            dlg.refresh_installed_lists();

            // Inject an encrypted remote commentary and Bible into catalog
            {
                let mut avail = imp.available_modules.borrow_mut();
                avail.push(RemoteModule {
                    name: "NET".to_string(),
                    description: "New English Translation".to_string(),
                    module_type: ModuleType::Bible,
                    language: "en".to_string(),
                    version: "1.0".to_string(),
                    install_size: None,
                    repository: "Bible.org".to_string(),
                    is_locked: true,
                    unlock_info: Some("https://store.bible.org/store/product/108".to_string()),
                });
                avail.push(RemoteModule {
                    name: "NETnotes".to_string(),
                    description: "NET Bible Notes".to_string(),
                    module_type: ModuleType::Commentary,
                    language: "en".to_string(),
                    version: "1.0".to_string(),
                    install_size: None,
                    repository: "Bible.org".to_string(),
                    is_locked: true,
                    unlock_info: Some("https://store.bible.org/store/product/108".to_string()),
                });
            }
            dlg.recompute_language_lists(true);
            dlg.populate_remote_catalog();

            // Remote Bibles list has NET with locked padlock icon
            dlg.set_download_category(ModuleType::Bible);
            let mut remote_bible_icons = Vec::new();
            collect_icon_names(imp.remote_modules_list.upcast_ref(), &mut remote_bible_icons);
            assert!(
                remote_bible_icons.iter().any(|n| n == "changes-prevent-symbolic"),
                "Remote Bible catalog must show closed padlock for encrypted Bible, got {:?}",
                remote_bible_icons
            );

            // Installed Bibles list has closed padlock for LockedBible
            let mut inst_bible_icons = Vec::new();
            collect_icon_names(imp.installed_bibles_list.upcast_ref(), &mut inst_bible_icons);
            assert!(
                inst_bible_icons.iter().any(|n| n == "changes-prevent-symbolic"),
                "Installed Bibles list must show closed padlock for locked Bible, got {:?}",
                inst_bible_icons
            );

            // Installed Commentaries list has open padlock + key button for UnlockedCom
            let mut inst_com_icons = Vec::new();
            collect_icon_names(imp.installed_commentaries_list.upcast_ref(), &mut inst_com_icons);
            assert!(
                inst_com_icons.iter().any(|n| n == "changes-allow-symbolic"),
                "Installed Commentaries list must show open padlock for unlocked paywalled commentary, got {:?}",
                inst_com_icons
            );
            assert!(
                inst_com_icons.iter().any(|n| n == "dialog-password-symbolic"),
                "Installed unlocked paywalled commentary must expose key-update button"
            );

            // Search filtering by "locked" keeps encrypted rows visible and hides unencrypted ones
            imp.remote_search_entry.set_text("locked");
            dlg.apply_search_filter();
            let visible_count = imp
                .catalog_rows
                .borrow()
                .iter()
                .filter(|(w, _)| w.is_visible())
                .count();
            assert!(visible_count >= 1);
            assert!(imp
                .catalog_rows
                .borrow()
                .iter()
                .all(|(w, h)| w.is_visible() == h.contains("locked")));

            // Clear search and switch to Commentaries category; remote Commentaries list has NETnotes with locked padlock icon
            imp.remote_search_entry.set_text("");
            dlg.set_download_category(ModuleType::Commentary);
            let mut remote_com_icons = Vec::new();
            collect_icon_names(imp.remote_modules_list.upcast_ref(), &mut remote_com_icons);
            assert!(
                remote_com_icons.iter().any(|n| n == "changes-prevent-symbolic"),
                "Remote Commentary catalog must show closed padlock for encrypted commentary, got {:?}",
                remote_com_icons
            );

            let _ = std::fs::remove_dir_all(&temp);
        });
    }

    #[test]
    fn test_resolve_unlock_info_falls_back_to_remote_catalog() {
        crate::ui::run_gtk_test(|| {
            let temp = std::env::temp_dir().join(format!(
                "spatha-ui-unlock-info-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
            ));
            let mgr = SwordManager::isolated_for_test(temp.join("state"));
            let dlg = SpathaModuleManager::new(Rc::new(RefCell::new(mgr)));
            dlg.set_catalog_cache_path(temp.join("catalog_cache.json"));
            dlg.set_network_access_approved(true);
            let imp = dlg.imp();

            let catalog_unlock = "Please visit the online store of bible.org to purchase an unlock key: <a href=\"https://store.bible.org/store/product/108\">NET Bible</a>";
            imp.available_modules.borrow_mut().push(RemoteModule {
                name: "NETnotes".to_string(),
                description: "NET Bible Footnotes".to_string(),
                module_type: ModuleType::Commentary,
                language: "en".to_string(),
                version: "1.0.1".to_string(),
                install_size: None,
                repository: "Bible.org".to_string(),
                is_locked: true,
                unlock_info: Some(catalog_unlock.to_string()),
            });

            // Installed module whose local .conf lacked UnlockInfo= falls back to catalog unlock_info
            let mut installed_no_ui = ModuleInfo::new(
                "NETnotes",
                "NET Bible Footnotes",
                ModuleType::Commentary,
                "en",
            );
            installed_no_ui.is_encrypted = true;
            installed_no_ui.is_locked = true;
            installed_no_ui.unlock_info = None;

            let resolved = dlg.resolve_unlock_info_for_module(&installed_no_ui);
            assert_eq!(resolved.as_deref(), Some(catalog_unlock));

            let parsed = crate::backend::cipher::parse_unlock_info(resolved.as_deref().unwrap());
            assert_eq!(
                parsed.text,
                "Please visit the online store of bible.org to purchase an unlock key."
            );
            assert_eq!(
                parsed.url.as_deref(),
                Some("https://store.bible.org/store/product/108")
            );

            // Local UnlockInfo takes precedence when present
            let mut installed_with_ui = installed_no_ui.clone();
            installed_with_ui.unlock_info = Some("Custom local info".to_string());
            assert_eq!(
                dlg.resolve_unlock_info_for_module(&installed_with_ui).as_deref(),
                Some("Custom local info")
            );

            let _ = std::fs::remove_dir_all(&temp);
        });
    }

    #[test]
    fn test_last_local_module_dir_persistence_and_validation() {
        crate::ui::run_gtk_test(|| {
            let dlg = SpathaModuleManager::default();
            assert_eq!(dlg.last_local_module_dir(), None);

            let temp = std::env::temp_dir().join(format!(
                "spatha-last-dir-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&temp).unwrap();
            let archive = temp.join("ASV.zip");

            dlg.save_last_local_module_dir(&archive);
            assert_eq!(dlg.last_local_module_dir().as_deref(), Some(temp.as_path()));

            // Removing the directory falls back cleanly to None
            let _ = std::fs::remove_dir_all(&temp);
            assert_eq!(dlg.last_local_module_dir(), None);
        });
    }

    #[test]
    fn test_network_access_permission_flow_and_revocation() {
        crate::ui::run_gtk_test(|| {
            let temp = std::env::temp_dir().join(format!(
                "spatha-network-flow-test-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let cache_path = temp.join("catalog_cache.json");

            let dlg = SpathaModuleManager::default();
            dlg.set_catalog_cache_path(cache_path.clone());
            let imp = dlg.imp();

            // Fail closed by default: no network access, no repositories, no catalog rows
            assert!(!dlg.is_network_access_approved());
            assert!(!repository::is_network_access_approved());
            assert_eq!(
                imp.catalog_stack.visible_child_name().as_deref(),
                Some("permission")
            );
            assert_eq!(
                imp.sources_stack.visible_child_name().as_deref(),
                Some("permission")
            );
            assert!(imp.available_modules.borrow().is_empty());
            assert!(imp.remote_modules_list.first_child().is_none());
            assert!(imp.repositories_list.first_child().is_none());

            // Backend download_bytes must refuse without opening any network connection
            let blocked_res = glib::MainContext::default().block_on(repository::download_bytes(
                "https://crosswire.org/ftpmirror/pub/sword/raw/mods.d.tar.gz",
                |_, _| {},
            ));
            assert!(blocked_res.is_err());
            assert!(blocked_res
                .unwrap_err()
                .contains("Network access blocked"));

            // Warning page contains the anti-persecution warning text and matches on Repositories tab
            let status_page = imp
                .catalog_stack
                .child_by_name("permission")
                .and_downcast::<adw::StatusPage>()
                .expect("permission child should be AdwStatusPage");
            let warning_text = status_page
                .description()
                .unwrap_or_default()
                .to_string();
            assert!(warning_text.contains("persecuted country"));
            assert!(warning_text.contains("should NOT download Bibles/Commentaries"));

            let sources_status_page = imp
                .sources_stack
                .child_by_name("permission")
                .and_downcast::<adw::StatusPage>()
                .expect("sources permission child should be AdwStatusPage");
            assert_eq!(sources_status_page.icon_name(), status_page.icon_name());
            assert_eq!(sources_status_page.title(), status_page.title());
            assert_eq!(sources_status_page.description(), status_page.description());
            assert!(sources_status_page.has_css_class("network-warning-page"));

            // Clicking "Stay Offline" on Repositories keeps permission false and returns to Installed tab
            dlg.show_tab("sources");
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("sources"));
            assert_eq!(
                imp.sources_stack.visible_child_name().as_deref(),
                Some("permission")
            );
            imp.sources_network_decline_btn.emit_clicked();
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("installed"));
            assert!(!dlg.is_network_access_approved());
            assert!(!repository::is_network_access_approved());
            assert!(imp.repositories_list.first_child().is_none());

            // Clicking "Stay Offline" on Download keeps permission false and returns to Installed tab
            dlg.show_tab("catalog");
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("catalog"));
            imp.network_decline_btn.emit_clicked();
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("installed"));
            assert!(!dlg.is_network_access_approved());
            assert!(!repository::is_network_access_approved());
            assert!(imp.repositories_list.first_child().is_none());

            // Approving network access persists in GSettings and reveals Download & Repositories
            // Without any cache or live fetch, no hardcoded Bibles are injected.
            dlg.set_network_access_approved(true);
            assert!(dlg.is_network_access_approved());
            assert!(repository::is_network_access_approved());
            assert!(imp.settings.boolean("network-access-approved"));
            assert_eq!(
                imp.catalog_stack.visible_child_name().as_deref(),
                Some("content")
            );
            assert_eq!(
                imp.sources_stack.visible_child_name().as_deref(),
                Some("content")
            );
            assert!(imp.available_modules.borrow().is_empty());
            assert!(imp.repositories_list.first_child().is_some());
            assert!(imp.remote_modules_list.first_child().is_some()); // status row

            // A new Module Manager instance remembers the approval without showing the warning
            let dlg2 = SpathaModuleManager::default();
            dlg2.set_catalog_cache_path(temp.join("catalog_cache_2.json"));
            assert!(dlg2.is_network_access_approved());
            assert_eq!(
                dlg2.imp().catalog_stack.visible_child_name().as_deref(),
                Some("content")
            );
            assert_eq!(
                dlg2.imp().sources_stack.visible_child_name().as_deref(),
                Some("content")
            );

            // Resetting the GSettings key (as Preferences "Show Again" does) immediately revokes,
            // deletes the cache file, and hides all repositories and catalog entries in open dialogs
            repository::save_catalog_cache_to(&cache_path, &[]).unwrap();
            assert!(cache_path.exists());
            let _ = imp.settings.set_boolean("network-access-approved", false);
            assert!(!cache_path.exists());
            assert!(!dlg.is_network_access_approved());
            assert!(!dlg2.is_network_access_approved());
            assert!(!repository::is_network_access_approved());
            assert_eq!(
                imp.catalog_stack.visible_child_name().as_deref(),
                Some("permission")
            );
            assert_eq!(
                imp.sources_stack.visible_child_name().as_deref(),
                Some("permission")
            );
            assert!(imp.available_modules.borrow().is_empty());
            assert!(imp.remote_modules_list.first_child().is_none());
            assert!(imp.repositories_list.first_child().is_none());

            // Clicking the Allow button directly on the Download tab grants permission
            // (revoke again immediately before main loop iterates so no socket is opened)
            dlg.show_tab("catalog");
            imp.network_allow_btn.emit_clicked();
            assert!(dlg.is_network_access_approved());
            assert_eq!(
                imp.catalog_stack.visible_child_name().as_deref(),
                Some("content")
            );
            let _ = imp.settings.set_boolean("network-access-approved", false);
            assert!(!repository::is_network_access_approved());
            let ctx = glib::MainContext::default();
            while ctx.iteration(false) {}
            assert_eq!(
                imp.catalog_stack.visible_child_name().as_deref(),
                Some("permission")
            );

            // Clicking the Allow button directly on the Repositories tab grants permission
            // (revoke again immediately before main loop iterates so no socket is opened)
            dlg.show_tab("sources");
            imp.sources_network_allow_btn.emit_clicked();
            assert!(dlg.is_network_access_approved());
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("sources"));
            assert_eq!(
                imp.sources_stack.visible_child_name().as_deref(),
                Some("content")
            );
            assert_eq!(
                imp.catalog_stack.visible_child_name().as_deref(),
                Some("content")
            );
            assert!(imp.repositories_list.first_child().is_some());
            let _ = imp.settings.set_boolean("network-access-approved", false);
            assert!(!repository::is_network_access_approved());
            while ctx.iteration(false) {}
            assert_eq!(
                imp.sources_stack.visible_child_name().as_deref(),
                Some("permission")
            );

            let _ = std::fs::remove_dir_all(&temp);
        });
    }

    #[test]
    fn test_narrow_hub_navigation_and_min_widths() {
        crate::ui::run_gtk_test(|| {
            let mgr = Rc::new(RefCell::new(SwordManager::new()));
            let dlg = SpathaModuleManager::new(mgr.clone());
            let imp = dlg.imp();

            // Wide mode starts on detail_page with no hub underneath.
            assert!(!dlg.is_narrow());
            assert!(!dlg.is_showing_hub());
            assert_eq!(
                imp.nav_view.visible_page().and_then(|p| p.tag()).as_deref(),
                Some("detail")
            );
            assert!(imp.nav_view.previous_page(&imp.detail_page.get()).is_none());

            // Entering narrow mode without an explicit tab lands on the Hub.
            dlg.apply_narrow_mode(true);
            assert!(dlg.is_narrow());
            assert!(dlg.is_showing_hub());
            assert_eq!(
                imp.hub_installed_row.title().as_str(),
                crate::i18n::tr("Installed").as_str()
            );
            assert!(!imp.hub_installed_row.subtitle().unwrap_or_default().is_empty());
            assert_eq!(
                imp.hub_sources_row.subtitle().as_deref(),
                Some(crate::i18n::tr("Safety warning required").as_str())
            );

            // Activating a Hub row pushes detail_page onto the NavigationView.
            ActionRowExt::activate(&*imp.hub_preferences_row);
            assert!(
                !dlg.is_showing_hub(),
                "expected detail_page after hub activation; tab={:?}, visible={:?}",
                dlg.visible_tab_name(),
                imp.nav_view.visible_page().and_then(|p| p.tag())
            );
            assert_eq!(dlg.visible_tab_name().as_deref(), Some("preferences"));
            assert_eq!(
                imp.detail_page.title().as_str(),
                crate::i18n::tr("Preferences").as_str()
            );
            assert!(imp.nav_view.previous_page(&imp.detail_page.get()).is_some());

            // Returning to wide mode replaces the stack with detail_page alone (no back button).
            dlg.apply_narrow_mode(false);
            assert!(!dlg.is_narrow());
            assert!(!dlg.is_showing_hub());
            assert!(imp.nav_view.previous_page(&imp.detail_page.get()).is_none());

            // Opening directly with show_tab("preferences") before entering narrow mode
            // lands straight on detail_page with hub_page underneath for Back navigation.
            let direct_dlg = SpathaModuleManager::new(mgr);
            let direct_imp = direct_dlg.imp();
            direct_dlg.show_tab("preferences");
            direct_dlg.apply_narrow_mode(true);
            assert!(!direct_dlg.is_showing_hub());
            assert_eq!(direct_dlg.visible_tab_name().as_deref(), Some("preferences"));
            assert!(direct_imp
                .nav_view
                .previous_page(&direct_imp.detail_page.get())
                .is_some());

            // Minimum horizontal widths for Hub, Download warning, and all tabs must fit 360dp.
            let (hub_min, _, _, _) = direct_imp.hub_page.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                hub_min <= 360,
                "hub_page min width {hub_min}px exceeds 360dp"
            );
            // Simulate breakpoint stacking of network_btns_box and sources_network_btns_box
            direct_imp.network_btns_box.set_orientation(gtk::Orientation::Vertical);
            direct_imp
                .sources_network_btns_box
                .set_orientation(gtk::Orientation::Vertical);
            for tab in ["installed", "catalog", "sources", "preferences"] {
                direct_dlg.show_tab(tab);
                let (w_min, _, _, _) = direct_imp.mod_stack.measure(gtk::Orientation::Horizontal, -1);
                assert!(
                    w_min <= 360,
                    "tab '{tab}' min width {w_min}px exceeds 360dp"
                );
            }
            // Also check unlocked Download / Repositories content pages.
            direct_imp.catalog_stack.set_visible_child_name("content");
            direct_imp.sources_stack.set_visible_child_name("content");
            for tab in ["catalog", "sources"] {
                direct_dlg.show_tab(tab);
                let (w_min, _, _, _) = direct_imp.mod_stack.measure(gtk::Orientation::Horizontal, -1);
                assert!(
                    w_min <= 360,
                    "unlocked tab '{tab}' min width {w_min}px exceeds 360dp"
                );
            }
            // Also check detail_page itself with narrow header title-widget swapped in.
            direct_imp.header_bar.set_title_widget(Some(&adw::WindowTitle::builder().title("Preferences").build()));
            let (detail_min, _, _, _) = direct_imp.detail_page.measure(gtk::Orientation::Horizontal, -1);
            assert!(
                detail_min <= 360,
                "detail_page min width {detail_min}px exceeds 360dp"
            );
        });
    }
}
