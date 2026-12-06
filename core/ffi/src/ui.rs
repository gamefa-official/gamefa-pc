//! The apps' shared interface: the phrases each screen is shown with, the bundled fonts, and the
//! settings menus' description (the core's phrases.rs and settings_schema.rs). None of it needs an
//! `Engine`: an app can read it before the engine starts (its first screen, its fonts).

use vi_translator_core::phrases::{self, Platform};
use vi_translator_core::settings_schema;

/// An interface language (the app's own words, not the game's: see `languages`).
#[derive(uniffi::Record, Clone, Debug)]
pub struct UiLanguage {
    pub code: String,
    /// its own name ("العربية")
    pub name: String,
    pub rtl: bool,
}

/// The interface languages, English first (the desktop's list).
#[uniffi::export]
pub fn ui_languages() -> Vec<UiLanguage> {
    phrases::ui_languages().into_iter().map(|l| UiLanguage { code: l.code, name: l.name, rtl: l.rtl }).collect()
}

/// The interface's phrases in a language, as a JSON object keyed by the English phrase:
/// `{"Live translations": "الترجمات المباشرة", …}`. `platform`: "android" or "ios" (the desktop's
/// phrases, the phone apps' and the app's own), "desktop" (the desktop's alone). `{}` for English;
/// a phrase it doesn't have stays English.
#[uniffi::export]
pub fn ui_phrases(lang: String, platform: String) -> String {
    serde_json::to_string(&phrases::ui_phrases(&lang, Platform::from_name(&platform))).unwrap_or_else(|_| "{}".into())
}

/// The fonts bundled with the core, by file name ("Tajawal-Regular.ttf" …): what the app draws its
/// Arabic and its font previews with (`ui_font`), without copies of its own.
#[uniffi::export]
pub fn ui_font_files() -> Vec<String> {
    phrases::font_files()
}

/// A bundled font file's bytes (one of `ui_font_files`), None for any other name.
#[uniffi::export]
pub fn ui_font(file: String) -> Option<Vec<u8>> {
    phrases::font(&file).map(<[u8]>::to_vec)
}

/// The settings menus, described for one app ("android", "ios", "desktop"): JSON, see the core's
/// settings_schema.rs. The apps draw their settings screens from it.
#[uniffi::export]
pub fn settings_schema(platform: String) -> String {
    let mut s = settings_schema::schema(Platform::from_name(&platform));
    // (no PaddleOCR in this build — 32-bit Android, where ONNX Runtime has no ready-made build: not offered)
    if !vi_translator_core::ocr::HAS_PAGES_READER {
        // (nothing to choose: every reader is the phone's)
        if let Some(o) = s.as_object_mut() {
            o.remove("readers");
        }
        for sec in s["sections"].as_array_mut().into_iter().flatten() {
            if let Some(items) = sec["items"].as_array_mut() {
                items.retain(|i| i["key"] != "paddle_pages");
            }
        }
    }
    s.to_string()
}
