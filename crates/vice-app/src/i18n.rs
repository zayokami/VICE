//! Interface translations. Each language is one flat JSON object of key → text in
//! `locales/<code>.json` next to the executable. English is also compiled in, so
//! a missing or damaged file falls back to English instead of blank labels.

use std::{borrow::Cow, cell::RefCell, collections::HashMap, path::Path, sync::LazyLock};
use vice_core::Problem;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    SimplifiedChinese,
    TraditionalChinese,
    Russian,
}

impl Language {
    pub const ALL: [Self; 4] = [
        Self::English,
        Self::SimplifiedChinese,
        Self::TraditionalChinese,
        Self::Russian,
    ];

    /// The BCP 47 tag, which is also the locale file name and the saved preference.
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::SimplifiedChinese => "zh-CN",
            Self::TraditionalChinese => "zh-TW",
            Self::Russian => "ru",
        }
    }

    /// The language's own name, shown untranslated so anyone can find theirs.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::SimplifiedChinese => "简体中文",
            Self::TraditionalChinese => "繁體中文",
            Self::Russian => "Русский",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|language| language.code().eq_ignore_ascii_case(code))
    }

    /// Maps an OS locale such as `zh-Hant-HK` or `ru-RU` to a supported language.
    pub fn from_system_locale(locale: &str) -> Self {
        let tag = locale.to_ascii_lowercase().replace('_', "-");
        let mut parts = tag.split('-');
        match parts.next() {
            Some("zh") => {
                let rest: Vec<_> = parts.collect();
                let traditional = rest
                    .iter()
                    .any(|part| matches!(*part, "hant" | "tw" | "hk" | "mo"))
                    && !rest.contains(&"hans");
                if traditional {
                    Self::TraditionalChinese
                } else {
                    Self::SimplifiedChinese
                }
            }
            Some("ru") => Self::Russian,
            _ => Self::English,
        }
    }

    pub fn system() -> Self {
        system_locale()
            .map(|locale| Self::from_system_locale(&locale))
            .unwrap_or(Self::English)
    }
}

#[cfg(windows)]
fn system_locale() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buffer = [0u16; 85];
    // SAFETY: the buffer length passed matches the stack buffer, which outlives the call.
    let written = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    locale_from_written(written, &buffer)
}

/// Turns `GetUserDefaultLocaleName`'s return value into the locale tag. The
/// count includes the terminating NUL; 0 or 1 mean no usable name.
#[cfg(windows)]
fn locale_from_written(written: i32, buffer: &[u16]) -> Option<String> {
    (written > 1).then(|| String::from_utf16_lossy(&buffer[..written as usize - 1]))
}

#[cfg(not(windows))]
fn system_locale() -> Option<String> {
    std::env::var("LANG").ok()
}

type Table = HashMap<String, String>;

static ENGLISH: LazyLock<Table> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../locales/en.json"))
        .expect("the bundled English locale is valid JSON")
});

struct Active {
    language: Language,
    table: Table,
}

// The interface is built on the UI thread, so the active language lives there.
// Background tasks return raw errors and the UI thread words them.
thread_local! {
    static ACTIVE: RefCell<Active> = RefCell::new(Active {
        language: Language::English,
        table: Table::new(),
    });
}

/// The directory holding the locale files: `locales` next to the executable,
/// or one level up when the binary runs from a `deps` folder (tests).
pub fn locale_dir() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.join("locales");
    if dir.is_dir() {
        return Some(dir);
    }
    let parent = dir.parent()?.parent()?.join("locales");
    parent.is_dir().then_some(parent)
}

/// Reads one locale file. Returns why it failed so the caller can report it.
pub fn read_table(dir: &Path, language: Language) -> Result<Table, String> {
    let path = dir.join(format!("{}.json", language.code()));
    let text =
        std::fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))
}

/// Switches the interface language. English needs no file. For another language,
/// a missing or invalid file leaves English text in place and returns the reason.
pub fn set_language(language: Language, dir: Option<&Path>) -> Result<(), String> {
    let table = match (language, dir) {
        (Language::English, _) => Ok(Table::new()),
        (_, Some(dir)) => read_table(dir, language),
        (_, None) => Err("The application folder could not be located.".into()),
    };
    let table = table?;
    ACTIVE.with_borrow_mut(|active| {
        active.language = language;
        active.table = table;
    });
    // Keep the kit's own strings (dialogs, menus) in step where it has a translation.
    gpui_kit::component::set_locale(language.code());
    Ok(())
}

pub fn language() -> Language {
    ACTIVE.with_borrow(|active| active.language)
}

fn lookup(key: &str) -> String {
    ACTIVE
        .with_borrow(|active| active.table.get(key).cloned())
        .or_else(|| ENGLISH.get(key).cloned())
        .unwrap_or_else(|| key.to_owned())
}

/// The translated text for `key`.
pub fn t(key: &str) -> String {
    lookup(key)
}

/// The translated text for `key` with each `{name}` replaced by its value.
pub fn tf(key: &str, args: &[(&str, &str)]) -> String {
    fill(lookup(key), args)
}

fn fill(text: String, args: &[(&str, &str)]) -> String {
    // Replace in one pass so a value that itself contains `{name}` is not
    // rewritten by a later argument.
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];
        let Some(end) = tail.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = &tail[..end];
        if let Some((_, value)) = args.iter().find(|(key, _)| *key == name) {
            out.push_str(value);
        } else {
            out.push('{');
            out.push_str(name);
            out.push('}');
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Translates a VICE-authored error reason; other errors keep the system's text.
pub fn problem_text(error: &std::io::Error) -> Cow<'static, str> {
    match Problem::of(error) {
        Some(problem) => {
            let args: Vec<_> = problem
                .args
                .iter()
                .map(|(name, value)| (*name, value.as_str()))
                .collect();
            Cow::Owned(tf(problem.code, &args))
        }
        None => Cow::Owned(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(code: &str) -> Table {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../locales")
            .join(format!("{code}.json"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn placeholders(text: &str) -> Vec<&str> {
        let mut names: Vec<_> = text
            .split('{')
            .skip(1)
            .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn every_locale_has_every_english_key_with_the_same_placeholders() {
        for language in Language::ALL {
            let table = load(language.code());
            for (key, english) in ENGLISH.iter() {
                let text = table
                    .get(key)
                    .unwrap_or_else(|| panic!("{} is missing {key}", language.code()));
                assert!(
                    !text.trim().is_empty(),
                    "{} {key} is empty",
                    language.code()
                );
                assert_eq!(
                    placeholders(text),
                    placeholders(english),
                    "{} {key}",
                    language.code()
                );
            }
            for key in table.keys() {
                assert!(
                    ENGLISH.contains_key(key),
                    "{} has unused key {key}",
                    language.code()
                );
            }
        }
    }

    #[test]
    fn settings_rows_have_their_translated_keys() {
        for key in ["settings.about", "settings.about_note"] {
            assert!(ENGLISH.contains_key(key), "{key}");
        }
    }

    #[test]
    fn language_codes_round_trip_case_insensitively() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(language.code()), Some(language));
            assert_eq!(
                Language::from_code(&language.code().to_uppercase()),
                Some(language)
            );
        }
        assert_eq!(Language::from_code("fr"), None);
        assert_eq!(Language::from_code(""), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_locale_buffer_drops_its_terminator() {
        let buffer = [u16::from(b'e'), u16::from(b'n'), 0, 0];
        assert_eq!(locale_from_written(0, &buffer), None);
        assert_eq!(locale_from_written(1, &buffer), None);
        assert_eq!(locale_from_written(3, &buffer).as_deref(), Some("en"));
    }

    #[test]
    fn system_locales_map_to_the_closest_supported_language() {
        for (locale, expected) in [
            ("zh-CN", Language::SimplifiedChinese),
            ("zh-Hans-SG", Language::SimplifiedChinese),
            ("zh-SG", Language::SimplifiedChinese),
            ("zh-TW", Language::TraditionalChinese),
            ("zh-HK", Language::TraditionalChinese),
            ("zh-Hant-MO", Language::TraditionalChinese),
            ("ru-RU", Language::Russian),
            ("en-US", Language::English),
            ("de-DE", Language::English),
            ("", Language::English),
        ] {
            assert_eq!(Language::from_system_locale(locale), expected, "{locale}");
        }
    }

    #[test]
    fn placeholder_values_are_not_rescanned() {
        assert_eq!(fill("{a} {b}".into(), &[("a", "{b}"), ("b", "X")]), "{b} X");
        assert_eq!(fill("{missing}".into(), &[]), "{missing}");
    }

    #[test]
    fn missing_keys_and_files_fall_back_to_english() {
        assert_eq!(
            fill("Close {name}".into(), &[("name", "demo")]),
            "Close demo"
        );
        let empty = tempfile::tempdir().unwrap();
        assert!(read_table(empty.path(), Language::Russian).is_err());
        std::fs::write(empty.path().join("ru.json"), "{ not json").unwrap();
        assert!(read_table(empty.path(), Language::Russian).is_err());
        assert_eq!(ENGLISH.get("nav.home").map(String::as_str), Some("Home"));
    }
}
