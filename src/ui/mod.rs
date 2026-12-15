pub mod accent;
pub mod commentary_panel;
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
