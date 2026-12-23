//! The settings menus every app draws, described once: which settings there are, what kind of
//! control each is, its range or choices, its default, the English words it is shown with (the
//! phrase key: each app translates them with its interface dictionaries, phrases.rs) and on which
//! apps it shows. The desktop's window (a Tauri command), Android and iOS (the phone library's
//! `settings_schema`) draw their menus from it in their own look, so a setting added or changed here
//! reaches every app; the screens that are an app's own (linking a console, the TVs) stay native.
//!
//! The values themselves are config.json's (config.rs): the apps read them from the settings JSON and
//! save a patch of the keys they changed, as before. `clean_patch` keeps a patch's values within what
//! the schema allows (a number in its range, a choice from its list).
//!
//! `schema(platform)` is resolved for one app: what it doesn't show is left out, and an item's
//! wording or range for that app (`for` below) is already applied. Its JSON:
//!
//! ```text
//! { "version": 1, "platform": "android",
//!   "sections": [{ "id": "timing", "title": "Timing", "target": "config", "items": [Item …] } …],
//!   "engines": [{ "id", "name", "badge", "about" }],          the translation services, in order
//!   "placements" | "text_pos" | "backgrounds" | "valign" | "halign": [Option],   a read area's choices
//!   "pos_labels": ["Left %", "Top %", "Width %", "Height %"],
//!   "fonts": [{ "name", "note", "file" }],                     the bundled fonts (phrases::font)
//!   "snap_services": [{ "id", "name" }],                       snapshot services beyond the engines
//!   "snap_reads_picture": ["claude", "openai"],                engines that read the picture itself
//!   "snap_help": { "<service id>" | "": "…" },                 the service's note ("" = any other)
//!   "content_groups": [{ "id", "title" }],                     What's translated: the headings …
//!   "content_switches": { "<switch id>": { "name", "about" } } … and each switch's words
//! }
//! Item:   { "key", "kind": check | range | size | select | text | password | textarea | color,
//!           "label", "help"?, "placeholder"?, "default"?, "min"?, "max"?, "step"?, "unit"?, "max_len"?,
//!           "options"?: [Option], "when"?: [Cond], "enabled_when"?: [Cond],
//!           "timed"?: true        (timing: the game profile's own until the player sets theirs),
//!           "look"?: "cover" | "above"   (fx: only with that look of the profile; else greyed out),
//!           "off_note"?: "…"      (fx: said under it while greyed out),
//!           "default_on"?: [area id]     (fx: on by default for these areas) }
//! Option: { "value", "label" }       Cond: { "key", "in": [value …] } (all of them must hold)
//! ```
//!
//! A section can be marked `only` for some apps, as an item can (left out of the others).
//! A section's `target` says where its keys are: "config" (config.json's top level), "style" (a read
//! area's text style: its own `style`, else the profile's), "fx" (`area_fx[<area id>]`).

use serde_json::{Map, Value, json};

use crate::config::{Config, Style};
use crate::phrases::Platform;

/// Goes up when the schema's shape changes (an app can tell an older core).
pub const VERSION: u32 = 1;

fn opts(list: &[(&str, &str)]) -> Value {
    Value::Array(list.iter().map(|(v, l)| json!({ "value": v, "label": l })).collect())
}

fn when(key: &str, values: Value) -> Value {
    json!([{ "key": key, "in": values }])
}

/// The Arabic varieties Claude and ChatGPT can write (translate.rs's prompts).
const DIALECTS: &[(&str, &str)] = &[
    ("msa", "Modern Standard (الفصحى)"),
    ("egyptian", "Egyptian (مصري)"),
    ("gulf", "Gulf (خليجي)"),
    ("levantine", "Levantine (شامي)"),
    ("saudi", "Saudi (سعودي)"),
];

const LLM_NOTES_HELP: &str = "Optional. Names, places, terms or a tone to keep the same, one per line. They are sent with every line the model translates (ready translations don't use them).";

/// The translation services (`Config::engine`), in the order they're offered.
fn engines() -> Value {
    json!([
        { "id": "local", "name": "Local (offline)", "badge": "Free",
          "about": "Runs on this PC. No account or internet after a one-time ~110 MB download per language. Basic, literal quality. Not every language has one.",
          // (the phones: their own on-device translation, Google's ML Kit or Apple's Translation, not an
          // offline model in the core: see translate::DeviceMt)
          "for": { "phone": { "about": "Runs on this phone: free, no account. Each language downloads once (about 30 MB), then it works offline. Basic, literal quality." } } },
        { "id": "memory", "name": "Translation memory only", "badge": "Free", "only": ["phone"],
          "about": "Only lines the translation memory and the reviewed translations know are shown. No account needed." },
        { "id": "deepl", "name": "DeepL", "badge": "Free tier", "about": "Very good quality. The free API plan includes 500,000 characters a month." },
        { "id": "azure", "name": "Microsoft Azure Translator", "badge": "Free tier", "about": "Good quality. The free tier includes 2 million characters a month." },
        { "id": "google", "name": "Google Cloud Translation", "badge": "Free tier", "about": "Good quality. Around 500,000 free characters a month." },
        { "id": "libre", "name": "LibreTranslate", "badge": "Free / self-hosted", "about": "Open source. Use your own server or a hosted one." },
        { "id": "claude", "name": "Claude (Anthropic)", "badge": "≈ $1 per game", "about": "Best with slang, jokes and context. Can use a dialect. Paid per use." },
        { "id": "openai", "name": "ChatGPT (OpenAI)", "badge": "≈ $1 per game", "about": "Natural translations with context, like Claude. Can use a dialect. Paid per use." },
    ])
}

/// Each translation service's own settings (its key, model …), shown under the chosen one.
fn engine_fields() -> Value {
    let llm = json!(["claude", "openai"]);
    json!([
        { "key": "deepl_key", "kind": "password", "label": "DeepL API key", "help": "Free keys end in :fx", "when": when("engine", json!(["deepl"])) },
        { "key": "azure_key", "kind": "password", "label": "Azure Translator key", "when": when("engine", json!(["azure"])) },
        { "key": "azure_region", "kind": "text", "label": "Region (e.g. westeurope)", "help": "Leave empty for a global resource", "when": when("engine", json!(["azure"])) },
        { "key": "google_key", "kind": "password", "label": "Google Cloud API key", "when": when("engine", json!(["google"])) },
        { "key": "libre_url", "kind": "text", "label": "Server URL", "when": when("engine", json!(["libre"])) },
        { "key": "libre_key", "kind": "password", "label": "API key (if the server needs one)", "when": when("engine", json!(["libre"])) },
        { "key": "claude_key", "kind": "password", "label": "Anthropic API key", "when": when("engine", json!(["claude"])) },
        { "key": "claude_model", "kind": "select", "label": "Model", "when": when("engine", json!(["claude"])),
          "options": opts(&[("claude-haiku-5-5", "Claude Haiku 5.5 — cheapest, fast"), ("claude-sonnet-5-5", "Claude Sonnet 5.5 — better"), ("claude-opus-5-5", "Claude Opus 5.5 — best, ~40× Haiku's price")]) },
        { "key": "openai_key", "kind": "password", "label": "OpenAI API key", "when": when("engine", json!(["openai"])) },
        { "key": "openai_model", "kind": "select", "label": "Model", "when": when("engine", json!(["openai"])),
          "options": opts(&[("gpt-6-luna", "GPT-6 Luna — cheapest, fast"), ("gpt-6.1-terra", "GPT-6.1 Terra — better"), ("gpt-6.2-sol", "GPT-6.2 Sol — best, ~20× Luna's price")]) },
        // (the Arabic variety only applies to Arabic)
        { "key": "dialect", "kind": "select", "label": "Arabic variety", "options": opts(DIALECTS),
          "when": [{ "key": "engine", "in": llm }, { "key": "target_lang", "in": ["ar"] }] },
        { "key": "llm_notes", "kind": "textarea", "label": "Your notes for the model", "help": LLM_NOTES_HELP, "max_len": 1500, "when": when("engine", llm) },
    ])
}

/// Source → Timing. The last three are the game profile's own timing until the player moves one
/// (`Config::timing`); the ranges are what `Config::timing` and `Timing::sanitize` keep them within.
fn timing() -> Value {
    json!([
        // (Gamefa, owner 2026-12-23; Android and Windows have it under «ظاهر زیرنویس»)
        { "key": "gamefa_stay_s", "kind": "range", "label": "Keep each subtitle on screen longer (seconds)", "min": 0, "max": 12, "step": 1, "only": ["ios"],
          "help": "Each subtitle stays this many seconds longer, to give you time to read. If the next line comes sooner, it takes its place. 0: as it was." },
        { "key": "picture_4k", "kind": "check", "label": "4K picture", "only": ["desktop"],
          "help": "A 4K capture card runs at 4K, and the picture in this app is shown in 4K (also a 4K game window). For playing on this app's picture on a 4K screen. Needs a strong PC; text is read either way." },
        { "key": "capture_fps", "kind": "range", "label": "Frames captured for reading text (per second)", "min": 1, "max": 60, "step": 1,
          "help": "Full-size frames used for reading text, game pages and saved frames. Also how often the pause menu checks whether its text changed. 12 is plenty; more costs CPU, especially at 4K. From OBS, about 12 is the most it can deliver.",
          // (a phone: 1–30, what `Config::normalize` keeps it within)
          "for": { "phone": { "max": 30 } } },
        { "key": "preview_fps", "kind": "range", "label": "Live preview frame rate (per second)", "min": 5, "max": 60, "step": 5, "only": ["desktop"],
          "help": "Only the picture in this app (small frames, made only while it's visible). Doesn't change how text is read." },
        // (a phone reads a fifth of a second apart at the quickest: see PHONE_TIMING)
        { "key": "interval_ms", "kind": "range", "label": "How often areas are read (ms)", "min": 16, "max": 1000, "step": 2, "timed": true,
          "help": "Lower = faster reaction, more CPU.", "for": { "phone": { "min": 100, "step": 50 } } },
        { "key": "stable_ms", "kind": "range", "label": "Wait for text to settle before translating (ms)", "min": 0, "max": 1500, "step": 10, "timed": true,
          "help": "Avoids translating half-faded lines.", "for": { "phone": { "step": 50 } } },
        { "key": "clear_after_ms", "kind": "range", "label": "Treat the English as gone after (ms)", "min": 50, "max": 3000, "step": 10, "timed": true,
          "help": "Ignores short OCR blinks. The translation then stays as long as the English was on screen, and switches to the next line as soon as it is ready.",
          "for": { "phone": { "min": 200, "step": 100 } } },
    ])
}

/// A read area's text style (`Style`; the area's font is chosen on its card). The ranges are
/// `Style::sanitize`'s.
fn style() -> Value {
    json!([
        { "key": "font_size", "kind": "size", "label": "Text size (px at 1080p; scales with the game window)", "min": 10, "max": 96, "step": 1, "unit": "px" },
        { "key": "bold", "kind": "check", "label": "Bold" },
        { "key": "line_height", "kind": "range", "label": "Line spacing", "min": 1, "max": 2.2, "step": 0.05 },
        { "key": "text_color", "kind": "color", "label": "Text color" },
        { "key": "keep_colors", "kind": "check", "label": "Color highlighted words like the game does" },
        { "key": "bg_color", "kind": "color", "label": "Box color" },
        { "key": "bg_opacity", "kind": "range", "label": "Box opacity", "min": 0, "max": 1, "step": 0.05 },
        { "key": "padding", "kind": "range", "label": "Box padding", "min": 0, "max": 30, "step": 1 },
        { "key": "radius", "kind": "range", "label": "Box corner roundness", "min": 0, "max": 30, "step": 1 },
        { "key": "outline_color", "kind": "color", "label": "Text outline color" },
        { "key": "outline_width", "kind": "range", "label": "Text outline width", "min": 0, "max": 6, "step": 0.5 },
        { "key": "shadow", "kind": "check", "label": "Text shadow" },
    ])
}

/// How an area's translation comes on screen (`AreaFx`), by area id, for every profile.
fn fx() -> Value {
    let fades: Vec<Value> = [0, 100, 150, 250, 400, 600].iter().map(|ms| json!({ "value": ms, "label": if *ms == 0 { "Off".to_string() } else { format!("{ms} ms") } })).collect();
    let on_for = |f: fn(&str) -> bool| -> Vec<&str> { ["subtitles", "help", "instructions"].into_iter().filter(|a| f(a)).collect() };
    json!([
        { "key": "cover_min", "kind": "check", "label": "Black box at least as big as the game's text", "default": true, "look": "cover" },
        { "key": "cover_early", "kind": "check", "label": "Black box as soon as the text appears, before its translation", "default": true, "look": "cover",
          "off_note": "The black box is for the look \"Over the game's text\" (Game profile)." },
        { "key": "stack_up", "kind": "check", "label": "Lines stack up from the bottom line: the lines above are read only when the bottom one is there",
          "default": false, "default_on": on_for(crate::config::stack_default) },
        { "key": "ride", "kind": "check", "label": "Right above the stacked lines, moving up with them (with the subtitles and the bottom instructions as one block)",
          "default": false, "default_on": on_for(crate::config::ride_default), "look": "above",
          "off_note": "Moving above the lines is for the look \"Above the game's text\" (Game profile)." },
        { "key": "accent", "kind": "check", "label": "A border in Vice City colours, to tell it apart", "default": false },
        { "key": "reviewed_only", "kind": "check", "label": "Only reviewed translations: a reading that matches none isn't shown",
          "default": false, "default_on": on_for(|a| crate::config::AreaFx::default().reviewed_only(a)) },
        { "key": "fade_ms", "kind": "select", "label": "Fade in", "default": 0, "options": fades },
    ])
}

/// Snapshot → its service's settings (the service itself is chosen from `engines` and
/// `snap_services`; the keyboard shortcut and the folder are the desktop's own).
fn snapshot() -> Value {
    let azure = when("snap_service", json!(["azure-image"]));
    let gemini = when("snap_service", json!(["gemini-image"]));
    json!([
        { "key": "snap_azure_endpoint", "kind": "text", "label": "Azure endpoint", "placeholder": "https://<name>.cognitiveservices.azure.com", "when": azure },
        { "key": "snap_azure_key", "kind": "password", "label": "Azure key", "when": azure },
        { "key": "snap_gemini_key", "kind": "password", "label": "Gemini API key", "when": gemini },
        { "key": "snap_gemini_model", "kind": "select", "label": "Model", "when": gemini,
          "options": opts(&[("gemini-nano-banana-2.1", "Nano Banana 2.1 — recommended, about $0.05 a picture"), ("gemini-3-pro-image", "Nano Banana Pro — best text, about $0.13 a picture"), ("gemini-3.1-flash-lite-image", "Nano Banana 2 Lite — fastest, about $0.03 a picture")]) },
        { "key": "snap_style", "kind": "select", "label": "Behind the translation", "options": opts(&[("blur", "The picture, blurred"), ("solid", "A solid color")]) },
        { "key": "snap_save", "kind": "check", "label": "Keep every snapshot in Pictures\\VI Translator\\snapshots",
          "for": { "android": { "label": "Keep every snapshot in the phone's Pictures, in VI Translator" }, "ios": { "label": "Keep every snapshot in Photos" } } },
        { "key": "snap_lan", "kind": "check", "label": "Allow snapshots from the home-network page", "help": "Phones and tablets showing the live translations get a snapshot button too." },
    ])
}

/// Show on → Preview: the preview's frames-per-second badge.
fn preview() -> Value {
    json!([
        { "key": "fps_badge", "kind": "check", "label": "Show frames per second (fps) on the preview" },
        { "key": "fps_corner", "kind": "select", "label": "Where it shows", "enabled_when": when("fps_badge", json!([true])),
          "options": opts(&[("top-left", "Top left"), ("top-right", "Top right"), ("bottom-left", "Bottom left"), ("bottom-right", "Bottom right")]) },
    ])
}

/// Streaming: Remote Play's stream from the PS5 or the Xbox, in every app (config.rs's `stream_*`).
/// Each one's default is how the stream worked before these settings. The numbers are
/// `config::STREAM_*`, which `Config::normalize` keeps to.
fn streaming() -> Value {
    let num = |v: u32, unit: &str| json!({ "value": v, "label": format!("{v}{unit}") });
    let resolutions: Vec<Value> = crate::config::STREAM_RESOLUTIONS.iter().map(|&r| num(r, "p")).collect();
    let xbox_resolutions: Vec<Value> = crate::config::XBOX_RESOLUTIONS
        .iter()
        .map(|&r| if r == crate::config::XBOX_AUTO_RESOLUTION { json!({ "value": r, "label": "Automatic" }) } else { num(r, "p") })
        .collect();
    let fps: Vec<Value> = crate::config::STREAM_FPS.iter().map(|&f| num(f, " fps")).collect();
    let bitrates: Vec<Value> = crate::config::STREAM_BITRATES
        .iter()
        .map(|&b| if b == 0 { json!({ "value": 0, "label": "Automatic" }) } else { num(b, " kbps") })
        .collect();
    let read: Vec<Value> = crate::config::STREAM_READ_FPS
        .iter()
        .map(|&f| if f == 0 { json!({ "value": 0, "label": "Same as the capture rate" }) } else { num(f, " fps") })
        .collect();
    json!([
        { "key": "ps5_resolution", "kind": "select", "label": "Stream resolution (PS5)", "options": resolutions,
          "help": "The picture the console sends. The stream starts again when it changes." },
        { "key": "xbox_resolution", "kind": "select", "label": "Stream resolution (Xbox)", "options": xbox_resolutions,
          "help": "The picture the console sends. Automatic: 1080p, or 720p on a phone that can't keep up with it. The stream starts again when it changes." },
        { "key": "stream_fps", "kind": "select", "label": "Stream frame rate", "options": fps,
          "help": "PS5 only. 30 halves the work of the network and the decoder." },
        { "key": "stream_bitrate_kbps", "kind": "select", "label": "Stream bitrate", "options": bitrates,
          "help": "PS5 only. Automatic: 15000 kbps at 1080p, 10000 at 720p. Lower helps on a weak Wi-Fi." },
        { "key": "stream_codec", "kind": "select", "label": "Video codec", "options": opts(&[("h264", "H.264"), ("h265", "H.265 (HEVC)")]),
          "help": "PS5 only. H.265 is sharper at the same bitrate but needs hardware decoding; without it the stream is H.264." },
        { "key": "stream_decoder", "kind": "select", "label": "Video decoder", "options": opts(&[("software", "Software (CPU)"), ("hardware", "Hardware (GPU)")]),
          // (iOS has no other decoder for the picture than its hardware one: no choice there)
          "default": "hardware", "for": { "ios": { "options": opts(&[("hardware", "Hardware (GPU)")]) } },
          "help": "Hardware decoding uses the graphics chip: less work for the CPU, and needed for H.265. If it can't start, software decoding is used." },
        { "key": "stream_read_fps", "kind": "select", "label": "Stream frames converted for reading text (per second)", "options": read,
          "help": "Fewer conversions leave the CPU more time. The preview keeps its own rate." },
        { "key": "stream_threaded", "kind": "check", "label": "Convert the picture on a separate thread",
          "help": "The stream's own thread only hands each picture over; a slow step skips a picture instead of holding up the stream." },
        { "key": "stream_fast_recovery", "kind": "check", "label": "Ask for a new keyframe right after a loss",
          "help": "After lost or damaged frames the picture recovers sooner, for a short burst of extra data." },
        { "key": "stream_stats", "kind": "check", "label": "Show stream statistics on the preview",
          "help": "Frames received, decoded and shown per second, decoding time, lost and bad frames, bitrate, size and codec." },
    ])
}

/// Show on → Live translations on other devices (the home-network page, lan_page.rs).
fn sharing() -> Value {
    json!([
        { "key": "lan_page", "kind": "check", "label": "Share on my home network" },
        { "key": "lan_control", "kind": "check", "label": "Allow changes from that page",
          "help": "Lets the page switch the overlays and the live translations, and show or hide read areas and game pages." },
    ])
}

/// What's translated (Game pages): the headings of `config::content_switches`' groups, and each
/// switch's name and note.
fn content() -> (Value, Value) {
    let groups = json!([
        { "id": "phone", "title": "Phone translations" },
        { "id": "menus", "title": "Pause menu and map" },
        { "id": "notices", "title": "Help, instructions and notices" },
        { "id": "screens", "title": "Other screens" },
    ]);
    let text: &[(&str, &str, &str)] = &[
        ("phone_text", "WhatUp chats", "The phone's chats, translated on a second phone beside it."),
        ("phone_bubble", "Message bubble", "A new message's bubble at the bottom right, translated above it."),
        ("pause_home", "First page and Game page", "The menu's first page (Map, Game, Store, Help…), saving and loading, and their questions."),
        ("pause_map", "Map", "The objective card at the top left of the map."),
        ("pause_map_index", "Map index", "The map's list on the left: Personal, Story, Robberies and the rest."),
        ("pause_map_box", "Map place box", "The box of the place or mission under the cursor, drawn again under it."),
        ("pause_map_buttons", "Map buttons", "The map's buttons at the bottom right: Recenter, 2D view, Add marker and the rest."),
        ("pause_brief", "Brief", "The Brief tab: what was said, help texts and objectives so far."),
        ("brief_text", "Brief text only", "In the Brief tab, only the text on the right: the dialogue, help texts and objectives. The rest of the pause menu isn't translated while it's on."),
        ("pause_jason_lucia", "Jason & Lucia", "The Jason & Lucia tab."),
        ("pause_progress", "Progress and stats", "The Progress tab's cards and the stats pages."),
        ("pause_help", "Help pages", "The Help menu's pages: Basics, Inventory, Vehicles and the rest."),
        ("pause_settings", "Settings pages", "The settings: controls, display, audio and the rest."),
        ("pause_tabs", "Tab names", "The row of tabs at the top of every page."),
        ("help", "Help box", "The help box at the top left."),
        ("instructions", "Instructions", "The instructions under the subtitles."),
        ("game_notices", "Game notices", "The game's notices, like “Controller disconnected”."),
        ("buttons", "Buttons", "The buttons at the bottom right, wherever they show: each icon with its word."),
        ("wasted", "Wasted and Busted", "The big “wasted” when you die and “busted” when you're arrested."),
        ("mission_failed", "Mission failed", "The “failed” page when a mission is lost: its reason and buttons."),
        ("weapon_wheel", "Weapon wheel", "The weapon and item wheel: its tabs, the selected item and its stats."),
        ("photo_mode", "Photo mode", "The photo mode's panel: its settings and their descriptions."),
        ("place_lookup", "Looking for a place", "Looking round for places while driving or walking: the card of the place in view, its actions and the legend."),
    ];
    let switches: Map<String, Value> = text.iter().map(|(id, name, about)| (id.to_string(), json!({ "name": name, "about": about }))).collect();
    (groups, Value::Object(switches))
}

/// The fonts bundled with the pages, with what each is good for, and the file each is drawn from
/// (fonts.css: a family's first file).
fn fonts() -> Value {
    let notes = [
        ("Lalezar", "heavy display, great for game titles"),
        ("Changa", "bold geometric"),
        ("Cairo", "clean, many weights"),
        ("Tajawal", "clean text"),
        ("Noto Sans Arabic Medium", "like GTA VI's subtitles"),
    ];
    let css = crate::tv_server::asset("fonts.css").map(|(_, b)| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    let file_of = |family: &str| -> String {
        let at = css.find(&format!("font-family: \"{family}\";"));
        at.and_then(|i| css[i..].split("url(\"fonts/").nth(1)).and_then(|s| s.split('"').next()).unwrap_or("").to_string()
    };
    Value::Array(notes.iter().map(|(name, note)| json!({ "name": name, "note": note, "file": file_of(name) })).collect())
}

fn section(id: &str, title: Option<&str>, target: &str, items: Value) -> Value {
    json!({ "id": id, "title": title, "target": target, "items": items })
}

/// The whole schema, before it is resolved for an app (`only` and `for` still in it).
fn raw() -> Value {
    let (content_groups, content_switches) = content();
    json!({
        "version": VERSION,
        "sections": [
            section("engine_fields", None, "config", engine_fields()),
            section("timing", Some("Timing"), "config", timing()),
            section("style", Some("Text style"), "style", style()),
            section("fx", Some("Showing the translation"), "fx", fx()),
            section("snapshot", Some("Snapshot service"), "config", snapshot()),
            section("preview", Some("Preview"), "config", preview()),
            section("sharing", Some("Live translations on other devices"), "config", sharing()),
            section("streaming", Some("Streaming"), "config", streaming()),
        ],
        "engines": engines(),
        "placements": opts(&[
            ("under_text", "Below the game's text box (same left edge, at most its width)"),
            ("above_text", "Just above the game's text (centred on it)"),
            ("above", "Above the area"), ("below", "Below the area"), ("right", "To the right"), ("left", "To the left"),
            ("over", "On top of the area"), ("custom", "Custom position (drag it in the preview)"),
        ]),
        // where the translation's box sits in its region (the preset placements)
        "text_pos": opts(&[
            ("", "Automatic for this placement"),
            ("top-left", "Top left"), ("top-center", "Top centre"), ("top-right", "Top right"),
            ("middle-left", "Middle left"), ("middle-center", "Middle centre"), ("middle-right", "Middle right"),
            ("bottom-left", "Bottom left"), ("bottom-center", "Bottom centre"), ("bottom-right", "Bottom right"),
        ]),
        "backgrounds": opts(&[("", "Its text style's box"), ("none", "None — outlined text, like game subtitles"), ("game", "Game-style dark box")]),
        // placement "custom": where the text sits in its region
        "valign": opts(&[("top", "Text at the top"), ("middle", "Text in the middle"), ("bottom", "Text at the bottom")]),
        "halign": opts(&[("right", "Right"), ("center", "Centre"), ("left", "Left")]),
        "pos_labels": ["Left %", "Top %", "Width %", "Height %"],
        "fonts": fonts(),
        "snap_services": [
            { "id": "gemini-image", "name": "Gemini (Nano Banana) — redraws the picture in the language" },
            { "id": "azure-image", "name": "Azure image translation — picture in, picture out" },
        ],
        "snap_reads_picture": ["claude", "openai"],
        "snap_help": {
            "gemini-image": "Google's image model redraws the whole picture with its text in the language: the most natural look. It can change small details (an icon, a number, a car), takes 10–30 s and Google bills about $0.03–0.13 per picture. Needs a Gemini API key from Google AI Studio.",
            "azure-image": "Azure redraws the picture with the translation. Needs an Azure Translator resource with its own endpoint (https://<name>.cognitiveservices.azure.com) and its key. Billed by Azure per picture.",
            "claude": "The picture and the text the app found go to the model in one request: it fixes misread words and translates with the whole screen as context. Uses the key and model from the Translator tab.",
            "openai": "The picture and the text the app found go to the model in one request: it fixes misread words and translates with the whole screen as context. Uses the key and model from the Translator tab.",
            "": "Each piece of text is translated on its own, the translation memory first, so the game's words match the subtitles.",
        },
        "content_groups": content_groups,
        "content_switches": content_switches,
    })
}

fn platform_name(p: Platform) -> &'static str {
    match p {
        Platform::Desktop => "desktop",
        Platform::Android => "android",
        Platform::Ios => "ios",
    }
}

/// Is a thing marked `only` for some apps shown on this one ("phone" = both phone apps)?
fn shown_on(v: &Value, p: Platform) -> bool {
    match v.get("only").and_then(Value::as_array) {
        None => true,
        Some(only) => only.iter().any(|o| o == platform_name(p) || (o == "phone" && p.is_phone())),
    }
}

/// An item (or engine) for one app: `for.phone`, then `for.<app>`, laid over it; `only`/`for` gone.
fn resolve_one(v: &Value, p: Platform) -> Value {
    let mut o = v.as_object().cloned().unwrap_or_default();
    let over = o.remove("for");
    o.remove("only");
    if let Some(over) = over {
        let mut keys = Vec::new();
        if p.is_phone() {
            keys.push("phone");
        }
        keys.push(platform_name(p));
        for k in keys {
            if let Some(m) = over.get(k).and_then(Value::as_object) {
                o.extend(m.clone());
            }
        }
    }
    Value::Object(o)
}

/// The settings menus as one app draws them (see the module's notes): with each config and style
/// item's default (the app's own: a phone's timing is PHONE_TIMING).
pub fn schema(p: Platform) -> Value {
    let mut s = raw();
    let defaults = Config { phone: p.is_phone(), ..Config::default() };
    let mut cfg = serde_json::to_value(&defaults).unwrap_or_default();
    let t = defaults.default_timing();
    for (k, v) in [("capture_fps", t.capture_fps as u64), ("preview_fps", t.preview_fps as u64), ("interval_ms", t.interval_ms), ("stable_ms", t.stable_ms), ("clear_after_ms", t.clear_after_ms)] {
        cfg[k] = json!(v);
    }
    // (the stream's, each app's own: 0 in a fresh config means "the app's")
    cfg["stream_fps"] = json!(defaults.default_stream_fps());
    cfg["ps5_resolution"] = json!(defaults.ps5_resolution());
    cfg["xbox_resolution"] = json!(defaults.xbox_resolution_choice());
    // Each read area's and game page's text reader, chosen on its own item (config.rs's `readers`): the choice's
    // words, and what's read with PaddleOCR unless the player chose (the rest: the system's reader)
    let paddle_by_default: Vec<&str> = ["area:subtitles", "area:instructions", "area:help", "chat", "bubble", "page:pause_map", "page:pause_map_box", "page:place_lookup"].into_iter().filter(|k| defaults.default_reader_paddle(k)).collect();
    let system = if p.is_phone() { "The phone's reader (faster)" } else { "System reader (faster)" };
    s["readers"] = json!({
        "label": "Text reader",
        "options": opts(&[("system", system), ("paddle", "PaddleOCR (better quality)")]),
        "paddle_by_default": paddle_by_default,
    });
    let style = serde_json::to_value(Style::default()).unwrap_or_default();
    // (a section marked `only` for some apps: left out of the others)
    if let Some(secs) = s["sections"].as_array_mut() {
        secs.retain(|sec| shown_on(sec, p));
        for sec in secs.iter_mut() {
            if let Some(o) = sec.as_object_mut() {
                o.remove("only");
            }
        }
    }
    for sec in s["sections"].as_array_mut().into_iter().flatten() {
        let from = match sec["target"].as_str() {
            Some("config") => Some(&cfg),
            Some("style") => Some(&style),
            _ => None,
        };
        let items: Vec<Value> = sec["items"].as_array().into_iter().flatten().filter(|i| shown_on(i, p)).map(|i| resolve_one(i, p)).collect();
        sec["items"] = Value::Array(
            items
                .into_iter()
                .map(|mut i| {
                    if i.get("default").is_none() {
                        if let Some(d) = from.and_then(|f| f.get(i["key"].as_str().unwrap_or(""))) {
                            i["default"] = d.clone();
                        }
                    }
                    i
                })
                .collect(),
        );
    }
    let engines: Vec<Value> = s["engines"].as_array().into_iter().flatten().filter(|e| shown_on(e, p)).map(|e| resolve_one(e, p)).collect();
    s["engines"] = Value::Array(engines);
    s["platform"] = json!(platform_name(p));
    s
}

/// Keep a settings patch (config.json's keys and their new values, as an app saves them) within what
/// the schema allows for that app: a number of a range clamped to it (whole when its steps are), a
/// switch a true or false, a choice one of its list. A value that can't be made right is left out
/// (the setting keeps what it had). Keys the schema doesn't describe pass as they are.
pub fn clean_patch(patch: &mut Map<String, Value>, p: Platform) {
    let s = schema(p);
    let items = s["sections"].as_array().into_iter().flatten().filter(|sec| sec["target"] == "config").flat_map(|sec| sec["items"].as_array().into_iter().flatten());
    for item in items {
        let Some(key) = item["key"].as_str() else { continue };
        let Some(v) = patch.get(key) else { continue };
        let fixed = match item["kind"].as_str().unwrap_or("") {
            "range" | "size" => v.as_f64().map(|x| {
                let (min, max) = (item["min"].as_f64().unwrap_or(f64::MIN), item["max"].as_f64().unwrap_or(f64::MAX));
                let x = x.clamp(min, max);
                let whole = item["step"].as_f64().is_some_and(|st| st.fract() == 0.0) && min.fract() == 0.0;
                if whole { json!(x.round() as i64) } else { json!(x) }
            }),
            "check" => v.as_bool().map(Value::Bool),
            "select" => item["options"].as_array().filter(|o| o.iter().any(|o| &o["value"] == v)).map(|_| v.clone()),
            "text" | "password" | "textarea" => {
                v.as_str().map(|t| match item["max_len"].as_u64() {
                    Some(n) => json!(t.chars().take(n as usize).collect::<String>()),
                    None => json!(t),
                })
            }
            _ => Some(v.clone()),
        };
        match fixed {
            Some(f) => {
                patch.insert(key.to_string(), f);
            }
            None => {
                patch.remove(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items<'a>(s: &'a Value, section: &str) -> Vec<&'a Value> {
        s["sections"].as_array().unwrap().iter().find(|x| x["id"] == section).unwrap()["items"].as_array().unwrap().iter().collect()
    }
    fn item<'a>(s: &'a Value, section: &str, key: &str) -> &'a Value {
        items(s, section).into_iter().find(|i| i["key"] == key).unwrap_or_else(|| panic!("no {key} in {section}"))
    }

    #[test]
    fn every_config_item_is_a_setting_of_config_json() {
        let cfg = serde_json::to_value(Config::default()).unwrap();
        let style = serde_json::to_value(Style::default()).unwrap();
        let fx = serde_json::to_value(crate::config::AreaFx { fade_ms: Some(0), ..Default::default() }).unwrap();
        for p in [Platform::Desktop, Platform::Android, Platform::Ios] {
            let s = schema(p);
            for sec in s["sections"].as_array().unwrap() {
                let of = match sec["target"].as_str().unwrap() {
                    "config" => &cfg,
                    "style" => &style,
                    "fx" => &fx,
                    t => panic!("target {t}"),
                };
                for i in sec["items"].as_array().unwrap() {
                    let key = i["key"].as_str().unwrap();
                    assert!(of.get(key).is_some(), "{key} ({}) isn't in config.rs", sec["id"]);
                    assert!(i["label"].as_str().is_some_and(|l| !l.is_empty()), "{key}: no label");
                    assert!(i.get("only").is_none() && i.get("for").is_none(), "{key}: not resolved");
                    let kind = i["kind"].as_str().unwrap();
                    assert!(["check", "range", "size", "select", "text", "password", "textarea", "color"].contains(&kind), "{key}: {kind}");
                    if sec["target"] != "fx" || i.get("default").is_some() {
                        assert!(i.get("default").is_some(), "{key}: no default");
                    }
                    if kind == "select" {
                        assert!(!i["options"].as_array().unwrap().is_empty(), "{key}: no options");
                    }
                    if kind == "range" || kind == "size" {
                        let (min, max, d) = (i["min"].as_f64().unwrap(), i["max"].as_f64().unwrap(), i["default"].as_f64().unwrap());
                        assert!(min < max && i["step"].as_f64().unwrap() > 0.0, "{key}");
                        assert!((min..=max).contains(&d), "{key}: default {d} outside {min}..{max} ({p:?})");
                    }
                }
            }
        }
    }

    #[test]
    fn each_app_gets_its_own() {
        let d = schema(Platform::Desktop);
        let a = schema(Platform::Android);
        let i = schema(Platform::Ios);
        // the desktop's own settings aren't on the phones
        assert!(items(&d, "timing").iter().any(|x| x["key"] == "preview_fps"));
        assert!(!items(&a, "timing").iter().any(|x| x["key"] == "preview_fps" || x["key"] == "picture_4k"));
        // a phone's ranges and defaults
        assert_eq!(item(&d, "timing", "interval_ms")["min"], 16);
        assert_eq!(item(&a, "timing", "interval_ms")["min"], 100);
        assert_eq!(item(&i, "timing", "capture_fps")["max"], 30);
        assert_eq!(item(&a, "timing", "interval_ms")["default"], crate::config::PHONE_TIMING.interval_ms);
        assert_eq!(item(&d, "timing", "interval_ms")["default"], crate::config::DEFAULT_TIMING.interval_ms);
        // its own words
        assert_eq!(item(&i, "snapshot", "snap_save")["label"], "Keep every snapshot in Photos");
        assert_eq!(item(&a, "snapshot", "snap_save")["label"], "Keep every snapshot in the phone's Pictures, in VI Translator");
        assert_eq!(d["engines"][0]["name"], "Local (offline)");
        assert_eq!(a["engines"][0]["name"], "Local (offline)");
        assert_eq!(a["engines"][1]["id"], "memory");
        assert_eq!(i["engines"][1]["name"], "Translation memory only");
        assert!(d["engines"].as_array().unwrap().iter().all(|e| e["id"] != "memory"));
        assert_eq!(i["platform"], "ios");
    }

    /// The sliders' ranges are what the core keeps the values within, so a value saved from any app
    /// is used as it is shown.
    #[test]
    fn the_ranges_are_the_cores() {
        let d = schema(Platform::Desktop);
        for i in items(&d, "style") {
            if !(i["kind"] == "range" || i["kind"] == "size") {
                continue;
            }
            let key = i["key"].as_str().unwrap();
            for (v, want) in [(-1000.0, &i["min"]), (1000.0, &i["max"])] {
                let mut st = serde_json::to_value(Style::default()).unwrap();
                st[key] = json!(v);
                let mut st: Style = serde_json::from_value(st).unwrap();
                st.sanitize();
                assert_eq!(serde_json::to_value(&st).unwrap()[key].as_f64(), want.as_f64(), "{key}");
            }
        }
        for (p, s) in [(false, d.clone()), (true, schema(Platform::Android))] {
            let mut c = Config { phone: p, timing_custom: Some(true), interval_ms: 1, stable_ms: 1_000_000, clear_after_ms: 1, ..Config::default() };
            c.normalize();
            let (interval, stable, _) = c.timing();
            assert_eq!(interval as f64, item(&s, "timing", "interval_ms")["min"].as_f64().unwrap(), "phone: {p}");
            assert_eq!(stable as f64, item(&s, "timing", "stable_ms")["max"].as_f64().unwrap());
        }
        // the fx defaults are the core's
        let fx = items(&d, "fx");
        let on = |k: &str| fx.iter().find(|i| i["key"] == k).unwrap()["default_on"].clone();
        assert_eq!(on("stack_up"), json!(["subtitles"]));
        assert_eq!(on("ride"), json!(["subtitles", "instructions"]));
        assert_eq!(on("reviewed_only"), json!([]), "Gamefa: the instructions are translated by the server too");
    }

    #[test]
    fn the_engines_and_their_fields() {
        let s = schema(Platform::Desktop);
        let ids: Vec<&str> = s["engines"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["local", "deepl", "azure", "google", "libre", "claude", "openai"]);
        // every engine but the offline one has a field, each field an engine
        for id in &ids[1..] {
            assert!(items(&s, "engine_fields").iter().any(|f| f["when"][0]["in"].as_array().unwrap().iter().any(|e| e == id)), "{id}");
        }
        let dialect = item(&s, "engine_fields", "dialect");
        assert_eq!(dialect["when"][1], json!({ "key": "target_lang", "in": ["ar"] }));
        assert_eq!(dialect["default"], "msa");
        // every What's-translated switch the core has, with its words under a heading
        let groups: Vec<&str> = s["content_groups"].as_array().unwrap().iter().map(|g| g["id"].as_str().unwrap()).collect();
        for sw in crate::config::content_switches("gta6") {
            assert!(s["content_switches"][sw.id]["name"].is_string(), "{}", sw.id);
            assert!(groups.contains(&sw.group), "{}", sw.group);
        }
        for f in s["fonts"].as_array().unwrap() {
            assert!(crate::phrases::font(f["file"].as_str().unwrap()).is_some(), "{f}");
        }
    }

    /// Every word the menus show is in the interface dictionaries (Arabic, kept complete): a phrase
    /// added here needs its translations.
    #[test]
    fn every_label_is_translated() {
        use crate::phrases::{Platform as P, ui_phrases};
        for p in [P::Desktop, P::Android, P::Ios] {
            let s = schema(p);
            let d = ui_phrases("ar", p);
            let mut words: Vec<String> = Vec::new();
            for sec in s["sections"].as_array().unwrap() {
                words.extend(sec["title"].as_str().map(String::from));
                for i in sec["items"].as_array().unwrap() {
                    for k in ["label", "help", "off_note"] {
                        words.extend(i[k].as_str().map(String::from));
                    }
                    for o in i["options"].as_array().into_iter().flatten() {
                        // (numbers, the dialects' and the codecs' own names are shown as they are)
                        let shown_as_is = |l: &str| l.ends_with(" ms") || l.starts_with(|c: char| c.is_ascii_digit()) || i["key"] == "dialect" || i["key"] == "stream_codec";
                        if let Some(l) = o["label"].as_str().filter(|l| !shown_as_is(l)) {
                            words.push(l.to_string());
                        }
                    }
                }
            }
            for e in s["engines"].as_array().unwrap() {
                for k in ["name", "badge", "about"] {
                    words.push(e[k].as_str().unwrap().to_string());
                }
            }
            for k in ["placements", "text_pos", "backgrounds", "valign", "halign"] {
                words.extend(s[k].as_array().unwrap().iter().map(|o| o["label"].as_str().unwrap().to_string()));
            }
            for g in s["content_groups"].as_array().unwrap() {
                words.push(g["title"].as_str().unwrap().to_string());
            }
            for (_, sw) in s["content_switches"].as_object().unwrap() {
                words.push(sw["name"].as_str().unwrap().to_string());
                words.push(sw["about"].as_str().unwrap().to_string());
            }
            words.extend(s["snap_help"].as_object().unwrap().values().map(|v| v.as_str().unwrap().to_string()));
            words.extend(s["fonts"].as_array().unwrap().iter().map(|f| f["note"].as_str().unwrap().to_string()));
            // (the services' own names)
            let brands: Vec<&str> = s["engines"].as_array().unwrap().iter().filter(|e| e["id"] != "local" && e["id"] != "memory").map(|e| e["name"].as_str().unwrap()).collect();
            let missing: Vec<&String> = words.iter().filter(|w| !d.contains_key(*w) && !brands.contains(&w.as_str())).collect();
            assert!(missing.is_empty(), "{p:?}: not in the Arabic dictionaries: {missing:#?}");
        }
    }

    fn values_s(s: &Value, k: &str) -> Vec<String> {
        item(s, "streaming", k)["options"].as_array().unwrap().iter().map(|o| o["value"].as_str().unwrap().to_string()).collect()
    }

    /// Streaming is on every app, each setting's default is how the stream was before it (the phones'
    /// decoder their system's, on the graphics chip), and its choices are what the core keeps to.
    #[test]
    fn streaming_defaults_are_the_old_behaviour() {
        for p in [Platform::Desktop, Platform::Android, Platform::Ios] {
            let s = schema(p);
            let keys: Vec<&str> = items(&s, "streaming").iter().map(|i| i["key"].as_str().unwrap()).collect();
            assert_eq!(
                keys,
                ["ps5_resolution", "xbox_resolution", "stream_fps", "stream_bitrate_kbps", "stream_codec", "stream_decoder", "stream_read_fps", "stream_threaded", "stream_fast_recovery", "stream_stats"],
                "{p:?}"
            );
            let d = |k: &str| item(&s, "streaming", k)["default"].clone();
            let (ps5, fps) = if p.is_phone() { (720, 30) } else { (1080, 30) };
            assert_eq!((d("ps5_resolution"), d("xbox_resolution"), d("stream_fps")), (json!(ps5), json!(crate::config::XBOX_AUTO_RESOLUTION), json!(fps)), "{p:?}: each app's own (the Xbox Automatic)");
            assert_eq!((d("stream_bitrate_kbps"), d("stream_read_fps")), (json!(0), json!(0)));
            assert_eq!(d("stream_codec"), crate::config::DEFAULT_STREAM_CODEC);
            assert_eq!((d("stream_threaded"), d("stream_fast_recovery"), d("stream_stats")), (json!(false), json!(false), json!(false)));
            assert_eq!(d("stream_decoder"), "hardware");
            assert_eq!(values_s(&s, "stream_decoder"), if p == Platform::Ios { vec!["hardware"] } else { vec!["software", "hardware"] }, "{p:?}");
            let values = |k: &str| item(&s, "streaming", k)["options"].as_array().unwrap().iter().map(|o| o["value"].as_u64().unwrap() as u32).collect::<Vec<_>>();
            assert_eq!(values("stream_bitrate_kbps"), crate::config::STREAM_BITRATES);
            assert_eq!(values("stream_read_fps"), crate::config::STREAM_READ_FPS);
            assert_eq!(values("stream_fps"), crate::config::STREAM_FPS);
            assert_eq!(values("ps5_resolution"), crate::config::STREAM_RESOLUTIONS);
            assert_eq!(values("xbox_resolution"), crate::config::XBOX_RESOLUTIONS);
        }
        let mut patch: Map<String, Value> = serde_json::from_value(json!({
            "stream_codec": "av1", "stream_decoder": "hardware", "stream_bitrate_kbps": 7000, "stream_fps": 30, "stream_threaded": 1, "ps5_resolution": 720
        }))
        .unwrap();
        clean_patch(&mut patch, Platform::Ios);
        assert!(!patch.contains_key("stream_codec") && !patch.contains_key("stream_bitrate_kbps") && !patch.contains_key("stream_threaded"), "not a choice / not a switch");
        assert_eq!((patch["stream_decoder"].as_str(), patch["stream_fps"].as_u64(), patch["ps5_resolution"].as_u64()), (Some("hardware"), Some(30), Some(720)));
    }

    #[test]
    fn a_patch_is_kept_within_the_schema() {
        let mut p: Map<String, Value> = serde_json::from_value(json!({
            "interval_ms": 20.4, "stable_ms": 99999, "capture_fps": 45, "fps_badge": "yes", "fps_corner": "middle",
            "snap_style": "solid", "dialect": "saudi", "llm_notes": "x".repeat(2000), "engine": "deepl", "areas": []
        }))
        .unwrap();
        clean_patch(&mut p, Platform::Android);
        assert_eq!(p["interval_ms"], 100, "the phone's least");
        assert_eq!(p["stable_ms"], 1500);
        assert_eq!(p["capture_fps"], 30);
        assert!(!p.contains_key("fps_badge") && !p.contains_key("fps_corner"), "not a switch / not a choice: left as they were");
        assert_eq!((p["snap_style"].as_str(), p["dialect"].as_str()), (Some("solid"), Some("saudi")));
        assert_eq!(p["llm_notes"].as_str().unwrap().len(), 1500);
        assert!(p.contains_key("engine") && p.contains_key("areas"), "what the schema doesn't describe passes");
        let mut d: Map<String, Value> = serde_json::from_value(json!({ "interval_ms": 20.4, "capture_fps": 45 })).unwrap();
        clean_patch(&mut d, Platform::Desktop);
        assert_eq!((d["interval_ms"].as_i64(), d["capture_fps"].as_i64()), (Some(20), Some(45)));
    }
}
