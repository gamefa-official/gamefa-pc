//! The phone API's interface calls: what an app reads before its first screen.

use vi_translator_ffi::ui::{settings_schema, ui_font, ui_font_files, ui_languages, ui_phrases};

#[test]
fn an_app_gets_its_words_fonts_and_menus() {
    let langs = ui_languages();
    assert_eq!(langs[0].code, "en");
    assert!(langs.iter().any(|l| l.code == "ar" && l.rtl));
    let ar: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&ui_phrases("ar".into(), "ios".into())).unwrap();
    assert!(ar.contains_key("Live translations") && ar.contains_key("Picture source"));
    assert_eq!(ui_phrases("en".into(), "android".into()), "{}");
    for f in ui_font_files() {
        assert!(ui_font(f.clone()).is_some_and(|b| !b.is_empty()), "{f}");
    }
    assert!(ui_font("fonts.css".into()).is_none());
    let s: serde_json::Value = serde_json::from_str(&settings_schema("android".into())).unwrap();
    assert_eq!(s["platform"], "android");
    assert!(s["sections"].as_array().is_some_and(|a| a.len() >= 5));
}
