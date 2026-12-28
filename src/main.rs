mod application;
mod backend;
pub mod config;
pub mod i18n;
pub mod i18n_catalog;
mod ui;
mod window;

use adw::prelude::*;
use std::process::ExitCode;
use tracing::info;

/// Install the global log subscriber.
///
/// Equivalent to `tracing_subscriber::fmt::init()` (INFO by default, `RUST_LOG`
/// targets honored), except that write failures are silently dropped. By
/// default the fmt layer reports a failed write with `eprintln!`, and
/// `eprintln!` panics if stderr is also gone. When Spatha is started by a
/// process that later exits (a terminal or a launcher), stdout and stderr both
/// become closed pipes, so the next log line would abort the app.
fn init_logging() {
    use tracing_subscriber::{filter::Targets, prelude::*};

    let targets = std::env::var("RUST_LOG")
        .ok()
        .and_then(|v| v.parse::<Targets>().ok())
        .unwrap_or_else(|| Targets::new().with_default(tracing::Level::INFO));

    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().log_internal_errors(false))
        .with(targets)
        .init();
}

fn main() -> ExitCode {
    init_logging();

    // Fallback for uninstalled local development GSettings
    if std::env::var("GSETTINGS_SCHEMA_DIR").is_err() {
        let p = std::path::PathBuf::from("data");
        if p.join("gschemas.compiled").exists() {
            std::env::set_var("GSETTINGS_SCHEMA_DIR", &p);
        }
    }

    // Use the language chosen in Preferences, or the system language (falls back to English)
    let preferred_lang = gio::Settings::new(config::BASE_ID).string("ui-language");
    let active_lang = i18n::init(&preferred_lang);
    info!("Initialized UI language: {}", active_lang);

    // Load compiled gresources
    gio::resources_register_include!("spatha.gresource").expect("Failed to register gresources");

    // Register bundled fonts (Atkinson Hyperlegible, OpenDyslexic) with Fontconfig
    // before GTK/Pango initialize their font map so widgets like the font dropdown
    // and Verse of the Day dialog render them natively.
    ui::register_bundled_fonts();

    // Initialize Libadwaita
    adw::init().expect("Failed to initialize Libadwaita");
    if !preferred_lang.is_empty() {
        // GTK derives this from the system locale, which the chosen language may not match.
        gtk::Widget::set_default_direction(if i18n::is_rtl(active_lang) {
            gtk::TextDirection::Rtl
        } else {
            gtk::TextDirection::Ltr
        });
    }

    info!("Starting Spatha Bible {}", config::VERSION);

    let app = application::SpathaApplication::new();
    let exit_status = app.run();

    if app.restart_requested() {
        use std::os::unix::process::CommandExt;
        i18n::restore_system_environment();
        // Only returns on failure.
        let error = std::env::current_exe()
            .map(|exe| std::process::Command::new(exe).exec())
            .unwrap_or_else(|e| e);
        tracing::error!("Could not restart Spatha: {}", error);
        return ExitCode::FAILURE;
    }

    if exit_status.value() == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
