use gettextrs::{bind_textdomain_codeset, bindtextdomain, dgettext, setlocale, textdomain, LocaleCategory};
use gtk::glib;
use gtk::prelude::*;
use std::path::PathBuf;
use std::sync::RwLock;

use crate::config::{GETTEXT_PACKAGE, LOCALEDIR};
use crate::i18n_catalog::{lookup_catalog, SUPPORTED_LANGUAGES};

static ACTIVE_LANG: RwLock<&'static str> = RwLock::new("en");

/// Initialize internationalization and localization from the system environment.
///
/// Detects the user's system language, configures gettext, and activates the
/// matching translation catalog if available, falling back to English (`"en"`).
pub fn init() -> &'static str {
    setlocale(LocaleCategory::LcAll, "");

    let locale_dir = resolve_locale_dir();
    if let Some(dir_str) = locale_dir.to_str() {
        let _ = bindtextdomain(GETTEXT_PACKAGE, dir_str);
    }
    let _ = bind_textdomain_codeset(GETTEXT_PACKAGE, "UTF-8");
    let _ = textdomain(GETTEXT_PACKAGE);

    let detected = detect_system_language();
    if let Ok(mut guard) = ACTIVE_LANG.write() {
        *guard = detected;
    }
    detected
}

fn resolve_locale_dir() -> PathBuf {
    let dev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data").join("locale");
    if dev_dir.is_dir() {
        return dev_dir;
    }
    PathBuf::from(LOCALEDIR)
}

/// Returns the currently active UI language code (e.g. `"en"`, `"es"`, `"zh_CN"`).
pub fn active_language() -> &'static str {
    ACTIVE_LANG.read().map(|g| *g).unwrap_or("en")
}

/// Sets the active UI language explicitly (resolving locale tags and falling back to `"en"`).
pub fn set_active_language(locale_tag: &str) -> &'static str {
    let resolved = resolve_supported_language(locale_tag).unwrap_or("en");
    if let Ok(mut guard) = ACTIVE_LANG.write() {
        *guard = resolved;
    }
    resolved
}

/// Detects the preferred language from the system environment (`LC_ALL`, `LANGUAGE`,
/// `LC_MESSAGES`, `LANG`, and `glib::language_names()`), returning a supported language
/// code or falling back to `"en"`.
pub fn detect_system_language() -> &'static str {
    let lc_all = std::env::var("LC_ALL").ok();
    let language = std::env::var("LANGUAGE").ok();
    let lc_messages = std::env::var("LC_MESSAGES").ok();
    let lang = std::env::var("LANG").ok();

    if let Some(resolved) = resolve_from_env_values(
        lc_all.as_deref(),
        language.as_deref(),
        lc_messages.as_deref(),
        lang.as_deref(),
    ) {
        return resolved;
    }

    for name in glib::language_names() {
        let s = name.as_str();
        if is_c_or_posix(s) {
            continue;
        }
        if let Some(code) = resolve_supported_language(s) {
            return code;
        }
    }

    "en"
}

/// Resolves a supported language from standard POSIX locale environment variables.
/// Priority follows POSIX/GNU gettext conventions:
/// 1. `LC_ALL` (if set and non-empty; if `C`/`POSIX`, forces `"en"`)
/// 2. `LANGUAGE` (colon-separated priority list, ignored if effective locale is `C`/`POSIX`)
/// 3. `LC_MESSAGES`
/// 4. `LANG`
pub fn resolve_from_env_values(
    lc_all: Option<&str>,
    language: Option<&str>,
    lc_messages: Option<&str>,
    lang: Option<&str>,
) -> Option<&'static str> {
    if let Some(val) = lc_all.map(str::trim).filter(|s| !s.is_empty()) {
        if is_c_or_posix(val) {
            return Some("en");
        }
        return Some(resolve_supported_language(val).unwrap_or("en"));
    }

    let effective_locale = lc_messages
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| lang.map(str::trim).filter(|s| !s.is_empty()));

    if let Some(eff) = effective_locale {
        if is_c_or_posix(eff) {
            return Some("en");
        }
    }

    if let Some(lang_list) = language.map(str::trim).filter(|s| !s.is_empty()) {
        for item in lang_list.split(':') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            if is_c_or_posix(item) {
                return Some("en");
            }
            if let Some(code) = resolve_supported_language(item) {
                return Some(code);
            }
        }
    }

    if let Some(eff) = effective_locale {
        return Some(resolve_supported_language(eff).unwrap_or("en"));
    }

    None
}

fn is_c_or_posix(tag: &str) -> bool {
    let base = tag.split('.').next().unwrap_or(tag).split('@').next().unwrap_or(tag).trim();
    base.eq_ignore_ascii_case("c") || base.eq_ignore_ascii_case("posix")
}

/// Maps a locale identifier (such as `"es_MX.UTF-8"`, `"zh-Hant-HK"`, `"pt_BR"`, `"de"`,
/// `"in_ID"`, `"Unsupported_XX"`) to one of our supported languages, or `None` if unsupported.
pub fn resolve_supported_language(raw_tag: &str) -> Option<&'static str> {
    let cleaned = raw_tag
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .split('@')
        .next()
        .unwrap_or("")
        .replace('-', "_");

    if cleaned.is_empty() || is_c_or_posix(&cleaned) {
        return None;
    }

    let lower = cleaned.to_ascii_lowercase();

    // Handle Chinese script/region variants explicitly
    if lower.starts_with("zh") {
        if lower.contains("tw") || lower.contains("hk") || lower.contains("mo") || lower.contains("hant") {
            return Some("zh_TW");
        }
        return Some("zh_CN");
    }

    // Handle Brazilian Portuguese vs European/general Portuguese
    if lower == "pt_br" {
        return Some("pt_BR");
    }
    if lower.starts_with("pt") {
        return Some("pt");
    }

    // Legacy ISO code for Indonesian ("in" -> "id")
    if lower == "in" || lower.starts_with("in_") {
        return Some("id");
    }

    // Exact match against SUPPORTED_LANGUAGES (case-insensitive)
    for &supported in SUPPORTED_LANGUAGES {
        if supported.eq_ignore_ascii_case(&cleaned) {
            return Some(supported);
        }
    }

    // Match primary language subtag (e.g. "es_ES" -> "es", "en_US" -> "en", "ar_EG" -> "ar")
    let primary = lower.split('_').next().unwrap_or(&lower);
    for &supported in SUPPORTED_LANGUAGES {
        if supported.eq_ignore_ascii_case(primary) {
            return Some(supported);
        }
    }

    None
}

/// Translates `msgid` into the active language, falling back to English (`msgid`) if untranslated.
pub fn tr(msgid: &str) -> String {
    let lang = active_language();
    tr_for_lang(lang, msgid)
}

/// Translates `msgid` into a specific language code, falling back to English (`msgid`).
pub fn tr_for_lang(lang: &str, msgid: &str) -> String {
    if msgid.is_empty() || lang == "en" {
        return msgid.to_string();
    }
    if let Some(translated) = lookup_catalog(lang, msgid) {
        return translated.to_string();
    }
    let from_gettext = dgettext(GETTEXT_PACKAGE, msgid);
    if from_gettext != msgid {
        return from_gettext;
    }
    msgid.to_string()
}

/// Translates a format template `msgid` containing `{}` placeholders and substitutes `args`.
pub fn tr_fmt(msgid: &str, args: &[&str]) -> String {
    let template = tr(msgid);
    format_placeholders(&template, args)
}

fn format_placeholders(template: &str, args: &[&str]) -> String {
    let mut result = String::with_capacity(template.len() + 32);
    let mut remainder = template;
    for arg in args {
        if let Some(idx) = remainder.find("{}") {
            result.push_str(&remainder[..idx]);
            result.push_str(arg);
            remainder = &remainder[idx + 2..];
        } else {
            break;
        }
    }
    result.push_str(remainder);
    result
}

/// Localizes static strings inside the reader HTML template (`template.html`).
pub fn localize_html_template(html: &str) -> String {
    localize_html_template_for_lang(active_language(), html)
}

fn localize_html_template_for_lang(lang: &str, html: &str) -> String {
    if lang == "en" {
        return html.to_string();
    }
    html.replace(
        "title=\"Previous Chapter\">Previous Chapter</button>",
        &format!(
            "title=\"{t}\">{t}</button>",
            t = tr_for_lang(lang, "Previous Chapter")
        ),
    )
    .replace(
        "title=\"Next Chapter\">Next Chapter</button>",
        &format!(
            "title=\"{t}\">{t}</button>",
            t = tr_for_lang(lang, "Next Chapter")
        ),
    )
    .replace(
        "id=\"top-hint-text\">Previous Chapter</span>",
        &format!(
            "id=\"top-hint-text\">{}</span>",
            tr_for_lang(lang, "Previous Chapter")
        ),
    )
    .replace(
        "id=\"bottom-hint-text\">Next Chapter</span>",
        &format!(
            "id=\"bottom-hint-text\">{}</span>",
            tr_for_lang(lang, "Next Chapter")
        ),
    )
    .replace(
        "'Beginning of Genesis'",
        &format!("'{}'", tr_for_lang(lang, "Beginning of Genesis").replace('\'', "\\'")),
    )
    .replace(
        "'Previous Chapter'",
        &format!("'{}'", tr_for_lang(lang, "Previous Chapter").replace('\'', "\\'")),
    )
    .replace(
        "'End of Revelation'",
        &format!("'{}'", tr_for_lang(lang, "End of Revelation").replace('\'', "\\'")),
    )
    .replace(
        "'Next Chapter'",
        &format!("'{}'", tr_for_lang(lang, "Next Chapter").replace('\'', "\\'")),
    )
    .replace(
        "title=\"View Chapter Study Notes\"",
        &format!(
            "title=\"{}\"",
            tr_for_lang(lang, "View Chapter Study Notes")
        ),
    )
    .replace(
        "'Study Notes'",
        &format!("'{}'", tr_for_lang(lang, "Study Notes").replace('\'', "\\'")),
    )
}

/// Recursively localizes a GTK widget tree in-place using the active language catalog.
pub fn localize_widget_tree(root: &impl IsA<gtk::Widget>) {
    let lang = active_language();
    if lang == "en" {
        return;
    }
    localize_widget_recursive(root.upcast_ref::<gtk::Widget>(), lang);
}

fn localize_widget_recursive(widget: &gtk::Widget, lang: &str) {
    // Translate common string properties if present on this GObject
    for prop_name in [
        "label",
        "title",
        "subtitle",
        "description",
        "tooltip-text",
        "placeholder-text",
    ] {
        if let Some(pspec) = widget.find_property(prop_name) {
            if pspec.value_type() == glib::Type::STRING
                && pspec.flags().contains(glib::ParamFlags::READWRITE)
            {
                if let Some(val) = widget.property::<Option<String>>(prop_name) {
                    if !val.is_empty() {
                        if let Some(translated) = lookup_catalog(lang, &val) {
                            widget.set_property(prop_name, &translated);
                        }
                    }
                }
            }
        }
    }

    // Translate AdwViewStackPage titles if this widget is an AdwViewStack
    if let Some(stack) = widget.downcast_ref::<adw::ViewStack>() {
        let pages = stack.pages();
        for i in 0..pages.n_items() {
            if let Some(obj) = pages.item(i) {
                if let Ok(page) = obj.downcast::<adw::ViewStackPage>() {
                    if let Some(title) = page.title() {
                        if let Some(translated) = lookup_catalog(lang, title.as_str()) {
                            page.set_title(Some(translated));
                        }
                    }
                }
            }
        }
    }

    // If this widget is a GtkMenuButton with a popover, localize the popover tree too
    if let Some(menu_btn) = widget.downcast_ref::<gtk::MenuButton>() {
        if let Some(popover) = menu_btn.popover() {
            localize_widget_recursive(popover.upcast_ref::<gtk::Widget>(), lang);
        }
    }

    // Recurse into child widgets
    let mut child_opt = widget.first_child();
    while let Some(child) = child_opt {
        let next = child.next_sibling();
        localize_widget_recursive(&child, lang);
        child_opt = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_supported_languages_all_20_popular() {
        let cases = [
            ("en_US.UTF-8", "en"),
            ("es_ES.UTF-8", "es"),
            ("es_MX", "es"),
            ("fr_FR.UTF-8", "fr"),
            ("de_DE.UTF-8", "de"),
            ("pt_PT.UTF-8", "pt"),
            ("pt_BR.UTF-8", "pt_BR"),
            ("pt-BR", "pt_BR"),
            ("it_IT.UTF-8", "it"),
            ("ru_RU.UTF-8", "ru"),
            ("tr_TR.UTF-8", "tr"),
            ("id_ID.UTF-8", "id"),
            ("in_ID", "id"),
            ("vi_VN.UTF-8", "vi"),
            ("sw_KE.UTF-8", "sw"),
            ("zh_CN.UTF-8", "zh_CN"),
            ("zh-Hans-CN", "zh_CN"),
            ("zh_SG.UTF-8", "zh_CN"),
            ("zh_TW.UTF-8", "zh_TW"),
            ("zh_HK.UTF-8", "zh_TW"),
            ("zh-Hant-HK", "zh_TW"),
            ("ja_JP.UTF-8", "ja"),
            ("ko_KR.UTF-8", "ko"),
            ("ar_SA.UTF-8", "ar"),
            ("ur_PK.UTF-8", "ur"),
            ("hi_IN.UTF-8", "hi"),
            ("bn_BD.UTF-8", "bn"),
            ("mr_IN.UTF-8", "mr"),
            ("te_IN.UTF-8", "te"),
            ("ta_IN.UTF-8", "ta"),
        ];

        for (input, expected) in cases {
            assert_eq!(
                resolve_supported_language(input),
                Some(expected),
                "Failed to resolve locale '{}'",
                input
            );
        }
    }

    #[test]
    fn test_unsupported_language_falls_back_to_english() {
        assert_eq!(resolve_supported_language("fi_FI.UTF-8"), None);
        assert_eq!(resolve_supported_language("nl_NL.UTF-8"), None);
        assert_eq!(resolve_supported_language("C"), None);
        assert_eq!(resolve_supported_language("POSIX"), None);

        // resolve_from_env_values falls back to "en" when locale is unsupported
        assert_eq!(
            resolve_from_env_values(None, None, None, Some("nl_NL.UTF-8")),
            Some("en")
        );
        assert_eq!(
            resolve_from_env_values(Some("C.UTF-8"), Some("es:fr"), None, Some("es_ES.UTF-8")),
            Some("en")
        );
        assert_eq!(
            resolve_from_env_values(None, Some("nl_NL:de_DE:en"), None, Some("nl_NL.UTF-8")),
            Some("de")
        );
    }

    #[test]
    fn test_catalog_completeness_across_all_supported_languages() {
        let core_keys = [
            "Spatha Bible",
            "Welcome to Spatha Bible",
            "Select a Bible module and passage to begin reading.",
            "Bookmarks",
            "Study Notes",
            "Manage Modules…",
            "Keyboard Shortcuts",
            "About Spatha Bible",
            "Search Scripture",
            "Module Manager",
            "Old Testament",
            "New Testament",
            "Book Not Available in Translation",
            "Passage Unavailable",
        ];

        for &lang in SUPPORTED_LANGUAGES {
            if lang == "en" {
                continue;
            }
            for key in core_keys {
                let translated = lookup_catalog(lang, key);
                assert!(
                    translated.is_some(),
                    "Missing translation for '{}' in language '{}'",
                    key,
                    lang
                );
                assert!(
                    !translated.unwrap().is_empty(),
                    "Empty translation for '{}' in language '{}'",
                    key,
                    lang
                );
            }
        }
    }

    #[test]
    fn test_tr_fmt_substitutes_placeholders() {
        let formatted = format_placeholders(
            "Copied {} ({}) to clipboard",
            &["John 3:16", "KJV"],
        );
        assert_eq!(formatted, "Copied John 3:16 (KJV) to clipboard");
    }

    #[test]
    fn test_localize_html_template_translates_overscroll_buttons() {
        let raw_html = include_str!("../data/resources/reader/template.html");
        let localized = localize_html_template_for_lang("es", raw_html);
        assert!(localized.contains("id=\"top-hint-text\">Capítulo anterior</span>"));
        assert!(localized.contains("id=\"bottom-hint-text\">Capítulo siguiente</span>"));
        assert!(localized.contains("'Capítulo anterior'"));
        assert!(localized.contains("'Capítulo siguiente'"));
    }
}
