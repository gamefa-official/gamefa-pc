//! The apps' interface phrases, one source for every app: each phrase is looked up by its English
//! text, and a phrase missing from a dictionary stays English.
//!
//! - `web/i18n/<code>.js`: the desktop's interface (and the pages the core serves: the live page,
//!   the TV page). Its language list is `web/i18n.js`'s `UI_LANGS`. Both are already in the library
//!   (tv_server's bundled files): read from there, not bundled twice.
//! - `phrases/phone/<code>.json`: what only the phone apps say (the console's picture, the TVs …);
//! - `phrases/android/<code>.json`, `phrases/ios/<code>.json`: what only that app says, and its own
//!   wording where the two phone apps' translations of a phrase differ.
//!
//! A phone app asks `ui_phrases(code, platform)`: the desktop's dictionary, then the phone one, then
//! its own, the later ones winning. The desktop's window reads its `.js` files itself (copied into
//! its window's files when it builds).

use std::collections::BTreeMap;

use serde::Serialize;

/// Which app asks: what it says on top of the desktop's phrases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Desktop,
    Android,
    Ios,
}

impl Platform {
    /// "desktop" | "android" | "ios" (anything else: the desktop's phrases alone)
    pub fn from_name(s: &str) -> Platform {
        match s {
            "android" => Platform::Android,
            "ios" => Platform::Ios,
            _ => Platform::Desktop,
        }
    }
    pub fn is_phone(self) -> bool {
        self != Platform::Desktop
    }
}

/// An interface language: its code, its own name, written right to left.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UiLang {
    pub code: String,
    pub name: String,
    pub rtl: bool,
}

macro_rules! dicts {
    ($dir:literal: $($code:literal),* $(,)?) => {
        &[$(($code, include_str!(concat!("../phrases/", $dir, "/", $code, ".json")))),*]
    };
}

/// The phone apps' dictionaries (every interface language but English).
const PHONE: &[(&str, &str)] = dicts!("phone": "ar", "bn", "cs", "de", "el", "es-ES", "es-MX", "fa", "fil", "fr", "hi", "id", "it", "ja",
    "ko", "mr", "ms", "nl", "pl", "pt-BR", "ro", "ru", "sw", "ta", "te", "th", "tr", "uk", "ur", "vi", "zh-Hans", "zh-Hant");
const ANDROID: &[(&str, &str)] = dicts!("android": "ar", "bn", "cs", "de", "el", "es-ES", "es-MX", "fa", "fil", "fr", "hi", "id", "it", "ja",
    "ko", "mr", "ms", "nl", "pl", "pt-BR", "ro", "ru", "sw", "ta", "te", "th", "tr", "uk", "ur", "vi", "zh-Hans", "zh-Hant");
const IOS: &[(&str, &str)] = dicts!("ios": "ar", "bn", "cs", "de", "el", "es-ES", "es-MX", "fa", "fil", "fr", "hi", "id", "it", "ja",
    "ko", "mr", "ms", "nl", "pl", "pt-BR", "ro", "ru", "sw", "ta", "te", "th", "tr", "uk", "ur", "vi", "zh-Hans", "zh-Hant");

/// The interface languages, English first (`UI_LANGS` in web/i18n.js: the desktop's list is the list).
pub fn ui_languages() -> Vec<UiLang> {
    let js = bundled("i18n.js");
    let Some(start) = js.find("UI_LANGS") else { return vec![english()] };
    let end = js[start..].find("];").map(|e| start + e).unwrap_or(js.len());
    let mut out = Vec::new();
    // each `{ code: "ar", name: "العربية", rtl: true },`
    for entry in js[start..end].split('{').skip(1) {
        let field = |name: &str| -> Option<String> {
            let at = entry.find(&format!("{name}:"))? + name.len() + 1;
            let rest = entry[at..].trim_start();
            if let Some(q) = rest.strip_prefix('"') {
                q.find('"').map(|e| q[..e].to_string())
            } else {
                Some(rest.split([',', '}', ' ']).next().unwrap_or("").trim().to_string())
            }
        };
        if let (Some(code), Some(name)) = (field("code"), field("name")) {
            out.push(UiLang { code, name, rtl: field("rtl").as_deref() == Some("true") });
        }
    }
    if out.is_empty() { vec![english()] } else { out }
}

fn english() -> UiLang {
    UiLang { code: "en".into(), name: "English".into(), rtl: false }
}

fn bundled(path: &str) -> String {
    crate::tv_server::asset(path).map(|(_, b)| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

/// The desktop's dictionary for a language (web/i18n/<code>.js); empty for English or an unknown code.
pub fn desktop_dictionary(code: &str) -> BTreeMap<String, String> {
    if !valid_code(code) {
        return BTreeMap::new();
    }
    js_object(&bundled(&format!("i18n/{code}.js")))
}

fn valid_code(code: &str) -> bool {
    !code.is_empty() && code.len() <= 8 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The phrases an app shows in a language, by their English: the desktop's, then the phone apps'
/// and the app's own (the later winning). Empty for English.
pub fn ui_phrases(code: &str, platform: Platform) -> BTreeMap<String, String> {
    let mut d = desktop_dictionary(code);
    let mut layer = |set: &[(&str, &str)]| {
        if let Some((_, json)) = set.iter().find(|(c, _)| *c == code) {
            d.extend(serde_json::from_str::<BTreeMap<String, String>>(json).unwrap_or_default());
        }
    };
    match platform {
        Platform::Desktop => {}
        Platform::Android => {
            layer(PHONE);
            layer(ANDROID);
        }
        Platform::Ios => {
            layer(PHONE);
            layer(IOS);
        }
    }
    d
}

/// The object literal of a dictionary file (`I18N.add("xx", { "English": "…", … });`): JSON once its
/// `//` comments and trailing commas are gone (the files are JavaScript, written by hand).
fn js_object(text: &str) -> BTreeMap<String, String> {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else { return BTreeMap::new() };
    if end < start {
        return BTreeMap::new();
    }
    let src: Vec<char> = text[start..=end].chars().collect();
    let mut out = String::with_capacity(src.len());
    let (mut i, mut in_str) = (0, false);
    while i < src.len() {
        let c = src[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < src.len() {
                out.push(src[i + 1]);
                i += 1;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && src.get(i + 1) == Some(&'/') {
            // a comment, to the end of its line
            while i < src.len() && src[i] != '\n' {
                i += 1;
            }
            continue;
        } else if c == ',' {
            // (a trailing comma: dropped)
            let next = src[i + 1..].iter().find(|c| !c.is_whitespace());
            if !matches!(next, Some('}') | Some(']')) {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    serde_json::from_str(&out).unwrap_or_default()
}

/// The fonts bundled with the pages (web/fonts, SIL Open Font License), by file name: the phone apps
/// load them from here instead of carrying their own copies.
/// (fonts.css's `url("fonts/<file>")`s: the files the pages draw with)
pub fn font_files() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in bundled("fonts.css").split("url(\"fonts/").skip(1) {
        let file = part.split('"').next().unwrap_or("").to_string();
        if file.ends_with(".ttf") && !out.contains(&file) {
            out.push(file);
        }
    }
    out
}

/// A bundled font file's bytes (`font_files`), None for any other name.
pub fn font(file: &str) -> Option<&'static [u8]> {
    if !file.ends_with(".ttf") || file.contains('/') {
        return None;
    }
    crate::tv_server::asset(&format!("fonts/{file}")).map(|(_, b)| b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_languages_are_the_desktops_list() {
        let langs = ui_languages();
        assert_eq!(langs[0], english());
        assert_eq!(langs.len(), 33, "{langs:?}");
        let ar = langs.iter().find(|l| l.code == "ar").unwrap();
        assert_eq!((ar.name.as_str(), ar.rtl), ("العربية", true));
        assert!(langs.iter().any(|l| l.code == "zh-Hant" && !l.rtl));
        assert_eq!(langs.iter().filter(|l| l.rtl).count(), 3, "ar, ur, fa");
    }

    #[test]
    fn every_language_has_its_dictionaries() {
        for l in ui_languages().iter().filter(|l| l.code != "en") {
            let desktop = desktop_dictionary(&l.code);
            assert!(desktop.len() > 300, "{}: {} desktop phrases (a file that doesn't read?)", l.code, desktop.len());
            for set in [PHONE, ANDROID, IOS] {
                let json = set.iter().find(|(c, _)| *c == l.code).unwrap_or_else(|| panic!("no phone dictionary for {}", l.code)).1;
                serde_json::from_str::<BTreeMap<String, String>>(json).unwrap_or_else(|e| panic!("{}: {e}", l.code));
            }
            assert!(ui_phrases(&l.code, Platform::Android).len() > desktop.len());
            assert!(ui_phrases(&l.code, Platform::Ios).len() > desktop.len());
        }
        // (and no dictionary file left out of the lists above)
        for dir in ["phone", "android", "ios"] {
            let n = std::fs::read_dir(format!("{}/phrases/{dir}", env!("CARGO_MANIFEST_DIR"))).unwrap().count();
            assert_eq!(n, PHONE.len(), "phrases/{dir}");
        }
    }

    /// F268 (support #1767): on the Xbox's Home the stream waits for a game; that is said in Persian, with what to do.
    #[test]
    fn the_xbox_home_is_said_in_persian() {
        let desktop = "Paused while {name} shows Home (so the game keeps HDR and Atmos)";
        assert!(desktop_dictionary("fa").get(desktop).is_some_and(|s| s.contains("(Home)")));
        // (a message with a name in it is only found through this list)
        assert!(include_str!("../web/i18n.js").contains(&format!("\"{desktop}\",")));
        assert!(ui_phrases("fa", Platform::Ios).contains_key("Paused while the Xbox shows Home (so the game keeps HDR and Atmos)"));
    }

    #[test]
    fn the_later_dictionaries_win() {
        let desktop = desktop_dictionary("ar");
        assert_eq!(desktop.get("Live translations").map(String::as_str), Some("الترجمات المباشرة"));
        let android = ui_phrases("ar", Platform::Android);
        let ios = ui_phrases("ar", Platform::Ios);
        // a phone phrase, in both phone apps
        assert!(android.contains_key("Picture source") && ios.contains_key("Picture source"));
        // what only the iPhone app says stays its own
        let only_ios: BTreeMap<String, String> = serde_json::from_str(IOS.iter().find(|(c, _)| *c == "ar").unwrap().1).unwrap();
        for (k, v) in &only_ios {
            assert_eq!(ios.get(k), Some(v));
        }
        assert!(ui_phrases("en", Platform::Ios).is_empty());
        assert!(ui_phrases("../x", Platform::Ios).is_empty());
    }

    #[test]
    fn a_dictionary_file_reads_with_its_comments_and_trailing_commas() {
        let d = js_object("I18N.add(\"xx\", {\n  // a comment, with \"quotes\", and a comma,\n  \"A, b\": \"c // not a comment\",\n  \"Say \\\"hi\\\"\": \"d\",\n});");
        assert_eq!(d.get("A, b").map(String::as_str), Some("c // not a comment"));
        assert_eq!(d.get("Say \"hi\"").map(String::as_str), Some("d"));
    }

    #[test]
    fn the_fonts_are_the_pages_own() {
        let files = font_files();
        assert!(files.iter().any(|f| f == "Lalezar-Regular.ttf") && files.iter().any(|f| f == "NotoSansArabic.ttf"), "{files:?}");
        // (Gamefa: "Tajawal" draws Noto Sans Arabic, see web/fonts.css)
        assert_eq!(files.len(), 4, "{files:?}");
        for f in &files {
            assert!(font(f).is_some_and(|b| b.len() > 10_000), "{f}");
        }
        assert!(font("Cairo-OFL.txt").is_none() && font("../fonts.css").is_none());
    }
}
