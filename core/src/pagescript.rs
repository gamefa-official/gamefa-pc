//! Game pages (menus, "mission failed" pages, caption cards …) recognised by scripts, so a new game's pages can come
//! from the server instead of an app update.
//!
//! A script is JavaScript, run by an embedded QuickJS in a sandbox: no files, no network, nothing of
//! the PC — only the frame it's given, through a few fast helpers the app provides (the pixel work
//! runs here in Rust; a script only decides). Each call has a time limit and the engine a memory cap.
//!
//! The script registers its pages:
//!
//! ```js
//! pages.add({
//!   id: "gta6_caption",            // the page's id (the overlay draws it by its layout)
//!   option: "captions",            // the profile's switch for it ("" = always on; see pages.option)
//!   present(f) { … },              // cheap: is it on screen? → anything (passed to read) or null
//!   read(f, found) { … },          // the page's layout (see screens::ScreenLayout) or null
//!   same(f, old) { … },            // while it's up: still the same page? true / false
//! });
//! ```
//!
//! A page's `option` is a switch the script declares, which then shows in Game pages with its name
//! and explanation (text, or text by interface language, `en` the fallback):
//!
//! ```js
//! pages.option({ id: "heists", name: { en: "Heist board", ar: "لوحة السرقات" }, about: "…", on: true });
//! ```
//!
//! A page up alongside the others (`alongside: true`: the game's buttons bottom right) is looked for on its own,
//! every frame, and drawn beside whatever else is up; the subtitles and the phone go on. Its `present` answers
//! `{key}`, a key that changes when what's there does: it's read again only then.
//!
//! A page made of parts the player switches one by one (the pause menu's tabs) lists their switches in
//! `anyOf`: it is looked for while any of them is on (an app without `anyOf` goes by `option`), and its
//! functions ask `vi.on("pause_map")` which parts to read. A switch that took the place of an older one (one
//! switch split in several) says so with `inherits`: until the player sets it, it is as the older one is set.
//!
//! ```js
//! pages.option({ id: "pause_map", name: "Map", on: true, inherits: "pause_menu" });
//! pages.add({ id: "pause", option: "pause_menu", anyOf: ["pause_map", "pause_brief"], … });
//! ```
//!
//! Pictures the script carries (inside the script, so they're signed with it) can be looked for:
//!
//! ```js
//! pages.image("cross", "iVBORw0KGgo…");        // a PNG (at most 512 × 512), base64; 256 per script
//! f.find(rect, "cross", { scales: [0.75, 1, 1.25], min: 0.8 })
//! // → {score, x, y, w, h}: the best place in rect, however poor (score 1 = the same, 0 = unrelated);
//! //   null if the picture doesn't fit in rect, or (with min) if even the best place scores below it
//! ```
//!
//! A script can also say whether the picture is its game (for switching games automatically;
//! without it, any of its pages being on screen counts):
//!
//! ```js
//! pages.recognize((f) => !!f.find({ x: 0, y: 0, w: f.w, h: f.h * 0.2 }, "logo", { min: 0.8 }));
//! ```
//!
//! Page functions answer at once: an `async` one (or one returning a promise) is an error.
//!
//! A page object stays alive while the script is loaded, so it can keep what it needs between
//! frames (`this.x = …` in its functions); `ended(f)` is called when its page goes.
//!
//! and gets, in each call, a frame `f` with: `f.w`, `f.h` (pixels), and
//!  - `f.pixels(rect, {step, bright: [min, max], spread: [min, max], near: [r, g, b], tol})` →
//!    `{count, box}`: how many sampled pixels match (bright = brightest channel, spread = brightest −
//!    darkest; near/tol: within tol of a colour) and the box around them (or null);
//!  - `f.ocr(rect, {scale})` → `{text, words: [{text, x, y, w, h}]}` (frame pixels);
//!  - `f.box(x, y, w, h)` → the same rectangle as fractions of the frame, for layouts;
//!
//! The game's controller icons the app carries (`game_icons.rs`): `vi.gameIcon("L2")` → a PNG data URL, and
//! `f.gameIconAt(rect)` → which of them is there ("X", "L2" …) or "".
//!
//! and `vi.lang()`: the language the player translates into ("ar", "fr" …), for a page's fixed
//! words the script translates itself (a title's `title_ar`; anything left in English goes to the
//! translator).
//!
//! Scripts come from the server inside the game's layout update, signed with the app's update key
//! (they're code: an unsigned or changed one never runs). The app also carries its own copy of each
//! (`pages/<game>.js`); the newer one wins, by its `// pages-version: N` first line.
//!
//! Limits: a call may run 250 ms of script code (the app's helpers don't count), and 5 s in all,
//! helpers included (then they answer "nothing" and the call is stopped); loading may run 2 s. A
//! result over 2 MB counts as nothing found, and a page's layout is kept to what a page can show
//! (see `screens::limit`).

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use rquickjs::{Context, Function, Runtime};
use serde::Deserialize;

use crate::frame::FrameData;
use crate::ocr::{self, Crop, Ocr};
use crate::screens::ScreenLayout;

/// The scripts the app carries itself, by game (`pages/<game>.js`). One built in is a starting point
/// that works offline; a newer download replaces it.
fn built_in(game: &str) -> Option<&'static str> {
    match game {
        "gta6" => Some(include_str!("../pages/gta6.js")),
        _ => None,
    }
}

/// Bumped when a layout update saves a new script: the detection loop loads it again.
pub static GENERATION: AtomicU64 = AtomicU64::new(0);

/// A layout update may carry pages scripts: `"pages": {"script": "...", "sig": "<base64>"}`, or a
/// list of them, newest first, each optionally only for testers:
/// `"pages": [{"script", "sig", "channel": "test", "installs": ["<install id>"]}, {"script", "sig"}]`.
/// The first one this app can use is saved (and loaded by the detection loop): signed with the app's
/// key, not needing a newer app (`// requires-app: X.Y.Z`), and for everyone, or a test one for an
/// install named in its `installs`. So a script that needs a newer app comes with the one before it
/// for older apps, and a new script can go to a few installs first.
pub fn save_from_layout(data_dir: &Path, game: &str, layout: &serde_json::Value, install_id: &str) -> bool {
    let entries: Vec<&serde_json::Value> = match &layout["pages"] {
        serde_json::Value::Array(list) => list.iter().collect(),
        v @ serde_json::Value::Object(_) => vec![v],
        _ => return false,
    };
    let mine = |e: &serde_json::Value| -> bool {
        match e["channel"].as_str().unwrap_or("") {
            "" | "stable" => true,
            // (installs are listed by the SHA-256 of their id: the ids themselves aren't published)
            "test" => e["installs"].as_array().is_some_and(|l| l.iter().any(|i| i.as_str().is_some_and(|i| i.eq_ignore_ascii_case(&install_hash(install_id))))),
            _ => false,
        }
    };
    let pick = entries.iter().find_map(|e| {
        let (script, sig) = (e["script"].as_str()?, e["sig"].as_str()?);
        if !mine(e) || !runs_here(script) {
            return None;
        }
        if !signed(script, sig) {
            eprintln!("[pages] a {game} script in the layout update is not signed by VI Translator: ignored");
            return None;
        }
        Some((script, sig))
    });
    let (js, sg) = files(data_dir, game);
    let Some((script, sig)) = pick else {
        // None is for this install now (a test it's no longer in, say): the app's own pages again.
        // (But one that is for it and can't be used — a bad signature, a newer app needed — keeps
        // the last good script rather than leaving the game without pages.)
        if !entries.iter().any(|e| mine(e)) && std::fs::remove_file(&js).is_ok() {
            let _ = std::fs::remove_file(&sg);
            GENERATION.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        return false;
    };
    // (the same script, and its signature kept with it: nothing to do)
    if std::fs::read_to_string(&js).is_ok_and(|old| old == script) && std::fs::read_to_string(&sg).is_ok_and(|old| old.trim() == sig.trim()) {
        return false;
    }
    // each file whole or not at all (a signature that doesn't match its script is never used)
    if crate::config::write_atomic(&js, script.as_bytes()).is_ok() && crate::config::write_atomic(&sg, sig.as_bytes()).is_ok() {
        GENERATION.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    false
}

/// An install id as test lists name it: its SHA-256, in hex.
pub fn install_hash(install_id: &str) -> String {
    use sha2::Digest as _;
    format!("{:x}", sha2::Sha256::digest(install_id.trim().to_lowercase().as_bytes()))
}

/// `// requires-app: X.Y.Z` in a script's first lines: the oldest app version that can run it. A
/// version that isn't written like that ("v1.5") asks for one no app has: the script is not run.
pub fn requires_of(script: &str) -> Option<Vec<u64>> {
    script.lines().take(10).find_map(|l| l.trim().strip_prefix("// requires-app:")).map(|v| {
        let v = v.trim();
        let ok = !v.is_empty() && v.split('.').count() <= 3 && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        if ok { version_parts(v) } else { vec![u64::MAX] }
    })
}

fn version_parts(v: &str) -> Vec<u64> {
    v.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

/// Can this app run the script (it needs no newer app)?
pub fn runs_here(script: &str) -> bool {
    requires_of(script).is_none_or(|need| need <= version_parts(env!("CARGO_PKG_VERSION")))
}

/// Longest a single call may run (a script that loops forever is stopped): script code only.
const CALL_LIMIT_MS: u64 = 250;
/// …and loading the script (it may decode its pictures meanwhile, which doesn't count either).
const LOAD_LIMIT_MS: u64 = 2000;
/// `read_folder` running: a call's script time may be 20 times CALL_LIMIT_MS (a reader compared on a slow
/// emulator ran out of the script's own time, whatever the reader).
static LENIENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Longest a call may take in all, the app's helpers included: past it, helpers answer "nothing" at
/// once and the call is stopped (a loop of slow helper calls would otherwise hold detection up).
const CALL_TOTAL_MS: u64 = 5000;
/// A result bigger than this counts as nothing found.
const MAX_RESULT_BYTES: usize = 2 << 20;
/// Pictures one script may carry (memory).
const MAX_IMAGES: usize = 256;

/// A page a script recognises.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct PageInfo {
    pub id: String,
    /// the profile's switch for it (one the script declares with `pages.option`), or "" (always on)
    pub option: String,
    /// `anyOf`: the switches of its parts, the page looked for while any of them is on (then `option` is
    /// only for apps without `anyOf`)
    pub any_of: Vec<String>,
    /// While it's up (`hold` in the script): keep showing it this long after `same` stops seeing it
    /// (a title that blinks out while the scene fades); 0 = gone at once.
    pub hold_ms: u64,
    /// …but end it straight away once the screen has gone dark.
    pub end_when_dark: bool,
    /// Read it again this often while it's up (new words: a new reason, Yes / No buttons); 0 = never.
    /// The measured places are kept (the translation doesn't jump), only the words change.
    pub reread_ms: u64,
    /// `hold: {follow: "menu", content, buttons}`: followed like the pause menu (see
    /// `screens::menu_rects`): `same` says whether it's still up, `reread` reads it again when its
    /// boxes change; content / buttons are its content area and button row (frame fractions).
    pub follow: String,
    pub content: Option<crate::screens::Rect>,
    pub buttons: Option<crate::screens::Rect>,
    /// `alongside: true`: up beside whatever else is (the game's buttons bottom right), looked for on its own —
    /// not one of the pages that take the screen (the subtitles and the phone go on while it's up). Its
    /// `present` answers `{key}`, which changes when what it shows does: read again only then.
    pub alongside: bool,
}

/// A switch a script declares for its pages (shown in Game pages).
#[derive(Deserialize, serde::Serialize, Clone, Debug, Default)]
#[serde(default)]
pub struct OptionInfo {
    pub id: String,
    /// text, or `{"en": …, "ar": …}`
    pub name: serde_json::Value,
    pub about: serde_json::Value,
    /// on unless the profile says otherwise
    pub on: bool,
    /// an older switch this one comes from (one switch split in several): while the profile hasn't set
    /// this one, it is as the older one is set (else `on`)
    pub inherits: String,
    /// another switch this one takes the place of (`replaces: "pause_menu"`): off while this one is on —
    /// a part of a page translated alone, instead of the whole page
    pub replaces: String,
}

pub struct Pages {
    _rt: Runtime,
    ctx: Context,
    /// when the call in progress must stop: µs of script time since `started` (u64::MAX: none)
    deadline: Arc<AtomicU64>,
    started: Instant,
    pub list: Vec<PageInfo>,
    /// the switches it declares
    pub options: Vec<OptionInfo>,
    /// where the script came from and its version, for the log
    pub origin: String,
    /// its `// pages-version: N`
    pub version: u32,
}

/// Pictures a script carries (`pages.image`), by a key made from their bytes: its own, freed with it.
type Images = Arc<std::sync::Mutex<Vec<(String, Arc<Gray>)>>>;

thread_local! {
    /// The frame (and OCR) of the call in progress, for the helpers.
    static CURRENT: RefCell<Option<(*const FrameData, Option<*const Ocr>)>> = const { RefCell::new(None) };
    /// Time spent in the app's helpers during the call in progress (µs): it doesn't count against the
    /// script's time limit, which is there to stop runaway script code, not slow OCR.
    static NATIVE_US: Cell<u64> = const { Cell::new(0) };
    /// When the call in progress must end in all, helpers included (see CALL_TOTAL_MS).
    static CALL_END: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The script's switches as the profile in use has them (`vi.on`; see `Pages::set_switches`).
    static SWITCHES: RefCell<std::collections::HashMap<String, bool>> = RefCell::new(std::collections::HashMap::new());
}

/// Run one of the app's helpers: its time doesn't count against the script.
fn native<R>(f: impl FnOnce() -> R) -> R {
    let t = Instant::now();
    let out = f();
    NATIVE_US.with(|n| n.set(n.get() + t.elapsed().as_micros() as u64));
    out
}

/// The call in progress has used up its time in all.
fn out_of_time() -> bool {
    CALL_END.with(|e| e.get()).is_some_and(|t| Instant::now() >= t)
}

/// A text helper: "nothing" (`none`) once the call has used up its time, or for text longer than
/// `max` bytes (a page's words are short; this keeps every call quick); else `f`, as app time.
fn text_helper<R>(s: &str, max: usize, none: R, f: impl FnOnce() -> R) -> R {
    if out_of_time() || s.len() > max { none } else { native(f) }
}

/// Run `f`; a panic in it (an app helper's bug) is an error, not the end of the detection thread.
fn guarded<R>(f: impl FnOnce() -> Result<R>) -> Result<R> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(anyhow!("an app helper failed")))
}

/// `// pages-version: N` on the first line (0 if none).
pub fn version_of(script: &str) -> u32 {
    script.lines().next().and_then(|l| l.trim().strip_prefix("// pages-version:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// The script file a layout update saved for a game, and its signature.
pub fn files(data_dir: &Path, game: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    (data_dir.join(format!("pages-{game}.js")), data_dir.join(format!("pages-{game}.js.sig")))
}

/// A downloaded script, if its signature is the app's.
fn downloaded(data_dir: &Path, game: &str) -> Option<String> {
    let (js, sig) = files(data_dir, game);
    let script = std::fs::read_to_string(js).ok()?;
    let sig = std::fs::read_to_string(sig).ok()?;
    // (saved by a newer app, then the app went back a version)
    if !runs_here(&script) {
        return None;
    }
    signed(&script, &sig).then_some(script)
}

/// Check a script's signature (for a layout update, before it's saved). Only a page script counts:
/// its first line is `// pages-version: N` (so nothing else signed with the same key — the text an
/// update's signature signs — can pass for one).
pub fn signed(script: &str, sig: &str) -> bool {
    version_of(script) > 0 && crate::sign::verify(script.as_bytes(), sig.trim(), crate::sign::PUBLIC_KEY).is_ok()
}

impl Pages {
    /// The pages script for a game: the downloaded one if it's signed and newer than the app's own.
    pub fn for_game(game: &str, data_dir: &Path) -> Option<Pages> {
        let own = built_in(game);
        let got = downloaded(data_dir, game);
        let (script, origin) = match (own, got) {
            (Some(o), Some(d)) if version_of(&d) > version_of(o) => (d, "downloaded"),
            (Some(o), _) => (o.to_string(), "built in"),
            (None, Some(d)) => (d, "downloaded"),
            (None, None) => return None,
        };
        match Pages::load(&script) {
            Ok(mut p) => {
                p.version = version_of(&script);
                p.origin = format!("{origin}, version {}", p.version);
                Some(p)
            }
            Err(e) => {
                eprintln!("[pages] {game} script ({origin}) failed to load: {e:#}");
                // a broken download must not take the app's own pages away
                (origin == "downloaded").then(|| own.and_then(|o| Pages::load(o).ok())).flatten()
            }
        }
    }

    /// Start the engine with a script.
    pub fn load(script: &str) -> Result<Pages> {
        let rt = Runtime::new()?;
        rt.set_memory_limit(32 * 1024 * 1024);
        rt.set_max_stack_size(512 * 1024);
        let started = Instant::now();
        let deadline = Arc::new(AtomicU64::new(u64::MAX));
        let d = deadline.clone();
        rt.set_interrupt_handler(Some(Box::new(move || {
            let script_us = (started.elapsed().as_micros() as u64).saturating_sub(NATIVE_US.with(|n| n.get()));
            script_us > d.load(Ordering::Relaxed) || out_of_time()
        })));
        let ctx = Context::full(&rt)?;
        let pages = Pages { _rt: rt, ctx, deadline, started, list: Vec::new(), options: Vec::new(), origin: String::new(), version: 0 };
        let images: Images = Default::default();
        pages.arm_for(LOAD_LIMIT_MS);
        let list = guarded(|| pages.ctx.with(|ctx| -> Result<(String, String)> {
            let g = ctx.globals();
            g.set("__w", Function::new(ctx.clone(), || with_frame(|f, _| f.w).unwrap_or(0))?)?;
            g.set("__h", Function::new(ctx.clone(), || with_frame(|f, _| f.h).unwrap_or(0))?)?;
            g.set("__pixels", Function::new(ctx.clone(), |rect: String, opts: String| helper_pixels(&rect, &opts))?)?;
            g.set("__ocr", Function::new(ctx.clone(), |rect: String, opts: String| helper_ocr(&rect, &opts))?)?;
            g.set("__profile", Function::new(ctx.clone(), |rect: String, opts: String| helper_profile(&rect, &opts))?)?;
            g.set("__run", Function::new(ctx.clone(), |rect: String, opts: String| helper_run(&rect, &opts))?)?;
            g.set("__mean", Function::new(ctx.clone(), |rect: String, opts: String| helper_mean(&rect, &opts))?)?;
            g.set("__blobs", Function::new(ctx.clone(), |rect: String, opts: String| helper_blobs(&rect, &opts))?)?;
            g.set("__icon", Function::new(ctx.clone(), |rect: String, thr: f64| helper_icon(&rect, thr))?)?;
            g.set("__game_icon_at", Function::new(ctx.clone(), |rect: String| helper_game_icon_at(&rect))?)?;
            g.set("__game_icon_scores", Function::new(ctx.clone(), |rect: String| helper_game_icon_scores(&rect))?)?;
            // (text helpers: bounded input, and "nothing" once the call is out of time, like the frame helpers)
            g.set("__letters", Function::new(ctx.clone(), |s: String| text_helper(&s, 4096, String::new(), || crate::screens::letters(&s)))?)?;
            g.set("__lang", Function::new(ctx.clone(), || crate::screens::words_lang())?)?;
            g.set("__game_icon", Function::new(ctx.clone(), |name: String| crate::game_icons::data_url(&name).unwrap_or("").to_string())?)?;
            g.set("__similar", Function::new(ctx.clone(), |a: String, b: String| {
                text_helper(&a, 4096, false, || b.len() <= 4096 && ocr::similar(&a, &b))
            })?)?;
            g.set("__button_word", Function::new(ctx.clone(), |read: String| text_helper(&read, 256, "null".to_string(), || helper_button_word(&read)))?)?;
            g.set("__runs", Function::new(ctx.clone(), |rect: String, opts: String| helper_runs(&rect, &opts))?)?;
            g.set("__median", Function::new(ctx.clone(), |rect: String, opts: String| helper_median(&rect, &opts))?)?;
            g.set("__contrast", Function::new(ctx.clone(), |rect: String, against: String, share: f64| helper_contrast(&rect, &against, share))?)?;
            let imgs = images.clone();
            // (a 512 x 512 picture is well under 2 MB of base64)
            g.set("__image_add", Function::new(ctx.clone(), move |png: String| text_helper(&png, 2 << 20, String::new(), || image_add(&imgs, &png)))?)?;
            let imgs = images.clone();
            g.set("__find", Function::new(ctx.clone(), move |rect: String, key: String, opts: String| helper_find(&imgs, &rect, &key, &opts))?)?;
            g.set("__sig", Function::new(ctx.clone(), |rect: String| helper_sig(&rect))?)?;
            g.set("__same", Function::new(ctx.clone(), |rect: String, sig: String| helper_same(&rect, &sig))?)?;
            g.set("__letter_height", Function::new(ctx.clone(), |rect: String| helper_letter_height(&rect))?)?;
            g.set("__tab_word", Function::new(ctx.clone(), |read: String| {
                text_helper(&read, 256, "null".to_string(), || {
                    crate::screens::tab_words().iter().find(|(e, _)| *e == read).map(|(e, a)| serde_json::json!([e, a]).to_string()).unwrap_or_else(|| "null".into())
                })
            })?)?;
            g.set("__menu_item_word", Function::new(ctx.clone(), |read: String| {
                text_helper(&read, 256, "null".to_string(), || {
                    crate::screens::menu_item_word(&read).map(|(e, a)| serde_json::json!([e, a]).to_string()).unwrap_or_else(|| "null".into())
                })
            })?)?;
            g.set("__switch_on", Function::new(ctx.clone(), |id: String| SWITCHES.with(|s| s.borrow().get(&id).copied().unwrap_or(true)))?)?;
            g.set("__fix_contractions", Function::new(ctx.clone(), |s: String| text_helper(&s, 4096, s.clone(), || ocr::fix_contractions(&s)))?)?;
            ctx.eval::<(), _>(PRELUDE).map_err(|e| js_error(&ctx, e))?;
            ctx.eval::<(), _>(script).map_err(|e| js_error(&ctx, e))?;
            let list: String = ctx.eval("__list()").map_err(|e| js_error(&ctx, e))?;
            let options: String = ctx.eval("__option_list()").map_err(|e| js_error(&ctx, e))?;
            Ok((list, options))
        }));
        pages.disarm();
        let (list, options) = list?;
        let mut pages = pages;
        pages.list = serde_json::from_str(&list).context("the page list")?;
        pages.options = serde_json::from_str(&options).context("the switches")?;
        Ok(pages)
    }

    /// Time limits for a call: CALL_LIMIT_MS of script code, CALL_TOTAL_MS in all.
    fn arm(&self) {
        // (`read_folder`, comparing readers on a slow device or emulator: the script's own time isn't what's measured)
        self.arm_for(if LENIENT.load(Ordering::Relaxed) { CALL_LIMIT_MS * 20 } else { CALL_LIMIT_MS });
    }
    fn arm_for(&self, limit_ms: u64) {
        NATIVE_US.with(|n| n.set(0));
        CALL_END.with(|e| e.set(Some(Instant::now() + Duration::from_millis(CALL_TOTAL_MS.max(limit_ms)))));
        self.deadline.store(self.started.elapsed().as_micros() as u64 + limit_ms * 1000, Ordering::Relaxed);
    }
    fn disarm(&self) {
        self.deadline.store(u64::MAX, Ordering::Relaxed);
        CALL_END.with(|e| e.set(None));
    }

    /// Call `page.<func>(frame, arg)`; its result as JSON (null when the page has no such function,
    /// or on any error — a failing script just finds nothing).
    fn call(&self, id: &str, func: &str, frame: &FrameData, ocr: Option<&Ocr>, arg: &serde_json::Value) -> serde_json::Value {
        // (a picture taller than 1080p, a 1440p or 4K window or upscaler, is given to the script at 1080p:
        // the scripts are tuned on 1080p pictures, and their results are fractions of the frame)
        let scaled = script_frame(frame);
        let frame: &FrameData = scaled.as_deref().unwrap_or(frame);
        CURRENT.with(|c| *c.borrow_mut() = Some((frame as *const _, ocr.map(|o| o as *const _))));
        self.arm();
        let out = guarded(|| {
            self.ctx.with(|ctx| -> Result<String> {
                let call: Function = ctx.globals().get("__call")?;
                let out = call.call((id, func, arg.to_string())).map_err(|e| js_error(&ctx, e));
                // promise jobs an async helper left behind (the answer itself can't be one): run them
                // now, within the time limit (a chain of them that goes on is stopped by it), rather than
                // let them pile up; a job that fails is dropped with its error
                let _ = ctx.drain_jobs();
                out
            })
        });
        self.disarm();
        CURRENT.with(|c| *c.borrow_mut() = None);
        match out {
            Ok(json) if json.len() > MAX_RESULT_BYTES => {
                if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                    eprintln!("[pages] {id}.{func}: a result of {} bytes: ignored", json.len());
                }
                serde_json::Value::Null
            }
            Ok(json) => serde_json::from_str(&json).unwrap_or(serde_json::Value::Null),
            Err(e) => {
                if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                    eprintln!("[pages] {id}.{func}: {e:#}");
                }
                serde_json::Value::Null
            }
        }
    }

    /// Is the page on screen? Whatever `present` found (handed on to `read`), or None.
    pub fn present(&self, id: &str, frame: &FrameData, ocr: &Ocr) -> Option<serde_json::Value> {
        Some(self.call(id, "present", frame, Some(ocr), &serde_json::Value::Null)).filter(|v| !v.is_null() && v != &serde_json::Value::Bool(false))
    }

    /// Read the page into a layout the overlay draws.
    pub fn read(&self, id: &str, frame: &FrameData, ocr: &Ocr, found: &serde_json::Value) -> Option<ScreenLayout> {
        // (the page's text read with the reader its switch is set to: the system's by default, the parts that ask
        // for the accurate one with it — `accurate`)
        let v = self.call(id, "read", frame, Some(self.reader_for(id, ocr)), found);
        self.to_layout(id, "read", frame, v)
    }

    /// What `read` / `reread` returned, as a layout: None for nothing (null), something that isn't a
    /// layout, or a layout with nothing to show (it would only hide the subtitles).
    fn to_layout(&self, id: &str, func: &str, frame: &FrameData, v: serde_json::Value) -> Option<ScreenLayout> {
        if v.is_null() {
            return None;
        }
        let mut l: ScreenLayout = match serde_json::from_value(v) {
            Ok(l) => l,
            Err(e) => {
                if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                    eprintln!("[pages] {id}.{func}: not a layout: {e}");
                }
                return None;
            }
        };
        crate::screens::limit(&mut l);
        // (Gamefa: the pause menu with none of its parts read is still the pause menu: up, so it isn't read again every round and
        // the areas aren't read off it)
        if crate::screens::is_blank(&l) && id != "gta6_pause" {
            if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                eprintln!("[pages] {id}.{func}: a layout with nothing to show: ignored");
            }
            return None;
        }
        self.stamp(id, &mut l);
        crate::screens::take_sigs(frame, &mut l);
        Some(l)
    }

    /// A layout the script read: its id, and how it's followed.
    fn stamp(&self, id: &str, l: &mut ScreenLayout) {
        l.id = id.to_string();
        if let Some(info) = self.info(id).filter(|i| !i.follow.is_empty()) {
            l.follow = info.follow.clone();
            l.content_rect = l.content_rect.take().or_else(|| info.content.clone());
            l.buttons_rect = l.buttons_rect.take().or_else(|| info.buttons.clone());
        }
    }

    /// Is the picture this script's game? Its `recognize`, else any of its pages on screen.
    pub fn recognize(&self, frame: &FrameData, ocr: &Ocr) -> bool {
        if self.probe("__has_recognizer()") {
            return self.call("", "recognize", frame, Some(ocr), &serde_json::Value::Null).as_bool() == Some(true);
        }
        self.list.iter().any(|p| self.present(&p.id, frame, ocr).is_some())
    }

    /// The page went (`ended(f)` in the script, to forget what it kept about it).
    pub fn ended(&self, id: &str, frame: &FrameData) {
        if self.can(id, "ended") {
            self.call(id, "ended", frame, None, &serde_json::Value::Null);
        }
    }

    /// Read a page that's up again, quickly (`reread(f, {old, unchanged})` in the script): None if
    /// the script has no `reread` or found nothing.
    pub fn reread(&self, id: &str, frame: &FrameData, ocr: &Ocr, old: &ScreenLayout) -> Option<ScreenLayout> {
        let arg = serde_json::json!({ "old": old, "unchanged": crate::screens::unchanged(frame, old) });
        let v = self.call(id, "reread", frame, Some(self.reader_for(id, ocr)), &arg);
        self.to_layout(id, "reread", frame, v)
    }

    pub fn can(&self, id: &str, func: &str) -> bool {
        self.has(id) && self.probe(&format!("(() => {{ const p = __pages.get({}); return !!p && typeof p[{}] === 'function'; }})()", serde_json::json!(id), serde_json::json!(func)))
    }

    /// A quick yes / no from the script, under the call's time limits: what it touches (a page's
    /// getter, a Proxy, a replaced Map.prototype.get) is script code too. False on any error.
    fn probe(&self, src: &str) -> bool {
        self.arm();
        let out = guarded(|| {
            Ok(self.ctx.with(|ctx| match ctx.eval::<bool, _>(src) {
                Ok(b) => b,
                Err(e) => {
                    let _ = js_error(&ctx, e); // (takes the exception, so none is left pending)
                    false
                }
            }))
        })
        .unwrap_or(false);
        self.disarm();
        out
    }

    /// While the page is up: is it still the same page? None if the script doesn't say.
    pub fn same(&self, id: &str, frame: &FrameData, ocr: &Ocr, old: &ScreenLayout) -> Option<bool> {
        self.call(id, "same", frame, Some(ocr), &serde_json::to_value(old).ok()?).as_bool()
    }

    pub fn has(&self, id: &str) -> bool {
        self.list.iter().any(|p| p.id == id)
    }

    pub fn info(&self, id: &str) -> Option<&PageInfo> {
        self.list.iter().find(|p| p.id == id)
    }

    /// Is a switch on in the profile? The app's own switches as the profile has them; one the script
    /// declares as the profile set it, else the script's default — and off, whatever it's set to, while a
    /// switch that replaces it is on.
    pub fn switch_on(&self, opts: &crate::config::ProfileOpts, option: &str) -> bool {
        option.is_empty() || (option_on(&self.options, &opts.more, option) && !self.replaced(opts, option))
    }

    /// Is a switch replaced by another that's on (`replaces`)? Its page isn't looked for then, whatever
    /// its parts (`anyOf`) are set to: "Brief text only" instead of the whole pause menu.
    fn replaced(&self, opts: &crate::config::ProfileOpts, option: &str) -> bool {
        !option.is_empty() && self.options.iter().any(|o| o.replaces == option && o.id != option && option_on(&self.options, &opts.more, &o.id))
    }

    /// Is the page looked for? With `anyOf`: while any of its parts' switches is on; else its `option`.
    /// The reader page `id` is read with: as its switches are set (Game pages), see `Ocr::for_page`.
    fn reader_for<'a>(&self, id: &str, ocr: &'a Ocr) -> &'a Ocr {
        let switches: Vec<&str> = match self.info(id) {
            Some(i) if !i.any_of.is_empty() => i.any_of.iter().map(String::as_str).collect(),
            Some(i) if !i.option.is_empty() => vec![i.option.as_str()],
            _ => vec![id],
        };
        ocr.for_page(&switches)
    }

    pub fn page_on(&self, opts: &crate::config::ProfileOpts, page: &PageInfo) -> bool {
        if self.replaced(opts, &page.option) {
            false
        } else if page.any_of.is_empty() {
            self.switch_on(opts, &page.option)
        } else {
            page.any_of.iter().any(|id| self.switch_on(opts, id))
        }
    }

    /// The profile's switches, for the script's `vi.on` in the calls that follow (on this thread).
    pub fn set_switches(&self, opts: &crate::config::ProfileOpts) {
        SWITCHES.with(|s| {
            let mut s = s.borrow_mut();
            s.clear();
            for o in &self.options {
                s.insert(o.id.clone(), option_on(&self.options, &opts.more, &o.id));
            }
        });
    }
}

/// A switch as the profile has it (`more`): as the player set it; else, for one that `inherits` an older
/// switch, as that one is set; else the script's default (on for one the script doesn't declare).
pub fn option_on(options: &[OptionInfo], more: &std::collections::BTreeMap<String, bool>, id: &str) -> bool {
    // (down the chain of older switches, a few at most: the map's index from the map, the map from the pause menu)
    let mut id = id;
    for _ in 0..4 {
        if let Some(&on) = more.get(id) {
            return on;
        }
        match options.iter().find(|o| o.id == id) {
            Some(o) if !o.inherits.is_empty() && o.inherits != o.id => match options.iter().find(|x| x.id == o.inherits) {
                // (an older switch the script declares: as it is set, or as its own older one is)
                Some(_) => id = &o.inherits,
                // (one it no longer declares: as set, else this one's default)
                None => return more.get(&o.inherits).copied().unwrap_or(o.on),
            },
            Some(o) => return o.on,
            None => return true,
        }
    }
    options.iter().find(|o| o.id == id).map_or(true, |o| o.on)
}

/// The JavaScript side of the helpers and the page registry.
const PRELUDE: &str = r#"
const __pages = new Map();
const __options = new Map();
const __images = new Map();
let __recognizer = null;
// page functions answer at once: an async one would only ever give a promise
const __not_async = (fn, what) => {
  if (typeof fn === "function" && /Async|Generator/.test(Object.prototype.toString.call(fn))) throw new Error(what + " can't be async: a page function returns its answer");
};
globalThis.pages = Object.freeze({
  image(name, png) {
    const key = __image_add(String(png || ""));
    if (!key) throw new Error("not a PNG picture: " + name);
    __images.set(String(name), key);
  },
  recognize(fn) {
    if (typeof fn !== "function") throw new Error("recognize needs a function");
    __not_async(fn, "recognize");
    __recognizer = fn;
  },
  add(p) {
    if (!p || typeof p.id !== "string" || !p.id) throw new Error("a page needs an id");
    for (const k of ["present", "read", "reread", "same", "ended"]) __not_async(p[k], p.id + "." + k);
    __pages.set(p.id, p);
  },
  option(o) {
    if (!o || typeof o.id !== "string" || !/^[a-z0-9_]{1,32}$/.test(o.id)) throw new Error("a switch needs an id (a-z, 0-9, _)");
    const text = (v) => (typeof v === "string" ? v : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).filter(([, t]) => typeof t === "string")) : "");
    const inherits = typeof o.inherits === "string" && /^[a-z0-9_]{1,32}$/.test(o.inherits) ? o.inherits : "";
    __options.set(o.id, { id: o.id, name: text(o.name) || o.id, about: text(o.about), on: o.on !== false, inherits, replaces: typeof o.replaces === "string" ? o.replaces : "" });
  },
});
function __frame() {
  const w = __w(), h = __h();
  return Object.freeze({
    w, h,
    pixels: (r, o) => JSON.parse(__pixels(JSON.stringify(r), JSON.stringify(o || {}))),
    profile: (r, o) => JSON.parse(__profile(JSON.stringify(r), JSON.stringify(o || {}))),
    run: (r, o) => __run(JSON.stringify(r), JSON.stringify(o || {})),
    mean: (r, o) => __mean(JSON.stringify(r), JSON.stringify(o || {})),
    blobs: (r, o) => JSON.parse(__blobs(JSON.stringify(r), JSON.stringify(o || {}))),
    ocr: (r, o) => JSON.parse(__ocr(JSON.stringify(r), JSON.stringify(o || {}))),
    icon: (r, threshold) => __icon(JSON.stringify(r), threshold ?? 140) || null,
    // which of the game's icons the app carries is there ("X", "L2" …), or "" (then f.icon cuts it)
    gameIconAt: (r) => __game_icon_at(JSON.stringify(r)),
    // the carried icons most like the picture there, best first: [[name, score], …]
    gameIconScores: (r) => JSON.parse(__game_icon_scores(JSON.stringify(r))),
    runs: (r, o) => JSON.parse(__runs(JSON.stringify(r), JSON.stringify(o || {}))),
    median: (r, o) => JSON.parse(__median(JSON.stringify(r), JSON.stringify(o || {}))),
    contrast: (r, against, share) => JSON.parse(__contrast(JSON.stringify(r), JSON.stringify(against), share ?? 0.125)),
    letterHeight: (r) => __letter_height(JSON.stringify(r)),
    sig: (r) => __sig(JSON.stringify(r)),
    find: (r, name, o) => JSON.parse(__find(JSON.stringify(r), __images.get(String(name)) || "", JSON.stringify(o || {}))),
    same: (r, sig) => __same(JSON.stringify(r), String(sig || "")),
    box: (x, y, bw, bh) => ({ x: x / w, y: y / h, w: bw / w, h: bh / h }),
  });
}
// text and the game's word lists (built in, plus layout updates)
globalThis.vi = Object.freeze({
  letters: (s) => __letters(String(s)),
  // the language the player translates into ("ar", "fr" …): for words a script translates itself
  lang: () => __lang(),
  // the game's controller icon by name ("X", "L2", "DPAD-UP" …), carried by the app: a PNG data URL, or ""
  gameIcon: (name) => __game_icon(String(name)),
  similar: (a, b) => __similar(String(a), String(b)),
  buttonWord: (read) => JSON.parse(__button_word(String(read))),
  tabWord: (read) => JSON.parse(__tab_word(String(read))),
  menuItemWord: (read) => JSON.parse(__menu_item_word(String(read))),
  fixContractions: (s) => __fix_contractions(String(s)),
  // is the player's switch on ("pause_map")? (one the script doesn't declare: on)
  on: (id) => __switch_on(String(id)),
});
globalThis.__list = () => JSON.stringify([...__pages.values()].map((p) => ({
  id: p.id, option: p.option || "", any_of: Array.isArray(p.anyOf) ? p.anyOf.filter((x) => typeof x === "string") : [],
  hold_ms: (p.hold && p.hold.ms) || 0, end_when_dark: !!(p.hold && p.hold.endWhenDark), reread_ms: (p.hold && p.hold.rereadMs) || 0,
  follow: (p.hold && p.hold.follow) || "", content: (p.hold && p.hold.content) || null, buttons: (p.hold && p.hold.buttons) || null,
  alongside: !!p.alongside,
})));
globalThis.__option_list = () => JSON.stringify([...__options.values()]);
globalThis.__has_recognizer = () => !!__recognizer;
globalThis.__call = (id, fn, arg) => {
  const answer = (r) => {
    if (r && (typeof r === "object" || typeof r === "function") && typeof r.then === "function") throw new Error((id || "recognize") + "." + fn + " returned a promise");
    return r;
  };
  if (id === "" && fn === "recognize") return JSON.stringify(__recognizer ? !!answer(__recognizer(__frame())) : null);
  const p = __pages.get(id);
  if (!p || typeof p[fn] !== "function") return "null";
  const r = answer(p[fn](__frame(), JSON.parse(arg)));
  // (a layout is an object)
  if ((fn === "read" || fn === "reread") && (typeof r !== "object" || r === null || Array.isArray(r))) return "null";
  return JSON.stringify(r === undefined ? null : r);
};
// what the app calls stays the app's
for (const k of ["__call", "__list", "__option_list", "__has_recognizer"]) {
  Object.defineProperty(globalThis, k, { value: globalThis[k], writable: false, configurable: false, enumerable: false });
}
"#;

/// A script error with its message (QuickJS keeps the exception aside).
fn js_error(ctx: &rquickjs::Ctx, e: rquickjs::Error) -> anyhow::Error {
    if let rquickjs::Error::Exception = e {
        let ex = ctx.catch();
        let msg = ex.as_exception().map(|x| format!("{}", x.message().unwrap_or_default())).unwrap_or_else(|| format!("{ex:?}"));
        return anyhow!("script error: {msg}");
    }
    anyhow!("{e}")
}

fn with_frame<R>(f: impl FnOnce(&FrameData, Option<&Ocr>) -> R) -> Option<R> {
    // (the call has used up its time: helpers answer "nothing" at once, and the script is stopped
    // at its next check)
    if out_of_time() {
        return None;
    }
    native(|| {
        CURRENT.with(|c| {
            let cur = *c.borrow();
            // (set only for the duration of a `Pages::call`, which holds both alive)
            cur.map(|(frame, ocr)| unsafe { f(&*frame, ocr.map(|o| &*o)) })
        })
    })
}

#[derive(Deserialize)]
struct PxRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A rectangle in frame pixels, inside the frame: x0, y0, x1, y1 (exclusive).
fn clamp_rect(r: &PxRect, fw: u32, fh: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = r.x.max(0.0).min(fw as f64) as u32;
    let y0 = r.y.max(0.0).min(fh as f64) as u32;
    let x1 = (r.x + r.w).max(0.0).min(fw as f64) as u32;
    let y1 = (r.y + r.h).max(0.0).min(fh as f64) as u32;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Which pixels count: every given range must hold. `bright` is the brightest channel, `low` the
/// darkest, `spread` brightest − darkest; `rg`, `rb`, `gb` are channel differences (r − g …);
/// `near` + `tol`: within `tol` of a colour.
#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct Rule {
    r: Option<[i32; 2]>,
    g: Option<[i32; 2]>,
    b: Option<[i32; 2]>,
    bright: Option<[i32; 2]>,
    low: Option<[i32; 2]>,
    spread: Option<[i32; 2]>,
    rg: Option<[i32; 2]>,
    rb: Option<[i32; 2]>,
    gb: Option<[i32; 2]>,
    near: Option<[i32; 3]>,
    tol: Option<i32>,
}

impl Rule {
    fn ok(&self, r: i32, g: i32, b: i32) -> bool {
        let inr = |v: i32, range: &Option<[i32; 2]>| range.is_none_or(|[lo, hi]| v >= lo && v <= hi);
        let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
        inr(r, &self.r)
            && inr(g, &self.g)
            && inr(b, &self.b)
            && inr(hi, &self.bright)
            && inr(lo, &self.low)
            && inr(hi - lo, &self.spread)
            && inr(r - g, &self.rg)
            && inr(r - b, &self.rb)
            && inr(g - b, &self.gb)
            && self.near.is_none_or(|[nr, ng, nb]| {
                let t = self.tol.unwrap_or(24);
                (r - nr).abs() <= t && (g - ng).abs() <= t && (b - nb).abs() <= t
            })
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PxOpts {
    step: Option<u32>,
    /// also the median colour of the matching pixels
    median: bool,
    /// profile: "rows" (one count per sampled row) or "cols"
    axis: Option<String>,
    /// blobs: columns this far apart (or less) belong to the same blob
    gap: Option<u32>,
    #[serde(flatten)]
    rule: Rule,
}

/// The picture as the scripts see it: frames taller than `SCRIPT_H` scaled down to it (None: as it is).
/// The last one is kept, so the pages that look at the same frame scale it once.
const SCRIPT_H: u32 = 1080;

fn script_frame(f: &FrameData) -> Option<std::sync::Arc<FrameData>> {
    thread_local! {
        static LAST: std::cell::RefCell<Option<((u64, u32, u32, usize), std::sync::Arc<FrameData>)>> = const { std::cell::RefCell::new(None) };
    }
    if f.h <= SCRIPT_H + SCRIPT_H / 9 || f.w == 0 || f.rgba.len() < (f.w * f.h * 4) as usize {
        return None;
    }
    let key = (f.seq, f.w, f.h, f.rgba.as_ptr() as usize);
    if let Some(hit) = LAST.with(|l| l.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, s)| s.clone())) {
        return Some(hit);
    }
    let h = SCRIPT_H;
    let w = ((f.w as u64 * h as u64) / f.h as u64).max(1) as u32;
    let img = image::RgbaImage::from_raw(f.w, f.h, f.rgba[..(f.w * f.h * 4) as usize].to_vec())?;
    let small = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
    let out = std::sync::Arc::new(FrameData { w, h, rgba: small.into_raw(), seq: f.seq });
    LAST.with(|l| *l.borrow_mut() = Some((key, out.clone())));
    Some(out)
}

fn px(f: &FrameData, x: u32, y: u32) -> (i32, i32, i32) {
    let i = ((y * f.w + x) * 4) as usize;
    (f.rgba[i] as i32, f.rgba[i + 1] as i32, f.rgba[i + 2] as i32)
}

fn parse(rect: &str, opts: &str) -> Option<(PxRect, PxOpts)> {
    Some((serde_json::from_str(rect).ok()?, serde_json::from_str(opts).ok()?))
}

/// `f.pixels(rect, {step, median, ...rule})`: how many sampled pixels match, their box (and median colour).
fn helper_pixels(rect: &str, opts: &str) -> String {
    const NONE: &str = r#"{"count":0,"box":null,"median":null}"#;
    let Some((r, o)) = parse(rect, opts) else { return NONE.into() };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return NONE.to_string() };
        let step = o.step.unwrap_or(1).clamp(1, 64) as usize;
        let (mut count, mut bx0, mut by0, mut bx1, mut by1) = (0u64, u32::MAX, u32::MAX, 0u32, 0u32);
        let (mut rs, mut gs, mut bs) = (Vec::new(), Vec::new(), Vec::new());
        for y in (y0..y1).step_by(step) {
            for x in (x0..x1).step_by(step) {
                let (pr, pg, pb) = px(f, x, y);
                if o.rule.ok(pr, pg, pb) {
                    count += 1;
                    (bx0, by0, bx1, by1) = (bx0.min(x), by0.min(y), bx1.max(x), by1.max(y));
                    if o.median {
                        rs.push(pr);
                        gs.push(pg);
                        bs.push(pb);
                    }
                }
            }
        }
        let bx = (count > 0).then(|| serde_json::json!({ "x": bx0, "y": by0, "w": bx1 - bx0 + 1, "h": by1 - by0 + 1 }));
        let med = |v: &mut Vec<i32>| {
            v.sort_unstable();
            v[v.len() / 2]
        };
        let median = (!rs.is_empty()).then(|| serde_json::json!({ "r": med(&mut rs), "g": med(&mut gs), "b": med(&mut bs) }));
        serde_json::json!({ "count": count, "box": bx, "median": median }).to_string()
    })
    .unwrap_or_else(|| NONE.into())
}

/// `f.profile(rect, {axis: "rows" | "cols", step, ...rule})`: matching pixels per sampled row (or column).
fn helper_profile(rect: &str, opts: &str) -> String {
    let Some((r, o)) = parse(rect, opts) else { return "[]".into() };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return "[]".to_string() };
        let step = o.step.unwrap_or(1).clamp(1, 64) as usize;
        let cols = o.axis.as_deref() == Some("cols");
        let counts: Vec<u32> = if cols {
            (x0..x1).step_by(step).map(|x| (y0..y1).step_by(step).filter(|&y| { let (a, b, c) = px(f, x, y); o.rule.ok(a, b, c) }).count() as u32).collect()
        } else {
            (y0..y1).step_by(step).map(|y| (x0..x1).step_by(step).filter(|&x| { let (a, b, c) = px(f, x, y); o.rule.ok(a, b, c) }).count() as u32).collect()
        };
        serde_json::to_string(&counts).unwrap_or_else(|_| "[]".into())
    })
    .unwrap_or_else(|| "[]".into())
}

/// `f.run(rect, rule)`: the longest unbroken row of matching pixels, over the rect's rows.
fn helper_run(rect: &str, opts: &str) -> u32 {
    let Some((r, o)) = parse(rect, opts) else { return 0 };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return 0 };
        let mut best = 0u32;
        for y in y0..y1 {
            let mut run = 0u32;
            for x in x0..x1 {
                let (a, b, c) = px(f, x, y);
                if o.rule.ok(a, b, c) {
                    run += 1;
                    best = best.max(run);
                } else {
                    run = 0;
                }
            }
        }
        best
    })
    .unwrap_or(0)
}

/// `f.mean(rect, {step})`: the average brightness (brightest channel) of the sampled pixels.
fn helper_mean(rect: &str, opts: &str) -> f64 {
    let Some((r, o)) = parse(rect, opts) else { return 0.0 };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return 0.0 };
        let step = o.step.unwrap_or(1).clamp(1, 64) as usize;
        let (mut sum, mut n) = (0u64, 0u64);
        for y in (y0..y1).step_by(step) {
            for x in (x0..x1).step_by(step) {
                let (a, b, c) = px(f, x, y);
                sum += a.max(b).max(c) as u64;
                n += 1;
            }
        }
        if n == 0 { 0.0 } else { (sum / n) as f64 }
    })
    .unwrap_or(0.0)
}

/// `f.blobs(rect, {gap, ...rule})`: shapes side by side on a line (words, icons): columns holding a
/// matching pixel, grouped when at most `gap` columns apart; each with its own height. Left to right.
fn helper_blobs(rect: &str, opts: &str) -> String {
    let Some((r, o)) = parse(rect, opts) else { return "[]".into() };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return "[]".to_string() };
        let on = |x: u32, y: u32| { let (a, b, c) = px(f, x, y); o.rule.ok(a, b, c) };
        let max_gap = o.gap.unwrap_or(3);
        let col_on: Vec<bool> = (x0..x1).map(|x| (y0..y1).any(|y| on(x, y))).collect();
        let mut out = Vec::new();
        let close = |s: u32, e: u32, out: &mut Vec<serde_json::Value>| {
            let ys: Vec<u32> = (y0..y1).filter(|&y| (s..=e).any(|x| on(x, y))).collect();
            if let (Some(&t), Some(&b)) = (ys.first(), ys.last()) {
                out.push(serde_json::json!({ "x": s, "y": t, "w": e - s + 1, "h": b - t + 1 }));
            }
        };
        let (mut start, mut end, mut gap): (Option<u32>, u32, u32) = (None, 0, 0);
        for (i, &c) in col_on.iter().enumerate() {
            let x = x0 + i as u32;
            if c {
                start.get_or_insert(x);
                end = x;
                gap = 0;
            } else if let Some(s) = start {
                gap += 1;
                if gap > max_gap {
                    close(s, end, &mut out);
                    start = None;
                }
            }
        }
        if let Some(s) = start {
            close(s, end, &mut out);
        }
        serde_json::to_string(&out).unwrap_or_else(|_| "[]".into())
    })
    .unwrap_or_else(|| "[]".into())
}

/// `f.icon(rect, threshold)`: a picture of a button icon (PNG data URL) for the overlay's replica.
fn helper_icon(rect: &str, thr: f64) -> Option<String> {
    let r: PxRect = serde_json::from_str(rect).ok()?;
    with_frame(|f, _| {
        // a margin around it (the icon cut-out pads by 2), then the icon's box inside that
        let m = 4.0;
        let outer = PxRect { x: r.x - m, y: r.y - m, w: r.w + 2.0 * m, h: r.h + 2.0 * m };
        let (x0, y0, x1, y1) = clamp_rect(&outer, f.w, f.h)?;
        let (cw, ch) = (x1 - x0, y1 - y0);
        let mut rgba = Vec::with_capacity((cw * ch * 4) as usize);
        for y in y0..y1 {
            let s = ((y * f.w + x0) * 4) as usize;
            rgba.extend_from_slice(&f.rgba[s..s + (cw * 4) as usize]);
        }
        let c = Crop { w: cw, h: ch, rgba };
        let inner = ((r.x as u32).saturating_sub(x0), (r.y as u32).saturating_sub(y0), r.w as u32, r.h as u32);
        ocr::icon_png(&c, inner, thr.clamp(0.0, 255.0) as u8)
    })
    .flatten()
}

/// `f.gameIconAt(rect)`: the name of the game's icon the app carries that is there ("X", "L2" …), or "".
/// `f.gameIconScores(rect)`: the carried icons most like the picture there, best first: `[[name, score], …]` (3).
fn helper_game_icon_scores(rect: &str) -> String {
    let Ok(r) = serde_json::from_str::<PxRect>(rect) else { return "[]".into() };
    with_frame(|f, _| {
        let (x, y) = (r.x.max(0.0) as u32, r.y.max(0.0) as u32);
        let pic = crate::game_icons::Picture { w: f.w, h: f.h, rgba: &f.rgba };
        let s = crate::game_icons::ranked(&pic, (x, y, r.w.max(0.0) as u32, r.h.max(0.0) as u32)).unwrap_or_default();
        serde_json::to_string(&s.iter().take(3).map(|(n, v)| (n, (*v * 1000.0).round() / 1000.0)).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
    })
    .unwrap_or_else(|| "[]".into())
}

fn helper_game_icon_at(rect: &str) -> String {
    let Ok(r) = serde_json::from_str::<PxRect>(rect) else { return String::new() };
    with_frame(|f, _| {
        let (x, y) = (r.x.max(0.0) as u32, r.y.max(0.0) as u32);
        let pic = crate::game_icons::Picture { w: f.w, h: f.h, rgba: &f.rgba };
        crate::game_icons::identify(&pic, (x, y, r.w.max(0.0) as u32, r.h.max(0.0) as u32)).unwrap_or("").to_string()
    })
    .unwrap_or_default()
}

/// A picture a script carries (`pages.image`): grey levels.
struct Gray {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

/// Add a picture to a script's store; its key, or "" if it isn't a small picture (or the script
/// has too many).
fn image_add(images: &Images, png_b64: &str) -> String {
    use base64::Engine as _;
    use sha2::Digest as _;
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(png_b64.trim()) else { return String::new() };
    let key = format!("{:x}", sha2::Sha256::digest(&bytes));
    {
        let all = images.lock().unwrap_or_else(|e| e.into_inner());
        if all.iter().any(|(k, _)| *k == key) {
            return key;
        }
        if all.len() >= MAX_IMAGES {
            return String::new();
        }
    }
    // (small pictures only: icons, logos — a bigger one is refused from its header, before decoding)
    let Ok(mut reader) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format() else { return String::new() };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    reader.limits(limits);
    let Ok(img) = reader.decode() else { return String::new() };
    let g = img.to_luma8();
    if g.width() == 0 || g.height() == 0 {
        return String::new();
    }
    let mut all = images.lock().unwrap_or_else(|e| e.into_inner());
    if !all.iter().any(|(k, _)| *k == key) {
        all.push((key.clone(), Arc::new(Gray { w: g.width(), h: g.height(), px: g.into_raw() })));
    }
    key
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FindOpts {
    /// sizes of the picture to try (1 = as it is)
    scales: Vec<f64>,
    /// look at every n-th place (1 = every pixel; more is faster, less exact)
    step: u32,
    /// lowest score that counts as found (below it: null); none = always the best place
    min: Option<f64>,
}

/// `f.find(rect, name, {scales, step, min})`: where in the rectangle the picture looks most alike
/// (normalised correlation of grey levels: 1 = the same, 0 = unrelated): `{score, x, y, w, h}` —
/// the best place however poor, unless `min` says how good it must be — or null if the rectangle
/// is smaller than the picture.
fn helper_find(images: &Images, rect: &str, key: &str, opts: &str) -> String {
    let (Ok(r), Ok(o)) = (serde_json::from_str::<PxRect>(rect), serde_json::from_str::<FindOpts>(opts)) else { return "null".into() };
    let Some(tpl) = images.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| k == key).map(|(_, g)| g.clone()) else { return "null".into() };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return "null".to_string() };
        let (rw, rh) = (x1 - x0, y1 - y0);
        let area: Vec<f32> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (y, x))).map(|(y, x)| { let (a, b, c) = px(f, x, y); a as f32 * 0.3 + b as f32 * 0.6 + c as f32 * 0.1 }).collect();
        let scales = if o.scales.is_empty() { vec![1.0] } else { o.scales.iter().copied().filter(|s| (0.1..=4.0).contains(s)).take(8).collect() };
        let mut best: Option<(f64, u32, u32, u32, u32)> = None;
        for s in scales {
            let (tw, th) = (((tpl.w as f64 * s).round() as u32).max(1), ((tpl.h as f64 * s).round() as u32).max(1));
            if tw > rw || th > rh {
                continue;
            }
            // the picture at this size (nearest pixel), minus its mean
            let t: Vec<f32> = (0..th).flat_map(|y| (0..tw).map(move |x| (y, x))).map(|(y, x)| tpl.px[((y * tpl.h / th) * tpl.w + x * tpl.w / tw) as usize] as f32).collect();
            let tm = t.iter().sum::<f32>() / t.len() as f32;
            let t: Vec<f32> = t.iter().map(|v| v - tm).collect();
            let tn = t.iter().map(|v| v * v).sum::<f32>().sqrt();
            if tn < 1.0 {
                continue; // a flat picture matches anything
            }
            let places = ((rw - tw + 1) * (rh - th + 1)) as u64;
            let step = o.step.max(1).max((((places * (tw * th) as u64) / 30_000_000) as f64).sqrt().ceil() as u32);
            let mut y = 0;
            while y + th <= rh {
                let mut x = 0;
                while x + tw <= rw {
                    let (mut sum, mut sq, mut dot) = (0f32, 0f32, 0f32);
                    for j in 0..th {
                        let row = ((y + j) * rw + x) as usize;
                        let trow = (j * tw) as usize;
                        for i in 0..tw as usize {
                            let a = area[row + i];
                            sum += a;
                            sq += a * a;
                            dot += a * t[trow + i];
                        }
                    }
                    let n = (tw * th) as f32;
                    let var = (sq - sum * sum / n).max(0.0).sqrt();
                    let score = if var < 1.0 { 0.0 } else { (dot / (var * tn)) as f64 };
                    if best.is_none_or(|b| score > b.0) {
                        best = Some((score, x0 + x, y0 + y, tw, th));
                    }
                    x += step;
                }
                y += step;
            }
        }
        match best {
            Some((score, x, y, w, h)) if o.min.is_none_or(|m| score >= m) => {
                serde_json::json!({ "score": (score * 1000.0).round() / 1000.0, "x": x, "y": y, "w": w, "h": h }).to_string()
            }
            _ => "null".to_string(),
        }
    })
    .unwrap_or_else(|| "null".into())
}

/// `f.sig(rect)`: a small picture of the rectangle (to keep, e.g. in the page's own memory), and
/// `f.same(rect, sig)`: does it still look like that? (what the app uses to follow menus)
fn helper_sig(rect: &str) -> String {
    use base64::Engine as _;
    let Ok(r) = serde_json::from_str::<PxRect>(rect) else { return String::new() };
    with_frame(|f, _| {
        let fr = crate::screens::Rect { x: r.x / f.w as f64, y: r.y / f.h as f64, w: r.w / f.w as f64, h: r.h / f.h as f64 };
        base64::engine::general_purpose::STANDARD.encode(crate::screens::region_sig(f, &fr))
    })
    .unwrap_or_default()
}

fn helper_same(rect: &str, sig: &str) -> bool {
    use base64::Engine as _;
    let (Ok(r), Ok(sig)) = (serde_json::from_str::<PxRect>(rect), base64::engine::general_purpose::STANDARD.decode(sig)) else { return false };
    with_frame(|f, _| {
        let fr = crate::screens::Rect { x: r.x / f.w as f64, y: r.y / f.h as f64, w: r.w / f.w as f64, h: r.h / f.h as f64 };
        !sig.is_empty() && crate::screens::region_same(f, &fr, &sig)
    })
    .unwrap_or(false)
}

/// `f.runs(rect, rule)`: for each row, its longest unbroken run of matching pixels: `[start, length]`
/// (start in frame pixels; [0, 0] for a row without one).
fn helper_runs(rect: &str, opts: &str) -> String {
    let Some((r, o)) = parse(rect, opts) else { return "[]".into() };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return "[]".to_string() };
        let mut out = Vec::with_capacity((y1 - y0) as usize);
        for y in y0..y1 {
            let (mut best, mut best_s, mut run, mut s) = (0u32, 0u32, 0u32, 0u32);
            for x in x0..x1 {
                let (a, b, c) = px(f, x, y);
                if o.rule.ok(a, b, c) {
                    if run == 0 {
                        s = x;
                    }
                    run += 1;
                    if run > best {
                        (best, best_s) = (run, s);
                    }
                } else {
                    run = 0;
                }
            }
            out.push([best_s, best]);
        }
        serde_json::to_string(&out).unwrap_or_else(|_| "[]".into())
    })
    .unwrap_or_else(|| "[]".into())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MedianOpts {
    step_x: Option<u32>,
    step_y: Option<u32>,
    /// pixels inside this rectangle (inclusive edges) are left out
    exclude: Option<[i64; 4]>,
}

/// `f.median(rect, {step_x, step_y, exclude: [x0, y0, x1, y1]})`: the median colour of the sampled
/// pixels (a background around a word, say), or null if none.
fn helper_median(rect: &str, opts: &str) -> String {
    let (Ok(r), Ok(o)) = (serde_json::from_str::<PxRect>(rect), serde_json::from_str::<MedianOpts>(opts)) else { return "null".into() };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return "null".to_string() };
        let (sx, sy) = (o.step_x.unwrap_or(1).clamp(1, 64) as usize, o.step_y.unwrap_or(1).clamp(1, 64) as usize);
        let (mut rs, mut gs, mut bs) = (Vec::new(), Vec::new(), Vec::new());
        for y in (y0..y1).step_by(sy) {
            for x in (x0..x1).step_by(sx) {
                if let Some([ex0, ey0, ex1, ey1]) = o.exclude {
                    let (xi, yi) = (x as i64, y as i64);
                    if xi >= ex0 && xi <= ex1 && yi >= ey0 && yi <= ey1 {
                        continue;
                    }
                }
                let (a, b, c) = px(f, x, y);
                rs.push(a);
                gs.push(b);
                bs.push(c);
            }
        }
        if rs.is_empty() {
            return "null".to_string();
        }
        let med = |v: &mut Vec<i32>| {
            v.sort_unstable();
            v[v.len() / 2]
        };
        serde_json::json!({ "r": med(&mut rs), "g": med(&mut gs), "b": med(&mut bs) }).to_string()
    })
    .unwrap_or_else(|| "null".into())
}

#[derive(Deserialize)]
struct Rgb {
    r: i32,
    g: i32,
    b: i32,
}

/// `f.contrast(rect, background, share)`: the colour of the letters in a box: the median of the
/// pixels least like the background (the top `share` of them).
fn helper_contrast(rect: &str, against: &str, share: f64) -> String {
    let (Ok(r), Ok(bg)) = (serde_json::from_str::<PxRect>(rect), serde_json::from_str::<Rgb>(against)) else { return "null".into() };
    with_frame(|f, _| {
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return "null".to_string() };
        let mut ins: Vec<(i32, i32, i32)> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| px(f, x, y)).collect();
        if ins.is_empty() {
            return "null".to_string();
        }
        let dist = |p: &(i32, i32, i32)| (p.0 - bg.r).abs() + (p.1 - bg.g).abs() + (p.2 - bg.b).abs();
        ins.sort_by_key(|p| std::cmp::Reverse(dist(p)));
        let n = ((ins.len() as f64 * share.clamp(0.0, 1.0)) as usize).max(1);
        let top = &ins[..n.min(ins.len())];
        let med = |mut v: Vec<i32>| {
            v.sort_unstable();
            v.get(v.len() / 2).copied().unwrap_or(0)
        };
        serde_json::json!({
            "r": med(top.iter().map(|p| p.0).collect()),
            "g": med(top.iter().map(|p| p.1).collect()),
            "b": med(top.iter().map(|p| p.2).collect()),
        })
        .to_string()
    })
    .unwrap_or_else(|| "null".into())
}

/// `f.letterHeight(rect)`: the height of the bright letters inside a box (pixels).
fn helper_letter_height(rect: &str) -> u32 {
    let Ok(r) = serde_json::from_str::<PxRect>(rect) else { return 0 };
    with_frame(|f, _| {
        let (x0, y0) = (r.x.max(0.0) as u32, r.y.max(0.0) as u32);
        let (x1, y1) = ((r.x + r.w - 1.0).max(0.0) as u32, (r.y + r.h - 1.0).max(0.0) as u32);
        crate::screens::letter_height(f, x0, y0, x1, y1)
    })
    .unwrap_or(0)
}

/// `vi.buttonWord(read)`: the game's button word read here ([english, translation]) or null.
fn helper_button_word(read: &str) -> String {
    let read = crate::screens::letters(read);
    crate::screens::button_words()
        .iter()
        .find(|(en, _)| read == crate::screens::letters(en) || (read.len() >= 4 && ocr::similar(&read, &crate::screens::letters(en))))
        .map(|(en, ar)| serde_json::json!([en, ar]).to_string())
        .unwrap_or_else(|| "null".into())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct OcrOpts {
    /// read the crop enlarged this many times (small text reads better)
    scale: Option<u32>,
    /// or shrunk to at most this many pixels tall (huge title letters read better at text size)
    shrink: Option<u32>,
    /// put the crop on a black canvas with this margin first (a word OCR skips next to an icon)
    isolate: Option<u32>,
    /// resizing filter: "catmullrom" (default), "lanczos", "triangle"
    filter: Option<String>,
    /// "brightest": OCR's preparation for light text on mixed backgrounds (else the default)
    prep: Option<String>,
    /// faint text: each channel becomes (v − 6) × boost before reading
    boost: Option<i32>,
    /// words exactly as OCR saw them (in the enlarged picture), with the crop's origin `x0`, `y0`
    /// and the enlargement `k`: for arithmetic that must divide sums, not parts
    raw: bool,
    /// read with the app's accurate reader (PaddleOCR on the phones), when it has one: text the platform's
    /// reader gets wrong (a map place's box). Slower: kept to the few parts that need it.
    accurate: bool,
    /// the game page switch this read is for, when it has a text reader of its own ("pause_map_box": the map's
    /// place box): with `accurate`, read as that switch is set — PaddleOCR unless it's set to the system's reader
    part: Option<String>,
}

/// `f.ocr(rect, opts)`: the text in a rectangle, cleaned, and its words (frame pixels).
fn helper_ocr(rect: &str, opts: &str) -> String {
    const NONE: &str = r#"{"text":"","words":[]}"#;
    let (Ok(r), Ok(o)) = (serde_json::from_str::<PxRect>(rect), serde_json::from_str::<OcrOpts>(opts)) else { return NONE.into() };
    with_frame(|f, ocr| {
        let Some(ocr) = ocr else { return NONE.to_string() };
        let ocr = match (o.accurate, &o.part) {
            (true, Some(part)) => ocr.for_own_part(part),
            (true, None) => ocr.for_asked_part(),
            _ => ocr,
        };
        let Some((x0, y0, x1, y1)) = clamp_rect(&r, f.w, f.h) else { return NONE.to_string() };
        let (cw, ch) = (x1 - x0, y1 - y0);
        if cw < 8 || ch < 8 {
            return NONE.to_string();
        }
        let mut rgba = Vec::with_capacity((cw * ch * 4) as usize);
        for y in y0..y1 {
            let s = ((y * f.w + x0) * 4) as usize;
            rgba.extend_from_slice(&f.rgba[s..s + (cw * 4) as usize]);
        }
        let filter = match o.filter.as_deref() {
            Some("lanczos") => image::imageops::FilterType::Lanczos3,
            Some("triangle") => image::imageops::FilterType::Triangle,
            _ => image::imageops::FilterType::CatmullRom,
        };
        let mut img = image::RgbaImage::from_raw(cw, ch, rgba).expect("crop size");
        if let Some(boost) = o.boost.filter(|&b| b > 0) {
            for p in img.pixels_mut() {
                for ch in 0..3 {
                    p.0[ch] = ((p.0[ch] as i32 - 6).max(0) * boost).min(255) as u8;
                }
            }
        }
        // on black, with a margin (words are then reported relative to the crop: the margin comes off)
        let pad = o.isolate.unwrap_or(0).min(200);
        if pad > 0 {
            let mut canvas = image::RgbaImage::from_pixel(cw + 2 * pad, ch + 2 * pad, image::Rgba([0, 0, 0, 255]));
            image::imageops::overlay(&mut canvas, &img, pad as i64, pad as i64);
            img = canvas;
        }
        let (iw, ih) = img.dimensions();
        // scale up (k) or down (to `shrink` pixels tall); positions are mapped back below
        let (nw, nh) = if let Some(max_h) = o.shrink.filter(|&m| ih > m && m >= 8) {
            (((iw as u64 * max_h as u64) / ih as u64).max(8) as u32, max_h)
        } else {
            let mut k = o.scale.unwrap_or(1).clamp(1, 4);
            // (at most about one 4K frame's pixels: OCR time grows with them)
            while k > 1 && (iw as u64 * k as u64) * (ih as u64 * k as u64) > 8_294_400 {
                k -= 1;
            }
            (iw * k, ih * k)
        };
        let img = if (nw, nh) == (iw, ih) {
            img
        } else {
            image::imageops::resize(&img, nw, nh, if o.shrink.is_some() { image::imageops::FilterType::Triangle } else { filter })
        };
        let crop = Crop { w: nw, h: nh, rgba: img.into_raw() };
        let read = if o.prep.as_deref() == Some("brightest") { ocr.recognize_with(&crop, ocr::Prep::Brightest) } else { ocr.recognize(&crop) };
        let Ok(mut words) = read else { return NONE.to_string() };
        let text = ocr::clean(&words);
        if o.raw {
            let ws: Vec<serde_json::Value> =
                words.iter().map(|w| serde_json::json!({ "text": w.text, "x": w.rect.0, "y": w.rect.1, "w": w.rect.2, "h": w.rect.3, "line": w.line })).collect();
            return serde_json::json!({ "text": text, "words": ws, "x0": x0, "y0": y0, "k": nw / iw.max(1), "pad": pad }).to_string();
        }
        // back to the crop's pixels: whole-number enlargements divide exactly; a shrink scales
        let k = nw / iw.max(1);
        for w in words.iter_mut() {
            let (x, y, ww, wh) = if nw >= iw && k >= 1 && nw == iw * k {
                (w.rect.0 / k, w.rect.1 / k, w.rect.2 / k, w.rect.3 / k)
            } else {
                let (sx, sy) = (iw as f64 / nw as f64, ih as f64 / nh as f64);
                ((w.rect.0 as f64 * sx) as u32, (w.rect.1 as f64 * sy) as u32, (w.rect.2 as f64 * sx) as u32, (w.rect.3 as f64 * sy) as u32)
            };
            w.rect = (x.saturating_sub(pad), y.saturating_sub(pad), ww, wh);
        }
        let ws: Vec<serde_json::Value> = words
            .iter()
            .map(|w| serde_json::json!({ "text": w.text, "x": x0 + w.rect.0, "y": y0 + w.rect.1, "w": w.rect.2, "h": w.rect.3, "line": w.line }))
            .collect();
        serde_json::json!({ "text": text, "words": ws }).to_string()
    })
    .unwrap_or_else(|| NONE.into())
}

/// What a pages script reads on every saved frame (PNG or JPEG) in a folder, page by page, a line a
/// page: the desktop's `--read-pages` and the phones' debug builds, so a phone's reading can be set
/// beside the desktop's on the same frames. `ocr` is the reader the app would use (its `pages()` reads
/// the pages' text). `fresh`: each frame read by a script just loaded (`load`), as if it were the first
/// one — the frames of a folder are often from different moments, and what a script keeps from frame to
/// frame (a page that just went, a bar still fading) would then depend on how fast the reader is.
pub fn read_folder(load: &dyn Fn() -> Option<Pages>, dir: &Path, ocr: &Ocr, fresh: bool) -> Result<String> {
    let mut pages = load().ok_or_else(|| anyhow!("no pages script"))?;
    struct Lenient;
    impl Drop for Lenient {
        fn drop(&mut self) {
            LENIENT.store(false, Ordering::Relaxed);
        }
    }
    LENIENT.store(true, Ordering::Relaxed);
    let _lenient = Lenient;
    use std::fmt::Write as _;
    let mut out = String::new();
    let mut files: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "png" || x == "jpg") && !p.file_name().is_some_and(|n| n.to_string_lossy().ends_with("_overlay.png")))
        .collect();
    files.sort();
    let (mut n, mut found) = (0, 0);
    for path in files {
        let Ok(img) = image::open(&path) else { continue };
        let img = img.to_rgba8();
        let (w, h) = img.dimensions();
        n += 1;
        let frame = FrameData { w, h, rgba: img.into_raw(), seq: n };
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if fresh && n > 1 {
            pages = load().ok_or_else(|| anyhow!("no pages script"))?;
        }
        let mut any = false;
        for info in &pages.list {
            let t = Instant::now();
            let Some(k) = pages.present(&info.id, &frame, ocr) else { continue };
            let read = pages.read(&info.id, &frame, ocr, &k);
            let ms = t.elapsed().as_millis();
            any = true;
            found += 1;
            let Some(l) = read else {
                let _ = writeln!(out, "{name} {}: on screen, but read() found nothing ({ms} ms)", info.id);
                continue;
            };
            let mut parts = Vec::new();
            if !l.title_en.is_empty() {
                parts.push(format!("title {:?}", l.title_en));
            }
            if !l.reason_en.is_empty() {
                parts.push(format!("reason {:?}", l.reason_en));
            }
            if !l.buttons.is_empty() {
                parts.push(format!("buttons {:?}", l.buttons.iter().map(|b| b.en.as_str()).collect::<Vec<_>>()));
            }
            if !l.labels.is_empty() {
                parts.push(format!("labels {:?}", l.labels.iter().map(|b| b.en.as_str()).collect::<Vec<_>>()));
            }
            if let Some(p) = &l.player {
                parts.push(format!("player {:?}", p.en));
            }
            for c in &l.cards {
                parts.push(format!("card {:?} · {:?} · {} rows", c.title_en, c.text_en, c.rows.len()));
            }
            if !l.menu.is_empty() {
                let shown: Vec<String> = l.menu.iter().map(|m| if m.private { "(private)".to_string() } else { m.en.clone() }).collect();
                parts.push(format!("{} text box(es) {:?}", l.menu.len(), shown));
            }
            let _ = writeln!(out, "{name} {} ({ms} ms): {}", info.id, if parts.is_empty() { "an empty page".to_string() } else { parts.join(" · ") });
        }
        if !any {
            let _ = writeln!(out, "{name}: no page");
        }
    }
    let _ = writeln!(out, "{n} frames, {found} pages on screen");
    Ok(out)
}

#[cfg(test)]
mod built_in_tests {
    use super::*;

    #[test]
    fn the_built_in_gta6_script_loads() {
        let p = Pages::load(built_in("gta6").expect("carried")).expect("loads");
        assert!(p.list.iter().any(|i| i.id == "gta6_wasted"));
        assert!(p.options.iter().any(|o| o.id == "wasted" && o.on));
        assert!(p.list.iter().any(|i| i.id == "gta6_pause"));
        // (the pause menu: a switch for each of its parts, each from the old "pause_menu")
        assert!(p.options.iter().filter(|o| o.id.starts_with("pause_")).all(|o| o.on && (o.inherits == "pause_menu" || (o.id.starts_with("pause_map_") && o.inherits == "pause_map"))));
        assert_eq!(p.options.iter().filter(|o| o.inherits == "pause_menu").count(), 8);
        // (the map's parts, each from the map's switch)
        assert_eq!(p.options.iter().filter(|o| o.inherits == "pause_map").count(), 3);
        // down the chain: the map's index as the map is set, the map as the old pause menu switch was, until each is set
        let mut o = crate::config::ProfileOpts::default();
        assert!(p.switch_on(&o, "pause_map_index"));
        o.more.insert("pause_menu".into(), false);
        assert!(!p.switch_on(&o, "pause_map") && !p.switch_on(&o, "pause_map_index"), "from the pause menu, through the map");
        o.more.insert("pause_map".into(), true);
        assert!(p.switch_on(&o, "pause_map_index") && p.switch_on(&o, "pause_map_buttons"), "from the map");
        o.more.insert("pause_map_index".into(), false);
        assert!(!p.switch_on(&o, "pause_map_index") && p.switch_on(&o, "pause_map_box"), "each its own once set");
    }

    /// A frame the game saved (`tests/frames`, cut down to 720p: the size of the phones' PS5 stream).
    fn game_frame(name: &str) -> FrameData {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames").join(name);
        let img = image::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).to_rgba8();
        let (w, h) = img.dimensions();
        FrameData { w, h, rgba: img.into_raw(), seq: 1 }
    }

    /// What the pause menu's `present` says of a frame (pixels only: no OCR needed).
    fn pause_kind(name: &str) -> serde_json::Value {
        let p = Pages::load(built_in("gta6").expect("carried")).expect("loads");
        p.call("gta6_pause", "present", &game_frame(name), None, &serde_json::Value::Null)
    }

    /// (Gamefa F280, support #1832) an Xbox's menu through a capture card, the tabs' names 2% lower: BRIEF is told by its pink
    #[test]
    fn f280_the_brief_of_an_xbox_with_its_tabs_lower() {
        let k = pause_kind("f280_xbox_brief.png");
        assert_eq!(k["kind"], "hub", "{k}");
        let x = k["pink"]["x"].as_f64().unwrap_or(0.0) / 1280.0;
        assert!((0.51..0.53).contains(&x), "BRIEF: {k}");
    }

    /// The info box's place in 1080p pixels (the frames are 720p).
    fn box_1080(k: &serde_json::Value) -> [f64; 4] {
        let b = &k["box"];
        let s = 1080.0 / 720.0;
        [b["x0"].as_f64().unwrap() * s, b["y0"].as_f64().unwrap() * s, b["x1"].as_f64().unwrap() * s, b["y1"].as_f64().unwrap() * s]
    }

    #[test]
    fn the_map_and_the_box_of_the_place_under_the_cursor() {
        // the map (its bar on top, MAP in pink) with a mission's box: its edges, its lavender line on top
        let k = pause_kind("map_box.png");
        assert_eq!(k["kind"], "hub", "{k}");
        let [x0, y0, x1, y1] = box_1080(&k);
        // (the game's box: x 1031 … 1565, y 437 … 641 at 1080p)
        assert!((x0 - 1031.0).abs() <= 6.0 && (x1 - 1565.0).abs() <= 6.0, "{k}");
        assert!((y0 - 437.0).abs() <= 6.0 && (y1 - 641.0).abs() <= 6.0, "{k}");
        let colour = k["box"]["line"]["colour"].as_str().expect("its line");
        let rgb: Vec<i64> = (0..3).map(|i| i64::from_str_radix(&colour[1 + 2 * i..3 + 2 * i], 16).unwrap()).collect();
        assert!(rgb[2] > 200 && rgb[0] > 150 && rgb[1] < rgb[0], "lavender, {colour}");
        // the map with no box up: the map, no box
        let k = pause_kind("map_plain.png");
        assert_eq!(k["kind"], "hub", "{k}");
        assert!(k["box"].is_null(), "{k}");
    }

    #[test]
    fn the_maps_index_open_on_the_left() {
        // the index over the map's left side (its bar on top hidden): its own kind of page, the box still told
        let k = pause_kind("map_index_box.png");
        assert_eq!(k["kind"], "mapindex", "{k}");
        let [x0, y0, x1, _] = box_1080(&k);
        assert!((x0 - 1031.0).abs() <= 6.0 && (x1 - 1565.0).abs() <= 6.0 && (y0 - 414.0).abs() <= 8.0, "{k}");
        assert!(k["box"]["line"]["colour"].is_string(), "a mission's pink line: {k}");
    }

    #[test]
    fn the_story_lists_rows_are_all_missions() {
        // the map index's STORY list (i7asin's report): "Watch the Real Dimez" (the selected row), "Speak with
        // Evelyn" and "Mentor Yago" were dropped as places' names (their first word no task verb), left in English
        let p = Pages::load(built_in("gta6").expect("carried")).expect("loads");
        for en in ["Watch the Real Dimez", "Speak with Evelyn", "Mentor Yago", "Steal the Zorrusso for Randy", "Meet Brett"] {
            assert!(p.probe(&format!("!indexPlaceRow('STORY', {en:?})")), "STORY: {en}");
            assert!(p.probe(&format!("!indexPlaceRow(null, {en:?})")), "a task by its verb: {en}");
        }
        // other sections' places stay the game's own ("Dunk's Trailer", "Moses"); headings in capitals are no rows
        for en in ["Dunk's Trailer", "Moses", "Pawn & Gun - Port Gellhorn"] {
            assert!(p.probe(&format!("indexPlaceRow('ROBBERIES', {en:?})")), "{en}");
        }
        assert!(p.probe("!indexPlaceRow('ROBBERIES', 'DROP-OFFS - GOODS')"));
        // the section told from the title as read, with a slip
        assert!(p.probe("indexTitle('ST0RY') === 'STORY'"));
    }

    #[test]
    fn a_box_over_the_fog_keeps_its_own_edges() {
        // the map's dark fog right of the box, out to the screen's side: the box's own right edge, not the fog's
        // (it was taken for the box's, a twin twice as wide), and its whole height with fog on both sides
        let k = pause_kind("map_index_fog.png");
        assert_eq!(k["kind"], "mapindex", "{k}");
        let [x0, y0, x1, y1] = box_1080(&k);
        // (the game's box: x 1031 … 1565, y 392 … 688 at 1080p)
        assert!((x0 - 1031.0).abs() <= 6.0 && (x1 - 1565.0).abs() <= 6.0, "{k}");
        assert!((y0 - 392.0).abs() <= 8.0 && (y1 - 688.0).abs() <= 8.0, "{k}");
    }

    /// The map's frame made a page with no map: its column of icons on the left painted over with the panels' dark,
    /// and the Exit ◎ bottom right replaced by `icon` (drawn over the panels' dark), or by nothing.
    fn menu_page_with(icon: Option<&dyn Fn(i32, i32) -> bool>) -> FrameData {
        let mut f = game_frame("map_plain.png");
        let (w, h) = (f.w as i32, f.h as i32);
        let mut paint = |x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 3], keep: &dyn Fn(i32, i32) -> bool| {
            for y in y0..y1 {
                for x in x0..x1 {
                    if keep(x, y) {
                        let i = ((y * w + x) * 4) as usize;
                        f.rgba[i..i + 3].copy_from_slice(&c);
                    }
                }
            }
        };
        let all = |_: i32, _: i32| true;
        let dark = [22, 20, 34];
        // (the map's column: x 0.009 … 0.046, y 0.1 … 0.47)
        paint(0, (h as f32 * 0.09) as i32, (w as f32 * 0.06) as i32, (h as f32 * 0.48) as i32, dark, &all);
        // (the ◎: right of the word EXIT, which ends at x ≈ 0.958)
        let (x0, y0) = ((w as f32 * 0.959) as i32, (h as f32 * 0.925) as i32);
        paint(x0, y0, w, h, dark, &all);
        if let Some(icon) = icon {
            paint(x0, y0, w, h, [235, 235, 235], icon);
        }
        f
    }

    fn pause_kind_of(f: &FrameData) -> serde_json::Value {
        let p = Pages::load(built_in("gta6").expect("carried")).expect("loads");
        p.call("gta6_pause", "present", f, None, &serde_json::Value::Null)
    }

    /// (Gamefa, F270; support #1778: "the cards of the map come some ten seconds late") An open map is read once: the same picture again
    /// costs no reading, a place's box only its own few, and with the cursor off it the box is gone. The readings are a real
    /// reader's, kept by picture (`examples/map_time.rs`).
    #[test]
    fn f270_the_map_is_not_read_whole_again_for_each_box() {
        struct Said(serde_json::Map<String, serde_json::Value>, std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl crate::ocr::TextEngine for Said {
            fn read(&self, b: &[u8], w: u32, h: u32) -> Result<Vec<crate::ocr::RawWord>> {
                self.1.fetch_add(1, Ordering::Relaxed);
                let hash = b.iter().fold(0xcbf29ce484222325u64, |a, x| (a ^ *x as u64).wrapping_mul(0x100000001b3));
                let v = self.0.get(&format!("{w}x{h}:{hash:016x}")).unwrap_or_else(|| panic!("a picture never read before: {w}x{h}"));
                Ok(v.as_array().unwrap().iter().map(|x| {
                    let n = |i: usize| x[i].as_f64().unwrap() as _;
                    crate::ocr::RawWord { line: x[5].as_u64().unwrap() as _, text: x[0].as_str().unwrap().into(), x: n(1), y: n(2), w: n(3), h: n(4) }
                }).collect())
            }
        }
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reads = serde_json::from_slice(include_bytes!("../tests/frames/f270_reads.json")).unwrap();
        let ocr = Ocr::with_engine(Box::new(Said(reads, asked.clone())));
        let p = Pages::load(built_in("gta6").expect("carried")).expect("loads");
        let mut last: Option<ScreenLayout> = None;
        let mut look = |name: &str| {
            let f = game_frame(name);
            asked.store(0, Ordering::Relaxed);
            let k = p.present("gta6_pause", &f, &ocr).expect("the map");
            let l = match &last {
                Some(old) => p.reread("gta6_pause", &f, &ocr, old),
                None => p.read("gta6_pause", &f, &ocr, &k),
            }
            .expect("read");
            last = Some(l.clone());
            (asked.load(Ordering::Relaxed), l.labels.len(), l.buttons.len(), l.cards.iter().map(|c| c.head_en.clone()).collect::<Vec<_>>())
        };
        let first = look("map_plain.png");
        assert_eq!((first.1, first.2, first.3.len()), (4, 5, 0), "{first:?}");
        assert!(first.0 >= 4, "all of it read once: {first:?}");
        assert_eq!(look("map_plain.png"), (0, 4, 5, vec![]), "the same picture: nothing read");
        let card = look("map_box.png");
        assert!(card.0 <= 4 && card.1 == 4 && card.2 == 5 && card.3 == ["DUNK'S ROBBERY TIPS"], "{card:?}");
        assert_eq!(look("map_box.png"), (0, 4, 5, vec!["DUNK'S ROBBERY TIPS".into()]), "still there, nothing read");
        let gone = look("map_plain.png");
        assert!(gone.0 <= 4 && gone.1 == 4 && gone.2 == 5 && gone.3.is_empty(), "{gone:?}");
    }

    /// (Gamefa, F206) A chat on the phone in the hand, its BACK button at the bottom right: the pale row between two of its
    /// lines was a question's thin line, and the message was drawn over, line by line, as the menu's title and sentence.
    #[test]
    fn f206_a_chat_on_the_phone_is_no_menu_question() {
        let k = pause_kind("f206_chat_no_menu.png");
        assert!(k.is_null(), "a chat: {k}");
        let k = pause_kind("f206_menu_question.png");
        assert_eq!(k["kind"], "dialog", "a question of the menu's still is: {k}");
    }

    #[test]
    fn an_xbox_pages_b_button_is_the_menus_back_button() {
        // the Xbox's Exit / Back button: Ⓑ, a white disc with a dark B (at 720p about 19 pixels across), where the
        // PlayStation shows ◎. Without the map's column only the button tells the page (Brief, Progress …): with
        // only the ◎ looked for, an Xbox's menu pages were never translated, only its map
        let (cx, cy, r) = (1244, 691, 9.5f32);
        let b_disc = move |x: i32, y: i32| {
            let (dx, dy) = ((x - cx) as f32, (y - cy) as f32);
            let inside = dx * dx + dy * dy <= r * r;
            // the dark B: its upright and three bars, a little left of the middle
            let upright = (-4..=-2).contains(&(x - cx)) && (-5..=5).contains(&(y - cy));
            let bars = (-4..=3).contains(&(x - cx)) && [-5, 0, 5].contains(&(y - cy));
            let bowls = (2..=3).contains(&(x - cx)) && (-5..=5).contains(&(y - cy)) && y != cy;
            inside && !(upright || bars || bowls)
        };
        let k = pause_kind_of(&menu_page_with(Some(&b_disc)));
        assert_eq!(k["kind"], "hub", "the Xbox's Ⓑ: {k}");
        // nothing there: no menu (it's the button that tells it)
        let k = pause_kind_of(&menu_page_with(None));
        assert!(k.is_null(), "no button: {k}");
        // a white square there is no button
        let square = move |x: i32, y: i32| (x - cx).abs() <= 9 && (y - cy).abs() <= 9;
        let k = pause_kind_of(&menu_page_with(Some(&square)));
        assert!(k.is_null(), "a square: {k}");
        // a white dot far smaller than a button is none either
        let dot = move |x: i32, y: i32| (x - cx).pow(2) + (y - cy).pow(2) <= 9;
        let k = pause_kind_of(&menu_page_with(Some(&dot)));
        assert!(k.is_null(), "a dot: {k}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A black 1920×1080 frame with a white caption-like block of "letters" in the middle (any frame
    /// will do for most tests).
    fn caption_frame() -> FrameData {
        let (w, h) = (1920u32, 1080u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for i in (3..rgba.len()).step_by(4) {
            rgba[i] = 255;
        }
        // 40 "letters": 3×24 white strokes with gaps, centred, at mid-height
        for k in 0..40u32 {
            let x0 = 960 - 200 + k * 10;
            for y in 528..552u32 {
                for x in x0..x0 + 3 {
                    let i = ((y * w + x) * 4) as usize;
                    rgba[i..i + 3].copy_from_slice(&[235, 235, 235]);
                }
            }
        }
        FrameData { w, h, rgba, seq: 1 }
    }

    #[test]
    fn a_switch_split_in_parts() {
        let p = Pages::load(r#"
            pages.option({ id: "tab_a", name: "A", inherits: "menu" });
            pages.option({ id: "tab_b", name: "B", inherits: "menu" });
            pages.option({ id: "tab_c", name: "C", on: false, inherits: "menu" });
            pages.add({ id: "m", option: "menu", anyOf: ["tab_a", "tab_b"], present() { return vi.on("tab_a") ? 1 : null; } });"#)
        .expect("loads");
        let page = p.info("m").unwrap().clone();
        assert_eq!(page.any_of, ["tab_a", "tab_b"]);
        assert_eq!(p.options[0].inherits, "menu");
        let mut o = crate::config::ProfileOpts::default();
        // the older switch never set: each part its own default
        assert!(p.switch_on(&o, "tab_a") && !p.switch_on(&o, "tab_c") && p.page_on(&o, &page));
        // the older switch set: each part as it, until set itself
        o.more.insert("menu".into(), false);
        assert!(!p.switch_on(&o, "tab_a") && !p.switch_on(&o, "tab_b") && !p.page_on(&o, &page));
        o.more.insert("menu".into(), true);
        assert!(p.switch_on(&o, "tab_c"));
        o.more.insert("menu".into(), false);
        o.more.insert("tab_b".into(), true);
        assert!(!p.switch_on(&o, "tab_a") && p.switch_on(&o, "tab_b") && p.page_on(&o, &page), "any part on: looked for");
        // the script asks with vi.on
        let f = caption_frame();
        p.set_switches(&o);
        assert!(p.call("m", "present", &f, None, &serde_json::Value::Null).is_null(), "tab_a off");
        o.more.insert("tab_a".into(), true);
        p.set_switches(&o);
        assert_eq!(p.call("m", "present", &f, None, &serde_json::Value::Null), serde_json::json!(1), "tab_a on");
    }

    #[test]
    fn a_script_that_never_ends_is_stopped() {
        let p = Pages::load(r#"pages.add({ id: "loop", present(f) { for (;;) {} } });"#).expect("loads");
        let f = caption_frame();
        let t = Instant::now();
        assert!(p.call("loop", "present", &f, None, &serde_json::Value::Null).is_null());
        assert!(t.elapsed().as_millis() < 2000, "stopped after {} ms", t.elapsed().as_millis());
        // and the engine still works afterwards
        assert!(p.call("loop", "nothing", &f, None, &serde_json::Value::Null).is_null());
    }

    /// A script stopped by its time limit at any point leaves the engine sound. QuickJS-ng before
    /// rquickjs 0.15 freed `Array.prototype.find`'s last element a second time when the limit struck
    /// between two elements: a later call then crashed on the freed object (TestFlight: an iPhone X,
    /// slow enough to hit the limit in the pause menu's `rows.find`). Here the stop comes at every
    /// check in turn, not by the clock.
    #[test]
    fn a_script_stopped_at_any_point_leaves_the_engine_sound() {
        use std::sync::atomic::AtomicI64;
        let rt = Runtime::new().unwrap();
        let checks = Arc::new(AtomicI64::new(i64::MAX));
        let c = checks.clone();
        // (stops at the n-th time QuickJS asks)
        rt.set_interrupt_handler(Some(Box::new(move || c.fetch_sub(1, Ordering::Relaxed) == 1)));
        let ctx = Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            ctx.eval::<(), _>(
                r#"
                var kept = [];
                function step() {
                  const rows = [];
                  for (let i = 0; i < 24; i++) rows.push({ y0: i, y1: i + 3, ws: [{ h: i }] });
                  rows.find((r) => r.y1 - r.y0 > 100);
                  rows.findLast((r) => r.y1 - r.y0 > 100);
                  rows.findIndex((r) => r.y1 - r.y0 > 100);
                  rows.map((r) => r.ws).filter((w) => w.length).some((w) => w[0].h > 100);
                  rows.reduce((a, r) => a + r.y0, 0);
                  kept.push(rows);
                  if (kept.length > 30) kept.shift();
                }
                "#,
            )
            .unwrap()
        });
        for n in (1..300).cycle().take(30_000) {
            checks.store(n, Ordering::Relaxed);
            ctx.with(|ctx| {
                let step: Function = ctx.globals().get("step").unwrap();
                let _ = step.call::<_, ()>(());
                let _ = ctx.catch();
            });
        }
        // the arrays kept are freed now (a freed element would crash here)
        checks.store(i64::MAX, Ordering::Relaxed);
        ctx.with(|ctx| {
            let _: () = ctx.eval("kept = []; step(); kept.length").map(|_: i32| ()).unwrap();
        });
        rt.run_gc();
    }

    #[test]
    fn time_in_the_apps_helpers_doesnt_count_against_the_script() {
        // ~40 full-frame pixel passes: well over the limit in total, but all of it in the helpers
        let p = Pages::load(r#"pages.add({ id: "busy", present(f) {
            let n = 0;
            for (let i = 0; i < 40; i++) n += f.pixels({ x: 0, y: 0, w: f.w, h: f.h }, { bright: [200, 255] }).count;
            return n;
        } });"#).expect("loads");
        let f = caption_frame();
        let t = Instant::now();
        let v = p.call("busy", "present", &f, None, &serde_json::Value::Null);
        assert!(t.elapsed().as_millis() > CALL_LIMIT_MS as u128 || !v.is_null(), "the test should exceed the limit in helpers");
        assert!(!v.is_null(), "stopped although only the helpers were slow");
    }

    #[test]
    fn a_script_gets_nothing_of_the_pc() {
        let p = Pages::load(
            r#"pages.add({ id: "probe", present(f) {
                 return [typeof require, typeof fetch, typeof XMLHttpRequest, typeof std, typeof os, typeof process, typeof Deno].join(",");
               } });"#,
        )
        .expect("loads");
        let v = p.call("probe", "present", &caption_frame(), None, &serde_json::Value::Null);
        assert_eq!(v, "undefined,undefined,undefined,undefined,undefined,undefined,undefined");
    }

    /// A grey frame with a white cross (11 x 11, 3 px thick) at (400, 300).
    fn cross_frame() -> FrameData {
        let (w, h) = (960u32, 540u32);
        let mut rgba = vec![60u8; (w * h * 4) as usize];
        for y in 0..11u32 {
            for x in 0..11u32 {
                if (4..7).contains(&x) || (4..7).contains(&y) {
                    let i = (((300 + y) * w + 400 + x) * 4) as usize;
                    rgba[i..i + 3].copy_from_slice(&[250, 250, 250]);
                }
            }
        }
        FrameData { w, h, rgba, seq: 3 }
    }

    fn cross_png() -> String {
        use base64::Engine as _;
        let img = image::GrayImage::from_fn(11, 11, |x, y| image::Luma([if (4..7).contains(&x) || (4..7).contains(&y) { 250 } else { 60 }]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    }

    #[test]
    fn scripts_find_their_pictures_remember_and_recognise() {
        let script = format!(
            r#"pages.image("cross", "{}");
            pages.recognize((f) => {{ const m = f.find({{ x: 0, y: 0, w: f.w, h: f.h }}, "cross"); return !!m && m.score > 0.9; }});
            pages.add({{ id: "p",
              hold: {{ follow: "menu", content: {{ x: 0.1, y: 0.1, w: 0.5, h: 0.5 }} }},
              present(f) {{ this.seen = (this.seen || 0) + 1; return f.find({{ x: 300, y: 200, w: 300, h: 300 }}, "cross", {{ scales: [1, 2] }}); }},
              same(f) {{ this.sig = this.sig || f.sig({{ x: 390, y: 290, w: 30, h: 30 }}); return f.same({{ x: 390, y: 290, w: 30, h: 30 }}, this.sig); }},
              ended() {{ this.seen = 0; }},
              read() {{ return {{ seen: this.seen }}; }} }});"#,
            cross_png()
        );
        let p = Pages::load(&script).expect("loads");
        let f = cross_frame();
        let m = p.call("p", "present", &f, None, &serde_json::Value::Null);
        assert_eq!((m["x"].as_u64(), m["y"].as_u64(), m["w"].as_u64()), (Some(400), Some(300), Some(11)), "{m}");
        assert!(m["score"].as_f64().unwrap() > 0.99, "{m}");
        // a page object keeps what it learnt between calls, until it's told the page went
        p.call("p", "present", &f, None, &serde_json::Value::Null);
        assert_eq!(p.call("p", "read", &f, None, &serde_json::Value::Null)["seen"], 2);
        p.ended("p", &f);
        assert_eq!(p.call("p", "read", &f, None, &serde_json::Value::Null)["seen"], 0);
        // the same picture is still there; a changed one isn't
        assert_eq!(p.call("p", "same", &f, None, &serde_json::Value::Null), true);
        let mut g = cross_frame();
        for y in 290..320u32 { for x in 390..420u32 { let i = ((y * g.w + x) * 4) as usize; g.rgba[i..i + 3].copy_from_slice(&[0, 0, 200]); } }
        assert_eq!(p.call("p", "same", &g, None, &serde_json::Value::Null), false);
        // its game, by the picture
        assert_eq!(p.call("", "recognize", &f, None, &serde_json::Value::Null), true);
        let blank = FrameData { w: 960, h: 540, rgba: vec![60; 960 * 540 * 4], seq: 4 };
        assert_eq!(p.call("", "recognize", &blank, None, &serde_json::Value::Null), false);
        // followed like a menu, with its own content area
        let mut l = ScreenLayout::default();
        p.stamp("p", &mut l);
        assert_eq!((l.id.as_str(), l.follow.as_str()), ("p", "menu"));
        let (content, _) = crate::screens::menu_rects(&l).unwrap();
        assert_eq!(content.w, 0.5);
        // not a picture: a load error
        assert!(Pages::load(r#"pages.image("x", "bm90IGEgcG5n");"#).is_err());
    }

    #[test]
    fn a_call_stops_in_all_even_in_slow_helpers() {
        // script time stays tiny (each pass is in the helper): the total limit stops it
        let p = Pages::load(r#"pages.add({ id: "g", present(f) { for (;;) f.pixels({ x: 0, y: 0, w: f.w, h: f.h }, {}); } });"#).expect("loads");
        let f = caption_frame();
        let t = Instant::now();
        assert!(p.call("g", "present", &f, None, &serde_json::Value::Null).is_null());
        assert!(t.elapsed() < Duration::from_millis(CALL_TOTAL_MS + 2000), "stopped after {:?}", t.elapsed());
        // and the next call has its own time
        assert!(!out_of_time());
    }

    #[test]
    fn text_helpers_stop_with_the_call_too() {
        // ~4000-letter strings: each comparison is real work, all of it in the app's helper
        let p = Pages::load(
            r#"const a = "ab".repeat(2000), b = "ba".repeat(2000);
               pages.add({ id: "g", present(f) { let n = 0; for (;;) { if (vi.similar(a, b)) n++; vi.letters(a); } } });"#,
        )
        .expect("loads");
        let t = Instant::now();
        assert!(p.call("g", "present", &caption_frame(), None, &serde_json::Value::Null).is_null());
        assert!(t.elapsed() < Duration::from_millis(CALL_TOTAL_MS + 3000), "stopped after {:?}", t.elapsed());
        // over-long text: nothing, at once
        let q = Pages::load(r#"pages.add({ id: "h", present(f) { return [vi.similar("x".repeat(5000), "x"), vi.letters("a".repeat(5000)), vi.buttonWord("b".repeat(300))]; } });"#).expect("loads");
        assert_eq!(q.call("h", "present", &caption_frame(), None, &serde_json::Value::Null), serde_json::json!([false, "", null]));
    }

    #[test]
    fn the_quick_questions_are_time_limited_too() {
        let p = Pages::load(
            r#"pages.add({ id: "g", get ended() { for (;;) {} }, get reread() { for (;;) {} } });
               pages.add({ id: "h", ended() {} });"#,
        );
        // (the getters run when the page is added: a load that never ends is stopped too)
        assert!(p.is_err());
        let p = Pages::load(r#"pages.add({ id: "h", ended() {} }); Map.prototype.get = function () { for (;;) {} };"#).expect("loads");
        let t = Instant::now();
        assert!(!p.can("h", "ended"));
        p.ended("h", &caption_frame());
        assert!(t.elapsed().as_millis() < 3000, "{:?}", t.elapsed());
    }

    #[test]
    fn answers_come_at_once_and_as_layouts() {
        assert!(Pages::load(r#"pages.add({ id: "a", async present(f) { return 1; } });"#).is_err(), "async page function");
        assert!(Pages::load(r#"pages.recognize(async (f) => true);"#).is_err(), "async recognizer");
        let p = Pages::load(
            r#"const later = async () => ({ title_en: "x" });
               pages.add({ id: "p", present(f) { return later(); }, read(f) { return [1, 2]; } });
               pages.add({ id: "q", read(f) { return {}; } });
               pages.add({ id: "r", read(f) { return { title_en: "Mission Failed", title: f.box(10, 10, 100, 20) }; } });
               pages.add({ id: "big", read(f) { return { menu: Array.from({ length: 2000 }, (_, i) => ({ en: "Item " + i })) }; } });
               try { globalThis.__call = () => "\"mine\""; } catch (e) {}"#,
        )
        .expect("loads");
        let f = caption_frame();
        assert!(p.call("p", "present", &f, None, &serde_json::Value::Null).is_null(), "a promise is no answer");
        assert!(p.to_layout("p", "read", &f, p.call("p", "read", &f, None, &serde_json::Value::Null)).is_none(), "a list is no layout");
        assert!(p.to_layout("q", "read", &f, p.call("q", "read", &f, None, &serde_json::Value::Null)).is_none(), "nothing to show");
        let l = p.to_layout("r", "read", &f, p.call("r", "read", &f, None, &serde_json::Value::Null)).expect("a layout");
        assert_eq!((l.id.as_str(), l.title_en.as_str()), ("r", "Mission Failed"), "the app's own entry point can't be replaced");
        let big = p.to_layout("big", "read", &f, p.call("big", "read", &f, None, &serde_json::Value::Null)).expect("a layout");
        assert_eq!(big.menu.len(), 300, "kept to what a page can show");
    }

    #[test]
    fn each_script_keeps_its_own_pictures() {
        use base64::Engine as _;
        let png = |i: u32| {
            let img = image::GrayImage::from_fn(4, 4, |x, y| {
                image::Luma([match (x, y) {
                    (0, 0) => (i & 255) as u8,
                    (1, 0) => (i >> 8) as u8,
                    _ => ((x * 4 + y) * 13) as u8,
                }])
            });
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            base64::engine::general_purpose::STANDARD.encode(out.into_inner())
        };
        let a = Pages::load(&format!(
            r#"pages.image("cross", "{}"); pages.add({{ id: "p", present(f) {{ return f.find({{ x: 300, y: 200, w: 300, h: 300 }}, "cross", {{ min: 0.9 }}); }} }});"#,
            cross_png()
        ))
        .expect("loads");
        // other scripts with many pictures of their own
        let many: String = (0..200).map(|i| format!("pages.image(\"p{i}\", \"{}\");", png(i))).collect();
        let _b = Pages::load(&many).expect("loads");
        let _c = Pages::load(&many.replace("\"p", "\"q")).expect("loads");
        let m = a.call("p", "present", &cross_frame(), None, &serde_json::Value::Null);
        assert_eq!((m["x"].as_u64(), m["y"].as_u64()), (Some(400), Some(300)), "{m}");
        // min: a poor best place is no place
        let blank = FrameData { w: 960, h: 540, rgba: vec![60; 960 * 540 * 4], seq: 4 };
        assert!(a.call("p", "present", &blank, None, &serde_json::Value::Null).is_null());
        // too many pictures: a load error
        let too_many: String = (0..(MAX_IMAGES as u32 + 1)).map(|i| format!("pages.image(\"p{i}\", \"{}\");", png(i))).collect();
        assert!(Pages::load(&too_many).is_err());
        // a picture too big is refused before it's decoded
        let huge = {
            let img = image::GrayImage::new(600, 10);
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            base64::engine::general_purpose::STANDARD.encode(out.into_inner())
        };
        assert!(Pages::load(&format!(r#"pages.image("big", "{huge}");"#)).is_err());
    }

    #[test]
    fn scripts_from_a_layout_are_kept_and_given_up_only_when_meant() {
        assert!(!runs_here("// pages-version: 2\n// requires-app: v1.5\n"), "a version not written X.Y.Z: not run");
        assert!(runs_here("// pages-version: 2\n// requires-app: 0.9\n"));
        assert_eq!(install_hash("ABC"), install_hash("abc"));
        assert_eq!(install_hash("abc").len(), 64);
        let dir = std::env::temp_dir().join(format!("vit-pages-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (js, _) = files(&dir, "g");
        // a saved script stays when the layout's entry for this install can't be used (bad signature)
        std::fs::write(&js, "// pages-version: 1\n").unwrap();
        let bad = serde_json::json!({"pages": [{"script": "// pages-version: 2\n", "sig": "AAAA"}]});
        assert!(!save_from_layout(&dir, "g", &bad, "id"));
        assert!(js.exists(), "kept: the update was meant for this install but can't be used");
        // ... and goes when no entry is for this install any more (a test version for others)
        let test_only = serde_json::json!({"pages": [{"script": "// pages-version: 2\n", "sig": "AAAA", "channel": "test", "installs": [install_hash("other")]}]});
        assert!(save_from_layout(&dir, "g", &test_only, "id"));
        assert!(!js.exists());
        // a layout without pages changes nothing
        assert!(!save_from_layout(&dir, "g", &serde_json::json!({"areas": []}), "id"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_script_is_an_error_not_a_crash() {
        assert!(Pages::load("this is not javascript (").is_err());
        assert!(Pages::load(r#"pages.add({});"#).is_err(), "a page needs an id");
        assert!(Pages::load(r#"pages.option({ id: "Bad Id" });"#).is_err(), "a switch id is a-z, 0-9, _");
        let p = Pages::load(r#"
            pages.option({ id: "heists", name: { en: "Heist board", ar: "لوحة" }, about: "Plans", on: false });
            pages.option({ id: "camp", name: "Camp" });
            pages.add({ id: "board", option: "heists" });
            pages.add({ id: "fire", option: "camp" });"#).expect("loads");
        assert_eq!(p.options.len(), 2);
        assert_eq!(p.options[0].name["ar"], "لوحة");
        let mut o = crate::config::ProfileOpts::default();
        assert!(!p.switch_on(&o, "heists") && p.switch_on(&o, "camp") && p.switch_on(&o, "unknown"));
        o.more.insert("heists".into(), true);
        o.more.insert("camp".into(), false);
        assert!(p.switch_on(&o, "heists") && !p.switch_on(&o, "camp") && p.switch_on(&o, ""));
        // a switch that replaces another: the other is off while it's on, and as it was set once it's off again
        let p = Pages::load(r#"
            pages.option({ id: "menu", name: "Menu" });
            pages.option({ id: "log", name: "The menu's log alone", on: false, replaces: "menu" });"#).expect("loads");
        let mut o = crate::config::ProfileOpts::default();
        assert!(p.switch_on(&o, "menu") && !p.switch_on(&o, "log"));
        o.more.insert("log".into(), true);
        assert!(!p.switch_on(&o, "menu") && p.switch_on(&o, "log"));
        o.more.insert("log".into(), false);
        assert!(p.switch_on(&o, "menu"));
        assert_eq!(version_of("// pages-version: 7\npages.add({id:'x'})"), 7);
        assert!(runs_here("// pages-version: 7\n// requires-app: 0.9.3\n"));
        assert!(runs_here(&format!("// requires-app: {}\n", env!("CARGO_PKG_VERSION"))));
        assert!(!runs_here("// pages-version: 7\n// requires-app: 99.0.0\n"));
        assert!(runs_here("// pages-version: 7\n"));
    }

    #[test]
    fn only_a_signed_script_counts() {
        assert!(!signed("pages.add({id:'x'})", "AAAA"));
    }
}

/// The switches a game's pages script declares (loaded once per game and script version).
pub fn options_for(game: &str, data_dir: &Path) -> Vec<OptionInfo> {
    static CACHE: std::sync::Mutex<Option<(String, u64, Vec<OptionInfo>)>> = std::sync::Mutex::new(None);
    let generation = GENERATION.load(Ordering::Relaxed);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((g, n, list)) = cache.as_ref() {
        if g == game && *n == generation {
            return list.clone();
        }
    }
    let list = Pages::for_game(game, data_dir).map(|p| p.options.clone()).unwrap_or_default();
    *cache = Some((game.to_string(), generation, list.clone()));
    list
}

/// The game pages a game's script has, the switches it declares, and the game's What's-translated
/// switches (`config::content_switches`, with only the page switches this script declares) for Game pages:
/// {"pages": [{"id", "option", "any_of"}], "options": [{"id", "name", "about", "on", "inherits"}],
///  "groups": [{"id", "group", "areas", "pages", "setting"}]} (`groups`: each switch, one thing each).
pub fn page_options(game: &str, data_dir: &Path) -> serde_json::Value {
    match Pages::for_game(game, data_dir) {
        Some(p) => {
            let groups: Vec<crate::config::ContentSwitch> = crate::config::content_switches(game)
                .into_iter()
                .map(|mut g| {
                    g.pages.retain(|id| p.options.iter().any(|o| o.id == *id));
                    g
                })
                .filter(|g| !g.setting.is_empty() || !g.areas.is_empty() || !g.pages.is_empty())
                .collect();
            serde_json::json!({ "pages": p.list.iter().map(|i| serde_json::json!({ "id": i.id, "option": i.option, "any_of": i.any_of })).collect::<Vec<_>>(), "options": p.options, "groups": groups })
        }
        None => serde_json::json!({ "pages": [], "options": [], "groups": [] }),
    }
}

#[cfg(test)]
mod content_tests {
    #[test]
    fn gta6_whats_translated_switches_cover_what_the_game_has() {
        let dir = std::env::temp_dir().join(format!("vit-content-{}", std::process::id()));
        let v = super::page_options("gta6", &dir);
        let groups = v["groups"].as_array().unwrap();
        // every switch kept: each page one the built-in script declares
        // (Gamefa: the weapon wheel is not translated, owner 2026-11-24 F021: its switch has no page)
        assert_eq!(groups.len(), crate::config::content_switches("gta6").len() - 1);
        let ids: Vec<&str> = groups.iter().map(|g| g["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [
            "phone_text", "phone_bubble",
            "pause_home", "pause_map", "pause_map_index", "pause_map_box", "pause_map_buttons", "pause_brief", "pause_jason_lucia", "pause_progress", "pause_help", "pause_settings", "pause_tabs",
            "help", "instructions", "game_notices", "buttons",
            "wasted", "mission_failed", "photo_mode", "place_lookup",
        ]);
        // each page switch on by default (today's behaviour) but one that replaces another, and every switch
        // the script declares is one of them
        // (none left over as a card of its own, none covering another)
        let options = v["options"].as_array().unwrap();
        let page_ids: Vec<&serde_json::Value> = groups.iter().flat_map(|g| g["pages"].as_array().unwrap()).collect();
        for opt in options {
            assert!(page_ids.contains(&&opt["id"]), "{} has a checkbox", opt["id"]);
            assert_eq!(opt["on"], opt["replaces"] == "", "{}", opt["id"]);
        }
        // the pause menu looked for while any of its parts is on
        let pause = v["pages"].as_array().unwrap().iter().find(|p| p["id"] == "gta6_pause").unwrap();
        assert_eq!(pause["any_of"].as_array().unwrap().len(), 11, "its 8 parts and the map's 3");
        // another game has none
        assert!(super::page_options("rdr2", &dir)["groups"].as_array().unwrap().is_empty());
    }

    /// A profile from before the switches were split keeps what it had: the pause menu's parts as "pause_menu"
    /// was set, "mission_failed" as "wasted" (one switch for Wasted, Busted and Failed then).
    #[test]
    fn gta6_split_switches_start_as_the_old_ones_were() {
        let dir = std::env::temp_dir().join(format!("vit-split-{}", std::process::id()));
        let p = super::Pages::for_game("gta6", &dir).expect("built-in script");
        let parts = ["pause_home", "pause_map", "pause_brief", "pause_jason_lucia", "pause_progress", "pause_help", "pause_settings", "pause_tabs"];
        let pause = p.info("gta6_pause").unwrap().clone();
        let failed = p.info("gta6_failed").unwrap().clone();
        // a new profile: everything on
        let mut o = crate::config::ProfileOpts::default();
        assert!(parts.iter().all(|id| p.switch_on(&o, id)) && p.page_on(&o, &pause) && p.page_on(&o, &failed));
        // the old switches off: their parts off, the pages not looked for
        o.more.insert("pause_menu".into(), false);
        o.more.insert("wasted".into(), false);
        assert!(parts.iter().all(|id| !p.switch_on(&o, id)) && !p.page_on(&o, &pause));
        assert!(!p.switch_on(&o, "mission_failed") && !p.page_on(&o, &failed));
        // one part turned on again: the menu looked for, the others still off
        o.more.insert("pause_map".into(), true);
        assert!(p.page_on(&o, &pause) && !p.switch_on(&o, "pause_brief"));
        // Mission failed on its own, Wasted and Busted still off
        o.more.insert("mission_failed".into(), true);
        assert!(p.page_on(&o, &failed) && !p.switch_on(&o, "wasted"));
    }
}
