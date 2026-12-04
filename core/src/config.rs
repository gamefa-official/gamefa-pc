//! User settings, saved as JSON in the app's config folder.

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

/// Text to show (a name from the server or a settings file): no control characters, at most `max`
/// characters. (The window escapes it too; this keeps it short and printable.)
pub fn clean_text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

/// A colour as the style form and the overlays use it: "#rrggbb".
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// A font family name: letters, digits, spaces and - _ . only (anything else: none, the default).
pub fn clean_font(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= 64 && s.chars().all(|c| c.is_alphanumeric() || " -_.".contains(c)) { s.to_string() } else { String::new() }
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
    /// Gamefa PC 0.1.56 (owner 2026-11-28: "by default only the game's subtitles; the new things off, the player turns
    /// them on with a warning"): the phone's messages, notices and cards were switched off once (see normalize)
    #[serde(default)]
    pub gamefa_lite_areas: bool,
    /// (Gamefa 2026-11-30, owner: "from now on only the game's subtitles") done once: see normalize
    pub gamefa_lite_areas2: bool,
    /// (Gamefa PC 0.1.61, owner 2026-12-04: "the mission and what you must do translated too") done once: GTA VI's
    /// bottom instructions and the mission card on again (see normalize)
    #[serde(default)]
    pub gamefa_objectives_on: bool,
    pub claude_key: String,
    pub claude_model: String,
    /// ChatGPT (OpenAI API)
    pub openai_key: String,
    pub openai_model: String,
    /// Claude only: msa | egyptian | gulf | levantine
    pub dialect: String,
    pub interval_ms: u64,
    pub stable_ms: u64,
    pub clear_after_ms: u64,
    /// The player chose their own timing (the three values above) instead of the game profile's.
    /// None only in a settings file from before this setting: worked out once when it is loaded.
    /// (missing in a file: None, not the default's value, so an older file is recognised)
    #[serde(default)]
    pub timing_custom: Option<bool>,
    pub overlays_enabled: bool,
    /// The list of live translations (in the app and on the home-network page) keeps filling,
    /// whether or not the overlays are on.
    pub live_translations: bool,
    /// The preview's "NN fps" badge: shown or not, and in which corner of the picture
    /// (top-left | top-right | bottom-left | bottom-right).
    pub fps_badge: bool,
    pub fps_corner: String,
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
        self.interval_ms = fit(self.interval_ms, 100, 1000);
        self.stable_ms = self.stable_ms.min(1500);
        self.clear_after_ms = fit(self.clear_after_ms, 200, 3000);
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
            Area {
                id: "help".into(),
                name: "Instructions (top left)".into(),
                // GTA VI's instructions box starts at ~0.27 of the height and grows downward: four lines
                // reach ~0.41 (seen on gameplay frames), so the area goes down to 0.48
                x: 0.01,
                y: 0.18,
                w: 0.30,
                h: HELP_H,
                // right under GTA's own box: same left edge, at most its width, growing downward
                placement: "under_text".into(),
                text_pos: "top-left".into(),
                font_family: "Tajawal".into(),
                style: Some(gta6_text()),
                // square, dark see-through box like GTA's own instructions box
                background: "game".into(),
                // matched size × 92% looks the same as GTA's instruction text
                font_scale: 0.92,
                // the opening credits' names in this corner have no box: not help text
                needs_box: true,
                ..Area::default()
            },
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
        }),
        _ => None,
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

/// The subtitles' Persian above the game's own: its bottom at 0.77 of the picture, over GTA VI's highest line.
fn gamefa_above_subtitles(a: &mut Area) {
    a.placement = "custom".into();
    (a.out_x, a.out_y, a.out_w, a.out_h) = (0.10, 0.57, 0.80, 0.20);
    a.out_valign = "bottom".into();
    a.out_halign = "center".into();
}

/// GTA VI's game pages (pages/gta6.js `pages.option`).
const GTA6_PAGES: [&str; 4] = ["wasted", "pause_menu", "game_notices", "weapon_wheel"];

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
            deepl_key: String::new(),
            azure_key: String::new(),
            azure_region: String::new(),
            google_key: String::new(),
            libre_url: "http://localhost:5000".into(),
            libre_key: String::new(),
            gamefa_offline: false,
            gamefa_look: None,
            gamefa_lite_areas: false,
            gamefa_lite_areas2: false,
            gamefa_objectives_on: false,
            claude_key: String::new(),
            claude_model: "claude-haiku-5-5".into(),
            openai_key: String::new(),
            openai_model: "gpt-6-luna".into(),
            dialect: "msa".into(),
            interval_ms: 250,
            stable_ms: 300,
            clear_after_ms: 800,
            timing_custom: Some(false),
            overlays_enabled: true,
            live_translations: true,
            fps_badge: false,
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
            capture_fps: 12,
            preview_fps: 60,
            picture_4k: false,
            snap_service: String::new(),
            snap_azure_endpoint: String::new(),
            snap_azure_key: String::new(),
            snap_gemini_model: "gemini-nano-banana-2.1".into(),
            snap_gemini_key: String::new(),
            shown: Default::default(),
            lan_control: true,
            snap_save: true,
            snap_lan: true,
            snap_style: "blur".into(),
            debug_save_frames: false,
            debug_frame_interval_ms: 1000,
            profile: "gta6".into(),
            profile_rev: 0,
            unreadable: false,
            defaults_version: DEFAULTS_VERSION,
            defaults_moved: false,
            profiles: Vec::new(),
            builtins: BUILTINS.iter().filter_map(|id| builtin_profile(id)).collect(),
            // 0 here too: a settings file from before profiles has no such field and takes this
            // value, which is what tells `normalize` to move its setup into a profile
            profiles_version: 0,
            profile_opts: builtin_profile("gta6").expect("built-in").pages,
            areas: builtin_profile("gta6").expect("built-in").areas,
            style: Style::default(),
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
pub const DEFAULTS_VERSION: u32 = 4;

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
        if !c.unreadable {
            c.defaults_moved = c.move_to_new_defaults();
        }
        c.normalize();
        c
    }

    /// Reading timing in use (interval, settle, clear after; ms): the player's own where they moved
    /// the slider (Source → Timing), else the profile's game timing if it has one, else the app's.
    pub fn timing(&self) -> (u64, u64, u64) {
        let t = self.builtins.iter().chain(self.profiles.iter()).find(|p| p.id == self.profile).map(|p| p.timing.clone()).unwrap_or_default();
        // the player's own timing, or the game profile's (each value it has; 0 = it has none)
        let own = self.timing_custom == Some(true);
        let pick = |mine: u64, game: u64| if own || game == 0 { mine } else { game };
        // (within the Timing sliders' ranges, whatever a settings file or a layout says)
        (
            pick(self.interval_ms, t.interval_ms).clamp(100, 1000),
            pick(self.stable_ms, t.stable_ms).min(1500),
            pick(self.clear_after_ms, t.clear_after_ms).clamp(200, 3000),
        )
    }

    /// A built-in profile (the app's own, or a game the server added)?
    pub fn is_builtin(&self, id: &str) -> bool {
        BUILTINS.contains(&id) || self.server_games.iter().any(|g| g == id)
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
    pub fn normalize(&mut self) {
        self.source_crop = self.source_crop.and_then(clean_crop);
        self.overlay_crop = self.overlay_crop.and_then(clean_crop);
        for id in BUILTINS {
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
        if !self.gamefa_lite_areas && !cfg!(target_os = "android") {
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
        // Gamefa (owner 2026-11-30: "from now on only the game's subtitles"): once, every GTA VI area but the
        // subtitles off and every game page off (the same once as 0.1.58). Turning one on again stays the player's.
        if !self.gamefa_lite_areas2 && !cfg!(target_os = "android") {
            self.gamefa_lite_areas2 = true;
            let gta: Vec<(String, Vec<String>)> = self
                .builtins
                .iter()
                .chain(self.profiles.iter())
                .filter(|p| p.game == "gta6")
                .map(|p| (p.id.clone(), p.areas.iter().map(|a| a.id.clone()).collect()))
                .collect();
            for (id, areas) in gta {
                let e = self.shown.entry(id).or_default();
                for a in areas.iter().filter(|a| a.as_str() != "subtitles") {
                    e.areas.insert(a.clone(), false);
                }
                for pg in GTA6_PAGES {
                    e.pages.insert(pg.to_string(), false);
                }
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.areas.iter_mut().filter(|a| a.id != "subtitles").for_each(|a| a.enabled = false);
                for pg in GTA6_PAGES {
                    p.pages.more.insert(pg.to_string(), false);
                }
            }
        }
        // Gamefa PC 0.1.61 (owner 2026-12-04: "the mission and what you must do translated too"): once, GTA VI's
        // objective line (bottom instructions) and the mission card on in every GTA VI profile; off again stays the player's
        if !self.gamefa_objectives_on && !cfg!(target_os = "android") {
            self.gamefa_objectives_on = true;
            const ON: [&str; 2] = ["instructions", "mission_card"];
            let ids: Vec<String> = self.builtins.iter().chain(self.profiles.iter()).filter(|p| p.game == "gta6").map(|p| p.id.clone()).collect();
            for id in ids {
                let e = self.shown.entry(id).or_default();
                for x in ON {
                    e.areas.insert(x.to_string(), true);
                }
            }
            for p in self.profiles.iter_mut().filter(|p| p.game == "gta6") {
                p.areas.iter_mut().filter(|a| ON.contains(&a.id.as_str())).for_each(|a| a.enabled = true);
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
        // Gamefa PC 0.1.60 (owner 2026-11-30, F096: "show it above the English subtitle, without a background, no
        // jumping"): the subtitles' Persian in one fixed place above the game's subtitles, not placed by the English as
        // read (it landed on a line of a stack); no box behind it unless the player chose one
        if active.game == "gta6" {
            for a in self.areas.iter_mut().filter(|a| a.id == "subtitles") {
                a.background = "none".into();
                if a.placement != "custom" {
                    gamefa_above_subtitles(a);
                }
            }
        }
        if let Some(look) = self.gamefa_look.clone().filter(|_| active.game == "gta6") {
            let style = self.style.clone();
            for a in self.areas.iter_mut().filter(|a| a.id == "subtitles") {
                look.apply(a, &style);
            }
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
            if !ok_id || BUILTINS.contains(&p.id.as_str()) || p.name.is_empty() {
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

    #[test]
    fn what_the_server_sends_is_kept_to_what_the_app_uses() {
        let mut c = Config::default();
        c.normalize();
        let list = serde_json::json!({"games": [{
            "id": "rdr2", "name": "Red Dead\u{0007} <b>Redemption</b> 2",
            "style": {"text_color": "#fff\"><img src=x onerror=alert(1)>", "bg_color": "#112233", "font_family": "x';background:url(//e)", "font_size": 9999.0},
            "areas": [{"id": "phone texts", "x": 0.1}, {"id": "subtitles", "x": 5.0, "font_family": "Tajawal", "placement": "<script>"}, {"id": "subtitles", "x": 0.2}],
            "pages": {"title_font": "Lalezar", "more": {"camp": false, "Bad Key": true}},
            "timing": {"interval_ms": 1, "clear_after_ms": 999999}
        }]});
        assert_eq!(c.apply_games(&list, 1), vec!["rdr2".to_string()]);
        let p = c.builtins.iter().find(|p| p.id == "rdr2").unwrap();
        assert_eq!(p.name, "Red Dead <b>Redemption</b> 2", "printable (the window escapes it), no control characters");
        assert_eq!(p.style.text_color, "#ffffff");
        assert_eq!(p.style.bg_color, "#112233");
        assert_eq!(p.style.font_family, "Segoe UI");
        assert_eq!(p.style.font_size, 96.0);
        assert_eq!(p.areas.len(), 1, "an id line uploads can't take, and a repeated one, go");
        assert_eq!((p.areas[0].x, p.areas[0].font_family.as_str(), p.areas[0].placement.as_str()), (1.0, "Tajawal", "above"));
        assert_eq!(p.pages.more.keys().collect::<Vec<_>>(), vec!["camp"]);
        assert_eq!((p.timing.interval_ms, p.timing.clear_after_ms), (100, 3000));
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
        // a value the player had chosen stays
        let mut c: Config = serde_json::from_str(r#"{"capture_fps": 20}"#).unwrap();
        c.move_to_new_defaults();
        assert_eq!(c.capture_fps, 20);
        // a new install already has the new defaults
        assert_eq!((Config::default().capture_fps, Config::default().defaults_version), (12, DEFAULTS_VERSION));
    }

    #[test]
    fn objectives_on_once_and_the_subtitles_shift() {
        let mut c = Config::default();
        c.normalize();
        let on = |c: &Config, id: &str| c.areas.iter().find(|a| a.id == id).map(|a| a.enabled);
        assert_eq!(on(&c, "subtitles"), Some(true));
        assert_eq!(on(&c, "instructions"), Some(true));
        assert_eq!(on(&c, "help"), Some(false));
        // turned off by the player: stays off
        assert!(c.set_shown("area", "instructions", false));
        c.normalize();
        assert_eq!(on(&c, "instructions"), Some(false));
        let y0 = c.areas.iter().find(|a| a.id == "subtitles").unwrap().out_y;
        c.gamefa_look = Some(GamefaLook { place: "game".into(), shift: 5, ..Default::default() });
        c.normalize();
        let a = c.areas.iter().find(|a| a.id == "subtitles").unwrap();
        // (the game place, 0.57, five hundredths up)
        assert!((a.out_y - 0.52).abs() < 1e-9 && y0 > 0.5, "{} {}", a.out_y, y0);
        assert_eq!(a.background, "none");
    }

    #[test]
    fn areas_and_pages_can_be_hidden_in_a_built_in_profile() {
        let mut c = Config::default();
        c.gamefa_lite_areas2 = true;
        c.normalize();
        assert!(c.is_builtin(&c.profile));
        assert!(c.areas.iter().find(|a| a.id == "help").unwrap().enabled);
        assert!(c.set_shown("area", "help", false));
        assert!(c.set_shown("page", "weapon_wheel", false));
        // (saving copies the built-in profile in again: the choice stays)
        c.normalize();
        assert!(!c.areas.iter().find(|a| a.id == "help").unwrap().enabled);
        assert_eq!(c.profile_opts.more.get("weapon_wheel"), Some(&false));
        // the built-in profile itself is unchanged
        assert!(c.builtins.iter().find(|p| p.id == "gta6").unwrap().areas.iter().find(|a| a.id == "help").unwrap().enabled);
        assert!(!c.set_shown("colour", "x", true));
    }

    #[test]
    fn gta6_help_needs_its_box_after_the_update() {
        let mut c = Config::default();
        c.normalize();
        for p in c.builtins.iter_mut() {
            for a in p.areas.iter_mut() {
                a.needs_box = false;
            }
        }
        c.defaults_version = 1;
        assert!(c.move_to_new_defaults());
        let gta6 = c.builtins.iter().find(|p| p.id == "gta6").unwrap();
        assert!(gta6.areas.iter().find(|a| a.id == "help").unwrap().needs_box);
        assert!(!gta6.areas.iter().find(|a| a.id == "subtitles").unwrap().needs_box);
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
    fn gta6_help_reaches_lower_after_the_update() {
        let mut c = Config::default();
        c.normalize();
        let set = |c: &mut Config, h: f64| {
            for p in c.builtins.iter_mut() {
                p.areas.iter_mut().filter(|a| a.id == "help").for_each(|a| a.h = h);
            }
            c.areas.iter_mut().filter(|a| a.id == "help").for_each(|a| a.h = h);
        };
        set(&mut c, 0.20);
        c.defaults_version = 2;
        assert!(c.move_to_new_defaults());
        let gta6 = c.builtins.iter().find(|p| p.id == "gta6").unwrap();
        assert_eq!(gta6.areas.iter().find(|a| a.id == "help").unwrap().h, 0.30);
        // a height the player chose stays
        set(&mut c, 0.25);
        c.defaults_version = 2;
        c.move_to_new_defaults();
        assert_eq!(c.builtins.iter().find(|p| p.id == "gta6").unwrap().areas.iter().find(|a| a.id == "help").unwrap().h, 0.25);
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
    fn older_settings_keep_the_players_own_timing() {
        let dir = std::env::temp_dir().join(format!("vit-timing-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("config.json");
        // moved off the default before `timing_custom` existed: their own
        std::fs::write(&path, r#"{"clear_after_ms": 900}"#).unwrap();
        assert_eq!(Config::load(&path).timing_custom, Some(true));
        // never moved: the game's
        std::fs::write(&path, r#"{}"#).unwrap();
        assert_eq!(Config::load(&path).timing_custom, Some(false));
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
            {"id": "rdr2", "name": "Red Dead Redemption 2", "areas": [], "pages": {"more": {"camp": false}}},
            {"id": "gta6", "name": "Not this one"},
            {"id": "Bad Id", "name": "x"}
        ]});
        assert_eq!(c.apply_games(&list, 3), vec!["rdr2".to_string()]);
        assert!(c.is_builtin("rdr2") && !c.is_builtin("custom-1"));
        assert_eq!(c.builtins.iter().find(|p| p.id == "gta6").unwrap().name, "Grand Theft Auto VI");
        assert!(c.apply_games(&list, 3).is_empty(), "same version: nothing new");
        c.profile = "rdr2".into();
        c.normalize();
        assert_eq!((c.game().as_str(), c.areas.len(), c.profile_opts.more.get("camp")), ("rdr2", 0, Some(&false)));
        // kept across a save and a load
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        let mut back = back;
        back.normalize();
        assert_eq!(back.profile, "rdr2");
        // a copy of it is for that game
        back.profiles.push(Profile { id: "custom-9".into(), name: "Mine".into(), game: "rdr2".into(), ..Profile::default() });
        back.normalize();
        assert_eq!(back.profiles[0].game, "rdr2");
        // a newer list that drops it: the game stays
        assert!(back.apply_games(&serde_json::json!({"games": []}), 4).is_empty());
        assert!(back.is_builtin("rdr2"));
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
        assert_eq!(c.builtins.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["gta6"]);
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
}

/// Gamefa PC 0.1.29 (owner 2026-11-24: "when the subscription becomes required, those who have not bought it cannot use
/// the Windows app"): set by the app from gamefa.com's msg/me (`sub.active`, gft-app-login 1.3.0's «رایگان برای همه»
/// switch); while it is on, no line is translated, from the pack on this PC or online.
pub static GAMEFA_NO_SUB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Gamefa PC 0.1.40 (owner 2026-11-24: "when the key is no longer valid, the app logs out by itself and the login page
/// comes"): set when gtr answers 403 (the site no longer knows this key: a login on a sixth device drops the oldest, or
/// «خروج» elsewhere); the app asks gtr's /me once more and, if it is still 403, logs out and shows the login screen.
pub static GAMEFA_KEY_REJECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The message a player without a subscription sees instead of the translation.
pub const GAMEFA_NO_SUB_MSG: &str = "اشتراک ترجمهٔ شما فعال نیست؛ در «راهنما» › «اشتراک» ببینید.";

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
    /// Gamefa PC 0.1.61 (owner 2026-12-04: "the subtitle's place in the player's hands"): moves the Persian up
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
            a.background = if o > 0.0 { String::new() } else { "none".into() };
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
    fn the_subtitles_persian_is_above_the_english_without_a_box() {
        let mut c = Config::default();
        c.normalize();
        let a = c.areas.iter().find(|a| a.id == "subtitles").expect("subtitles");
        assert_eq!((a.background.as_str(), a.placement.as_str(), a.out_valign.as_str()), ("none", "custom", "bottom"));
        // (0.1.61: the objective line and the mission card on too)
        assert!(c.areas.iter().all(|a| a.enabled == ["subtitles", "instructions", "mission_card"].contains(&a.id.as_str())));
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
        let a = c.areas.iter().find(|a| a.id == "subtitles").unwrap();
        assert_eq!((a.placement.as_str(), a.out_y + a.out_h < 0.78), ("custom", true));
    }
}
