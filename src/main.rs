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

fn main() -> ExitCode {
    tracing_subscriber::fmt::init();

    // Initialize system language detection and gettext (falls back to English)
    let active_lang = i18n::init();
    info!("Initialized UI language: {}", active_lang);

    // Load compiled gresources
    gio::resources_register_include!("spatha.gresource").expect("Failed to register gresources");

    // Fallback for uninstalled local development GSettings
    if std::env::var("GSETTINGS_SCHEMA_DIR").is_err() {
        let p = std::path::PathBuf::from("data");
        if p.join("gschemas.compiled").exists() {
            std::env::set_var("GSETTINGS_SCHEMA_DIR", &p);
        }
    }

    // Initialize Libadwaita
    adw::init().expect("Failed to initialize Libadwaita");

    info!("Starting Spatha Bible {}", config::VERSION);

    let app = application::SpathaApplication::new();
    let exit_status = app.run();

    if exit_status.value() == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
