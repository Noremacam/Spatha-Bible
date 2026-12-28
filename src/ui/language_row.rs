//! The interface language selector shown at the top of Preferences.

use crate::i18n::{self, tr, tr_for_lang, UI_LANGUAGES};
use adw::prelude::*;
use gtk::{gio, glib};

const SETTING: &str = "ui-language";

/// Languages as `(code, label)`, sorted by their name in `lang`. Each label shows the name in
/// `lang` followed by the language's own name, e.g. `"German — Deutsch"`.
fn language_choices(lang: &str) -> Vec<(&'static str, String)> {
    let mut choices: Vec<_> = UI_LANGUAGES
        .iter()
        .map(|&(code, english, native)| (code, i18n::language_name_for_lang(lang, english), native))
        .collect();
    choices.sort_by_cached_key(|(_, name, _)| glib::CollationKey::from(name.as_str()));
    choices
        .into_iter()
        .map(|(code, name, native)| {
            let label = if name.to_lowercase() == native.to_lowercase() {
                native.to_string()
            } else {
                // Isolates keep the dash in place when the two names run in opposite directions.
                format!("\u{2068}{name}\u{2069} — \u{2068}{native}\u{2069}")
            };
            (code, label)
        })
        .collect()
}

/// List entries that show the whole label; the default ones cut off long names.
fn list_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.append(&label);
        content.append(&check);
        item.set_child(Some(&content));

        item.property_expression("item")
            .chain_property::<gtk::StringObject>("string")
            .bind(&label, "label", gtk::Widget::NONE);
        item.bind_property("selected", &check, "opacity")
            .transform_to(|_, selected: bool| Some(if selected { 1.0 } else { 0.0 }))
            .sync_create()
            .build();
    });
    factory
}

/// Builds the row. The choice is saved immediately and takes effect at the next start;
/// `on_restart` is called if the user chooses to restart right away.
pub fn build_language_row(
    settings: &gio::Settings,
    on_restart: impl Fn() + 'static,
) -> adw::ComboRow {
    let choices = language_choices(i18n::active_language());
    let model = gtk::StringList::new(&[tr("System Default").as_str()]);
    for (_, label) in &choices {
        model.append(label);
    }
    // Index 0 is "System Default", stored as an empty string.
    let codes: Vec<&'static str> = std::iter::once("")
        .chain(choices.iter().map(|&(code, _)| code))
        .collect();

    let row = adw::ComboRow::builder()
        .title(tr("Language"))
        .expression(gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<&gtk::Expression>,
            "string",
        ))
        .enable_search(true)
        .search_match_mode(gtk::StringFilterMatchMode::Substring)
        .use_subtitle(true)
        .list_factory(&list_factory())
        .build();
    // Set after `use-subtitle`, which only takes effect when the selection changes.
    row.set_model(Some(&model));

    let saved = settings.string(SETTING);
    let selected = codes.iter().position(|code| *code == saved.as_str()).unwrap_or(0);
    row.set_selected(selected as u32);

    let settings = settings.clone();
    let on_restart = std::rc::Rc::new(on_restart);
    row.connect_selected_notify(move |row| {
        let Some(&code) = codes.get(row.selected() as usize) else {
            return;
        };
        if settings.string(SETTING) == code {
            return;
        }
        if let Err(e) = settings.set_string(SETTING, code) {
            tracing::warn!("Could not save the interface language: {}", e);
            return;
        }
        let new_lang = if code.is_empty() { i18n::system_language() } else { code };
        if new_lang != i18n::active_language() {
            present_restart_dialog(row, new_lang, on_restart.clone());
        }
    });
    row
}

/// Offers a restart, worded in the language the user just picked.
fn present_restart_dialog(
    parent: &impl IsA<gtk::Widget>,
    lang: &str,
    on_restart: std::rc::Rc<impl Fn() + 'static>,
) {
    let alert = adw::AlertDialog::new(
        Some(&tr_for_lang(lang, "Restart to Change the Language?")),
        Some(&tr_for_lang(
            lang,
            "Spatha will use the new language after it restarts. Your bookmarks, notes, and place in the text are saved.",
        )),
    );
    alert.add_responses(&[
        ("later", &tr_for_lang(lang, "Later")),
        ("restart", &tr_for_lang(lang, "Restart Now")),
    ]);
    alert.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("restart"));
    alert.set_close_response("later");
    alert.connect_response(Some("restart"), move |_, _| on_restart());
    alert.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_choices_show_both_names() {
        for (lang, code, expected) in [
            ("en", "de", "\u{2068}German\u{2069} — \u{2068}Deutsch\u{2069}"),
            ("es", "de", "\u{2068}Alemán\u{2069} — \u{2068}Deutsch\u{2069}"),
            ("es", "es", "Español"),
            ("ja", "ar", "\u{2068}アラビア語\u{2069} — \u{2068}العربية\u{2069}"),
        ] {
            let choices = language_choices(lang);
            assert_eq!(choices.len(), UI_LANGUAGES.len());
            let label = &choices.iter().find(|(c, _)| *c == code).unwrap().1;
            assert_eq!(label, expected);
        }
    }

    #[test]
    fn test_language_row_saves_and_restores_choice() {
        crate::ui::run_gtk_test(|| {
            let settings = gio::Settings::new(crate::config::BASE_ID);
            let row = build_language_row(&settings, || {});
            assert_eq!(row.selected(), 0, "follows the system by default");
            assert_eq!(row.subtitle().unwrap(), tr("System Default"));

            let german = language_choices(i18n::active_language())
                .iter()
                .position(|(code, _)| *code == "de")
                .unwrap() as u32
                + 1;
            row.set_selected(german);
            assert_eq!(settings.string(SETTING), "de");
            assert_eq!(build_language_row(&settings, || {}).selected(), german);

            row.set_selected(0);
            assert_eq!(settings.string(SETTING), "");
        });
    }
}
