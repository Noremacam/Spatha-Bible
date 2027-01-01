pub mod accent;
pub mod commentary_panel;
pub mod language_row;
pub mod module_manager;
pub mod notes_manager_dialog;
pub mod passage_picker;
pub mod reader;
pub mod search_dialog;
pub mod study_panel;
pub mod verse_of_the_day_dialog;

pub use commentary_panel::SpathaCommentaryPanel;
pub use module_manager::SpathaModuleManager;
pub use notes_manager_dialog::SpathaNotesManagerDialog;
pub use passage_picker::SpathaPassagePicker;
pub use reader::{AdjacentChapterData, ReaderColorScheme, SpathaReaderView};
pub use search_dialog::SpathaSearchDialog;
pub use study_panel::SpathaStudyPanel;
pub use verse_of_the_day_dialog::SpathaVerseOfTheDayDialog;

pub fn a11y_interface_settings() -> Option<gtk::gio::Settings> {
    let schema = gtk::gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.a11y.interface", true))?;
    schema
        .has_key("reduced-motion")
        .then(|| gtk::gio::Settings::new("org.gnome.desktop.a11y.interface"))
}

/// Returns whether the desktop "reduced motion" accessibility preference is enabled.
///
/// Checks GTK 4.22+'s `GtkSettings:gtk-interface-reduced-motion` property first
/// (matching GNOME's Accessibility → Reduced Animation / Reduced Motion setting),
/// and falls back to `org.gnome.desktop.a11y.interface`'s `reduced-motion` key on
/// older GTK versions.
pub fn prefers_reduced_motion() -> bool {
    use adw::prelude::*;
    use gtk::glib;

    if let Some(settings) = gtk::Settings::default() {
        if settings.find_property("gtk-interface-reduced-motion").is_some() {
            let value = settings.property_value("gtk-interface-reduced-motion");
            if let Some((_, enum_value)) = glib::EnumValue::from_value(&value) {
                return enum_value.nick() == "reduce";
            }
        }
    }

    if let Some(a11y_settings) = a11y_interface_settings() {
        return a11y_settings.string("reduced-motion") == "reduce";
    }

    false
}

/// Returns whether the desktop "high contrast" accessibility preference is enabled.
///
/// Checks `AdwStyleManager:high-contrast` (GNOME Accessibility → High Contrast) as well
/// as GTK 4.22+'s `GtkSettings:gtk-interface-contrast` (`"more"`) when available.
pub fn prefers_high_contrast() -> bool {
    use adw::prelude::*;
    use gtk::glib;

    if adw::StyleManager::default().is_high_contrast() {
        return true;
    }

    if let Some(settings) = gtk::Settings::default() {
        if settings.find_property("gtk-interface-contrast").is_some() {
            let value = settings.property_value("gtk-interface-contrast");
            if let Some((_, enum_value)) = glib::EnumValue::from_value(&value) {
                return enum_value.nick() == "more";
            }
        }
    }

    false
}

/// Returns whether what's behind a popover on `display` can be blurred.
///
/// Popovers are separate surfaces, so `backdrop-filter` can't see the window beneath them.
/// GTK 4.23.3+ asks the Wayland compositor for that blur instead, which needs
/// `ext-background-effect` support there too (GNOME Shell 51+). A Flatpak brings its own GTK
/// but not the compositor, so check both. Without blur, a translucent popover would show
/// sharp text through it.
pub fn popovers_can_blur(display: &gtk::gdk::Display) -> bool {
    use gtk::prelude::*;

    gtk_requests_popover_blur((
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version(),
    )) && display
        .downcast_ref::<gdk_wayland::WaylandDisplay>()
        .is_some_and(|d| d.query_registry("ext_background_effect_manager_v1"))
}

fn gtk_requests_popover_blur(gtk_version: (u32, u32, u32)) -> bool {
    gtk_version >= (4, 23, 3)
}

/// Lets Ctrl+W close an `adw::Dialog`, matching the usual GNOME
/// "close this window" shortcut. The shortcut fires while focus is
/// anywhere inside the dialog.
pub fn add_close_shortcut(dialog: &impl gtk::prelude::IsA<adw::Dialog>) {
    use adw::prelude::*;
    use gtk::glib;

    let controller = gtk::ShortcutController::new();
    let action = gtk::CallbackAction::new(|widget, _| {
        if let Some(dialog) = widget.downcast_ref::<adw::Dialog>() {
            dialog.close();
        }
        glib::Propagation::Stop
    });
    controller.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>w"),
        Some(action),
    ));
    dialog.as_ref().add_controller(controller);
}

#[cfg(target_os = "linux")]
#[link(name = "fontconfig")]
extern "C" {
    fn FcConfigGetCurrent() -> *mut std::ffi::c_void;
    fn FcConfigAppFontAddFile(
        config: *mut std::ffi::c_void,
        file: *const std::ffi::c_char,
    ) -> std::ffi::c_int;
}

/// Converts a WOFF1 font container into an SFNT (OTF/TTF) font binary so
/// Fontconfig/Pango can load and render it.
fn woff1_to_sfnt(data: &[u8]) -> Option<Vec<u8>> {
    use flate2::read::ZlibDecoder;
    use std::io::Read;

    if data.len() < 44 || &data[0..4] != b"wOFF" {
        return None;
    }
    let flavor = u32::from_be_bytes(data[4..8].try_into().ok()?);
    let num_tables = u16::from_be_bytes(data[12..14].try_into().ok()?) as usize;
    if data.len() < 44 + num_tables * 20 {
        return None;
    }

    let mut tables = Vec::with_capacity(num_tables);
    for i in 0..num_tables {
        let base = 44 + i * 20;
        let tag = &data[base..base + 4];
        let offset = u32::from_be_bytes(data[base + 4..base + 8].try_into().ok()?) as usize;
        let comp_len = u32::from_be_bytes(data[base + 8..base + 12].try_into().ok()?) as usize;
        let orig_len = u32::from_be_bytes(data[base + 12..base + 16].try_into().ok()?) as usize;
        let checksum = u32::from_be_bytes(data[base + 16..base + 20].try_into().ok()?);
        let end = offset.checked_add(comp_len)?;
        if end > data.len() {
            return None;
        }
        let raw = if comp_len < orig_len {
            let mut decoded = Vec::with_capacity(orig_len);
            ZlibDecoder::new(&data[offset..end])
                .read_to_end(&mut decoded)
                .ok()?;
            decoded
        } else {
            data[offset..end].to_vec()
        };
        tables.push((tag, checksum, orig_len as u32, raw));
    }

    let mut entry_selector = 0u16;
    while (1usize << (entry_selector + 1)) <= num_tables {
        entry_selector += 1;
    }
    let search_range = (1u16 << entry_selector) * 16;
    let range_shift = (num_tables as u16) * 16 - search_range;

    let body_offset = 12 + num_tables * 16;
    let mut out = Vec::with_capacity(body_offset + tables.iter().map(|t| t.3.len() + 4).sum::<usize>());
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&(num_tables as u16).to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut body = Vec::new();
    for (tag, checksum, orig_len, raw) in tables {
        let table_offset = (body_offset + body.len()) as u32;
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&table_offset.to_be_bytes());
        out.extend_from_slice(&orig_len.to_be_bytes());
        body.extend_from_slice(&raw);
        let pad = (4 - (raw.len() % 4)) % 4;
        body.resize(body.len() + pad, 0);
    }
    out.extend_from_slice(&body);
    Some(out)
}

pub const FONT_OPTIONS: [(&str, &str, &str); 6] = [
    ("System Default", "system", "font-opt-system"),
    ("Noto Serif (Serif)", "serif", "font-opt-serif"),
    ("Liberation Serif (Classic)", "classic-serif", "font-opt-classic-serif"),
    ("Inter (Sans-Serif)", "sans", "font-opt-sans"),
    (
        "Atkinson Hyperlegible (Sans-Serif)",
        "atkinson_hyperlegible",
        "font-opt-atkinson",
    ),
    (
        "OpenDyslexic (Dyslexia Friendly)",
        "dyslexic",
        "font-opt-dyslexic",
    ),
];

pub fn normalize_font_family(family: &str) -> &'static str {
    match family {
        "serif" => "serif",
        "classic-serif" => "classic-serif",
        "sans" => "sans",
        "atkinson_hyperlegible" | "atkinson-hyperlegible" => "atkinson_hyperlegible",
        "dyslexic" => "dyslexic",
        _ => "system",
    }
}

/// Builds a custom vertical list of font options where each option label is
/// rendered in its own typeface, returning the container and `(key, check_image)`
/// handles so callers can keep checkmarks synced with state changes.
pub fn build_font_picker_list<F>(
    current_font: &str,
    popover: &gtk::Popover,
    on_select: F,
) -> (gtk::Box, Vec<(&'static str, gtk::Image)>)
where
    F: Fn(&'static str) + 'static,
{
    use adw::prelude::*;
    use std::rc::Rc;

    let list = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(1)
        .build();
    list.add_css_class("spatha-font-picker-list");

    let on_select = Rc::new(on_select);
    let mut items = Vec::with_capacity(FONT_OPTIONS.len());

    for (label, key, css_class) in FONT_OPTIONS {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk::Align::Center)
            .build();

        let check = gtk::Image::builder()
            .icon_name("object-select-symbolic")
            .pixel_size(14)
            .valign(gtk::Align::Center)
            .can_target(false)
            .build();
        check.add_css_class("spatha-font-option-check");
        check.set_opacity(if current_font == key { 1.0 } else { 0.0 });

        let text_label = gtk::Label::builder()
            .label(&crate::i18n::tr(label))
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        text_label.add_css_class(css_class);

        row.append(&check);
        row.append(&text_label);

        let btn = gtk::Button::builder().child(&row).build();
        btn.add_css_class("flat");
        btn.add_css_class("spatha-font-option-btn");

        let cb = on_select.clone();
        let pop = popover.clone();
        btn.connect_clicked(move |_| {
            cb(key);
            pop.popdown();
        });

        items.push((key, check));
        list.append(&btn);
    }

    (list, items)
}

/// Builds the `Aa ▾` button content matching the headerbar and commentary font control groups.
pub fn build_font_menu_button_content() -> gtk::Box {
    use adw::prelude::*;

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(2)
        .valign(gtk::Align::Center)
        .halign(gtk::Align::Center)
        .build();

    let label = gtk::Label::new(Some("Aa"));
    label.add_css_class("spatha-font-menu-label");

    let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
    arrow.set_pixel_size(14);
    arrow.add_css_class("spatha-passage-arrow");

    content.append(&label);
    content.append(&arrow);
    content
}

/// Extracts the embedded OpenDyslexic `@font-face` CSS block from the reader template
/// so the commentary template can reuse it without duplicating the base64 payload.
pub fn extract_opendyslexic_font_face_css() -> Option<String> {
    use gtk::gio;

    let bytes = gio::resources_lookup_data(
        "/io/github/noremacam/Spatha/reader/template.html",
        gio::ResourceLookupFlags::NONE,
    )
    .ok()?;
    let html = std::str::from_utf8(&bytes).ok()?;
    let marker = "font-family: 'OpenDyslexic';";
    let marker_pos = html.find(marker)?;
    let start = html[..marker_pos].rfind("@font-face")?;
    let end = start + html[start..].find('}')? + 1;
    Some(html[start..end].to_string())
}

fn extract_opendyslexic_otf() -> Option<Vec<u8>> {
    use gtk::gio;
    use gtk::glib;

    let bytes = gio::resources_lookup_data(
        "/io/github/noremacam/Spatha/reader/template.html",
        gio::ResourceLookupFlags::NONE,
    )
    .ok()?;
    let html = std::str::from_utf8(&bytes).ok()?;
    let marker = "data:font/woff;base64,";
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    let end = rest.find('\'')?;
    let woff_bytes = glib::base64_decode(&rest[..end]);
    woff1_to_sfnt(&woff_bytes)
}

/// Registers Spatha's bundled fonts (Atkinson Hyperlegible and OpenDyslexic)
/// with Fontconfig so GTK/Pango widgets (e.g., the font dropdown and Verse of
/// the Day dialog) render them in their actual typefaces.
///
/// Must be called after registering gresources and before `adw::init()` / `gtk::init()`.
pub fn register_bundled_fonts() {
    use std::sync::Once;
    static REGISTER_ONCE: Once = Once::new();

    REGISTER_ONCE.call_once(|| {
        #[cfg(target_os = "linux")]
        {
            use gtk::{gio, glib};
            use std::ffi::CString;
            use std::fs;
            use std::os::unix::ffi::OsStrExt;

            let cache_dir = glib::user_cache_dir().join("spatha").join("fonts");
            let dir = if fs::create_dir_all(&cache_dir).is_ok() {
                cache_dir
            } else {
                let fallback = std::env::temp_dir().join("spatha-fonts");
                if fs::create_dir_all(&fallback).is_err() {
                    return;
                }
                fallback
            };

            let write_and_register = |filename: &str, bytes: &[u8]| {
                let path = dir.join(filename);
                let needs_write = fs::metadata(&path)
                    .map(|m| m.len() != bytes.len() as u64)
                    .unwrap_or(true);
                if needs_write && fs::write(&path, bytes).is_err() {
                    return;
                }
                if let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) {
                    unsafe {
                        let cfg = FcConfigGetCurrent();
                        if !cfg.is_null() {
                            let ok = FcConfigAppFontAddFile(cfg, c_path.as_ptr());
                            if ok == 0 {
                                tracing::warn!("Fontconfig failed to register {}", filename);
                            }
                        }
                    }
                }
            };

            if let Ok(bytes) = gio::resources_lookup_data(
                "/io/github/noremacam/Spatha/fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Regular.ttf",
                gio::ResourceLookupFlags::NONE,
            ) {
                write_and_register("AtkinsonHyperlegible-Regular.ttf", &bytes);
            }

            if let Some(otf_bytes) = extract_opendyslexic_otf() {
                write_and_register("OpenDyslexic-Regular.otf", &otf_bytes);
            }
        }
    });
}

#[cfg(test)]
pub fn run_gtk_test<F: FnOnce() + Send + 'static>(f: F) {
    use std::any::Any;
    use std::sync::{mpsc, Mutex, OnceLock};

    type Job = Box<dyn FnOnce() + Send + 'static>;
    type Reply = Result<(), Box<dyn Any + Send + 'static>>;

    static GTK_RUNNER: OnceLock<Mutex<mpsc::Sender<(Job, mpsc::Sender<Reply>)>>> = OnceLock::new();

    let sender = GTK_RUNNER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(Job, mpsc::Sender<Reply>)>();
        std::thread::spawn(move || {
            if std::env::var("GSETTINGS_SCHEMA_DIR").is_err() {
                for candidate in [
                    std::path::PathBuf::from("data"),
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data"),
                ] {
                    if candidate.join("gschemas.compiled").exists() {
                        std::env::set_var("GSETTINGS_SCHEMA_DIR", &candidate);
                        break;
                    }
                }
            }
            if std::env::var("GSETTINGS_BACKEND").is_err() {
                std::env::set_var("GSETTINGS_BACKEND", "memory");
            }
            let _ = gtk::gio::resources_register_include!("spatha.gresource");
            register_bundled_fonts();
            let ctx = gtk::glib::MainContext::default();
            let _guard = ctx.acquire();
            let ready = gtk::init().is_ok() && adw::init().is_ok();
            if ready {
                if let Some(display) = gtk::gdk::Display::default() {
                    let theme = gtk::IconTheme::for_display(&display);
                    theme.add_resource_path("/io/github/noremacam/Spatha/icons");
                    for candidate in [
                        std::path::PathBuf::from("data/icons"),
                        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/icons"),
                    ] {
                        if candidate.exists() {
                            theme.add_search_path(&candidate);
                            break;
                        }
                    }
                }
                gtk::Window::set_default_icon_name("io.github.noremacam.Spatha");
            }

            while let Ok((job, reply_tx)) = rx.recv() {
                let res = if ready {
                    use gtk::prelude::SettingsExt;
                    let settings = gtk::gio::Settings::new(crate::config::BASE_ID);
                    if let Some(schema) = settings.settings_schema() {
                        for key in schema.list_keys() {
                            settings.reset(&key);
                        }
                    }
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                } else {
                    Ok(())
                };
                let _ = reply_tx.send(res);
            }
        });
        Mutex::new(tx)
    });

    let (reply_tx, reply_rx) = mpsc::channel();
    sender
        .lock()
        .unwrap()
        .send((Box::new(f), reply_tx))
        .expect("GTK test runner thread terminated");

    if let Err(panic_payload) = reply_rx.recv().expect("GTK test runner failed to reply") {
        std::panic::resume_unwind(panic_payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adw::prelude::*;
    use gtk::glib;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn test_popover_blur_needs_recent_gtk() {
        // GTK 4.22 (GNOME 50) parses backdrop-filter but can't blur behind popovers.
        assert!(!gtk_requests_popover_blur((4, 22, 5)));
        assert!(!gtk_requests_popover_blur((4, 23, 2)));
        assert!(gtk_requests_popover_blur((4, 23, 3)));
        assert!(gtk_requests_popover_blur((4, 24, 0)));
    }

    #[test]
    fn test_close_shortcut_closes_dialog() {
        run_gtk_test(|| {
            let window = gtk::Window::new();
            let dialog = adw::Dialog::new();
            add_close_shortcut(&dialog);
            dialog.present(Some(&window));

            let closed = Rc::new(Cell::new(false));
            let closed_c = closed.clone();
            dialog.connect_closed(move |_| closed_c.set(true));

            let controllers = dialog.observe_controllers();
            let shortcut = (0..controllers.n_items())
                .filter_map(|i| controllers.item(i))
                .filter_map(|o| o.downcast::<gtk::ShortcutController>().ok())
                .flat_map(|c| {
                    (0..c.n_items())
                        .filter_map(move |i| c.item(i).and_downcast::<gtk::Shortcut>())
                        .collect::<Vec<_>>()
                })
                .find(|s| {
                    s.trigger().map(|t| t.to_str().to_string()).as_deref() == Some("<Control>w")
                })
                .expect("dialog should have a <Control>w shortcut");
            assert!(shortcut
                .action()
                .expect("shortcut should have an action")
                .activate(gtk::ShortcutActionFlags::empty(), &dialog, None));

            let ctx = glib::MainContext::default();
            while ctx.iteration(false) {}
            assert!(closed.get(), "Ctrl+W action should close the dialog");
            window.destroy();
        });
    }

    #[test]
    fn test_bundled_fonts_resolve_in_pango() {
        run_gtk_test(|| {
            use adw::prelude::*;

            let label = gtk::Label::new(Some("Test"));
            let font_map = label.pango_context().font_map().expect("pango font map");
            let families: Vec<String> = font_map
                .list_families()
                .into_iter()
                .map(|f| f.name().to_string())
                .collect();

            assert!(
                families.iter().any(|f| f == "Atkinson Hyperlegible"),
                "Pango should resolve bundled Atkinson Hyperlegible font"
            );
            assert!(
                families.iter().any(|f| f == "OpenDyslexic"),
                "Pango should resolve bundled OpenDyslexic font"
            );
        });
    }
}
