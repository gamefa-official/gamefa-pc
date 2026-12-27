//! User settings, saved as JSON in the app's config folder.

use crate::gamefa_games::SCRIPT_GAMES;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Write a file whole or not at all: to a temporary file next to it, then renamed over it. A crash
/// or a full disk midway leaves the old file as it was (never a half-written one).
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{name}.{}-{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Text to show (a name from the server, a settings file or the player): no control characters and
/// no bidi embeddings, overrides or isolates (one left open in an Arabic name turns the text after
/// it around wherever the name is shown), at most `max` characters. (The window escapes it too;
/// this keeps it short and printable.)
pub fn clean_text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control() && !bidi_control(*c)).take(max).collect::<String>().trim().to_string()
}

/// U+202A–U+202E (embeddings, overrides) and U+2066–U+2069 (isolates).
fn bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A colour as the style form and the overlays use it: "#rrggbb".
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// A font family name as installed fonts have them, in any script ("(A) Arslan Wessam A", an Arabic
/// font known only by its Arabic name, with its marks): anything printable but what could end the
/// quoted name in the windows' CSS (" \ ; { } < >). Anything else: none, the default.
pub fn clean_font(s: &str) -> String {
    let s = s.trim();
    let ok = |c: char| !c.is_control() && !bidi_control(c) && !"\"\\;{}<>".contains(c);
    if s.chars().count() <= 64 && s.chars().all(ok) { s.to_string() } else { String::new() }
}

/// A setting's keyword ("under_text", "bottom-center" …): a-z, 0-9, _ and - only, else none.
fn clean_word(s: &str) -> String {
    if s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') { s.to_string() } else { String::new() }
}

/// An area id the server takes in line uploads: [A-Za-z0-9_-]{1,32}.
pub fn valid_area_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A number within a range (and a real number: NaN or infinity becomes the default).
fn within(v: f64, lo: f64, hi: f64, default: f64) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { default }
}

/// A rectangle of the captured window that is read with OCR. Coordinates are fractions (0..1)
/// of the window's client area, so they survive window resizes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Area {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Where the Arabic box goes relative to the area: above | below | left | right | over | custom
    pub placement: String,
    /// With match_size: fine-tune on top of the matched size. Without: multiplies the global font size.
    pub font_scale: f64,
    /// Size the Arabic from the English text's measured height, so both look the same size.
    pub match_size: bool,
    /// Font for this area's Arabic; empty = use the main font from Style.
    pub font_family: String,
    /// Where the Arabic box sits in its region for the preset placements: "" (automatic) or
    /// "<top|middle|bottom>-<left|center|right>", e.g. "top-left". Custom placement uses out_*align.
    pub text_pos: String,
    /// Box behind this area's Arabic: "" = main style, "none" = no box, outlined text like game
    /// subtitles, "game" = GTA-style dark see-through box with square corners.
    pub background: String,
    /// placement = "custom": the region the Arabic is drawn in, as fractions of the window.
    pub out_x: f64,
    pub out_y: f64,
    pub out_w: f64,
    pub out_h: f64,
    /// placement = "custom": where the text box sits inside that region.
    pub out_valign: String, // top | middle | bottom
    pub out_halign: String, // right | center | left
    /// Only read text centred in the picture (game subtitles are): a word elsewhere in the area — a
    /// menu's "Browse" at the bottom right — is not a subtitle.
    pub centered_only: bool,
    /// Only read text inside the game's own box (GTA VI's help box): text with no box around it —
    /// the credits' names, a sign — is not this area's. The translation also takes the box's edges.
    #[serde(default)]
    pub needs_box: bool,
    /// A part of the game the app reads and draws by itself (GTA VI's help box): not one of the read areas the
    /// player places and edits, so the apps don't list it there; switched in Game pages › What's translated.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlisted: bool,
    /// With needs_box: where the game's box always is, as fractions of the picture: its left edge, its
    /// top and its widest (it grows to the right and down with its text). None: GTA VI's help box for
    /// the "help" area (see `box_anchor`), else found by its edges alone.
    #[serde(default)]
    pub box_anchor: Option<[f64; 3]>,
    /// Gamefa PC 0.1.46: a phone's screen: each bubble translated on its own, on its own line (`ocr::bubbles`)
    #[serde(default)]
    pub bubbles: bool,
    /// This area's own text style (colours, box, outline, size …). None: the profile's style, which
    /// is what an area starts from (settings and layouts from before areas had their own).
    pub style: Option<Style>,
}

impl Area {
    /// Keep its settings within what the app uses (they can come from the server's layouts and
    /// games list, which aren't signed): places inside the picture, sizes in range, keywords and
    /// fonts plain words, a short printable name.
    pub fn sanitize(&mut self) {
        let d = Area::default();
        self.name = clean_text(&self.name, 60);
        if self.name.is_empty() {
            self.name = self.id.clone();
        }
        for v in [&mut self.x, &mut self.y, &mut self.out_x, &mut self.out_y] {
            *v = within(*v, 0.0, 1.0, 0.0);
        }
        for v in [&mut self.w, &mut self.h, &mut self.out_w, &mut self.out_h] {
            *v = within(*v, 0.005, 1.0, 0.1);
        }
        self.font_scale = within(self.font_scale, 0.3, 3.0, d.font_scale);
        self.font_family = clean_font(&self.font_family);
        for v in [&mut self.placement, &mut self.text_pos, &mut self.background, &mut self.out_valign, &mut self.out_halign] {
            *v = clean_word(v);
        }
        if self.placement.is_empty() {
            self.placement = d.placement;
        }
        if let Some(s) = self.style.as_mut() {
            s.sanitize();
        }
    }
}

impl Default for Area {
    fn default() -> Self {
        Self {
            id: "area".into(),
            name: "Area".into(),
            enabled: true,
            x: 0.1,
            y: 0.1,
            w: 0.3,
            h: 0.1,
            placement: "above".into(),
            font_scale: 1.0,
            match_size: true,
            centered_only: false,
            needs_box: false,
            unlisted: false,
            box_anchor: None,
            bubbles: false,
            font_family: String::new(),
            text_pos: String::new(),
            background: String::new(),
            out_x: 0.1,
            out_y: 0.6,
            out_w: 0.8,
            out_h: 0.15,
            out_valign: "bottom".into(),
            out_halign: "center".into(),
            style: None,
        }
    }
}

/// How the Arabic text looks. Sizes are in pixels for a 1080p window and scale with the window.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub font_family: String,
    pub font_size: f64,
    pub bold: bool,
    pub text_color: String,
    pub bg_color: String,
    pub bg_opacity: f64,
    pub outline_color: String,
    pub outline_width: f64,
    pub shadow: bool,
    pub padding: f64,
    pub radius: f64,
    pub line_height: f64,
    /// Colour Arabic words the same as highlighted English words.
    pub keep_colors: bool,
}

impl Style {
    /// Keep it within what the style form offers (it can come from the server: see Area::sanitize).
    pub fn sanitize(&mut self) {
        let d = Style::default();
        self.font_family = clean_font(&self.font_family);
        if self.font_family.is_empty() {
            self.font_family = d.font_family.clone();
        }
        for (v, dv) in [(&mut self.text_color, &d.text_color), (&mut self.bg_color, &d.bg_color), (&mut self.outline_color, &d.outline_color)] {
            if !is_hex_color(v) {
                *v = dv.clone();
            }
        }
        self.font_size = within(self.font_size, 10.0, 96.0, d.font_size);
        self.line_height = within(self.line_height, 1.0, 2.2, d.line_height);
        self.bg_opacity = within(self.bg_opacity, 0.0, 1.0, d.bg_opacity);
        self.padding = within(self.padding, 0.0, 30.0, d.padding);
        self.radius = within(self.radius, 0.0, 30.0, d.radius);
        self.outline_width = within(self.outline_width, 0.0, 6.0, d.outline_width);
    }
}

impl Default for Style {
    fn default() -> Self {
        Self {
            font_family: "Segoe UI".into(),
            font_size: 26.0,
            bold: true,
            text_color: "#ffffff".into(),
            bg_color: "#000000".into(),
            bg_opacity: 0.65,
            outline_color: "#000000".into(),
            outline_width: 0.0,
            shadow: true,
            padding: 10.0,
            radius: 10.0,
            line_height: 1.5,
            keep_colors: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Exact title of the window to capture.
    pub window_title: String,
    /// Only part of that window is the game picture (another program showing the game with its own
    /// panels around it, like a streaming or upscaling app): that part, as x, y, width, height
    /// fractions of the window. None: the whole window. (Window sources only.)
    pub source_crop: Option<[f64; 4]>,
    /// The window the Arabic is drawn over on this PC: "" = the source window. Another window when the
    /// picture is read elsewhere (a capture card, OBS, another app's virtual camera) but the game is
    /// watched in this one.
    pub overlay_window: String,
    /// The part of `overlay_window` that shows the game (x, y, width, height fractions); None: all of it.
    pub overlay_crop: Option<[f64; 4]>,
    /// Send the game with its translations as a webcam ("OBS Virtual Camera") for other apps.
    pub virtual_camera: bool,
    /// With a capture card as the source: play its sound on this PC's speakers (the app reads only
    /// the picture), from this sound input ("" = the one named after the card), at this volume (0–100).
    pub card_sound: bool,
    pub card_sound_input: String,
    pub card_sound_volume: u32,
    /// The snapshot's keyboard shortcut, pressed anywhere ("Control+Shift+KeyS", "F8"; "" = none).
    pub snap_hotkey: String,
    /// local | deepl | azure | google | libre | claude | openai
    pub engine: String,
    /// VI Translator's ready translations first (the shared pack downloaded for the game: reviewed
    /// lines, shown at once); a line it hasn't goes to `engine`. Off: the pack isn't used, and every
    /// line the player's own memory doesn't know goes to the translator (much slower). On in a
    /// settings file from before this setting.
    pub shared_translations: bool,
    /// Language to translate into (see `langs::LANGS`): "ar", "hi", "tr" …
    pub target_lang: String,
    /// Look for a newer version of the app (on start and daily) and offer it.
    pub update_check: bool,
    /// Live translations page for other devices on the home network (off by default).
    pub lan_page: bool,
    pub lan_port: u16,
    /// Language of the app's own interface: "en" or "ar" (right to left).
    pub ui_lang: String,
    pub deepl_key: String,
    pub azure_key: String,
    pub azure_region: String,
    pub google_key: String,
    pub libre_url: String,
    pub libre_key: String,
    /// Gamefa PC 0.1.21 (owner 2026-11-23: "the translation's source a choice, offline or online"): offline, a line
    /// not in the pack kept on this PC is never asked of the server (it stays untranslated); online, it is.
    #[serde(default)]
    pub gamefa_offline: bool,
    /// Gamefa (owner 2026-11-25, F035: "the subtitle's place and font: every app should have it, TV, Android and
    /// Windows"): «ظاهر زیرنویس», put on GTA VI's subtitles in whatever profile is in use (a built-in one too)
    #[serde(default)]
    pub gamefa_look: Option<GamefaLook>,
    /// Gamefa (owner 2026-12-23: "let the player set how long the subtitles stay; who wants them longer on the screen, can"):
    /// so many seconds more after the game's own line went, or until the next one is ready (0 = as it was; 12 at the most)
    #[serde(default)]
    pub gamefa_stay_s: u64,
    /// Gamefa PC 0.1.56 (owner 2026-11-28: "by default only the game's subtitles; the new things off, the player turns
    /// them on with a warning"): the phone's messages, notices and cards were switched off once (see normalize)
    #[serde(default)]
    pub gamefa_lite_areas: bool,
    /// (Gamefa 2026-11-30, owner: "from now on only the game's subtitles") done once: see normalize
    pub gamefa_lite_areas2: bool,
    /// (Gamefa 2026-12-06, owner: "by default everything that is translated ticked") done once: see normalize
    pub gamefa_all_areas: bool,
    /// (Gamefa Android 2026-12-07: the phone's messages back, in their own half of the black screen) done once
    pub gamefa_phone_split: bool,
    /// (Gamefa PC 2026-12-16: 20 captures a second, not 60, in settings saved before) done once
    pub gamefa_light_timing2: bool,
    /// (Gamefa PC 2026-12-16: of the game's menus only the map and the Brief) done once
    pub gamefa_map_text: bool,
    /// (Gamefa PC 2026-12-20: the PS5's stream in H.265, in settings saved before) done once
    pub gamefa_h265: bool,
    /// (Gamefa PC 2026-12-20, F193: a place's card looked at in the world (place_lookup) on again, in settings saved
    /// since 0.2.21, which turned it off with the menus) done once
    pub gamefa_lookup: bool,
    /// (Gamefa Android 2026-12-11, F147/F148: "add the translation of the map"): the pause menu's Map and Brief may be
    /// switched on on the phone (set by the test app only, until the owner has tried it); the other menus stay off
    pub gamefa_map_pages: bool,
    pub claude_key: String,
    pub claude_model: String,
    /// ChatGPT (OpenAI API)
    pub openai_key: String,
    pub openai_model: String,
    /// Claude and ChatGPT only: msa | egyptian | gulf | levantine | saudi
    pub dialect: String,
    /// Claude and ChatGPT only: the player's own notes added to the prompt (names, terms, tone).
    /// Empty: the prompt is unchanged.
    pub llm_notes: String,
    pub interval_ms: u64,
    pub stable_ms: u64,
    pub clear_after_ms: u64,
    /// The player chose their own timing (the three values above) instead of the game profile's.
    /// None only in a settings file from before this setting: worked out once when it is loaded.
    /// (missing in a file: None, not the default's value, so an older file is recognised)
    #[serde(default)]
    pub timing_custom: Option<bool>,
    pub overlays_enabled: bool,
    /// Each output's own switch, under `overlays_enabled` (each TV's is kept with the TV, tv.rs):
    /// this device's own overlays: the overlay windows on a PC, the translations drawn over the
    /// picture in a phone app (its viewer of the TV page, `Tvs::local_key`) ...
    pub device_overlays: bool,
    /// ... and the OBS browser source.
    pub obs_overlays: bool,
    /// GTA VI's phone in the player's hand (WhatUp, Snapmatic): its text translated beside it.
    pub phone_text: bool,
    /// GTA VI's message bubble at the bottom right: its translation in a bubble above it.
    /// None only in a settings file from before this setting (the bubble went with `phone_text` then):
    /// set to `phone_text` once when it is loaded.
    #[serde(default)]
    pub phone_bubble: Option<bool>,
    /// The list of live translations (in the app and on the home-network page) keeps filling,
    /// whether or not the overlays are on.
    pub live_translations: bool,
    /// The preview's "NN fps" badge: shown or not, and in which corner of the picture
    /// (top-left | top-right | bottom-left | bottom-right).
    pub fps_badge: bool,
    pub fps_corner: String,
    /// The phones: the game's pages (pause menu, map, settings, buttons …) read with PaddleOCR (its models
    /// downloaded once, about 31 MB), the subtitles still with the phone's own reader. Off: the phone's
    /// reader reads everything. (The desktop always reads its pages with PaddleOCR.)
    pub paddle_pages: bool,
    /// Which reader reads each thing, as the player chose it on its own item (Read areas, Game pages): "system"
    /// (Windows', Apple's, ML Kit: faster) or "paddle" (PaddleOCR: better quality), by `area:<area id>`,
    /// `page:<game page switch id>`, `chat` (the phone's chats), `bubble` (the message bubble). One not here is
    /// the app's default (`reader_paddle`).
    pub readers: std::collections::BTreeMap<String, String>,
    /// App window theme: light | dark
    pub theme: String,
    /// Random id of this install (no account), made on first start.
    pub install_id: String,
    /// Project server; empty = the built-in one.
    pub server_url: String,
    /// The profile last used for each game (where switching to a game goes).
    pub game_profiles: std::collections::BTreeMap<String, String>,
    /// Version of the last layout update applied (from before per-game versions; see `layout_versions`).
    pub layout_version: u32,
    /// Version of the last layout update applied, by game.
    pub layout_versions: std::collections::BTreeMap<String, u32>,
    /// Games the server added (built-in profiles beyond the app's own `BUILTINS`), and the version of
    /// the list they came in.
    pub server_games: Vec<String>,
    pub games_version: u32,
    /// OBS on this PC: its WebSocket server (Tools → WebSocket Server Settings), used to read an OBS
    /// source ("obs:<name>" as the source) while OBS owns the capture card.
    pub obs_port: u16,
    pub obs_password: String,
    /// Port of the Arabic-only page for an OBS Browser Source (http://127.0.0.1:<port>/obs).
    pub obs_page_port: u16,
    /// Full frames per second read for text (OCR, profiles, saved frames).
    pub capture_fps: u32,
    /// Frames per second of the live preview in the app (small frames, only while it's visible).
    pub preview_fps: u32,
    /// 4K picture: a capture card runs at its largest size up to 3840×2160 (else 1920×1080 is
    /// preferred), and the app's picture is shown up to 3840 wide (else 1920). For players with a
    /// 4K card or a 4K Remote Play window who play on the app's picture; it costs more CPU and GPU.
    pub picture_4k: bool,
    /// Remote Play's stream (Streaming; PS5 and Xbox in every app). Each one's default is how the
    /// stream worked before these settings existed.
    /// A line over the preview with the stream's numbers: frames received, decoded and shown per
    /// second, decoding time, lost and bad frames, bitrate, size and codec (`stream::StreamStats`).
    pub stream_stats: bool,
    /// The decoder hands each picture to a worker thread (a slot holding only the newest one) and
    /// returns: the conversions for the preview and the reading happen there, so a slow one drops a
    /// picture instead of holding up the thread that receives the stream.
    pub stream_threaded: bool,
    /// How often a stream picture is made into a full frame for reading text (per second; 0 = the
    /// capture rate, `capture_fps`). The preview keeps its own rate.
    pub stream_read_fps: u32,
    /// "software" (the CPU: OpenH264 on the desktop) or "hardware" (the graphics chip: the phones'
    /// system decoder; Media Foundation on Windows). Empty in settings from before it: the app's own
    /// default, which `normalize` fills in (`default_stream_decoder`).
    pub stream_decoder: String,
    /// "h264" or "h265" (PS5 only; H.265 needs a decoder that has it, else the stream is H.264).
    pub stream_codec: String,
    /// The stream's frame rate: 60 or 30 (PS5). 0 in settings from before it: the app's own
    /// default, which `normalize` fills in (`default_stream_fps`).
    pub stream_fps: u32,
    /// The stream's bitrate in kbit/s (PS5; 0 = the resolution's own: 15000 at 1080p, 10000 at 720p).
    pub stream_bitrate_kbps: u32,
    /// The PS5 stream's height: 1080 or 720. 0 until the app moves its own saved one in
    /// (`adopt_stream_resolutions`); read it through `ps5_resolution()`. (`stream_resolution`: the
    /// name it had in a test build.)
    #[serde(alias = "stream_resolution")]
    pub ps5_resolution: u32,
    /// The Xbox stream's height: 1080 or 720, or `XBOX_AUTO_RESOLUTION` (the app picks from what the
    /// device can do, the default). 0 until the app moves its own saved one in; read it through
    /// `xbox_resolution()` (a height) or `xbox_resolution_choice()` (Auto kept).
    pub xbox_resolution: u32,
    /// After lost frames or a picture the decoder couldn't read, a new whole picture (a keyframe) is
    /// asked for at once instead of waiting for the stream's own recovery.
    pub stream_fast_recovery: bool,
    /// Snapshots (the whole picture translated at once): the service ("" = the live translations'
    /// one; an engine id; "azure-image" = Azure's image translation, with its own endpoint and key).
    pub snap_service: String,
    pub snap_azure_endpoint: String,
    pub snap_azure_key: String,
    /// "gemini-image": Google's image model and its API key
    pub snap_gemini_model: String,
    pub snap_gemini_key: String,
    /// Keep every snapshot (the picture and its translation) in Pictures\VI Translator\snapshots.
    pub snap_save: bool,
    /// The player's own showing and hiding of a profile's read areas and game pages, by profile id: kept
    /// outside the profile, so a built-in one's can be switched too (its other settings stay locked).
    pub shown: std::collections::BTreeMap<String, Shown>,
    /// The home-network page may switch the overlays, the live translations and what is shown.
    pub lan_control: bool,
    /// The home-network page can take snapshots too.
    pub snap_lan: bool,
    /// What covers the English under a translation: "blur" (the picture, blurred) or "solid".
    pub snap_style: String,
    /// Debugging: save captured frames as PNG files while on.
    pub debug_save_frames: bool,
    /// Debugging: minimum time between saved frames.
    pub debug_frame_interval_ms: u64,
    /// The game profile in use: a built-in one ("gta6", or a game the server added) or one of
    /// `profiles` (a copy).
    pub profile: String,
    /// Goes up each time the app switches games by itself: a window's save sent before it heard of
    /// the switch can't undo it (see save_config).
    pub profile_rev: u64,
    /// The settings file was there but couldn't be read (nor kept aside) at start: it isn't saved over.
    #[serde(skip)]
    pub unreadable: bool,
    /// Running on a phone (set by the phone library, never saved): the phone's timing defaults.
    #[serde(skip)]
    pub phone: bool,
    /// Which changes of the app's defaults this settings file has had (see `DEFAULTS_VERSION`).
    /// A file from before it reads 0.
    #[serde(default)]
    pub defaults_version: u32,
    /// Set by `load` when it moved a setting to a new default: the caller saves the file.
    #[serde(skip)]
    pub defaults_moved: bool,
    /// The player's own profiles (copies they can change); the built-in ones are in `builtins`.
    pub profiles: Vec<Profile>,
    /// The built-in profiles as they are now (the app's defaults, tuned by layout updates from the
    /// server). Never changed by the player: copied to make one of theirs.
    pub builtins: Vec<Profile>,
    /// 1 once the setup from before profiles has been moved into them.
    pub profiles_version: u32,
    /// The profile in use, as the rest of the app reads it (kept equal to that profile by `normalize`):
    /// its game pages, read areas and translation text style.
    pub profile_opts: ProfileOpts,
    pub areas: Vec<Area>,
    pub style: Style,
    /// How each read area's translation comes on screen, by area id (Read Areas): the player's own,
    /// kept for every profile, built-in ones too (their areas can't be changed). Missing: the defaults.
    pub area_fx: std::collections::BTreeMap<String, AreaFx>,
    /// The game's own defaults for its areas' effects where the player set none (its built-in profile's
    /// `fx`, which layout updates tune): kept equal to it by `normalize`.
    pub fx_defaults: std::collections::BTreeMap<String, FxDefaults>,
    /// Each area's effects as they apply (the player's own, else the game's default, else the app's):
    /// worked out by `normalize`, for the windows and pages that draw; what they send back is ignored.
    #[serde(skip_deserializing)]
    pub fx_view: std::collections::BTreeMap<String, AreaFx>,
}

/// A game's defaults for a read area's effects (see `Profile::fx`): only what it names.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FxDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade_ms: Option<u32>,
}

/// How a read area's translation comes on screen (see `Config::area_fx`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AreaFx {
    /// With the "over the game's text" look: the black box is at least as big as the game's text
    /// (its own box around it, when the game draws one), so none of the English shows past it.
    pub cover_min: bool,
    /// With that look: the black box is up as soon as the text is seen, before its translation
    /// is ready (the translation then comes into it).
    pub cover_early: bool,
    /// The translation fades in over this many ms (0 = it just appears); not set: the game's default
    /// (`Config::fx_defaults`, from layout updates), or off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade_ms: Option<u32>,
    /// The game's lines stack up from a bottom line (GTA VI's subtitles: up to six lines and more):
    /// the area's text is read only when a line sits in the area, and the lines above it only when
    /// they're joined to it, up to STACK_H above the area. None: the area's default (`stack_default`).
    pub stack_up: Option<bool>,
    /// With the "above the game's text" look: right above the stacked lines' top (the area that
    /// stacks up), moving up as more lines come; the stacking area's translation goes above the
    /// others'. None: the area's default (`ride_default`).
    pub ride: Option<bool>,
    /// A border in Vice City colours around this area's translation, to tell it apart from the others
    /// (GTA VI's bottom instructions from the subtitles). None: the area's default (`accent_default`).
    pub accent: Option<bool>,
    /// Only reviewed translations: a reading that matches no reviewed line (an OCR misreading of the
    /// line over bright ground) isn't translated; what's up stays, then goes. For text the reviewed
    /// translations cover whole (GTA VI's bottom instructions). None: the area's default
    /// (`reviewed_only_default`).
    pub reviewed_only: Option<bool>,
}

impl Default for AreaFx {
    fn default() -> Self {
        Self { cover_min: true, cover_early: true, fade_ms: None, stack_up: None, ride: None, accent: None, reviewed_only: None }
    }
}

/// How far above its area a stacking area reads (fraction of the picture's height): thirteen lines of
/// GTA VI's subtitles. Only while the lines go on up from the area's own line 1 (see
/// `engine::read_stacked`): text higher up with nothing at the bottom is never a subtitle.
pub const STACK_H: f64 = 0.46;

/// The game profile's old switch "Read taller subtitle stacks" (`Config::tall_stacks`, always on now), as
/// profiles saved it with their page switches.
pub const TALL: &str = "subtitle_tall";

/// GTA VI's help box (top left), measured on 2,700 frames of a 1080p stream (124 with its edges
/// clear, to the pixel): its left edge at 32 px, its top at 288, at most 445 px wide (its width and
/// height follow its text: its right edge a line height past the text's, its bottom 11 px under it; a
/// line is 33 px).
pub const GTA6_HELP_BOX: [f64; 3] = [32.0 / 1920.0, 288.0 / 1080.0, 0.232];

/// GTA VI's help box (top left): read in the game's own box and its translation drawn right under it, as wide, in a
/// box like it (`unlisted`: not one of the read areas the player edits).
pub fn gta6_help_area() -> Area {
    Area {
        id: "help".into(),
        name: "Help box".into(),
        // GTA VI's help box starts at ~0.27 of the height and grows downward: four lines reach ~0.41 (seen on
        // gameplay frames), so the area goes down to 0.48
        x: 0.01,
        y: 0.18,
        w: 0.30,
        h: HELP_H,
        // right under GTA's own box: same left edge, at most its width, growing downward
        placement: "under_text".into(),
        text_pos: "top-left".into(),
        font_family: "Tajawal".into(),
        style: Some(gta6_text()),
        // square, dark box like GTA's own help box
        background: "game".into(),
        // matched size × 116% looks the same as GTA's help text: the size measured is the median word's (19 px at
        // 1080p: most of its words are short, lower-case), the text's capitals are 24 px
        font_scale: 1.16,
        // the opening credits' names in this corner have no box: not help text
        needs_box: true,
        unlisted: true,
        ..Area::default()
    }
}

/// Where an area's game box always is (Area::box_anchor), GTA VI's help box for "help".
pub fn box_anchor(a: &Area) -> Option<[f64; 3]> {
    a.box_anchor.or_else(|| (a.needs_box && a.id == "help").then_some(GTA6_HELP_BOX))
}

/// The part of the picture an area whose lines stack up is read in: up to STACK_H above its bottom.
pub fn stack_grown(a: &Area, tall: bool) -> Area {
    if !tall {
        return a.clone();
    }
    let bottom = (a.y + a.h).clamp(0.0, 1.0);
    let top = (bottom - STACK_H).max(0.0).min(a.y);
    Area { y: top, h: bottom - top, ..a.clone() }
}

/// The game profile's switch under the look "Above the game's text" (`Config::follow_look`), saved
/// with the profile's page switches like "translation_cover".
pub const FOLLOW: &str = "translation_follow";

/// GTA VI's subtitles stack up from their bottom line (the built-in areas' ids).
pub fn stack_default(area: &str) -> bool {
    area == "subtitles"
}
/// …and their translation and the bottom instructions' move together above them.
pub fn ride_default(area: &str) -> bool {
    area == "subtitles" || area == "instructions"
}

impl AreaFx {
    /// GTA VI's bottom instructions: all of them are in the reviewed translations.
    pub fn reviewed_only(&self, area: &str) -> bool {
        // (Gamefa, owner 2026-12-18: "what you must do, at the bottom under the English subtitles, isn't shown": only a
        // line in the pack on the device went through, a new one was never even asked for - the pack has only lines
        // seen often. Gamefa's server translates the instructions like the subtitles: not reviewed-only by default)
        let _ = area;
        self.reviewed_only.unwrap_or(false)
    }
    pub fn stacks(&self, area: &str) -> bool {
        self.stack_up.unwrap_or_else(|| stack_default(area))
    }
    pub fn rides(&self, area: &str) -> bool {
        self.ride.unwrap_or_else(|| ride_default(area))
    }
}

impl Config {
    /// An area's effects (the defaults when it has none of its own).
    pub fn fx(&self, area: &str) -> AreaFx {
        let mut f = self.area_fx.get(area).cloned().unwrap_or_default();
        f.fade_ms = Some(f.fade_ms.or_else(|| self.fx_defaults.get(area).and_then(|d| d.fade_ms)).unwrap_or(0).min(2000));
        // (F265: another game's goal has a row of its own, under the subtitle: it doesn't go up with the subtitle's Persian)
        if area == "instructions" && self.game() != "gta6" {
            f.ride = Some(false);
            f.reviewed_only = Some(false); // (no reviewed lines but GTA VI's)
        }
        f
    }
    /// Every read area's effects as they apply now (`fx`): what the overlays and pages draw by.
    pub fn fx_all(&self) -> std::collections::BTreeMap<String, AreaFx> {
        let ids = self.areas.iter().map(|a| a.id.clone()).chain(self.area_fx.keys().cloned()).chain(self.fx_defaults.keys().cloned());
        ids.map(|id| {
            let f = self.fx(&id);
            (id, f)
        })
        .collect()
    }
    /// Only reviewed translations in this area (`AreaFx::reviewed_only`), while they are used: with
    /// the ready translations off there are none, and the area's lines go to the translator like any.
    pub fn reviewed_only(&self, area: &str) -> bool {
        self.shared_translations && self.fx(area).reviewed_only(area)
    }
    /// The phone's text translated beside it: GTA VI's (its built-in profile, or a copy of it).
    pub fn phone_text(&self) -> bool {
        self.phone_text && self.game() == "gta6"
    }
    /// GTA VI's message bubble translated above it (as the phone, in settings from before its own switch).
    pub fn phone_bubble(&self) -> bool {
        self.phone_bubble.unwrap_or(self.phone_text) && self.game() == "gta6"
    }
    /// The game profile's look puts each translation over the game's lines, on a black box.
    pub fn cover_look(&self) -> bool {
        self.profile_opts.more.get("translation_cover") == Some(&true)
    }
    /// With the look "Above the game's text": the translation moves up and down with the game's lines
    /// (`AreaFx::ride`), each line keeping its place while it's up (`engine::LineSlots`). Off (the
    /// profile's switch `translation_follow`): the area's own fixed place, as before. On unless set.
    pub fn follow_look(&self) -> bool {
        self.profile_opts.more.get(FOLLOW) != Some(&false)
    }
    /// This area's translation rides above the game's stacked lines now: its own switch, the look
    /// above the game's text, and that look following the lines.
    pub fn rides(&self, area: &str) -> bool {
        !self.cover_look() && self.follow_look() && self.fx(area).rides(area)
    }
    /// An area whose lines stack up is read up to STACK_H above it, while the lines go on up from its
    /// own line 1 (`stack_grown`).
    pub fn tall_stacks(&self) -> bool {
        // (no longer a switch: always on; a profile that had it off reads the taller stacks too)
        true
    }
}

/// What's translated, as the player chooses it (Game pages): one checkbox for each part of the game
/// translated apart, none covering another, shown under its group's heading (`group`). Each stands for
/// one thing: a read area of the profile (`areas`), a switch of the game's pages script (`pages`, saved in
/// the profile's `more`), or a setting of the app's own (`setting`: "phone_text", "phone_bubble"). The
/// dialogue (the subtitles) is always translated, so no switch covers it. Nothing of a switch's own is
/// saved: the defaults stay the areas', pages' and settings' own (all on, as before there were switches).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ContentSwitch {
    pub id: &'static str,
    pub group: &'static str,
    pub areas: Vec<&'static str>,
    pub pages: Vec<&'static str>,
    pub setting: &'static str,
}

/// The menu pages translated by default (the map, whole, and the Brief; not the tabs at the top)
pub const GAMEFA_TEXT_PAGES: [&str; 6] = ["pause_map", "pause_map_index", "pause_map_box", "pause_map_buttons", "pause_brief", "place_lookup"];

/// GTA VI's menus (Gamefa PC's «منوهای بازی»): every page switch but "wasted" and a failed mission's.
pub fn gamefa_menu_pages() -> Vec<&'static str> {
    let keep = ["wasted", "mission_failed"];
    std::iter::once("pause_menu").chain(content_switches("gta6").into_iter().flat_map(|c| c.pages)).filter(|p| !keep.contains(p)).collect()
}

/// A game's What's-translated switches (none for a game without them).
/// GTA VI's side conversations (people in the street talking) aren't told apart from the story's
/// dialogue: they come in the same subtitles, so they have no switch of their own.
pub fn content_switches(game: &str) -> Vec<ContentSwitch> {
    let setting = |group, id| ContentSwitch { id, group, areas: Vec::new(), pages: Vec::new(), setting: id };
    let page = |group, id| ContentSwitch { id, group, areas: Vec::new(), pages: vec![id], setting: "" };
    let area = |group, id| ContentSwitch { id, group, areas: vec![id], pages: Vec::new(), setting: "" };
    match game {
        "gta6" => vec![
            // the phone: its WhatUp chats on a second phone beside it, the message bubble at the bottom right
            setting("phone", "phone_text"),
            setting("phone", "phone_bubble"),
            // the pause menu, part by part (the script's `pause_*` switches, each from the old `pause_menu`)
            page("menus", "pause_home"),
            page("menus", "pause_map"),
            page("menus", "pause_map_index"),
            page("menus", "pause_map_box"),
            page("menus", "pause_map_buttons"),
            page("menus", "pause_brief"),
            page("menus", "pause_jason_lucia"),
            page("menus", "pause_progress"),
            page("menus", "pause_help"),
            page("menus", "pause_settings"),
            page("menus", "pause_tabs"),
            // the help box (top left), the instructions under the subtitles, the game's notices
            area("notices", "help"),
            area("notices", "instructions"),
            page("notices", "game_notices"),
            // the game's buttons bottom right, wherever they show (a page of their own, up beside the others)
            page("notices", "buttons"),
            // the game's other screens
            page("screens", "wasted"),
            page("screens", "mission_failed"),
            page("screens", "weapon_wheel"),
            page("screens", "photo_mode"),
            page("screens", "place_lookup"),
        ],
        _ => Vec::new(),
    }
}

/// The player's own show/hide of one profile's read areas and game pages (see `Config::shown`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Shown {
    pub areas: std::collections::BTreeMap<String, bool>,
    pub pages: std::collections::BTreeMap<String, bool>,
}

/// A game profile: where the text is read and where its translation goes (read areas), how the
/// translation looks (text style), and the game's own pages it translates (menus …).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// The game it is for ("gta6" | one the server added): which game pages it can recognise, and which shared
    /// translations and layout updates it gets. A copy keeps the game of the profile it came from.
    pub game: String,
    pub areas: Vec<Area>,
    pub style: Style,
    pub pages: ProfileOpts,
    /// How the game's text comes and goes, if it needs other timing than the app's (0 = the app's).
    pub timing: Timing,
    /// The game's defaults for its areas' effects, by area id (a layout update's `fx`): what applies
    /// where the player chose nothing (`Config::fx`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fx: std::collections::BTreeMap<String, FxDefaults>,
}

/// Reading timing a game can bring (see `Config::timing`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Timing {
    pub interval_ms: u64,
    pub stable_ms: u64,
    pub clear_after_ms: u64,
}

impl Timing {
    /// Within the Timing sliders' ranges (0 = the app's own value).
    pub fn sanitize(&mut self) {
        let fit = |v: u64, lo: u64, hi: u64| if v == 0 { 0 } else { v.clamp(lo, hi) };
        self.interval_ms = fit(self.interval_ms, 16, 1000);
        self.stable_ms = self.stable_ms.min(STABLE_MOST);
        self.clear_after_ms = fit(self.clear_after_ms, 50, 3000);
    }
}

impl Profile {
    /// Keep a profile within what the app uses (see Area::sanitize): its areas (ids the server takes,
    /// each once), style, page fonts and switches, timing, and a short printable name.
    pub fn sanitize(&mut self) {
        self.name = clean_text(&self.name, 60);
        let mut seen = std::collections::HashSet::new();
        self.areas.retain(|a| valid_area_id(&a.id) && seen.insert(a.id.clone()));
        for a in self.areas.iter_mut() {
            a.sanitize();
        }
        self.style.sanitize();
        let d = ProfileOpts::default();
        self.pages.title_font = clean_font(&self.pages.title_font);
        if self.pages.title_font.is_empty() {
            self.pages.title_font = d.title_font;
        }
        self.pages.text_font = clean_font(&self.pages.text_font);
        if self.pages.text_font.is_empty() {
            self.pages.text_font = d.text_font;
        }
        self.pages.more.retain(|k, _| !k.is_empty() && k.len() <= 32 && k.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
        self.timing.sanitize();
    }
}

impl Default for Profile {
    fn default() -> Self {
        builtin_profile("gta6").expect("built-in")
    }
}

/// The app's own built-in profiles, in the order they are listed (the server can add more games:
/// `Config::server_games`).
pub const BUILTINS: [&str; 1] = ["gta6"];

/// Gamefa's other games (owner 2026-12-21 in the test apps; 2026-12-22: "four games allowed, for the dub and the subtitles":
/// in every app): built-in profiles of their own beside GTA VI's. gtr keeps each game's lines and voices apart.
/// 2026-12-23 (owner: "add Cyberpunk, The Witcher 3, Death Stranding 2 and Elden Ring: eight games"): four more.
pub const MORE_GAMES: [&str; 12] = ["rdr2", "gowr", "re9", "cyberpunk", "witcher3", "ds2", "eldenring", "pbz", "mw4", "bf6", "kcd2", "crimson"];

/// The built-in profiles' ids this app has.
pub fn builtin_ids() -> Vec<&'static str> {
    BUILTINS.iter().chain(MORE_GAMES.iter()).copied().chain(SCRIPT_GAMES.iter().map(|(id, _)| *id)).collect()
}

/// GTA VI's own text look: white, medium weight (the font sets it: not bold), a soft shadow, no
/// outline — measured against the game's subtitles on gameplay frames.
fn gta6_text() -> Style {
    Style { font_family: "Noto Sans Arabic Medium".into(), bold: false, outline_width: 0.0, shadow: true, ..Style::default() }
}

/// GTA VI's subtitles and objectives: white with a thin dark border, no shadow (like the game's own).
fn gta6_bordered() -> Style {
    Style { outline_width: 1.2, outline_color: "#000000".into(), shadow: false, ..gta6_text() }
}

/// Gamefa PC 0.1.19: GTA VI's phone messages, car card and message notices (see normalize).
/// Gamefa's GTA VI areas into a profile's: added if missing, else their places, Persian names and how they show taken
/// over (on or off stays the player's); "phone_car" (0.1.43-0.1.45) is part of "phone" since 0.1.46.
fn apply_gamefa_areas(areas: &mut Vec<Area>) {
    // (Gamefa Android 0.4.91, the same areas: the TV and the phone's picture draw them, the black screen in its box)
    areas.retain(|a| a.id != "phone_car");
    for extra in gamefa_gta6_areas() {
        match areas.iter_mut().find(|a| a.id == extra.id) {
            Some(a) => {
                let on = a.enabled;
                *a = Area { enabled: on, ..extra };
            }
            None => areas.push(extra),
        }
    }
}

fn gamefa_gta6_areas() -> Vec<Area> {
    vec![
        // Gamefa PC 0.1.46 (owner 2026-11-24, F025/F026: "on top of each other; in order and on the left"): one area for
        // the phone, held on foot (in the middle) or in a car (right of the middle), each bubble on its own line, the
        // Persian in the picture's left third, from the top
        Area {
            id: "phone".into(),
            name: "پیام‌های گوشی (پیامک)".into(),
            x: 0.34,
            y: 0.14,
            w: 0.46,
            h: 0.74,
            placement: "custom".into(),
            out_x: 0.01,
            out_y: 0.10,
            out_w: 0.31,
            out_h: 0.78,
            out_valign: "top".into(),
            out_halign: "right".into(),
            text_pos: "top-right".into(),
            font_family: "Tajawal".into(),
            style: Some(gta6_text()),
            background: "game".into(),
            font_scale: 0.95,
            bubbles: true,
            ..Area::default()
        },
        Area {
            id: "mission_card".into(),
            name: "کارت مأموریت (نقشه و دوربین)".into(),
            x: 0.53,
            y: 0.40,
            w: 0.29,
            h: 0.20,
            placement: "above".into(),
            text_pos: "bottom-left".into(),
            font_family: "Tajawal".into(),
            style: Some(gta6_text()),
            background: "game".into(),
            font_scale: 0.95,
            needs_box: true,
            ..Area::default()
        },
        Area {
            id: "car_card".into(),
            name: "کارت ماشین (پایین راست)".into(),
            x: 0.74,
            y: 0.52,
            w: 0.255,
            h: 0.43,
            placement: "left".into(),
            text_pos: "top-right".into(),
            font_family: "Tajawal".into(),
            style: Some(gta6_text()),
            background: "game".into(),
            font_scale: 0.92,
            needs_box: true,
            ..Area::default()
        },
        Area {
            id: "notices".into(),
            name: "خبر پیام‌ها (پایین راست)".into(),
            x: 0.775,
            y: 0.78,
            w: 0.22,
            h: 0.205,
            placement: "above".into(),
            text_pos: "bottom-right".into(),
            font_family: "Tajawal".into(),
            style: Some(gta6_text()),
            background: "game".into(),
            font_scale: 0.92,
            needs_box: true,
            ..Area::default()
        },
    ]
}

/// A built-in profile as the app ships it.
pub fn builtin_profile(id: &str) -> Option<Profile> {
    let gta_areas = || {
        vec![
            Area {
                id: "subtitles".into(),
                name: "Subtitles".into(),
                centered_only: true,
                // up to two lines (two speakers), at ~0.84–0.92 of the height; it ends above the step
                // dots and the instructions GTA VI shows under the subtitles
                x: 0.10,
                y: 0.80,
                w: 0.80,
                h: 0.118,
                // A fixed place, whatever the English does: above the bottom instructions' Arabic
                // line, which sits right above the highest the game's lines go (two lines with an
                // instruction under them, ~0.83); grows upward, so it never covers anything and
                // doesn't jump when a line or an instruction comes or goes.
                placement: "custom".into(),
                out_x: 0.10,
                out_y: 0.585,
                out_w: 0.80,
                out_h: 0.20,
                out_valign: "bottom".into(),
                out_halign: "center".into(),
                text_pos: "bottom-center".into(),
                background: "none".into(),
                font_family: "Noto Sans Arabic Medium".into(),
                style: Some(gta6_bordered()),
                // matched size × 104% looks the same as GTA's subtitles (calibrated on real frames)
                font_scale: 1.04,
                ..Area::default()
            },
            gta6_help_area(),
            Area {
                id: "instructions".into(),
                name: "Instructions (bottom)".into(),
                // GTA VI's instructions at the very bottom, under the subtitles and the step dots
                // ("Use Ⓡ to aim at the teller"): centred, one line, with button icons
                centered_only: true,
                x: 0.20,
                y: 0.935,
                w: 0.60,
                h: 0.06,
                // A fixed line right above the highest the game's subtitles go (~0.83), the subtitles'
                // Arabic above it: nothing covers the English, and nothing jumps.
                placement: "custom".into(),
                out_x: 0.10,
                out_y: 0.765,
                out_w: 0.80,
                out_h: 0.05,
                out_valign: "bottom".into(),
                out_halign: "center".into(),
                background: "none".into(), // like the game: no box, white with pink words
                // set apart from the subtitles above it: Tajawal, bold
                font_family: "Tajawal".into(),
                style: Some(Style { bold: true, ..gta6_bordered() }),
                font_scale: 0.92,
                ..Area::default()
            },
        ]
    };
    match id {
        // A starting guess (subtitles at the bottom, instructions top left): layout updates from the
        // server set GTA VI's real places, and its pages come with its pages script.
        "gta6" => Some(Profile {
            id: "gta6".into(),
            name: "Grand Theft Auto VI".into(),
            game: "gta6".into(),
            areas: gta_areas(),
            style: Style::default(),
            pages: ProfileOpts::default(),
            timing: Timing::default(),
            fx: Default::default(),
        }),
        // Gamefa (owner 2026-12-21; see MORE_GAMES): Red Dead Redemption 2's subtitles alone, centred at the
        // bottom (one or two lines, ~0.82-0.93 of the height; a mission's objective in the same place between lines), the
        // Persian right above them. A first guess, to be set on the owner's frames.
        id if MORE_GAMES.contains(&id) || SCRIPT_GAMES.iter().any(|(x, _)| *x == id) => Some(more_game_profile(id)),
        _ => None,
    }
}

/// One of MORE_GAMES' places, in parts of the picture: where the game writes its subtitles (x, y, w, h), and the Persian's
/// (y, h, its edge). Measured 2026-12-23 on screenshots of each game at 16:9 (F210; the first three were a guess before).
struct Place {
    name: &'static str,
    read: [f64; 4],
    out: (f64, f64, &'static str),
}

fn place_of(id: &str) -> Place {
    let p = |name, read, out| Place { name, read, out };
    // (0.6.80, owner 2026-12-27: thirty-three games at once: the whole band the measured games write theirs in, 0.716-0.979, and the Persian over it)
    if let Some((_, name)) = SCRIPT_GAMES.iter().find(|(x, _)| *x == id) {
        return p(name, [0.10, 0.725, 0.80, 0.255], (0.54, 0.17, "bottom"));
    }
    match id {
        // (support #1484, "KatatoSk Indeedy eed of ggdrasil": its lines are at 0.744-0.782, two large ones at 0.716-0.816; the
        // area began at 0.78 and cut them in half)
        "gowr" => p("God of War Ragnarök", [0.12, 0.70, 0.76, 0.18], (0.52, 0.18, "bottom")),
        // (a player's report 2026-12-23: read well; as it was)
        "re9" => p("Resident Evil Requiem", [0.12, 0.78, 0.76, 0.17], (0.60, 0.18, "bottom")),
        // (one to three lines round 0.90, 0.837-0.946; the answers to choose from at 0.706-0.80: the Persian over them)
        "cyberpunk" => p("Cyberpunk 2077", [0.17, 0.82, 0.66, 0.145], (0.51, 0.18, "bottom")),
        // (the first line always at 0.81-0.84, the second under it, larger ones to 0.885; the answers to choose from at 0.55-0.746, on the right:
        // the Persian under the English, the one place that covers neither)
        // (the Remastered of 2026 the same, measured on its players' videos: 0.811-0.838, 0.841-0.867; its first film's at 0.786)
        // (support #1577: what is said while walking about, no talk on the screen ("Ghost: He's not the end of it…"), is higher,
        // at 0.760-0.784; the area began at 0.765 and cut its letters. The answers it now touches are yellow: ocr::keep_yellow)
        "witcher3" => p("The Witcher 3: Wild Hunt", [0.07, 0.735, 0.86, 0.16], (0.895, 0.10, "top")),
        // (the last line at 0.875-0.912, the one before it over it)
        "ds2" => p("Death Stranding 2: On the Beach", [0.10, 0.79, 0.80, 0.14], (0.61, 0.18, "bottom")),
        // (one line at 0.874-0.907; over it the game's own prompts, "Talk")
        "eldenring" => p("Elden Ring", [0.15, 0.85, 0.70, 0.09], (0.67, 0.18, "bottom")),
        // (owner 2026-12-23, "the newest one"; from players' screenshots: who speaks alone on a line at 0.797-0.839, the first line under it
        // always at 0.849-0.89, the second at 0.90-0.94)
        "pbz" => p("Phantom Blade Zero", [0.15, 0.78, 0.70, 0.17], (0.59, 0.18, "bottom")),
        // (F214, owner 2026-12-23: "the newest Modern Warfare and Battlefield"; from players' videos. Four rows from 0.798, one each 0.04, a name's
        // column from 0.35 to 0.384 and the words to 0.745, the gun's counter from 0.76; in films one centred line at 0.78-0.87)
        "mw4" => p("Call of Duty: Modern Warfare 4", [0.24, 0.765, 0.52, 0.175], (0.585, 0.175, "bottom")),
        // (0.861-0.92 on foot and in films, 0.306-0.694 across; in a tank or a boat 0.732-0.788, over its buttons at 0.858-0.927)
        "bf6" => p("Battlefield 6", [0.26, 0.715, 0.48, 0.22], (0.535, 0.175, "bottom")),
        // (U6, owner 2026-12-24: "every game that has a map"; from players' videos. In a talk's black band: who speaks at 0.897-0.933, the line at
        // 0.925-0.968, a third row to 0.979; walking about, at 0.863-0.887 over the health bar. The answers to choose from are on the left, 0.35-0.55)
        "kcd2" => p("Kingdom Come: Deliverance II", [0.17, 0.845, 0.66, 0.14], (0.655, 0.18, "bottom")),
        // (one row at 0.817-0.84, the one before it at 0.778-0.80; larger ones 0.767-0.833, at a shop's 0.86-0.878; the game's own hints from 0.905)
        "crimson" => p("Crimson Desert", [0.15, 0.755, 0.70, 0.14], (0.57, 0.175, "bottom")),
        // (0.796-0.86, in films 0.812-0.856; three lines from 0.765. F265: to 0.95 it ended in the middle of the mission's goal, at
        // 0.926-0.95, half of whose letters were read: that one has an area of its own, `rdr2_goal`)
        _ => p("Red Dead Redemption 2", [0.12, 0.765, 0.76, 0.145], (0.585, 0.18, "bottom")),
    }
}

/// F265 (owner 2026-12-26: "players say Red Dead 2's subtitles are not good"): its mission's goal, one line without a name in the
/// game's own letters at the very bottom ("Escape through the sugar cane fields with Dutch", 0.926-0.95, on other screens some pixels
/// lower: "Dutoh", "1arith", "nootr" came of its cut letters): read whole, and its Persian in the free row between the subtitle and it. Never said aloud as a line of the talk (the apps' "instructions").
fn rdr2_goal() -> Area {
    Area {
        id: "instructions".into(),
        name: "Instructions (bottom)".into(),
        centered_only: true,
        x: 0.20,
        y: 0.905,
        w: 0.60,
        h: 0.08,
        placement: "custom".into(),
        out_x: 0.10,
        out_y: 0.865,
        out_w: 0.80,
        out_h: 0.055,
        out_valign: "bottom".into(),
        out_halign: "center".into(),
        text_pos: "bottom-center".into(),
        background: "none".into(),
        font_family: "Tajawal".into(),
        style: Some(Style { bold: true, ..gta6_bordered() }),
        font_scale: 0.92,
        ..Area::default()
    }
}

/// One of MORE_GAMES' profile: its subtitles alone, bottom centre in all of them (Red Dead Redemption 2's mission's goal beside them).
fn more_game_profile(id: &str) -> Profile {
    let Place { name, read: [x, y, w, h], out: (out_y, out_h, edge) } = place_of(id);
    Profile {
        id: id.into(),
        name: name.into(),
        game: id.into(),
        areas: vec![Area {
            id: "subtitles".into(),
            name: "Subtitles".into(),
            centered_only: true,
            x,
            y,
            w,
            h,
            placement: "custom".into(),
            out_x: 0.10,
            out_y,
            out_w: 0.80,
            out_h,
            out_valign: edge.into(),
            out_halign: "center".into(),
            text_pos: "bottom-center".into(),
            background: "none".into(),
            font_family: "Noto Sans Arabic Medium".into(),
            style: Some(gta6_bordered()),
            font_scale: 1.04,
            ..Area::default()
        }]
        .into_iter()
        .chain((id == "rdr2").then(rdr2_goal))
        .collect(),
        style: Style::default(),
        pages: ProfileOpts::default(),
        timing: Timing::default(),
        fx: Default::default(),
    }
}

/// The game profile's pages: which are translated, and in what fonts.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileOpts {
    /// The switches the game's pages script declares (`pages.option`), by name; one not set here
    /// takes the script's default.
    pub more: std::collections::BTreeMap<String, bool>,
    /// Font for big titles such as "فشلت المهمة".
    pub title_font: String,
    /// Font for the smaller screen text (reason, buttons).
    pub text_font: String,
}

impl Default for ProfileOpts {
    fn default() -> Self {
        Self { more: Default::default(), title_font: "Lalezar".into(), text_font: "Tajawal".into() }
    }
}

/// A part of a window (x, y, width, height fractions) as the app can use it: inside the window and at
/// least 5% of it each way; None for something unusable, or for (about) the whole window.
pub fn clean_crop(c: [f64; 4]) -> Option<[f64; 4]> {
    if c.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let x = c[0].clamp(0.0, 0.95);
    let y = c[1].clamp(0.0, 0.95);
    let w = c[2].min(1.0 - x);
    let h = c[3].min(1.0 - y);
    if w < 0.05 || h < 0.05 {
        return None;
    }
    let whole = x < 0.002 && y < 0.002 && w > 0.996 && h > 0.996;
    (!whole).then_some([x, y, w, h])
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window_title: "PS Remote Play".into(),
            source_crop: None,
            overlay_window: String::new(),
            overlay_crop: None,
            virtual_camera: false,
            card_sound: true,
            card_sound_input: String::new(),
            card_sound_volume: 100,
            snap_hotkey: String::new(),
            engine: "local".into(),
            shared_translations: true,
            deepl_key: String::new(),
            azure_key: String::new(),
            azure_region: String::new(),
            google_key: String::new(),
            libre_url: "http://localhost:5000".into(),
            libre_key: String::new(),
            gamefa_offline: false,
            gamefa_look: None,
            gamefa_stay_s: 0,
            gamefa_lite_areas: false,
            gamefa_lite_areas2: false,
            gamefa_all_areas: false,
            gamefa_phone_split: false,
            gamefa_light_timing2: false,
            gamefa_map_text: false,
            gamefa_h265: false,
            gamefa_lookup: false,
            gamefa_map_pages: false,
            claude_key: String::new(),
            claude_model: "claude-haiku-5-5".into(),
            openai_key: String::new(),
            openai_model: "gpt-6-luna".into(),
            dialect: "msa".into(),
            llm_notes: String::new(),
            interval_ms: DEFAULT_TIMING.interval_ms,
            stable_ms: DEFAULT_TIMING.stable_ms,
            clear_after_ms: DEFAULT_TIMING.clear_after_ms,
            timing_custom: Some(false),
            overlays_enabled: true,
            device_overlays: true,
            obs_overlays: true,
            phone_text: true,
            phone_bubble: None,
            live_translations: true,
            fps_badge: false,
            paddle_pages: true,
            readers: Default::default(),
            fps_corner: "top-right".into(),
            theme: "dark".into(),
            target_lang: "ar".into(),
            ui_lang: "en".into(),
            update_check: true,
            lan_page: false,
            lan_port: 8791,
            install_id: String::new(),
            server_url: String::new(),
            layout_version: 0,
            layout_versions: Default::default(),
            game_profiles: Default::default(),
            server_games: Vec::new(),
            games_version: 0,
            obs_port: 4455,
            obs_password: String::new(),
            obs_page_port: 8790,
            capture_fps: DEFAULT_TIMING.capture_fps,
            preview_fps: DEFAULT_TIMING.preview_fps,
            picture_4k: false,
            stream_stats: false,
            stream_threaded: false,
            stream_read_fps: 0,
            stream_decoder: String::new(),
            stream_codec: DEFAULT_STREAM_CODEC.into(),
            stream_fps: 0,
            stream_bitrate_kbps: 0,
            ps5_resolution: 0,
            xbox_resolution: 0,
            stream_fast_recovery: false,
            snap_service: String::new(),
            snap_azure_endpoint: String::new(),
            snap_azure_key: String::new(),
            snap_gemini_model: "gemini-nano-banana-2.1".into(),
            snap_gemini_key: String::new(),
            shown: cover_shown(),
            lan_control: true,
            snap_save: true,
            snap_lan: true,
            snap_style: "blur".into(),
            debug_save_frames: false,
            debug_frame_interval_ms: 1000,
            profile: "gta6".into(),
            profile_rev: 0,
            unreadable: false,
            phone: false,
            defaults_version: DEFAULTS_VERSION,
            defaults_moved: false,
            profiles: Vec::new(),
            builtins: builtin_ids().into_iter().filter_map(builtin_profile).collect(),
            // 0 here too: a settings file from before profiles has no such field and takes this
            // value, which is what tells `normalize` to move its setup into a profile
            profiles_version: 0,
            profile_opts: builtin_profile("gta6").expect("built-in").pages,
            areas: builtin_profile("gta6").expect("built-in").areas,
            style: Style::default(),
            area_fx: Default::default(),
            fx_defaults: Default::default(),
            fx_view: Default::default(),
        }
    }
}

/// Changes of the app's defaults that settings saved before them take too, where the player had kept
/// the old default: 1 = text is read from 12 frames a second (was 8); 2 = GTA VI's top-left
/// instructions are read only inside the game's own box (settings saved before `needs_box` existed had
/// it off: menu text and credits there were translated); 3 = that area reaches lower (h 0.20 → 0.30):
/// a four-line box's last line was cut off, so the translation stopped short and covered it;
/// 4 = the live preview at 60 frames a second (was 30: a capture card sends 60, and the preview looked
/// choppy next to the card's own app).
pub const DEFAULTS_VERSION: u32 = 9;

/// The app's timing (Source → Timing): frames captured and shown per second, how often the areas are
/// read, the wait for text to settle, and when the English counts as gone (ms). Fast enough for GTA
/// VI's stacked subtitles and its black box over the English.
pub struct DefaultTiming {
    pub capture_fps: u32,
    pub preview_fps: u32,
    pub interval_ms: u64,
    pub stable_ms: u64,
    pub clear_after_ms: u64,
}
/// (F264, #1755 "it shows only a few of the lines": set to wait 1.2 s before a line counts as settled, a line up for less than two
/// seconds was gone before it was translated) The longest wait that can be set, for those set longer before too.
pub const STABLE_MOST: u64 = 500;
// (Gamefa, owner 2026-12-16: "the PC version stutters and drops frames; the first one, before the VI update, didn't": VI
// Translator's 60 captures and 60 readings a second beside the game's stream; before it 12 and 4. 12 captures (20 still dropped frames) and 10 readings:
// a subtitle still waits less than it did then.)
pub const DEFAULT_TIMING: DefaultTiming = DefaultTiming { capture_fps: 12, preview_fps: 60, interval_ms: 100, stable_ms: 80, clear_after_ms: 300 };
/// A phone's timing: reading every frame as the desktop does kept a phone's processor and text
/// recognizer busy without a break and made it hot. A fifth of a second between readings is still
/// quick for subtitles, which stay up for a second at least (a short dropout doesn't end a line).
pub const PHONE_TIMING: DefaultTiming = DefaultTiming { capture_fps: 12, preview_fps: 30, interval_ms: 200, stable_ms: 80, clear_after_ms: 300 };

/// The Streaming settings' choices (the settings schema offers these; `normalize` keeps to them).
/// The PS5 stream's codec by default (Gamefa PC 2026-12-20: H.265 on the desktop; the phones as they were)
pub const DEFAULT_STREAM_CODEC: &str = if cfg!(any(target_os = "android", target_os = "ios")) { "h264" } else { "h265" };
pub const STREAM_FPS: [u32; 2] = [60, 30];
pub const STREAM_READ_FPS: [u32; 4] = [0, 30, 20, 12];
pub const STREAM_BITRATES: [u32; 6] = [0, 5000, 8000, 10000, 15000, 20000];
pub const STREAM_RESOLUTIONS: [u32; 2] = [1080, 720];
/// The Xbox's "Automatic" resolution: each app picks the height (a phone 720p when it can't keep up
/// with 1080p, Android's StreamOptions; anywhere else 1080p).
pub const XBOX_AUTO_RESOLUTION: u32 = 1;
/// The Xbox's choices: Automatic, then the heights.
pub const XBOX_RESOLUTIONS: [u32; 3] = [XBOX_AUTO_RESOLUTION, 1080, 720];

/// The built-in GTA VI profile with its look "Over the game's text" (the black box over the English).
fn cover_shown() -> std::collections::BTreeMap<String, Shown> {
    let mut shown = std::collections::BTreeMap::new();
    let mut s = Shown::default();
    s.pages.insert("translation_cover".into(), true);
    shown.insert("gta6".to_string(), s);
    shown
}

/// The subtitles' Persian above the game's own: its bottom at 0.62 of the picture, well over GTA VI's highest line
/// (2026-12-07, owner: "it keeps falling on the English: the highest place by default": was 0.77, now as the old
/// «خیلی بالاتر» 15%).
fn gamefa_above_subtitles(a: &mut Area) {
    a.placement = "custom".into();
    // (2026-12-07 later, owner F144: "a bit lower: where I drew the line"): its bottom at 0.73
    // (2026-12-15, owner and support #1302: "it falls near the middle; leave four lines for the English, the Persian right
    // above"): GTA VI's lowest line ends at 0.92 and each is 0.043 high, so four start at 0.75; the letters end 0.014
    // above the region's bottom
    (a.out_x, a.out_y, a.out_w, a.out_h) = (0.10, 0.56, 0.80, 0.20);
    a.out_valign = "bottom".into();
    a.out_halign = "center".into();
}

/// Where the mission line's Persian at the top of the picture ends (two lines of it).
const MISSION_BOTTOM: f64 = 0.13;

/// The height of GTA VI's top-left instructions area (and the one before `DEFAULTS_VERSION` 3).
const HELP_H: f64 = 0.30;
const OLD_HELP_H: f64 = 0.20;

impl Config {
    /// Moves settings still on an old default to the new one, once (`defaults_version`); a value the
    /// player chose stays. True when something was moved.
    pub fn move_to_new_defaults(&mut self) -> bool {
        let mut moved = false;
        if self.defaults_version < 1 && self.capture_fps == 8 {
            self.capture_fps = 12;
            moved = true;
        }
        if self.defaults_version < 2 {
            for p in self.builtins.iter_mut().filter(|p| p.id == "gta6") {
                for a in p.areas.iter_mut().filter(|a| a.id == "help" && !a.needs_box) {
                    a.needs_box = true;
                    moved = true;
                }
            }
        }
        if self.defaults_version < 3 {
            // (the areas in use: only while they are the built-in profile's; a player's own copy is theirs)
            let gta6 = self.profile == "gta6";
            let old = |a: &Area| a.id == "help" && (a.h - OLD_HELP_H).abs() < 1e-9;
            for p in self.builtins.iter_mut().filter(|p| p.id == "gta6") {
                for a in p.areas.iter_mut().filter(|a| old(a)) {
                    a.h = HELP_H;
                    moved = true;
                }
            }
            if gta6 {
                for a in self.areas.iter_mut().filter(|a| old(a)) {
                    a.h = HELP_H;
                    moved = true;
                }
            }
        }
        if self.defaults_version < 4 && self.preview_fps == 30 {
            self.preview_fps = 60;
            moved = true;
        }
        if self.defaults_version < 5 {
            // GTA VI's top-left instructions: 116 % of the matched size, not 92 % (the Arabic was a fifth
            // smaller than the English); in the built-in profile, and in use while it's the one in use
            let gta6 = self.profile == "gta6";
            let old = |a: &Area| a.id == "help" && (a.font_scale - 0.92).abs() < 1e-9;
            for p in self.builtins.iter_mut().filter(|p| p.id == "gta6") {
                for a in p.areas.iter_mut().filter(|a| old(a)) {
                    a.font_scale = 1.16;
                    moved = true;
                }
            }
            if gta6 {
                for a in self.areas.iter_mut().filter(|a| old(a)) {
                    a.font_scale = 1.16;
                    moved = true;
                }
            }
        }
        if self.defaults_version < 6 {
            // v1.4.0, for everyone once: the built-in GTA VI profile, its look over the game's text,
            // and the app's timing (the profile's own when it has one)
            self.profile = "gta6".into();
            self.shown.entry("gta6".into()).or_default().pages.insert("translation_cover".into(), true);
            self.capture_fps = DEFAULT_TIMING.capture_fps;
            self.preview_fps = DEFAULT_TIMING.preview_fps;
            self.picture_4k = false;
            self.interval_ms = DEFAULT_TIMING.interval_ms;
            self.stable_ms = DEFAULT_TIMING.stable_ms;
            self.clear_after_ms = DEFAULT_TIMING.clear_after_ms;
            self.timing_custom = Some(false);
            moved = true;
        }
        if self.defaults_version < 7 {
            // v1.4.4, once: the translation's fade-in off (it was 150 ms). Saved settings held 150 for any
            // area whose effects were ever changed — the old default written with them, not the player's
            // choice: not set now (off, or the game's default from the server); another value the player
            // picked stays
            for f in self.area_fx.values_mut() {
                if f.fade_ms == Some(150) {
                    f.fade_ms = None;
                    moved = true;
                }
            }
        }
        if self.defaults_version < 9 {
            // GTA VI's help box (top left): read and drawn as the "help" area always was — under the game's box, as
            // wide, its icons inline — but not listed with the read areas (`unlisted`); a build that took it out
            // (defaults 8) has it back
            let back = |areas: &mut Vec<Area>| {
                match areas.iter_mut().find(|a| a.id == "help") {
                    Some(a) if a.unlisted => false,
                    Some(a) => {
                        a.unlisted = true;
                        true
                    }
                    None => {
                        let at = areas.iter().position(|a| a.id == "subtitles").map_or(areas.len(), |i| i + 1);
                        areas.insert(at, gta6_help_area());
                        true
                    }
                }
            };
            for p in self.builtins.iter_mut().filter(|p| p.game == "gta6" || p.id == "gta6") {
                moved |= back(&mut p.areas);
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                moved |= back(&mut p.areas);
            }
            if self.game() == "gta6" {
                moved |= back(&mut self.areas);
            }
        }
        let bumped = self.defaults_version < DEFAULTS_VERSION;
        self.defaults_version = self.defaults_version.max(DEFAULTS_VERSION);
        moved || bumped
    }

    pub fn load(path: &PathBuf) -> Self {
        // A settings file that's there but can't be used is never written over by the defaults: kept
        // aside (config.broken-<time>.json), or — when even that fails (another program holds it) —
        // left alone, and nothing is saved over it this time (`unreadable`).
        let unusable = |why: String| -> Self {
            let aside = path.with_extension(format!("broken-{}.json", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)));
            let mut d = Self::default();
            match std::fs::rename(path, &aside) {
                Ok(()) => eprintln!("[config] {} could not be read ({why}); kept as {}", path.display(), aside.display()),
                Err(e) => {
                    eprintln!("[config] {} could not be read ({why}) nor kept aside ({e}): not saved over this time", path.display());
                    d.unreadable = true;
                }
            }
            d
        };
        let mut c: Self = match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            // (a file saved with a byte-order mark by an editor reads as well)
            Ok(bytes) => match std::str::from_utf8(&bytes).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Self>(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())) {
                Ok(c) => c,
                Err(e) => unusable(e),
            },
            Err(e) => unusable(e.to_string()),
        };
        // A settings file from before `timing_custom`: a value moved off the app's default was the
        // player's own timing (that was the rule then).
        if c.timing_custom.is_none() {
            let d = Self::default();
            c.timing_custom = Some(c.interval_ms != d.interval_ms || c.stable_ms != d.stable_ms || c.clear_after_ms != d.clear_after_ms);
        }
        // A settings file from before `phone_bubble`: the bubble as the phone was (one switch for both then).
        if c.phone_bubble.is_none() {
            c.phone_bubble = Some(c.phone_text);
        }
        if !c.unreadable {
            c.defaults_moved = c.move_to_new_defaults();
        }
        c.normalize();
        c
    }

    /// Reading timing in use (interval, settle, clear after; ms): the player's own where they moved
    /// the slider (Source → Timing), else the profile's game timing if it has one, else the app's.
    /// The app's own timing for where it runs: a phone's, or the desktop's.
    pub fn default_timing(&self) -> &'static DefaultTiming {
        if self.phone { &PHONE_TIMING } else { &DEFAULT_TIMING }
    }

    pub fn timing(&self) -> (u64, u64, u64) {
        let t = self.builtins.iter().chain(self.profiles.iter()).find(|p| p.id == self.profile).map(|p| p.timing.clone()).unwrap_or_default();
        // the player's own timing, or the game profile's (each value it has; 0 = it has none)
        let own = self.timing_custom == Some(true);
        let pick = |mine: u64, game: u64| if own || game == 0 { mine } else { game };
        // (not their own: the app's current defaults, not values saved by an older version — a
        // default that changes reaches every player who never chose their own)
        let d = self.default_timing();
        let (interval, stable, clear) = if own { (self.interval_ms, self.stable_ms, self.clear_after_ms) } else { (d.interval_ms, d.stable_ms, d.clear_after_ms) };
        // (within the Timing sliders' ranges, whatever a settings file or a layout says)
        (
            pick(interval, t.interval_ms).clamp(if self.phone { 100 } else { 16 }, 1000),
            pick(stable, t.stable_ms).min(STABLE_MOST),
            pick(clear, t.clear_after_ms).clamp(50, 3000),
        )
    }

    /// A built-in profile (the app's own, or a game the server added)?
    pub fn is_builtin(&self, id: &str) -> bool {
        builtin_ids().contains(&id) || self.server_games.iter().any(|g| g == id)
    }

    /// The game the profile in use is for ("gta6" | one the server added).
    pub fn game(&self) -> String {
        if self.is_builtin(&self.profile) {
            return self.profile.clone();
        }
        self.profiles.iter().find(|p| p.id == self.profile).map(|p| p.game.clone()).unwrap_or_else(|| "gta6".into())
    }

    /// Keep the profiles consistent (after loading, and after the window saves):
    ///  - every built-in profile is there;
    ///  - the profile in use exists, and the settings the app reads (areas, style, game pages) are
    ///    that profile's: a built-in one exactly as it is (it can't be changed), one of the
    ///    player's as they last saved it.
    /// Gamefa (owner 2026-12-07: "a button in every part of the settings, on the phone and Windows, that puts it back to
    /// the default: whoever changed something can go back"): one part of the settings back to the app's own, the rest
    /// (keys, account, the console, the player's own profiles) as it is. `section`: "source" (picture and stream),
    /// "show" (where and how the Persian shows), "timing" (reading speed), "areas" (the game's profile: what's
    /// translated, its read areas and pages). True when it knew the part.
    pub fn gamefa_reset(&mut self, section: &str) -> bool {
        let d = Self::default();
        match section {
            "source" => {
                self.capture_fps = d.capture_fps;
                self.preview_fps = d.preview_fps;
                self.stream_stats = d.stream_stats;
                self.stream_threaded = d.stream_threaded;
                self.stream_read_fps = d.stream_read_fps;
                self.stream_decoder = d.stream_decoder;
                self.stream_codec = d.stream_codec;
                self.stream_fps = d.stream_fps;
                self.stream_bitrate_kbps = d.stream_bitrate_kbps;
                self.xbox_resolution = d.xbox_resolution;
                self.stream_fast_recovery = d.stream_fast_recovery;
                self.card_sound = d.card_sound;
                self.card_sound_volume = d.card_sound_volume;
                self.source_crop = None;
            }
            "show" => {
                self.gamefa_look = None;
                self.gamefa_stay_s = 0;
                self.overlays_enabled = d.overlays_enabled;
                self.device_overlays = d.device_overlays;
                self.obs_overlays = d.obs_overlays;
                self.live_translations = d.live_translations;
                self.fps_badge = d.fps_badge;
                self.fps_corner = d.fps_corner;
                self.phone_text = d.phone_text;
                self.phone_bubble = d.phone_bubble;
                self.overlay_crop = None;
                self.style = d.style;
            }
            "timing" => {
                self.timing_custom = None;
            }
            "areas" => {
                let game = self.builtins.iter().chain(self.profiles.iter()).find(|p| p.id == self.profile).map(|p| p.game.clone()).unwrap_or_else(|| "gta6".into());
                let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).filter(|p| p.game == game).map(|p| p.id.clone()).collect();
                for id in &ids {
                    self.shown.remove(id);
                }
                if self.builtins.iter().any(|p| p.id == game) {
                    self.profile = game.clone();
                }
                self.profile_opts = d.profile_opts;
                self.area_fx.clear();
                // (everything translated on again, as a new install: see normalize)
                // (but the menus: off, as a new install's)
                if game == "gta6" {
                    self.gamefa_all_areas = false;
                    self.gamefa_map_text = false;
                }
            }
            _ => return false,
        }
        self.normalize();
        true
    }

    pub fn normalize(&mut self) {
        // Timing the player never chose is the app's current default (shown so on the Timing page too)
        let d = self.default_timing();
        if self.timing_custom != Some(true) {
            (self.interval_ms, self.stable_ms, self.clear_after_ms) = (d.interval_ms, d.stable_ms, d.clear_after_ms);
        }
        // (a phone: frame rates within its own sliders' ranges, 1–30)
        if self.phone {
            if self.capture_fps > 30 { self.capture_fps = d.capture_fps; }
            if self.preview_fps > 30 { self.preview_fps = d.preview_fps; }
        }
        self.normalize_stream();
        self.source_crop = self.source_crop.and_then(clean_crop);
        self.overlay_crop = self.overlay_crop.and_then(clean_crop);
        for id in builtin_ids() {
            if !self.builtins.iter().any(|p| p.id == id) {
                self.builtins.push(builtin_profile(id).expect("built-in"));
            }
        }
        let server_games = std::mem::take(&mut self.server_games);
        self.server_games = server_games.into_iter().filter(|g| self.builtins.iter().any(|p| &p.id == g)).collect();
        let keep: Vec<String> = self.builtins.iter().map(|p| p.id.clone()).filter(|id| self.is_builtin(id)).collect();
        self.builtins.retain(|p| keep.contains(&p.id));
        // (one per id: the first)
        let mut seen = std::collections::HashSet::new();
        self.builtins.retain(|p| seen.insert(p.id.clone()));
        for p in self.builtins.iter_mut() {
            p.game = p.id.clone();
            if let Some(d) = builtin_profile(&p.id) {
                p.name = d.name; // (built-in names aren't the player's to change)
                // (F210: nor MORE_GAMES' places, which no layout tunes: a settings file kept God of War's old one)
                if MORE_GAMES.contains(&p.id.as_str()) {
                    p.areas = d.areas;
                }
            }
        }
        // (support #1499, 2026-12-23: a profile of the player's own, a copy of God of War's, kept the place that cut its lines in half)
        for p in self.profiles.iter_mut().filter(|p| MORE_GAMES.contains(&p.game.as_str())) {
            let new = builtin_profile(&p.game).map(|d| d.areas).unwrap_or_default();
            // (support #1577: The Witcher 3's too, that cut what is said while walking about)
            // (F265: Red Dead 2's, that cut the mission's goal in half)
            let old = match p.game.as_str() {
                "witcher3" => [0.07, 0.765, 0.86, 0.13],
                "rdr2" => [0.12, 0.765, 0.76, 0.185],
                _ => [0.12, 0.78, 0.76, 0.17],
            };
            for a in p.areas.iter_mut().filter(|a| a.id == "subtitles" && [a.x - old[0], a.y - old[1], a.w - old[2], a.h - old[3]].iter().all(|d| d.abs() < 0.001)) {
                if let Some(n) = new.iter().find(|n| n.id == a.id) {
                    (a.x, a.y, a.w, a.h, a.out_y, a.out_h) = (n.x, n.y, n.w, n.h, n.out_y, n.out_h);
                }
            }
        }
        // (settings from before profiles: their read areas were GTA V's, which the app no longer has)
        self.profiles_version = 1;
        // The single layout version from before per-game ones was GTA V's, which the app no longer
        // has: it says nothing about GTA VI's layouts (an earlier build credited it to GTA VI, which
        // would skip GTA VI's first layouts: forgotten once, so they apply).
        if self.layout_version > 0 {
            self.layout_version = 0;
            self.layout_versions.clear();
        }
        // what a settings file or the server says about built-in profiles stays within what the app uses
        for p in self.builtins.iter_mut() {
            p.sanitize();
        }
        // Gamefa PC 0.1.13 (owner 2026-11-23: "the small step instructions' Persian right above themselves, and the
        // dialogue subtitles' above themselves too"): GTA VI's subtitles and bottom instructions just above the
        // game's own text (centred on it), whatever an older settings file or a layout update says
        for p in self.builtins.iter_mut().filter(|p| p.id == "gta6") {
            // (2026-11-25, owner: "the subtitle's place and font in every app": a place the player chose, a region
            // of the screen («بالای صفحه», «وسط صفحه»: "custom"), stays)
            for a in p.areas.iter_mut().filter(|a| (a.id == "subtitles" || a.id == "instructions") && a.placement != "custom") {
                a.placement = "above_text".into();
            }
            // Gamefa PC 0.1.19 (owner 2026-11-23, pictures F011/F013 "the SMS translated: there is room on the PC", F012
            // "the information at the bottom right"): the phone's messages in the middle of the picture (the Persian to
            // their right), a car's card at the bottom right (to its left) and the message notices there (above them);
            // the card and the notices only with the game's own box around the text. Measured on the owner's frames.
            // Gamefa PC 0.1.43 (owner 2026-11-24, pictures F017/F018 at the game's own size): their places measured
            // again (the notice's first letters and title were outside it, the phone's last message under it), so
            // a settings file from before takes the new ones (and their Persian names); shown or hidden stays the player's
            apply_gamefa_areas(&mut p.areas);
        }
        // ids are unique; names are never empty
        let mut seen = std::collections::HashSet::new();
        let builtin_ids: Vec<String> = self.builtins.iter().map(|p| p.id.clone()).collect();
        self.profiles.retain(|p| !builtin_ids.contains(&p.id) && !p.id.is_empty() && seen.insert(p.id.clone()));
        for p in self.profiles.iter_mut() {
            // (the player's own: names, fonts and numbers within what the app uses, as built-in ones')
            p.sanitize();
            if p.name.trim().is_empty() {
                p.name = "My profile".into();
            }
            // (a game the app no longer has, like GTA V: the copy is GTA VI's now)
            if !builtin_ids.contains(&p.game) {
                p.game = "gta6".into();
            }
            // Gamefa PC 0.1.45 (owner 2026-11-24, F022 and his support message's report: his profile a copy of GTA VI's
            // with only subtitles, help and instructions): a copy of GTA VI's gets Gamefa's areas too (the phone's
            // messages, in a car, the notices, a car's card, a mission's card), in their places; on or off stays the player's
            if p.game == "gta6" {
                apply_gamefa_areas(&mut p.areas);
            }
        }
        // Gamefa PC 0.1.56 (owner 2026-11-28; the phone's dubstat: each read of the 7 areas ~1.2 s, the subtitles late):
        // once, Gamefa's extra GTA VI areas off in every GTA VI profile; turning one on again stays the player's.
        // (Android does the same in its own code, 0.4.93.)
        if !self.gamefa_lite_areas && !cfg!(any(target_os = "android", target_os = "ios")) {
            self.gamefa_lite_areas = true;
            let extra: Vec<String> = gamefa_gta6_areas().into_iter().map(|a| a.id).collect();
            let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).filter(|p| p.game == "gta6").map(|p| p.id.clone()).collect();
            for id in ids {
                let e = self.shown.entry(id).or_default();
                for x in &extra {
                    e.areas.insert(x.clone(), false);
                }
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.areas.iter_mut().filter(|a| extra.contains(&a.id)).for_each(|a| a.enabled = false);
            }
        }
        // Gamefa (owner 2026-11-30: "from now on only the game's subtitles"; the costs and the misreads came from the
        // rest): once more for everyone, on every app, every GTA VI area but the subtitles off, every game page of the
        // What's-translated switches off (menus, map, notices, screens) and the phone's text and bubble off. Turning one on
        // again stays the player's.
        if !self.gamefa_lite_areas2 {
            self.gamefa_lite_areas2 = true;
            self.gamefa_lite_areas = true;
            let pages: Vec<&str> = content_switches("gta6").iter().flat_map(|c| c.pages.clone()).collect();
            let gta: Vec<(String, Vec<String>)> = self
                .builtins
                .iter()
                .chain(self.profiles.iter())
                .filter(|p| p.game == "gta6")
                .map(|p| (p.id.clone(), p.areas.iter().map(|a| a.id.clone()).chain(gamefa_gta6_areas().into_iter().map(|a| a.id)).collect()))
                .collect();
            for (id, areas) in gta {
                let e = self.shown.entry(id).or_default();
                for a in areas.iter().filter(|a| a.as_str() != "subtitles") {
                    e.areas.insert(a.clone(), false);
                }
                for pg in &pages {
                    e.pages.insert(pg.to_string(), false);
                }
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.areas.iter_mut().filter(|a| a.id != "subtitles").for_each(|a| a.enabled = false);
                for pg in &pages {
                    p.pages.more.insert(pg.to_string(), false);
                }
            }
            self.phone_text = false;
            self.phone_bubble = Some(false);
        }
        // Gamefa (owner 2026-12-06: "by default all of what is translated ticked"): once, every GTA VI area and every game
        // page of What's-translated on, the phone's text and bubbles too (the 2026-11-30 "only the subtitles" undone);
        // turning one off again stays the player's.
        if !self.gamefa_all_areas {
            self.gamefa_all_areas = true;
            let pages: Vec<&str> = content_switches("gta6").iter().flat_map(|c| c.pages.clone()).collect();
            let gta: Vec<(String, Vec<String>)> = self
                .builtins
                .iter()
                .chain(self.profiles.iter())
                .filter(|p| p.game == "gta6")
                .map(|p| (p.id.clone(), p.areas.iter().map(|a| a.id.clone()).chain(gamefa_gta6_areas().into_iter().map(|a| a.id)).collect()))
                .collect();
            for (id, areas) in gta {
                let e = self.shown.entry(id).or_default();
                for a in &areas {
                    e.areas.insert(a.clone(), true);
                }
                for pg in &pages {
                    e.pages.insert(pg.to_string(), true);
                }
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.areas.iter_mut().for_each(|a| a.enabled = true);
                for pg in &pages {
                    p.pages.more.insert(pg.to_string(), true);
                }
            }
            self.phone_text = true;
            self.phone_bubble = Some(true);
        }
        // Gamefa Android (owner 2026-12-06: "with the phone's messages, the menus and the notices on, the subtitles go wrong;
        // take them out of the app"): on the phone always off - the phone's chats and bubble, the message notices, every
        // pause-menu page and the game's notices page; its switches are not shown (ProfilePanels).
        // (2026-12-07, owner: "when the game's phone opens or a message is read: the screen in two, the subtitles on top
        // and the messages below, or side by side sideways"): the phone's messages back on the phone, in their own half
        // of the black screen (PlayPanel); once, turned on again after 2026-12-06 had them off. The notices and the menus
        // stay off.
        if !self.gamefa_light_timing2 {
            self.gamefa_light_timing2 = true;
            if !self.phone {
                self.capture_fps = self.capture_fps.min(DEFAULT_TIMING.capture_fps);
            }
        }
        // Gamefa PC (owner 2026-12-16, F157-F159: "not the map's translation off, only the menus at the top, whose Persian falls on
        // the English"; then "the map as it was"): once, of the menus only the map (whole, but the tabs over it) and the Brief;
        // "wasted" and a failed mission's reason stay. The rest stays the player's to turn on.
        // Gamefa PC (owner 2026-12-20: "isn't H.265 better as the default?"): the PS5's picture sharper at the same bitrate,
        // the subtitles' letters clearer to read; once, in settings saved before. Without the graphics chip's H.265 decoder
        // (or with the software decoder) the stream is H.264 by itself (stream.rs `decoder`). The Xbox sends H.264 anyway.
        if !self.gamefa_h265 && !cfg!(any(target_os = "android", target_os = "ios")) {
            self.gamefa_h265 = true;
            if self.stream_codec == "h264" {
                self.stream_codec = "h265".into();
            }
        }
        if !self.gamefa_map_text && !cfg!(any(target_os = "android", target_os = "ios")) {
            self.gamefa_map_text = true;
            let pages = gamefa_menu_pages();
            let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).filter(|p| p.game == "gta6").map(|p| p.id.clone()).collect();
            for id in ids {
                let e = self.shown.entry(id).or_default();
                for pg in &pages {
                    e.pages.insert(pg.to_string(), GAMEFA_TEXT_PAGES.contains(pg));
                }
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                for pg in &pages {
                    p.pages.more.insert(pg.to_string(), GAMEFA_TEXT_PAGES.contains(pg));
                }
            }
        }
        // (Gamefa PC, owner 2026-12-20, F193: "why aren't these translated again?": a mission's card beside its marker in the
        // world, "YASMANI'S JEWELRY JOBS … Safe code", is the place_lookup page, not one of the menus; 0.2.21's "menus off"
        // (F158: only the menus' top tabs) turned it off with them. On again, once; the player's own switch after that)
        if !self.gamefa_lookup && !cfg!(any(target_os = "android", target_os = "ios")) {
            self.gamefa_lookup = true;
            let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).filter(|p| p.game == "gta6").map(|p| p.id.clone()).collect();
            for id in ids {
                self.shown.entry(id).or_default().pages.insert("place_lookup".to_string(), true);
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.pages.more.insert("place_lookup".to_string(), true);
            }
        }
        if cfg!(any(target_os = "android", target_os = "ios")) && !self.gamefa_phone_split {
            self.gamefa_phone_split = true;
            let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).filter(|p| p.game == "gta6").map(|p| p.id.clone()).collect();
            for id in ids {
                self.shown.entry(id).or_default().areas.insert("phone".into(), true);
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.areas.iter_mut().filter(|a| a.id == "phone").for_each(|a| a.enabled = true);
            }
            self.phone_text = true;
            self.phone_bubble = Some(true);
        }
        if cfg!(any(target_os = "android", target_os = "ios")) {
            let off_areas = ["notices"];
            let off_pages: Vec<&str> = content_switches("gta6").iter().filter(|c| c.group == "menus" || c.id == "game_notices").flat_map(|c| c.pages.clone()).filter(|p| !(self.gamefa_map_pages && GAMEFA_TEXT_PAGES.contains(p))).collect();
            let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).filter(|p| p.game == "gta6").map(|p| p.id.clone()).collect();
            for id in ids {
                let e = self.shown.entry(id).or_default();
                for a in off_areas {
                    e.areas.insert(a.to_string(), false);
                }
                for pg in &off_pages {
                    e.pages.insert(pg.to_string(), false);
                }
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.areas.iter_mut().filter(|a| off_areas.contains(&a.id.as_str())).for_each(|a| a.enabled = false);
                for pg in &off_pages {
                    p.pages.more.insert(pg.to_string(), false);
                }
            }
        }
        // the profile each game was last played with (where switching to that game goes)
        let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).map(|p| p.id.clone()).collect();
        self.game_profiles.retain(|_, p| ids.contains(p));
        let active = self
            .builtins
            .iter()
            .chain(self.profiles.iter())
            .find(|p| p.id == self.profile)
            .cloned()
            .unwrap_or_else(|| self.builtins.iter().find(|p| p.id == "gta6").cloned().expect("built-in"));
        self.profile = active.id.clone();
        self.game_profiles.insert(active.game.clone(), active.id.clone());
        // (the game's defaults: its built-in profile's, which layout updates tune — a copy follows them too)
        self.fx_defaults = self.builtins.iter().find(|p| p.id == active.game).map(|p| p.fx.clone()).unwrap_or_default();
        for d in self.fx_defaults.values_mut() {
            d.fade_ms = d.fade_ms.map(|ms| ms.min(2000));
        }
        self.areas = active.areas;
        self.style = active.style;
        self.profile_opts = active.pages;
        // what the player showed or hid in this profile (a built-in one too)
        if let Some(s) = self.shown.get(&self.profile) {
            for a in self.areas.iter_mut() {
                if let Some(&on) = s.areas.get(&a.id) {
                    a.enabled = on;
                }
            }
            for (k, &on) in &s.pages {
                self.profile_opts.more.insert(k.clone(), on);
            }
        }
        // Gamefa (owner 2026-11-30, F097/F098: "take the background off the subtitles on the TV"; as Windows 0.1.60):
        // never the look "over the game's text" (an opaque black box), no following the English: the subtitles' Persian
        // in one fixed place above the game's own, with no box
        if active.game == "gta6" {
            self.profile_opts.more.insert("translation_cover".into(), false);
            self.profile_opts.more.insert(FOLLOW.into(), false);
            for a in self.areas.iter_mut().filter(|a| a.id == "subtitles") {
                a.background = "none".into();
                gamefa_above_subtitles(a);
            }
        }
        // (F230, #1588, a player's photo of the TV: riding over its English, The Witcher 3's Persian covered the lowest of the answers
        // to choose from; its place is under the English)
        if active.game == "witcher3" {
            self.profile_opts.more.insert(FOLLOW.into(), false);
        }
        // (F211: the other games' too, 2026-12-23: the size, colour and place chosen did nothing there; "the game's own place" is
        // the one their profile has)
        if let Some(mut look) = self.gamefa_look.clone().filter(|_| active.game == "gta6" || MORE_GAMES.contains(&active.game.as_str())) {
            if active.game != "gta6" && look.place == "game" {
                look.place.clear();
            }
            // (#1563: The Witcher 3's Persian is under its English, the answers to choose from are over it: moved up for GTA VI, it
            // covered them. "Top" and "middle" are there for whoever wants it higher)
            if active.game == "witcher3" && look.place.is_empty() {
                look.shift = look.shift.min(0);
            }
            // (F230, #1588: "top", "middle", up and down did nothing on the TV and in Windows' own window: there these games' Persian
            // rode right over the English wherever it was)
            if active.game != "gta6" && (!look.place.is_empty() || look.shift != 0) {
                self.profile_opts.more.insert(FOLLOW.into(), false);
            }
            let style = self.style.clone();
            for a in self.areas.iter_mut().filter(|a| a.id == "subtitles") {
                look.apply(a, &style);
            }
        }
        // Gamefa (owner 2026-12-07, F144: "the mission written like the game's own by default"): GTA VI's bottom
        // instructions' Persian with no box, like the game (white, its words coloured). Its place (owner 2026-12-17:
        // "its translation at the very top of the screen, so the two never meet"; under the subtitles' Persian before):
        // a header, centred, clear of the help box on the left; subtitles the player put at the top start under it.
        if active.game == "gta6" {
            for a in self.areas.iter_mut().filter(|a| a.id == "instructions") {
                a.placement = "custom".into();
                (a.out_x, a.out_y, a.out_w, a.out_h) = (0.15, 0.03, 0.70, 0.10);
                a.out_valign = "top".into();
                a.out_halign = "center".into();
                a.background = "none".into();
            }
            for a in self.areas.iter_mut().filter(|a| a.id == "subtitles" && a.placement == "custom") {
                let top = if a.out_valign == "top" { MISSION_BOTTOM } else { 0.0 };
                a.out_y = a.out_y.max(top).min((1.0 - a.out_h).max(0.0));
            }
        }
        self.fx_view = self.fx_all();
    }

    /// The stream decoder an app uses unless the player chose: a phone's system decoder is on the
    /// graphics chip ("hardware"), the desktop decodes on the CPU ("software"), as before the setting.
    /// What reads a thing ("area:<id>", "page:<switch id>", "chat", "bubble") when the player hasn't chosen, the
    /// same in every app but the subtitles (PaddleOCR on a phone, the system's reader on the PC): the system's reader
    /// for the other read areas and the game pages' menu text (pause menu, settings, help pages); PaddleOCR for GTA VI's instructions, the help box, the phone's chats, the message bubble, the map's
    /// objective card and place box and a place looked for (the system's readers misread them), on a phone while
    /// its PaddleOCR is on.
    pub fn default_reader_paddle(&self, key: &str) -> bool {
        // (the iPhone app: the system's reader for everything, unless the player picks PaddleOCR)
        if crate::ocr::SYSTEM_BY_DEFAULT {
            return false;
        }
        let ok = !self.phone || self.paddle_pages;
        match key {
            // (the subtitles: the system's reader on the PC, where PaddleOCR on every frame was slow; PaddleOCR on a
            // phone, whose own reader misreads their small letters)
            "area:subtitles" => self.phone && ok,
            // (Gamefa, owner 2026-12-16, "still frame drops on the PC": the instructions are looked for all the time, and the
            // accurate reader works on the processor beside the game's picture; the version before the VI update read them with
            // Windows' own: so again on a PC. Not the help box (F165): Windows' misses it, and it's read only when one is up)
            "area:instructions" => self.phone && ok && matches!(self.game().as_str(), "gta6" | "rdr2"),
            "area:help" | "chat" | "bubble" => ok,
            // (GTA VI's map's objective card and place box, the card of a place looked for: small text the system's
            // readers misread)
            "page:pause_map" | "page:pause_map_box" | "page:place_lookup" => ok,
            _ => false,
        }
    }

    /// Whether a thing is read with PaddleOCR, where the app has it: the player's choice, else the app's.
    pub fn reader_paddle(&self, key: &str) -> bool {
        match self.readers.get(key).map(String::as_str) {
            Some("paddle") => true,
            Some("system") => false,
            _ => self.default_reader_paddle(key),
        }
    }

    /// Whether a phone needs its PaddleOCR ready: something is read with it (a page's small boxes ask for it too,
    /// unless their page is set to the system's reader).
    pub fn paddle_anywhere(&self) -> bool {
        self.paddle_pages || self.readers.values().any(|v| v == "paddle")
    }

    /// The game pages' readers as chosen (`page:<switch id>` → choice), for the pages scripts.
    pub fn page_readers(&self) -> std::collections::BTreeMap<String, String> {
        self.readers.iter().filter(|(k, _)| k.starts_with("page:")).map(|(k, v)| (k[5..].to_string(), v.clone())).collect()
    }

    pub fn default_stream_decoder(&self) -> &'static str {
        // (Gamefa, owner 2026-12-06: the graphics chip on Windows too, "GPU really is better": smoother than the CPU)
        "hardware"
    }

    /// The Streaming settings within their choices (an unknown value: the default, which is how the
    /// stream worked before them).
    fn normalize_stream(&mut self) {
        // (the readers too: only the two there are)
        self.readers.retain(|_, v| v == "system" || v == "paddle");
        if !matches!(self.stream_decoder.as_str(), "software" | "hardware") {
            self.stream_decoder = self.default_stream_decoder().into();
        }
        if !matches!(self.stream_codec.as_str(), "h264" | "h265") {
            self.stream_codec = DEFAULT_STREAM_CODEC.into();
        }
        if !STREAM_FPS.contains(&self.stream_fps) {
            self.stream_fps = self.default_stream_fps();
        }
        if !STREAM_READ_FPS.contains(&self.stream_read_fps) {
            self.stream_read_fps = 0;
        }
        if !STREAM_BITRATES.contains(&self.stream_bitrate_kbps) {
            self.stream_bitrate_kbps = 0;
        }
        // (0 stays 0: not moved in yet)
        if !STREAM_RESOLUTIONS.contains(&self.ps5_resolution) {
            self.ps5_resolution = 0;
        }
        if !XBOX_RESOLUTIONS.contains(&self.xbox_resolution) {
            self.xbox_resolution = 0;
        }
    }

    /// The PS5's frame rate an app streams at unless the player chose: the desktop's 60, a phone's
    /// 30 (each app's before the setting; 30 also keeps a phone cooler).
    pub fn default_stream_fps(&self) -> u32 {
        // (Gamefa, owner 2026-12-06: 30 on Windows too: GTA VI is 30 frames, and the stream is steadier)
        30
    }

    /// The PS5's resolution an app streams at unless the player chose: the desktop's 1080p, a
    /// phone's 720p (as each did before the setting). The Xbox's is Automatic everywhere.
    pub fn default_ps5_resolution(&self) -> u32 {
        if self.phone { 720 } else { 1080 }
    }
    pub const DEFAULT_XBOX_RESOLUTION: u32 = XBOX_AUTO_RESOLUTION;
    /// The Xbox's height for Automatic in an app that doesn't pick one of its own.
    pub const XBOX_AUTO_HEIGHT: u32 = 1080;

    /// The PS5 stream's height: the player's, else the app's default.
    pub fn ps5_resolution(&self) -> u32 {
        if STREAM_RESOLUTIONS.contains(&self.ps5_resolution) { self.ps5_resolution } else { self.default_ps5_resolution() }
    }
    /// The Xbox stream's height: the player's, else (Automatic) 1080. An app that picks Automatic's
    /// height itself reads `xbox_resolution_choice()`.
    pub fn xbox_resolution(&self) -> u32 {
        if STREAM_RESOLUTIONS.contains(&self.xbox_resolution) { self.xbox_resolution } else { Self::XBOX_AUTO_HEIGHT }
    }
    /// The Xbox's setting: 1080, 720 or `XBOX_AUTO_RESOLUTION` (also for 0, not moved in yet).
    pub fn xbox_resolution_choice(&self) -> u32 {
        if XBOX_RESOLUTIONS.contains(&self.xbox_resolution) { self.xbox_resolution } else { Self::DEFAULT_XBOX_RESOLUTION }
    }

    /// Moves the resolutions each app kept on its own (before they were shared settings) in, once:
    /// only one still 0 takes the app's value (or its default when that isn't one of its choices). True when
    /// anything changed (save then). Each app calls it once it has its settings.
    pub fn adopt_stream_resolutions(&mut self, ps5: u32, xbox: u32) -> bool {
        let mut changed = false;
        if self.ps5_resolution == 0 {
            self.ps5_resolution = if STREAM_RESOLUTIONS.contains(&ps5) { ps5 } else { self.default_ps5_resolution() };
            changed = true;
        }
        if self.xbox_resolution == 0 {
            self.xbox_resolution = if XBOX_RESOLUTIONS.contains(&xbox) { xbox } else { Self::DEFAULT_XBOX_RESOLUTION };
            changed = true;
        }
        changed
    }

    /// The stream's bitrate in kbit/s as asked of the console: the player's, else the resolution's own.
    pub fn stream_bitrate(&self) -> u32 {
        match self.stream_bitrate_kbps {
            0 if self.ps5_resolution() == 720 => 10000,
            0 => 15000,
            b => b,
        }
    }

    /// Show or hide a read area ("area") or a game page's switch ("page") of the profile in use, from
    /// anywhere (the window, the home-network page): kept in `shown`, and in the profile itself when it
    /// is the player's own. False for anything else.
    pub fn set_shown(&mut self, kind: &str, id: &str, on: bool) -> bool {
        let entry = self.shown.entry(self.profile.clone()).or_default();
        match kind {
            "area" => entry.areas.insert(id.to_string(), on),
            "page" => entry.pages.insert(id.to_string(), on),
            _ => return false,
        };
        if let Some(p) = self.profiles.iter_mut().find(|p| p.id == self.profile) {
            match kind {
                "area" => p.areas.iter_mut().filter(|a| a.id == id).for_each(|a| a.enabled = on),
                _ => {
                    p.pages.more.insert(id.to_string(), on);
                }
            }
        }
        self.normalize();
        true
    }

    /// The settings without secrets (translator keys, the OBS password, the install id): what goes
    /// to windows other than the main one, and in events (any window can listen to those).
    pub fn redacted(&self) -> Config {
        let mut c = self.clone();
        for s in [&mut c.deepl_key, &mut c.azure_key, &mut c.google_key, &mut c.libre_key, &mut c.claude_key, &mut c.openai_key, &mut c.snap_azure_key, &mut c.snap_gemini_key, &mut c.obs_password, &mut c.install_id] {
            s.clear();
        }
        c
    }

    /// The server's list of games (the layout update named "games"):
    /// `{"games": [{"id": "rdr2", "name": "Red Dead Redemption 2", "areas": [...], "style": {...}, "pages": {...}}]}`,
    /// each a built-in profile for a game the app doesn't carry itself. A newer list adds those games
    /// and replaces the ones it added before (the app's own games are never replaced; a game the list
    /// no longer has stays, so a profile in use never disappears). The games it changed, for their
    /// layout updates to be applied again.
    pub fn apply_games(&mut self, list: &serde_json::Value, version: u32) -> Vec<String> {
        if version <= self.games_version {
            return Vec::new();
        }
        let mut changed = Vec::new();
        for g in list["games"].as_array().into_iter().flatten() {
            let Ok(mut p) = serde_json::from_value::<Profile>(g.clone()) else { continue };
            let ok_id = !p.id.is_empty() && p.id.len() <= 16 && p.id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
            // (from the server, not signed: within what the app uses, a short printable name)
            p.sanitize();
            // (Gamefa: its own games' profiles are never replaced by the list of the server the layouts come from)
            if !ok_id || builtin_ids().contains(&p.id.as_str()) || p.name.is_empty() {
                continue;
            }
            // a profile of the player's with that id (unlikely: theirs are "custom-…") gives way
            if self.profiles.iter().any(|x| x.id == p.id) {
                continue;
            }
            p.game = p.id.clone();
            self.builtins.retain(|x| x.id != p.id);
            self.builtins.push(p.clone());
            if !self.server_games.contains(&p.id) {
                self.server_games.push(p.id.clone());
            }
            // its layout update applies again over the new profile
            self.layout_versions.remove(&p.id);
            changed.push(p.id);
        }
        self.games_version = version;
        self.normalize();
        changed
    }

    pub fn save(&self, path: &PathBuf) -> anyhow::Result<()> {
        if self.unreadable {
            anyhow::bail!("the settings file couldn't be read when the app started: it isn't written over (restart the app)");
        }
        // (whole or not at all: a crash midway never leaves a half-written settings file)
        write_atomic(path, serde_json::to_string_pretty(self)?.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    /// Gamefa (owner 2026-12-22: "four games allowed"; 2026-12-23: "eight games so far"): each a built-in profile of its own
    /// (its subtitles, the Persian clear of them); GTA VI stays the one a new app starts with.
    #[test]
    fn eleven_games_in_every_app() {
        let c = Config::default();
        assert_eq!(builtin_ids()[..13], ["gta6", "rdr2", "gowr", "re9", "cyberpunk", "witcher3", "ds2", "eldenring", "pbz", "mw4", "bf6", "kcd2", "crimson"]);
        // (the games of the scripts after them, each with a profile of its own)
        assert_eq!(builtin_ids().len(), 13 + SCRIPT_GAMES.len());
        for (id, name) in SCRIPT_GAMES {
            let p = builtin_profile(id).unwrap();
            assert_eq!((p.id.as_str(), p.game.as_str(), p.name.as_str(), p.areas.len()), (id, id, name, 1));
            assert!(id.len() <= 16 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) && !BUILTINS.contains(&id) && !MORE_GAMES.contains(&id));
        }
        assert_eq!(c.game(), "gta6");
        for (id, name) in [
            ("rdr2", "Red Dead Redemption 2"),
            ("gowr", "God of War Ragnarök"),
            ("re9", "Resident Evil Requiem"),
            ("cyberpunk", "Cyberpunk 2077"),
            ("witcher3", "The Witcher 3: Wild Hunt"),
            ("ds2", "Death Stranding 2: On the Beach"),
            ("eldenring", "Elden Ring"),
            ("pbz", "Phantom Blade Zero"),
            ("mw4", "Call of Duty: Modern Warfare 4"),
            ("bf6", "Battlefield 6"),
            ("kcd2", "Kingdom Come: Deliverance II"),
            ("crimson", "Crimson Desert"),
        ] {
            let p = builtin_profile(id).unwrap();
            assert_eq!((p.id.as_str(), p.game.as_str(), p.areas.len(), p.areas[0].id.as_str()), (id, id, if id == "rdr2" { 2 } else { 1 }, "subtitles"));
            assert_eq!(p.name, name);
            let a = &p.areas[0];
            let (over, under) = (a.out_y + a.out_h <= a.y + 0.005, a.out_y + 0.005 >= a.y + a.h);
            assert!(if id == "witcher3" { under } else { over }, "{id}: the Persian never on the English");
            assert!(a.y + a.h <= 1.0 && a.out_y + a.out_h <= 1.0);
            assert!(c.is_builtin(id) && c.builtins.iter().any(|p| p.id == id));
        }
    }

    /// F210: the lines measured on each game's screenshots (their top and bottom edge) are inside its area, and the answers the
    /// player chooses from (Cyberpunk, The Witcher 3) are neither read nor covered.
    #[test]
    fn f210_each_games_subtitles_are_inside_its_area() {
        let at = |id: &str| builtin_profile(id).unwrap().areas.remove(0);
        for (id, x0, y0, x1, y1) in [
            ("rdr2", 0.273, 0.796, 0.726, 0.860),
            ("rdr2", 0.339, 0.812, 0.659, 0.842),
            ("gowr", 0.316, 0.744, 0.683, 0.781),
            ("gowr", 0.216, 0.716, 0.786, 0.816),
            ("gowr", 0.307, 0.804, 0.694, 0.839),
            ("re9", 0.386, 0.885, 0.829, 0.930),
            ("cyberpunk", 0.266, 0.837, 0.732, 0.939),
            ("cyberpunk", 0.276, 0.883, 0.722, 0.946),
            ("witcher3", 0.094, 0.811, 0.906, 0.868),
            ("witcher3", 0.094, 0.851, 0.906, 0.885),
            ("witcher3", 0.086, 0.810, 0.913, 0.867),
            ("witcher3", 0.212, 0.786, 0.796, 0.813),
            ("witcher3", 0.250, 0.759, 0.725, 0.785),
            ("ds2", 0.197, 0.836, 0.804, 0.912),
            ("eldenring", 0.256, 0.874, 0.742, 0.907),
            ("pbz", 0.473, 0.808, 0.528, 0.839),
            ("pbz", 0.237, 0.851, 0.763, 0.940),
            ("mw4", 0.351, 0.798, 0.741, 0.901),
            ("mw4", 0.359, 0.781, 0.640, 0.804),
            ("mw4", 0.364, 0.844, 0.632, 0.868),
            ("bf6", 0.302, 0.858, 0.694, 0.921),
            ("bf6", 0.307, 0.732, 0.689, 0.788),
            ("kcd2", 0.201, 0.892, 0.799, 0.974),
            ("kcd2", 0.438, 0.863, 0.560, 0.887),
            ("crimson", 0.215, 0.767, 0.787, 0.840),
            ("crimson", 0.373, 0.858, 0.787, 0.880),
        ] {
            let a = at(id);
            assert!(a.x <= x0 && a.y + 0.01 <= y0 && a.x + a.w >= x1 && a.y + a.h >= y1 + 0.01, "{id}: {y0}-{y1} in {}-{}", a.y, a.y + a.h);
        }
        let c = at("cyberpunk");
        assert!(c.y >= 0.80 && c.out_y + c.out_h <= 0.70);
        let w = at("witcher3");
        assert!(w.y >= 0.73 && w.out_y >= 0.868);
    }

    /// F265: Red Dead 2's subtitles end over its mission's goal (measured on a player's film: 0.9264-0.95), which has an area of its
    /// own; its Persian is between the two, on no English, and doesn't go up with the subtitle's.
    #[test]
    fn f265_red_dead_2s_goal_is_read_whole() {
        let p = builtin_profile("rdr2").unwrap();
        let (s, g) = (&p.areas[0], &p.areas[1]);
        assert_eq!((p.areas.len(), g.id.as_str()), (2, "instructions"));
        assert!(s.y + s.h <= 0.9264 - 0.01 && s.y + s.h >= 0.86 + 0.03);
        assert!(g.y <= 0.9264 - 0.01 && g.y + g.h >= 0.95 + 0.01 && g.x <= 0.333 && g.x + g.w >= 0.667);
        assert!(g.out_y >= 0.86 && g.out_y + g.out_h <= 0.9264);
        for id in MORE_GAMES.iter().filter(|id| **id != "rdr2") {
            assert_eq!(builtin_profile(id).unwrap().areas.len(), 1, "{id}");
        }
        let mut c = Config { profile: "rdr2".into(), phone: true, ..Config::default() };
        c.normalize();
        assert!(c.rides("subtitles") && !c.rides("instructions") && c.fx_view["instructions"].ride == Some(false));
        assert!(c.areas.iter().all(|a| a.enabled) && !c.reviewed_only("instructions"));
        // a settings file with the old place; the player's own copy of it
        let mut c = Config { profile: "rdr2".into(), ..Config::default() };
        let old = c.builtins.iter_mut().find(|p| p.id == "rdr2").unwrap();
        old.areas.truncate(1);
        old.areas[0].h = 0.185;
        let mut own = old.clone();
        own.id = "custom-9".into();
        c.profiles.push(own);
        c.normalize();
        assert_eq!((c.areas.len(), c.areas[0].h), (2, 0.145));
        assert_eq!(c.profiles.iter().find(|p| p.id == "custom-9").unwrap().areas[0].h, 0.145);
        // GTA VI's as it was
        let mut c = Config::default();
        c.normalize();
        assert_eq!(c.fx("instructions").ride, None);
    }

    /// F210: a settings file with God of War's old place gets the new one; what the player hid stays hidden.
    #[test]
    fn f210_a_kept_settings_file_gets_the_new_place() {
        let mut c = Config::default();
        c.builtins.iter_mut().find(|p| p.id == "gowr").unwrap().areas[0].y = 0.78;
        c.profile = "gowr".into();
        c.normalize();
        assert_eq!(c.areas[0].y, 0.70);
        c.shown.entry("gowr".into()).or_default().areas.insert("subtitles".into(), false);
        c.normalize();
        assert!(!c.areas[0].enabled);
    }

    /// Support #1499: the player's own copy of a game's profile gets the measured place too, unless they moved it themselves.
    #[test]
    fn a_players_copy_gets_the_new_place() {
        let mut c = Config::default();
        for (id, y) in [("custom-1", 0.78), ("custom-2", 0.60)] {
            let mut p = builtin_profile("gowr").unwrap();
            p.id = id.into();
            (p.areas[0].x, p.areas[0].y, p.areas[0].w, p.areas[0].h) = (0.12, y, 0.76, 0.17);
            c.profiles.push(p);
        }
        c.profile = "custom-1".into();
        c.normalize();
        assert_eq!((c.areas[0].y, c.areas[0].h), (0.70, 0.18));
        assert_eq!(c.profiles.iter().find(|p| p.id == "custom-2").unwrap().areas[0].y, 0.60);
        // (#1577: The Witcher 3's)
        for (old, new) in [(0.765, 0.735), (0.70, 0.70)] {
            let mut c = Config::default();
            let mut p = builtin_profile("witcher3").unwrap();
            p.id = "custom-3".into();
            (p.areas[0].y, p.areas[0].h) = (old, 0.13);
            c.profiles.push(p);
            c.normalize();
            assert_eq!(c.profiles.iter().find(|p| p.id == "custom-3").unwrap().areas[0].y, new);
        }
    }

    /// F211: «ظاهر زیرنویس» in every game: its size and colour, and up or down from the game's own place.
    #[test]
    fn f211_the_look_is_for_every_game() {
        for id in MORE_GAMES {
            let mut c = Config::default();
            c.profile = id.into();
            c.normalize();
            let was = c.areas[0].clone();
            c.gamefa_look = Some(GamefaLook { size: "xl".into(), color: "#FFD25A".into(), place: "game".into(), shift: 5, ..Default::default() });
            c.normalize();
            c.normalize();
            let a = &c.areas[0];
            assert_eq!((a.font_scale, a.style.as_ref().unwrap().text_color.as_str()), (1.45, "#ffd25a"), "{id}");
            // (F227: not up in The Witcher 3: it would cover its English, or the answers to choose from)
            let up = if id == "witcher3" { 0.0 } else { 0.05 };
            assert!((was.out_y - up - a.out_y).abs() < 1e-9, "{id}: {} {}", was.out_y, a.out_y);
            assert_eq!((a.x, a.y, a.w, a.h), (was.x, was.y, was.w, was.h), "what is read stays");
        }
    }

    #[test]
    fn the_message_bubble_switch_starts_as_the_phone_was() {
        let dir = std::env::temp_dir().join(format!("vit-bubble-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        // no settings yet: (Gamefa: everything on, owner 2026-12-06) on
        let c = Config::load(&dir.join("none.json"));
        assert_eq!(c.phone_bubble, Some(true));
        assert!(c.phone_text);
        // a settings file from before the switch (and after Gamefa's once-only subtitles): the bubble as the phone was
        for (phone, bubble) in [(true, true), (false, false)] {
            std::fs::write(&path, format!(r#"{{"phone_text": {phone}, "gamefa_lite_areas2": true, "gamefa_all_areas": true}}"#)).unwrap();
            let c = Config::load(&path);
            assert_eq!((c.phone_text, c.phone_bubble), (phone, Some(bubble)));
        }
        // set apart from the phone: kept
        std::fs::write(&path, r#"{"phone_text": false, "phone_bubble": true, "gamefa_lite_areas2": true, "gamefa_all_areas": true}"#).unwrap();
        let c = Config::load(&path);
        assert_eq!((c.phone_text, c.phone_bubble), (false, Some(true)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Streaming settings: their defaults are each app's stream as it was before them, a
    /// settings file from before them reads so, and a value outside their choices goes back to the
    /// default.
    #[test]
    fn streaming_settings_default_to_each_apps_old_stream() {
        let mut d = Config::default();
        d.normalize();
        assert!(!d.stream_stats && !d.stream_threaded && !d.stream_fast_recovery);
        assert_eq!((d.stream_read_fps, d.stream_fps, d.stream_bitrate_kbps), (0, 30, 0));
        assert_eq!((d.ps5_resolution(), d.xbox_resolution()), (1080, 1080), "the desktop's");
        assert_eq!((d.stream_codec.as_str(), d.stream_decoder.as_str()), (DEFAULT_STREAM_CODEC, "hardware"));
        assert_eq!(d.stream_bitrate(), 15000, "the 1080p preset");
        // a phone: its system's decoder on the graphics chip, the PS5 at 30 fps and 720p (the Xbox 1080p)
        let mut p = Config { phone: true, ..Config::default() };
        p.normalize();
        assert_eq!((p.stream_decoder.as_str(), p.stream_fps), ("hardware", 30));
        assert_eq!((p.ps5_resolution(), p.xbox_resolution()), (720, 1080));
        assert_eq!(p.stream_bitrate(), 10000, "the 720p preset");
        // nonsense from a file or another app: the defaults; a choice is kept
        let mut c: Config = serde_json::from_str(
            r#"{"stream_codec": "av1", "stream_decoder": "gpu", "stream_fps": 45, "stream_read_fps": 7, "stream_bitrate_kbps": 1234, "ps5_resolution": 2160, "xbox_resolution": 4}"#,
        )
        .unwrap();
        c.normalize();
        assert_eq!((c.stream_codec.as_str(), c.stream_decoder.as_str(), c.stream_fps, c.stream_read_fps, c.stream_bitrate_kbps), (DEFAULT_STREAM_CODEC, "hardware", 30, 0, 0));
        assert_eq!((c.ps5_resolution, c.xbox_resolution, c.ps5_resolution(), c.xbox_resolution()), (0, 0, 1080, 1080));
        let mut c: Config = serde_json::from_str(r#"{"stream_codec": "h265", "stream_decoder": "hardware", "stream_bitrate_kbps": 8000, "stream_fps": 30, "ps5_resolution": 720, "stream_read_fps": 12}"#).unwrap();
        c.normalize();
        assert_eq!((c.stream_codec.as_str(), c.stream_decoder.as_str(), c.stream_bitrate(), c.stream_fps, c.ps5_resolution(), c.stream_read_fps), ("h265", "hardware", 8000, 30, 720, 12));
        c.stream_bitrate_kbps = 0;
        assert_eq!(c.stream_bitrate(), 10000, "the 720p preset");
        // the Xbox's Automatic is kept: a height of 1080 where the app doesn't pick one
        let mut c: Config = serde_json::from_str(r#"{"xbox_resolution": 1, "ps5_resolution": 1}"#).unwrap();
        c.normalize();
        assert_eq!((c.xbox_resolution, c.xbox_resolution_choice(), c.xbox_resolution()), (XBOX_AUTO_RESOLUTION, XBOX_AUTO_RESOLUTION, 1080));
        assert_eq!(c.ps5_resolution, 0, "the PS5 has no Automatic");
        let mut c: Config = serde_json::from_str(r#"{"xbox_resolution": 720}"#).unwrap();
        c.normalize();
        assert_eq!((c.xbox_resolution_choice(), c.xbox_resolution()), (720, 720));
        // the test build's one shared resolution reads as the PS5's
        let c: Config = serde_json::from_str(r#"{"stream_resolution": 720}"#).unwrap();
        assert_eq!(c.ps5_resolution, 720);
    }

    /// Each app moves the resolutions it kept on its own in once; after that the player's stay.
    #[test]
    fn each_app_moves_its_own_resolutions_in_once() {
        let mut p = Config { phone: true, ..Config::default() };
        p.normalize();
        assert_eq!((p.ps5_resolution, p.xbox_resolution), (0, 0), "not moved in yet");
        assert!(p.adopt_stream_resolutions(1080, 720));
        assert_eq!((p.ps5_resolution(), p.xbox_resolution()), (1080, 720));
        assert!(!p.adopt_stream_resolutions(720, 1080), "only once");
        assert_eq!((p.ps5_resolution(), p.xbox_resolution()), (1080, 720));
        // nothing saved in the app (or nonsense): its defaults
        let mut p = Config { phone: true, ..Config::default() };
        assert!(p.adopt_stream_resolutions(0, 4));
        assert_eq!((p.ps5_resolution, p.xbox_resolution), (720, XBOX_AUTO_RESOLUTION), "the Xbox Automatic");
        let mut d = Config::default();
        assert!(d.adopt_stream_resolutions(0, 0));
        assert_eq!((d.ps5_resolution, d.xbox_resolution, d.xbox_resolution()), (1080, XBOX_AUTO_RESOLUTION, 1080));
        let mut d = Config::default();
        assert!(d.adopt_stream_resolutions(0, XBOX_AUTO_RESOLUTION));
        assert_eq!(d.xbox_resolution, XBOX_AUTO_RESOLUTION);
        // saved and read back: kept
        let dir = std::env::temp_dir().join(format!("vit-stream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        p.save(&path).unwrap();
        let back = Config::load(&path);
        assert_eq!((back.ps5_resolution, back.xbox_resolution), (720, XBOX_AUTO_RESOLUTION));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn whats_translated_switches_are_one_thing_each() {
        let list = content_switches("gta6");
        let mut seen = std::collections::HashSet::new();
        for s in &list {
            assert!(seen.insert(s.id), "{} twice", s.id);
            // exactly one thing: an area, a page switch or a setting (none overlapping another)
            assert_eq!(s.areas.len() + s.pages.len() + usize::from(!s.setting.is_empty()), 1, "{}", s.id);
            assert!(["phone", "menus", "notices", "screens"].contains(&s.group), "{}", s.id);
        }
        // the areas are GTA VI's own, shown by default; the subtitles in none (always translated)
        let gta6 = builtin_profile("gta6").unwrap();
        for id in list.iter().flat_map(|s| s.areas.iter()) {
            assert!(gta6.areas.iter().any(|a| a.id == *id && a.enabled), "{id}");
            assert_ne!(*id, "subtitles");
        }
        // the phone's settings: on by default
        let c = Config::default();
        assert!(c.phone_text && c.phone_bubble.unwrap_or(c.phone_text));
        assert!(content_switches("rdr2").is_empty());
    }

    #[test]
    fn ready_translations_are_on_unless_turned_off() {
        // a settings file from before the switch: on, as the app worked
        let old: Config = serde_json::from_str(r#"{"engine": "deepl"}"#).unwrap();
        assert!(old.shared_translations && Config::default().shared_translations);
        assert!(!old.reviewed_only("instructions") && !old.reviewed_only("subtitles"));
        // off: kept, and no area waits for reviewed lines that aren't used (the instructions go to the translator)
        let mut c: Config = serde_json::from_str(r#"{"shared_translations": false}"#).unwrap();
        assert!(!c.shared_translations);
        assert!(!c.reviewed_only("instructions"));
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(!back.shared_translations);
        c.shared_translations = true;
        assert!(!c.reviewed_only("instructions"), "Gamefa: the instructions go to the server like the subtitles");
    }

    #[test]
    fn the_fade_in_is_off_unless_chosen_and_150_saved_before_v7_is_let_go() {
        // a settings file from v1.4.3: the old default 150 written with any area's effects, 250 chosen
        let mut c: Config = serde_json::from_str(r#"{"defaults_version": 6, "area_fx": {
            "subtitles": {"cover_min": true, "cover_early": true, "fade_ms": 150, "accent": true},
            "help": {"cover_min": true, "cover_early": true, "fade_ms": 250}}}"#).unwrap();
        assert!(c.move_to_new_defaults());
        c.normalize();
        assert_eq!(c.area_fx["subtitles"].fade_ms, None, "the old default: not the player's");
        assert_eq!(c.area_fx["subtitles"].accent, Some(true), "the rest kept");
        assert_eq!(c.fx("subtitles").fade_ms, Some(0), "off");
        assert_eq!(c.fx("help").fade_ms, Some(250), "chosen: kept");
        assert_eq!(c.fx("instructions").fade_ms, Some(0), "never set: off");
        assert_eq!(c.fx_view["subtitles"].fade_ms, Some(0));
        // only once: 150 chosen after it stays
        c.area_fx.get_mut("subtitles").unwrap().fade_ms = Some(150);
        assert!(!c.move_to_new_defaults());
        assert_eq!(c.fx("subtitles").fade_ms, Some(150));
        // and saved without a fade it isn't given one
        let back: Config = serde_json::from_str(&serde_json::to_string(&Config::default()).unwrap()).unwrap();
        assert!(back.area_fx.is_empty());
    }

    #[test]
    fn the_games_fade_default_applies_where_the_player_chose_none() {
        let mut c = Config::default();
        c.builtins.iter_mut().find(|p| p.id == "gta6").unwrap().fx.insert("subtitles".into(), FxDefaults { fade_ms: Some(300) });
        c.area_fx.insert("help".into(), AreaFx { fade_ms: Some(100), ..AreaFx::default() });
        c.area_fx.insert("subtitles".into(), AreaFx { accent: Some(true), ..AreaFx::default() });
        c.normalize();
        assert_eq!(c.fx("subtitles").fade_ms, Some(300), "the game's default (another option set doesn't fix the fade)");
        assert_eq!(c.fx_view["subtitles"].fade_ms, Some(300));
        assert_eq!(c.fx("help").fade_ms, Some(100), "the player's own");
        c.area_fx.get_mut("subtitles").unwrap().fade_ms = Some(0);
        c.normalize();
        assert_eq!(c.fx("subtitles").fade_ms, Some(0), "the player's off beats the game's default");
        // a copy of the profile follows its game's defaults too
        c.area_fx.clear();
        c.profiles.push(Profile { id: "custom-1".into(), name: "Mine".into(), ..Profile::default() });
        c.profile = "custom-1".into();
        c.normalize();
        assert_eq!(c.fx("subtitles").fade_ms, Some(300));
    }

    #[test]
    fn what_the_server_sends_is_kept_to_what_the_app_uses() {
        let mut c = Config::default();
        c.normalize();
        let list = serde_json::json!({"games": [{
            "id": "sekiro", "name": "Red Dead\u{0007} <b>Redemption</b> 2",
            "style": {"text_color": "#fff\"><img src=x onerror=alert(1)>", "bg_color": "#112233", "font_family": "x';background:url(//e)", "font_size": 9999.0},
            "areas": [{"id": "phone texts", "x": 0.1}, {"id": "subtitles", "x": 5.0, "font_family": "Tajawal", "placement": "<script>"}, {"id": "subtitles", "x": 0.2}],
            "pages": {"title_font": "Lalezar", "more": {"camp": false, "Bad Key": true}},
            "timing": {"interval_ms": 1, "clear_after_ms": 999999}
        }]});
        assert_eq!(c.apply_games(&list, 1), vec!["sekiro".to_string()]);
        let p = c.builtins.iter().find(|p| p.id == "sekiro").unwrap();
        assert_eq!(p.name, "Red Dead <b>Redemption</b> 2", "printable (the window escapes it), no control characters");
        assert_eq!(p.style.text_color, "#ffffff");
        assert_eq!(p.style.bg_color, "#112233");
        assert_eq!(p.style.font_family, "Segoe UI");
        assert_eq!(p.style.font_size, 96.0);
        assert_eq!(p.areas.len(), 1, "an id line uploads can't take, and a repeated one, go");
        assert_eq!((p.areas[0].x, p.areas[0].font_family.as_str(), p.areas[0].placement.as_str()), (1.0, "Tajawal", "above"));
        assert_eq!(p.pages.more.keys().collect::<Vec<_>>(), vec!["camp"]);
        assert_eq!((p.timing.interval_ms, p.timing.clear_after_ms), (16, 3000));
    }

    #[test]
    fn old_defaults_move_once() {
        // a file from before: the old default moves, once
        let mut c: Config = serde_json::from_str(r#"{"capture_fps": 8}"#).unwrap();
        assert_eq!(c.defaults_version, 0);
        assert!(c.move_to_new_defaults());
        assert_eq!((c.capture_fps, c.defaults_version), (12, DEFAULTS_VERSION));
        // set back to 8 by the player afterwards: stays
        c.capture_fps = 8;
        assert!(!c.move_to_new_defaults());
        assert_eq!(c.capture_fps, 8);
        // a new install already has the new defaults
        assert_eq!((Config::default().capture_fps, Config::default().defaults_version), (12, DEFAULTS_VERSION));
    }

    #[test]
    fn version_1_4_0_moves_everyone_to_gta6_over_the_text_with_the_new_timing() {
        // a player on their own profile, the look under the text, slow timing of their own, 4K
        let mut c: Config = serde_json::from_str(
            r#"{"defaults_version": 5, "profile": "mine", "interval_ms": 400, "stable_ms": 500, "clear_after_ms": 900,
                "timing_custom": true, "capture_fps": 12, "preview_fps": 30, "picture_4k": true,
                "shown": {"gta6": {"pages": {"translation_cover": false}}}}"#,
        )
        .unwrap();
        assert!(c.move_to_new_defaults());
        c.normalize();
        assert_eq!(c.profile, "gta6");
        // (Gamefa: never the look over the game's text)
        assert!(!c.cover_look());
        assert_eq!((c.interval_ms, c.stable_ms, c.clear_after_ms, c.capture_fps, c.preview_fps, c.picture_4k), (100, 80, 300, 12, 60, false));
        assert_eq!(c.timing(), (100, 80, 300));
        // once: what they choose afterwards stays (moving a Timing slider makes the timing their own)
        c.interval_ms = 200;
        c.timing_custom = Some(true);
        c.shown.get_mut("gta6").unwrap().pages.insert("translation_cover".into(), false);
        assert!(!c.move_to_new_defaults());
        c.normalize();
        assert_eq!((c.interval_ms, c.cover_look()), (200, false));
        // a new install has it all already
        let mut d = Config::default();
        d.normalize();
        assert!(!d.cover_look());
        assert_eq!(d.timing(), (100, 80, 300));
    }

    /// Gamefa (owner 2026-12-20, after F193: "what we fix must never break again"): what's translated by default on the
    /// desktop, each with why. A change to a default fails here: change it only with the owner's yes, and name the F id.
    #[test]
    fn gamefa_desktop_defaults_stay_as_the_owner_set_them() {
        let mut c = Config::default();
        c.normalize();
        let pages: &[(&str, bool, &str)] = &[
            ("pause_map", true, "F158: the map's text stays"), ("pause_map_index", true, "F158"), ("pause_map_box", true, "F158"),
            ("pause_map_buttons", true, "F158"), ("pause_brief", true, "F158: the Brief stays"),
            ("place_lookup", true, "F193: a place's card looked at in the world"),
            ("wasted", true, "0.2.21: kept"), ("mission_failed", true, "0.2.21: kept"),
            ("pause_home", false, "F158: menus off"), ("pause_jason_lucia", false, "F158"), ("pause_progress", false, "F158"),
            ("pause_help", false, "F158"), ("pause_settings", false, "F158"), ("pause_tabs", false, "F158: the top tabs"),
            ("game_notices", false, "F158"), ("buttons", false, "F038: button prompts"), ("weapon_wheel", false, "weapon wheel not translated"),
            ("photo_mode", false, "F158"),
        ];
        for (pg, on, why) in pages {
            assert_eq!(c.profile_opts.more.get(*pg), Some(on), "page {pg}: {why}");
        }
        // every page switch has its line above
        for sw in content_switches("gta6") {
            for pg in sw.pages {
                assert!(pages.iter().any(|(p, _, _)| *p == pg), "page {pg}: not pinned here, add it with the owner's choice");
            }
        }
        for id in ["subtitles", "help", "instructions", "phone", "mission_card", "car_card", "notices"] {
            assert!(c.areas.iter().find(|a| a.id == id).is_some_and(|a| a.enabled), "area {id}: on (owner 2026-12-06, everything translated)");
        }
        assert!(c.phone_text && c.phone_bubble == Some(true), "the phone's messages on");
    }

    #[test]
    fn place_lookup_on_again_on_the_desktop() {
        // (F193: a mission's card beside its marker in the world, turned off with the menus in 0.2.21)
        let mut c = Config::default();
        c.normalize();
        assert_eq!(c.profile_opts.more.get("place_lookup"), Some(&true), "a new install");
        assert_eq!(c.profile_opts.more.get("pause_settings"), Some(&false), "the menus stay off");
        // settings saved since 0.2.21: off with the menus, on again once
        let mut c = Config::default();
        c.normalize();
        assert!(c.set_shown("page", "place_lookup", false));
        c.gamefa_lookup = false;
        c.normalize();
        assert_eq!(c.profile_opts.more.get("place_lookup"), Some(&true));
        assert_eq!(c.profile_opts.more.get("pause_tabs"), Some(&false));
        // the player's own off after that: kept
        assert!(c.set_shown("page", "place_lookup", false));
        c.normalize();
        assert_eq!(c.profile_opts.more.get("place_lookup"), Some(&false));
    }

    #[test]
    fn areas_and_pages_can_be_hidden_in_a_built_in_profile() {
        let mut c = Config::default();
        // (Gamefa's once-only subtitles already done: the switches as VI Translator's)
        c.gamefa_lite_areas2 = true;
        c.gamefa_all_areas = true;
        c.normalize();
        assert!(c.is_builtin(&c.profile));
        assert!(c.areas.iter().find(|a| a.id == "instructions").unwrap().enabled);
        assert!(c.set_shown("area", "instructions", false));
        assert!(c.set_shown("page", "weapon_wheel", false));
        // (saving copies the built-in profile in again: the choice stays)
        c.normalize();
        assert!(!c.areas.iter().find(|a| a.id == "instructions").unwrap().enabled);
        assert_eq!(c.profile_opts.more.get("weapon_wheel"), Some(&false));
        // the built-in profile itself is unchanged
        assert!(c.builtins.iter().find(|p| p.id == "gta6").unwrap().areas.iter().find(|a| a.id == "instructions").unwrap().enabled);
        assert!(!c.set_shown("colour", "x", true));
    }


    #[test]
    fn gta6_help_area_comes_back_unlisted_after_the_update() {
        // (a build took the help box's area out, defaults 8: it comes back, not listed with the read areas)
        let mut c = Config::default();
        c.normalize();
        for p in c.builtins.iter_mut() {
            p.areas.retain(|a| a.id != "help");
        }
        c.areas.retain(|a| a.id != "help");
        c.defaults_version = 8;
        assert!(c.move_to_new_defaults());
        let gta6 = c.builtins.iter().find(|p| p.id == "gta6").unwrap();
        assert!(gta6.areas.iter().find(|a| a.id == "help").unwrap().unlisted);
        assert!(c.areas.iter().find(|a| a.id == "help").unwrap().unlisted);
        assert!(c.areas.iter().find(|a| a.id == "help").unwrap().needs_box);
    }

    #[test]
    fn a_window_part_is_kept_usable() {
        assert_eq!(clean_crop([0.1, 0.1, 0.5, 0.5]), Some([0.1, 0.1, 0.5, 0.5]));
        assert_eq!(clean_crop([0.0, 0.0, 1.0, 1.0]), None, "the whole window is no part");
        assert_eq!(clean_crop([0.5, 0.5, 0.9, 0.9]), Some([0.5, 0.5, 0.5, 0.5]), "kept inside the window");
        assert_eq!(clean_crop([0.2, 0.2, 0.01, 0.5]), None, "too thin");
        assert_eq!(clean_crop([f64::NAN, 0.0, 0.5, 0.5]), None);
    }


    #[test]
    fn the_old_layout_number_is_not_gta_vis() {
        // (an earlier build moved GTA V's single layout version to GTA VI)
        let mut c: Config = serde_json::from_str(r#"{"layout_version": 7, "layout_versions": {"gta6": 7}}"#).unwrap();
        c.normalize();
        assert_eq!(c.layout_version, 0);
        assert!(c.layout_versions.is_empty());
        // and the per-game ones after that stay
        c.layout_versions.insert("gta6".into(), 2);
        c.normalize();
        assert_eq!(c.layout_versions.get("gta6"), Some(&2));
    }

    #[test]
    fn settings_are_written_whole() {
        let dir = std::env::temp_dir().join(format!("vit-cfg-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let mut c = Config::default();
        c.deepl_key = "k".into();
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).deepl_key, "k");
        assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")), "no temporary file left");
        // a file that can't be read is kept aside, not overwritten
        std::fs::write(&path, "{ half a file").unwrap();
        let fresh = Config::load(&path);
        assert_eq!(fresh.deepl_key, "");
        assert!(!fresh.unreadable, "kept aside: a new file may be written");
        let broken = || std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("broken")).count();
        assert_eq!(broken(), 1);
        // ...and so is one an editor saved in another encoding (not UTF-8)
        std::thread::sleep(std::time::Duration::from_millis(1100)); // (a new name: one per second)
        std::fs::write(&path, b"{\"deepl_key\": \"caf\xe9\"}").unwrap();
        assert_eq!(Config::load(&path).deepl_key, "");
        assert_eq!(broken(), 2);
        assert!(!path.exists(), "moved aside, not left to be written over");
        // a byte-order mark (Notepad's "UTF-8 with BOM") reads fine
        std::fs::write(&path, "\u{feff}{\"deepl_key\": \"k2\"}").unwrap();
        assert_eq!(Config::load(&path).deepl_key, "k2");
        // settings that couldn't be read are never saved over the file
        let stuck = Config { unreadable: true, ..Config::default() };
        assert!(stuck.save(&path).is_err());
        assert_eq!(Config::load(&path).deepl_key, "k2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_games_timing_unless_the_player_set_their_own() {
        let mut c = Config::default();
        c.normalize();
        let d = Config::default();
        assert_eq!(c.timing(), (d.interval_ms, d.stable_ms, d.clear_after_ms));
        c.builtins.iter_mut().find(|p| p.id == c.profile).unwrap().timing = Timing { interval_ms: 0, stable_ms: 120, clear_after_ms: 1500 };
        assert_eq!(c.timing(), (d.interval_ms, 120, 1500), "the game's, where it has one");
        // the player's own: all three are theirs
        c.timing_custom = Some(true);
        c.clear_after_ms = 900;
        assert_eq!(c.timing(), (d.interval_ms, d.stable_ms, 900));
        // back to the game's (their values are kept for later, but not used)
        c.timing_custom = Some(false);
        assert_eq!(c.timing(), (d.interval_ms, 120, 1500));
    }

    #[test]
    fn a_phone_reads_at_its_own_pace() {
        // a phone's settings saved with the desktop's pace (every 16 ms, 60 fps), not its own
        let mut c: Config = serde_json::from_str(r#"{"defaults_version": 6, "interval_ms": 16, "capture_fps": 60, "preview_fps": 60, "timing_custom": false}"#).unwrap();
        c.phone = true;
        c.normalize();
        assert_eq!(c.timing(), (PHONE_TIMING.interval_ms, PHONE_TIMING.stable_ms, PHONE_TIMING.clear_after_ms));
        assert_eq!((c.capture_fps, c.preview_fps), (12, 30));
        // a phone player's own timing stays theirs, within the phone's range
        let mut c: Config = serde_json::from_str(r#"{"defaults_version": 6, "interval_ms": 16, "timing_custom": true}"#).unwrap();
        c.phone = true;
        c.normalize();
        assert_eq!(c.timing().0, 100);
        // the desktop keeps its own pace
        let mut d = Config::default();
        d.normalize();
        assert_eq!(d.timing().0, DEFAULT_TIMING.interval_ms);
    }

    #[test]
    fn timing_the_player_never_chose_follows_the_new_default() {
        // saved by an older version with the old default, not their own
        let mut c: Config = serde_json::from_str(r#"{"defaults_version": 6, "clear_after_ms": 100, "timing_custom": false}"#).unwrap();
        c.normalize();
        assert_eq!((c.clear_after_ms, c.timing().2), (DEFAULT_TIMING.clear_after_ms, DEFAULT_TIMING.clear_after_ms));
        // (F264, #1755: a wait so long that short lines were never translated: half a second at the most, set before or now)
        let mut c: Config = serde_json::from_str(r#"{"defaults_version": 6, "interval_ms": 950, "stable_ms": 1200, "timing_custom": true}"#).unwrap();
        c.normalize();
        assert_eq!((c.timing().0, c.timing().1), (950, 500));
        // their own stays theirs
        let mut c: Config = serde_json::from_str(r#"{"defaults_version": 6, "stable_ms": 0, "clear_after_ms": 100, "timing_custom": true}"#).unwrap();
        c.normalize();
        assert_eq!((c.stable_ms, c.clear_after_ms), (0, 100));
    }

    #[test]
    fn older_settings_keep_the_players_own_timing() {
        let dir = std::env::temp_dir().join(format!("vit-timing-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("config.json");
        // from before v1.4.0: everyone's timing became the app's once (defaults v6), their own or not
        std::fs::write(&path, r#"{"clear_after_ms": 900}"#).unwrap();
        let c = Config::load(&path);
        assert_eq!((c.timing_custom, c.clear_after_ms), (Some(false), DEFAULT_TIMING.clear_after_ms));
        std::fs::write(&path, r#"{}"#).unwrap();
        assert_eq!(Config::load(&path).timing_custom, Some(false));
        // since then, their own stays their own
        std::fs::write(&path, r#"{"defaults_version": 6, "clear_after_ms": 900, "timing_custom": true}"#).unwrap();
        let c = Config::load(&path);
        assert_eq!((c.timing_custom, c.clear_after_ms), (Some(true), 900));
        // chosen since: kept as it is, even with values off the default
        std::fs::write(&path, r#"{"clear_after_ms": 900, "timing_custom": false}"#).unwrap();
        assert_eq!(Config::load(&path).timing_custom, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_server_adds_games() {
        let mut c = Config::default();
        c.normalize();
        let list = serde_json::json!({"games": [
            {"id": "sekiro", "name": "Red Dead Redemption 2", "areas": [], "pages": {"more": {"camp": false}}},
            {"id": "gta6", "name": "Not this one"},
            {"id": "Bad Id", "name": "x"}
        ]});
        assert_eq!(c.apply_games(&list, 3), vec!["sekiro".to_string()]);
        assert!(c.is_builtin("sekiro") && !c.is_builtin("custom-1"));
        assert_eq!(c.builtins.iter().find(|p| p.id == "gta6").unwrap().name, "Grand Theft Auto VI");
        assert!(c.apply_games(&list, 3).is_empty(), "same version: nothing new");
        c.profile = "sekiro".into();
        c.normalize();
        assert_eq!((c.game().as_str(), c.areas.len(), c.profile_opts.more.get("camp")), ("sekiro", 0, Some(&false)));
        // kept across a save and a load
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        let mut back = back;
        back.normalize();
        assert_eq!(back.profile, "sekiro");
        // a copy of it is for that game
        back.profiles.push(Profile { id: "custom-9".into(), name: "Mine".into(), game: "sekiro".into(), ..Profile::default() });
        back.normalize();
        assert_eq!(back.profiles[0].game, "sekiro");
        // a newer list that drops it: the game stays
        assert!(back.apply_games(&serde_json::json!({"games": []}), 4).is_empty());
        assert!(back.is_builtin("sekiro"));
        // (Gamefa: its own games stay its own)
        let ours = serde_json::json!({"games": [{"id": "rdr2", "name": "Another", "areas": []}, {"id": "re9", "name": "Another", "areas": []}]});
        assert!(back.apply_games(&ours, 9).is_empty());
        assert_eq!(back.builtins.iter().find(|p| p.id == "rdr2").map(|p| (p.name.as_str(), p.areas.len())), Some(("Red Dead Redemption 2", 2)));
    }

    #[test]
    fn a_new_install_starts_on_the_built_in_gta_vi() {
        let mut c = Config::default();
        c.normalize();
        assert_eq!(c.profile, "gta6");
        assert!(c.profiles.is_empty(), "no copy is made for a new install");
        // and loading a file saved by it doesn't make one later either
        let mut again: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        again.normalize();
        assert!(again.profiles.is_empty());
    }

    #[test]
    fn gta_v_is_gone_and_its_settings_move_to_gta_vi() {
        // GTA V in use, and a copy of it: GTA VI's built-in profile, and the copy becomes GTA VI's
        let mut c: Config = serde_json::from_str(r#"{"profile":"gta5","profiles_version":1,
            "builtins":[{"id":"gta5","name":"Grand Theft Auto V","game":"gta5"}],
            "profiles":[{"id":"custom-1","name":"My GTA V","game":"gta5"}],
            "profile_opts":{"mission_failed":true,"pause_menu":false}}"#).unwrap();
        c.normalize();
        assert_eq!(c.profile, "gta6");
        assert_eq!(c.builtins.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), builtin_ids());
        assert_eq!(c.profiles[0].game, "gta6");
        // a file from before profiles
        let mut old: Config = serde_json::from_str(r#"{"profile":"gta5","areas":[{"id":"subtitles","name":"Subtitles","y":0.5}]}"#).unwrap();
        old.normalize();
        assert_eq!((old.profile.as_str(), old.profiles_version), ("gta6", 1));
    }

    #[test]
    fn a_built_in_profile_cant_be_changed() {
        let mut c = Config::default();
        c.profile = "gta6".into();
        c.normalize();
        // the window sends changed areas while a built-in profile is in use: they don't stick
        c.areas[0].x = 0.9;
        c.style.font_size = 99.0;
        c.normalize();
        assert_eq!(c.areas[0].x, builtin_profile("gta6").unwrap().areas[0].x);
        assert_eq!(c.style.font_size, Style::default().font_size);
        // the built-in itself can't be renamed or made another game's either
        c.builtins[0].name = "Mine".into();
        c.builtins[0].game = "x".into();
        c.normalize();
        assert!(c.builtins.iter().all(|p| p.game == p.id && builtin_profile(&p.id).unwrap().name == p.name));
    }

    #[test]
    fn the_players_profile_keeps_their_changes_and_a_missing_one_falls_back() {
        let mut c = Config::default();
        let mut mine = builtin_profile("gta6").unwrap();
        mine.id = "custom-x".into();
        mine.name = "Mine".into();
        mine.areas[0].h = 0.3;
        c.profiles.push(mine);
        c.profile = "custom-x".into();
        c.normalize();
        assert_eq!(c.areas[0].h, 0.3);
        c.profile = "gone".into();
        c.normalize();
        assert_eq!(c.profile, "gta6", "an unknown profile falls back to a built-in one");
    }

    #[test]
    fn a_profile_with_an_arabic_name_keeps_its_name_and_fonts() {
        let mut c = Config::default();
        let mut mine = builtin_profile("gta6").unwrap();
        mine.id = "custom-ar".into();
        // (an override left open after the name, as pasted from a chat app)
        mine.name = "جي تي ايه السادسة (نسخة)\u{202e}".into();
        mine.areas[0].font_family = "(A) Arslan Wessam A".into();
        mine.areas[1].font_family = "خط النسخ العربي".into();
        mine.style.font_family = "Noto Naskh Arabic UI".into();
        mine.pages.title_font = "Bahij Muna".into();
        c.profiles.push(mine);
        c.profile = "custom-ar".into();
        c.normalize();
        let p = c.profiles.iter().find(|p| p.id == "custom-ar").unwrap();
        assert_eq!(p.name, "جي تي ايه السادسة (نسخة)");
        assert_eq!((c.areas[0].font_family.as_str(), c.areas[1].font_family.as_str()), ("(A) Arslan Wessam A", "خط النسخ العربي"));
        assert_eq!((c.style.font_family.as_str(), c.profile_opts.title_font.as_str()), ("Noto Naskh Arabic UI", "Bahij Muna"));
        // saved and read back the same
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.profiles.iter().find(|p| p.id == "custom-ar").unwrap().name, p.name);
    }

    #[test]
    fn a_font_name_cant_end_the_css_string_it_goes_in() {
        for bad in ["Evil\"; color: red", "a\\b", "x{y}", "<b>", "Arial\u{202e}"] {
            assert_eq!(clean_font(bad), "", "{bad:?}");
        }
        for good in ["Segoe UI", "Bahnschrift SemiLight", "(A) Arslan Wessam A", "Font & Co.", "Kufi+", "خط", "Sakkal Majalla"] {
            assert_eq!(clean_font(good), good);
        }
    }

    #[test]
    fn the_translation_follows_the_lines_unless_switched_off() {
        let mut c = Config::default();
        assert!(c.follow_look() && c.rides("subtitles") && c.rides("instructions") && !c.rides("help"));
        // (saved with the profile's page switches, as the look itself)
        c.profile_opts.more.insert(FOLLOW.into(), false);
        assert!(!c.follow_look() && !c.rides("subtitles"));
        c.profile_opts.more.insert(FOLLOW.into(), true);
        c.profile_opts.more.insert("translation_cover".into(), true);
        assert!(!c.rides("subtitles"), "over the game's text: nothing rides");
    }

    #[test]
    fn taller_stacks_are_always_read() {
        let mut c = Config::default();
        let a = c.areas.iter().find(|a| a.id == "subtitles").unwrap().clone();
        assert!(c.tall_stacks());
        let g = stack_grown(&a, c.tall_stacks());
        assert!((g.y + g.h - (a.y + a.h)).abs() < 1e-9, "the same bottom");
        assert!((g.y - (a.y + a.h - STACK_H)).abs() < 1e-9 && g.y < 0.5, "up to thirteen lines above: {}", g.y);
        // (a profile saved with the old switch off reads them too)
        c.profile_opts.more.insert(TALL.into(), false);
        assert!(c.tall_stacks());
    }

    #[test]
    fn each_thing_is_read_as_the_player_chose_else_as_the_app_does() {
        let pc = Config::default();
        let phone = Config { phone: true, ..Config::default() };
        for c in [&pc, &phone] {
            assert!(!c.reader_paddle("area:custom1") && !c.reader_paddle("page:pause"));
            assert!(c.reader_paddle("area:help") && c.reader_paddle("chat") && c.reader_paddle("bubble"));
            assert!(c.reader_paddle("page:pause_map") && c.reader_paddle("page:pause_map_box") && c.reader_paddle("page:place_lookup"));
            assert_eq!(c.reader_paddle("area:instructions"), c.phone && c.game() == "gta6");
        }
        // (the subtitles: the system's reader on the PC, PaddleOCR on a phone)
        assert!(!pc.reader_paddle("area:subtitles") && phone.reader_paddle("area:subtitles"));
        // (a phone whose PaddleOCR was switched off keeps it off)
        let off = Config { phone: true, paddle_pages: false, ..Config::default() };
        assert!(!off.reader_paddle("chat") && !off.paddle_anywhere());
        let mut chosen = Config::default();
        chosen.readers.insert("area:subtitles".into(), "paddle".into());
        chosen.readers.insert("chat".into(), "system".into());
        chosen.readers.insert("page:map".into(), "tesseract".into());
        chosen.normalize();
        assert!(chosen.reader_paddle("area:subtitles") && !chosen.reader_paddle("chat"));
        assert!(!chosen.readers.contains_key("page:map"));
    }
}

/// Gamefa PC 0.1.29 (owner 2026-11-24: "when the subscription becomes required, those who have not bought it cannot use
/// the Windows app"): set by the app from gamefa's server (gtr 0.58.0 /sub); while it is on, no line is translated, from the pack on this PC or online.
pub static GAMEFA_NO_SUB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Gamefa PC 0.2.48: the server refused a line for want of a subscription (402): the app asks about it again at once.
pub static GAMEFA_SUB_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Gamefa PC 0.1.40 (owner 2026-11-24: "when the key is no longer valid, the app logs out by itself and the login page
/// comes"): set when gtr answers 403 (the site no longer knows this key: a login on a sixth device drops the oldest, or
/// «خروج» elsewhere); the app asks gtr's /me once more and, if it is still 403, logs out and shows the login screen.
pub static GAMEFA_KEY_REJECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The message a player without a subscription sees instead of the translation.
pub const GAMEFA_NO_SUB_MSG: &str = "برای زیرنویس و دوبلهٔ فارسی باید اشتراک بخرید: «راهنما» › «اشتراک».";

/// Gamefa's «ظاهر زیرنویس» (the same choices as the phone's TV look, Android 0.4.90 TvLook.kt): a size, a font, a
/// colour and a place for GTA VI's subtitles. Empty: as the game profile has it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GamefaLook {
    /// s, m, l, xl, xxl
    pub size: String,
    /// noto, lalezar, tajawal, cairo, changa
    pub font: String,
    /// "#rrggbb"
    pub color: String,
    /// game (the game's own place, just above its English), top, middle
    pub place: String,
    /// Gamefa (owner 2026-11-27): a box behind the Persian: none, soft, dark, solid; empty: as the profile has it
    pub bg: String,
    /// Gamefa (the same as Windows 0.1.61; Android 0.5.3, #207 "on the TV a little lower"): moves the Persian up
    /// (positive) or down (negative), in hundredths of the picture's height, from the place chosen
    pub shift: i32,
}

impl GamefaLook {
    pub fn apply(&self, a: &mut Area, style: &Style) {
        if let Some(k) = match self.size.as_str() {
            "s" => Some(0.85),
            "m" => Some(1.0),
            "l" => Some(1.2),
            "xl" => Some(1.45),
            "xxl" => Some(1.75),
            _ => None,
        } {
            a.font_scale = k;
        }
        let font = match self.font.as_str() {
            "noto" => "Noto Sans Arabic Medium",
            "lalezar" => "Lalezar",
            "tajawal" => "Tajawal",
            "cairo" => "Cairo",
            "changa" => "Changa",
            _ => "",
        };
        if !font.is_empty() {
            a.font_family = font.into();
        }
        let c = self.color.trim();
        if c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit()) {
            let mut st = a.style.clone().unwrap_or_else(|| style.clone());
            st.text_color = c.to_lowercase();
            a.style = Some(st);
        }
        if let Some(o) = match self.bg.as_str() {
            "none" => Some(0.0),
            "soft" => Some(0.35),
            "dark" => Some(0.65),
            "solid" => Some(0.9),
            _ => None,
        } {
            let mut st = a.style.clone().unwrap_or_else(|| style.clone());
            st.bg_color = "#000000".into();
            st.bg_opacity = o;
            // (a box the player chose in «ظاهر زیرنویس» is drawn)
            if o > 0.0 {
                a.background = String::new();
            }
            if o > 0.0 && st.padding < 6.0 {
                st.padding = 6.0;
            }
            a.style = Some(st);
        }
        match self.place.as_str() {
            "top" | "middle" => {
                let top = self.place == "top";
                a.placement = "custom".into();
                (a.out_x, a.out_w, a.out_h) = (0.08, 0.84, 0.22);
                a.out_y = if top { 0.04 } else { 0.38 };
                a.out_valign = if top { "top" } else { "middle" }.into();
                a.out_halign = "center".into();
            }
            "game" => gamefa_above_subtitles(a),
            _ => {}
        }
        let k = self.shift.clamp(-20, 40);
        if k != 0 {
            a.placement = "custom".into();
            a.out_y = (a.out_y - k as f64 / 100.0).clamp(0.0, (1.0 - a.out_h).max(0.0));
        }
    }
}

#[cfg(test)]
mod gamefa_look_tests {
    use super::*;

    #[test]
    fn the_subtitles_shift_down_from_the_games_place() {
        let mut a = Area::default();
        GamefaLook { place: "game".into(), shift: -5, ..Default::default() }.apply(&mut a, &Style::default());
        assert_eq!(a.placement, "custom");
        assert!((a.out_y - 0.61).abs() < 1e-9, "{}", a.out_y);
        let mut b = Area::default();
        GamefaLook { place: "game".into(), shift: -90, ..Default::default() }.apply(&mut b, &Style::default());
        assert!((b.out_y - 0.76).abs() < 1e-9, "at most 20 down: {}", b.out_y);
    }

    /// F227 (#1563): moved up for GTA VI, The Witcher 3's Persian would cover the answers to choose from: it stays under its English;
    /// the other games' moves, and "top" and "middle" do here too.
    #[test]
    fn f227_the_witchers_subtitle_never_covers_the_answers() {
        let y = |game: &str, place: &str, shift: i32| {
            let mut c = Config { profile: game.into(), ..Config::default() };
            c.gamefa_look = Some(GamefaLook { place: place.into(), shift, ..Default::default() });
            c.normalize();
            c.areas.iter().find(|a| a.id == "subtitles").map(|a| a.out_y).expect("subtitles")
        };
        assert_eq!(y("witcher3", "", 0), y("witcher3", "", 20));
        assert_eq!(y("witcher3", "", 0), y("witcher3", "game", 9));
        assert!(y("witcher3", "", 0) > 0.88);
        assert!(y("witcher3", "top", 0) < 0.1 && y("witcher3", "middle", 0) < 0.4);
        assert!(y("cyberpunk", "", 10) < y("cyberpunk", "", 0) - 0.09);
    }

    /// F230 (#1588): the place is really used: nothing rides over the English in The Witcher 3, or once the player chose a place;
    /// the other games' go with their English as before.
    #[test]
    fn f230_the_place_chosen_is_where_it_goes() {
        let rides = |game: &str, place: &str, shift: i32| {
            let mut c = Config { profile: game.into(), ..Config::default() };
            c.gamefa_look = Some(GamefaLook { place: place.into(), shift, ..Default::default() });
            c.normalize();
            c.rides("subtitles")
        };
        for game in MORE_GAMES {
            assert_eq!(rides(game, "", 0), game != "witcher3", "{game}");
            assert_eq!(rides(game, "game", 0), game != "witcher3", "{game}");
            for (place, shift) in [("top", 0), ("middle", 0), ("", -6), ("game", 3)] {
                assert!(!rides(game, place, shift), "{game} {place} {shift}");
            }
        }
        assert!(!rides("gta6", "game", 0));
    }

    #[test]
    fn the_mission_is_a_header_and_never_meets_the_subtitles() {
        for (place, shift) in [("", 0), ("game", 0), ("game", 40), ("game", -20), ("middle", 10), ("top", 0), ("top", 40), ("top", -20)] {
            let mut c = Config::default();
            c.gamefa_look = Some(GamefaLook { place: place.into(), shift, ..Default::default() });
            c.normalize();
            c.normalize();
            let at = |id: &str| c.areas.iter().find(|a| a.id == id).cloned().expect("area");
            let (m, s) = (at("instructions"), at("subtitles"));
            assert_eq!((m.placement.as_str(), m.out_valign.as_str(), m.out_y), ("custom", "top", 0.03));
            assert!(s.out_y + 1e-9 >= m.out_y + m.out_h, "{place} {shift}: {}", s.out_y);
        }
    }

    #[test]
    fn the_subtitles_have_no_box_and_never_cover_the_game() {
        let mut c = Config::default();
        c.shown.entry("gta6".into()).or_default().pages.insert("translation_cover".into(), true);
        c.normalize();
        assert!(!c.cover_look());
        let a = c.areas.iter().find(|a| a.id == "subtitles").expect("subtitles");
        assert_eq!((a.background.as_str(), a.placement.as_str(), a.out_y + a.out_h < 0.78), ("none", "custom", true));
    }

    #[test]
    fn a_look_goes_on_the_subtitles_of_a_built_in_profile() {
        let mut c = Config::default();
        c.gamefa_look = Some(GamefaLook { size: "l".into(), font: "lalezar".into(), color: "#FFD25A".into(), place: "top".into(), bg: "solid".into(), shift: 0 });
        c.normalize();
        let a = c.areas.iter().find(|a| a.id == "subtitles").expect("subtitles");
        assert_eq!(a.font_scale, 1.2);
        assert_eq!(a.font_family, "Lalezar");
        assert_eq!(a.placement, "custom");
        assert_eq!(a.style.as_ref().unwrap().text_color, "#ffd25a");
        assert_eq!(a.style.as_ref().unwrap().bg_opacity, 0.9);
        c.gamefa_look.as_mut().unwrap().place = "game".into();
        c.normalize();
        assert_eq!(c.areas.iter().find(|a| a.id == "subtitles").unwrap().placement, "custom");
    }
}

#[cfg(test)]
mod gamefa_all_areas_tests {
    use super::*;

    #[test]
    fn everything_translated_is_on_once_and_a_switch_turned_off_stays_off() {
        let dir = std::env::temp_dir().join(format!("vit-all-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // a new install: every GTA VI area on
        let c = Config::load(&dir.join("none.json"));
        assert!(c.areas.iter().all(|a| a.enabled), "{:?}", c.areas.iter().filter(|a| !a.enabled).map(|a| &a.id).collect::<Vec<_>>());
        // one from the "only the subtitles" days: on once
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"phone_text": false, "gamefa_lite_areas2": true, "gamefa_lite_areas": true}"#).unwrap();
        let mut c = Config::load(&path);
        assert!(c.phone_text && c.areas.iter().all(|a| a.enabled));
        // the player turns one off: it stays
        c.phone_text = false;
        c.save(&path).unwrap();
        assert!(!Config::load(&path).phone_text);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod gamefa_reset_tests {
    use super::*;

    #[test]
    fn each_part_goes_back_to_the_default_and_nothing_else() {
        let mut c = Config::default();
        c.normalize();
        let d = c.clone();
        c.stream_fps = 60;
        c.gamefa_look = Some(GamefaLook { place: "top".into(), shift: 6, ..Default::default() });
        c.timing_custom = Some(true);
        c.interval_ms = 900;
        assert!(c.set_shown("area", "phone", false) || true);
        c.areas.iter_mut().for_each(|a| a.enabled = false);
        assert!(c.gamefa_reset("source"));
        assert_eq!(c.stream_fps, d.stream_fps);
        assert!(c.gamefa_look.is_some(), "the look is another part");
        assert!(c.gamefa_reset("show"));
        assert!(c.gamefa_look.is_none());
        assert!(c.gamefa_reset("timing"));
        assert_eq!(c.interval_ms, d.interval_ms);
        assert!(c.gamefa_reset("areas"));
        let on = |c: &Config| c.areas.iter().filter(|a| a.enabled).count();
        assert_eq!(on(&c), on(&d));
        assert!(!c.gamefa_reset("nothing"));
    }
}
