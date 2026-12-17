//! Gamefa, owner 2026-12-17 ("the game still drops frames on my PC: how do I find out why? the processor, memory and graphics
//! in the app's footer?"): what this PC is doing, measured every two seconds: the whole PC's, the app's own and the remote
//! play window's. In full screen nobody sees the footer, so the last minutes are kept and summed up for after the game, and
//! for the support report.
//! (No other file of the app is used: tools/capture-check builds it by itself and tries it on a real Windows.)

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const EVERY: Duration = Duration::from_secs(2);
/// How much is kept: ten minutes.
const KEPT: usize = 300;

/// One measurement: percents of the whole PC, megabytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    pub cpu: f32,
    pub cpu_app: f32,
    pub cpu_game: f32,
    pub ram: u32,
    pub ram_all: u32,
    pub ram_app: u32,
    /// the busiest engine of the graphics card (as Task Manager's number); None: Windows doesn't say
    pub gpu: Option<f32>,
    pub gpu_app: Option<f32>,
    pub gpu_game: Option<f32>,
    /// the card's own memory in use
    pub vram: Option<u32>,
    /// the remote play window is open
    pub game: bool,
}

static KEEP: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());

fn keep(s: Sample) {
    let mut k = KEEP.lock().unwrap_or_else(|e| e.into_inner());
    k.push_back(s);
    while k.len() > KEPT {
        k.pop_front();
    }
}

/// Average, and the highest that held for a while (the 95th of 100: one spike isn't the story).
fn avg_high(mut v: Vec<f32>) -> Option<(f32, f32)> {
    if v.is_empty() {
        return None;
    }
    let avg = v.iter().sum::<f32>() / v.len() as f32;
    v.sort_by(f32::total_cmp);
    Some((avg, v[(v.len() * 95 / 100).min(v.len() - 1)]))
}

/// {"now": the last measurement, "play": the last ten minutes' while the game's window was open}.
pub fn status() -> serde_json::Value {
    let k: Vec<Sample> = KEEP.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect();
    let one = |s: &Sample| {
        serde_json::json!({
            "cpu": s.cpu.round(), "cpu_app": s.cpu_app.round(), "cpu_game": s.cpu_game.round(),
            "ram": s.ram, "ram_all": s.ram_all, "ram_app": s.ram_app,
            "gpu": s.gpu.map(f32::round), "gpu_app": s.gpu_app.map(f32::round), "gpu_game": s.gpu_game.map(f32::round), "vram": s.vram, "game": s.game,
        })
    };
    let play: Vec<Sample> = k.iter().filter(|s| s.game).copied().collect();
    let stat = |f: &dyn Fn(&Sample) -> Option<f32>| avg_high(play.iter().filter_map(f).collect()).map(|(a, h)| serde_json::json!({ "avg": a.round(), "high": h.round() }));
    serde_json::json!({
        "now": k.last().map(one),
        "play": (play.len() >= 5).then(|| serde_json::json!({
            "seconds": play.len() as u64 * EVERY.as_secs(),
            "cpu": stat(&|s| Some(s.cpu)), "cpu_app": stat(&|s| Some(s.cpu_app)), "cpu_game": stat(&|s| Some(s.cpu_game)),
            "gpu": stat(&|s| s.gpu), "gpu_app": stat(&|s| s.gpu_app), "gpu_game": stat(&|s| s.gpu_game),
            "ram": stat(&|s| Some(s.ram as f32)), "ram_all": play.last().map(|s| s.ram_all),
        })),
    })
}

/// Pictures the stream lost on the network, from gamefa-chiaki's session log ("Detected missing or corrupt frame(s) from 10 to 12").
pub fn lost_frames(log: &str) -> u64 {
    log.lines()
        .filter_map(|l| {
            let (a, b) = l.split_once("missing or corrupt frame(s) from ")?.1.split_once(" to ")?;
            let b: String = b.chars().take_while(char::is_ascii_digit).collect();
            let (a, b) = (a.trim().parse::<u64>().ok()?, b.parse::<u64>().ok()?);
            // (the numbers start again after 65535)
            Some(if b >= a { (b - a).max(1) } else { 1 })
        })
        .sum()
}

/// A graphics counter's name: "pid_4412_luid_0x00000000_0x0000C5D1_phys_0_eng_0_engtype_3D" -> (4412, the card and its engine).
fn gpu_name(n: &str) -> Option<(u32, &str)> {
    let (pid, engine) = n.strip_prefix("pid_")?.split_once('_')?;
    Some((pid.parse().ok()?, engine))
}

/// (all, app's, game's) of the engines' use: each engine summed over the programs; the busiest one is the number.
fn gpu_use(v: &[(String, f64)], app: &HashSet<u32>, game: &HashSet<u32>) -> (f32, f32, f32) {
    let (mut all, mut a, mut g): (HashMap<&str, f64>, HashMap<&str, f64>, HashMap<&str, f64>) = Default::default();
    for (n, x) in v {
        let Some((pid, e)) = gpu_name(n) else { continue };
        *all.entry(e).or_default() += x;
        if app.contains(&pid) {
            *a.entry(e).or_default() += x;
        }
        if game.contains(&pid) {
            *g.entry(e).or_default() += x;
        }
    }
    let top = |m: HashMap<&str, f64>| m.values().cloned().fold(0.0, f64::max).min(100.0) as f32;
    (top(all), top(a), top(g))
}

/// The app's programs (itself and what it started, WebView2's) and the game's (gamefa-chiaki, or Sony's remote play).
fn whose(list: &[(u32, u32, String)], me: u32) -> (HashSet<u32>, HashSet<u32>) {
    let game: HashSet<u32> = list.iter().filter(|(_, _, n)| matches!(n.to_ascii_lowercase().as_str(), "chiaki.exe" | "remoteplay.exe")).map(|p| p.0).collect();
    let mut app = HashSet::from([me]);
    loop {
        let more: Vec<u32> = list.iter().filter(|(pid, up, _)| *pid != 0 && app.contains(up) && !app.contains(pid) && !game.contains(pid)).map(|p| p.0).collect();
        if more.is_empty() {
            return (app, game);
        }
        app.extend(more);
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::{GetCurrentThread, GetProcessTimes, GetSystemTimes, OpenProcess, SetThreadPriority, PROCESS_QUERY_LIMITED_INFORMATION, THREAD_PRIORITY_BELOW_NORMAL};

    fn ticks(t: FILETIME) -> u64 {
        ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
    }

    fn programs() -> Vec<(u32, u32, String)> {
        let mut out = Vec::new();
        unsafe {
            let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(h, &mut e).is_ok();
            while ok {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                out.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
                ok = Process32NextW(h, &mut e).is_ok();
            }
            let _ = CloseHandle(h);
        }
        out
    }

    /// (processor time so far, memory in MB) of one program.
    fn one(pid: u32) -> Option<(u64, u32)> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let (mut a, mut b, mut k, mut u) = Default::default();
            let t = GetProcessTimes(h, &mut a, &mut b, &mut k, &mut u).ok().map(|_| ticks(k) + ticks(u));
            let mut m = PROCESS_MEMORY_COUNTERS::default();
            let mem = GetProcessMemoryInfo(h, &mut m, std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32).map(|_| (m.WorkingSetSize >> 20) as u32).unwrap_or(0);
            let _ = CloseHandle(h);
            Some((t?, mem))
        }
    }

    /// The graphics card's counters (Windows 10 1709 and later; not there: no number).
    struct Gpu {
        q: PDH_HQUERY,
        engines: PDH_HCOUNTER,
        memory: Option<PDH_HCOUNTER>,
    }

    impl Gpu {
        fn new() -> Option<Gpu> {
            unsafe {
                let (mut q, mut engines, mut memory) = (PDH_HQUERY::default(), PDH_HCOUNTER::default(), PDH_HCOUNTER::default());
                if PdhOpenQueryW(PCWSTR::null(), 0, &mut q) != 0 || PdhAddEnglishCounterW(q, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut engines) != 0 {
                    return None;
                }
                let m = PdhAddEnglishCounterW(q, w!("\\GPU Adapter Memory(*)\\Dedicated Usage"), 0, &mut memory) == 0;
                PdhCollectQueryData(q);
                Some(Gpu { q, engines, memory: m.then_some(memory) })
            }
        }

        fn values(c: PDH_HCOUNTER) -> Vec<(String, f64)> {
            unsafe {
                let (mut size, mut n) = (0u32, 0u32);
                PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut n, None);
                if size == 0 {
                    return Vec::new();
                }
                // (the names are behind the items, in the same room; u64s: aligned as the items are)
                let mut room = vec![0u64; size as usize / 8 + 1];
                let p = room.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut n, Some(p)) != 0 {
                    return Vec::new();
                }
                std::slice::from_raw_parts(p, n as usize)
                    .iter()
                    .filter(|i| i.FmtValue.CStatus <= 1)
                    .map(|i| (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue))
                    .collect()
            }
        }
    }

    pub fn run(mut each: impl FnMut(Sample) -> bool) {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
        let me = std::process::id();
        let gpu = Gpu::new();
        let mut before: Option<(u64, u64, HashMap<u32, u64>)> = None;
        loop {
            let t0 = Instant::now();
            let (app, game) = whose(&programs(), me);
            let mut s = Sample { game: !game.is_empty(), ..Default::default() };
            let mut times = HashMap::new();
            for pid in app.iter().chain(&game) {
                if let Some((t, m)) = one(*pid) {
                    times.insert(*pid, t);
                    if app.contains(pid) {
                        s.ram_app += m;
                    }
                }
            }
            unsafe {
                let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
                if GlobalMemoryStatusEx(&mut m).is_ok() {
                    s.ram_all = (m.ullTotalPhys >> 20) as u32;
                    s.ram = ((m.ullTotalPhys - m.ullAvailPhys) >> 20) as u32;
                }
                let (mut idle, mut kernel, mut user) = Default::default();
                let _ = GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user));
                // (the kernel's time holds the idle time)
                let (idle, all) = (ticks(idle), ticks(kernel) + ticks(user));
                if let Some((i0, a0, t0)) = &before {
                    let span = all.saturating_sub(*a0).max(1) as f32;
                    s.cpu = (100.0 - idle.saturating_sub(*i0) as f32 * 100.0 / span).clamp(0.0, 100.0);
                    let part = |who: &HashSet<u32>| {
                        who.iter().filter_map(|p| Some(times.get(p)?.saturating_sub(*t0.get(p)?))).sum::<u64>() as f32 * 100.0 / span
                    };
                    s.cpu_app = part(&app).min(100.0);
                    s.cpu_game = part(&game).min(100.0);
                }
                if let Some(g) = &gpu {
                    if PdhCollectQueryData(g.q) == 0 {
                        let v = Gpu::values(g.engines);
                        if !v.is_empty() {
                            let (a, b, c) = gpu_use(&v, &app, &game);
                            (s.gpu, s.gpu_app, s.gpu_game) = (Some(a), Some(b), Some(c));
                        }
                        s.vram = g.memory.map(Gpu::values).filter(|v| !v.is_empty()).map(|v| (v.iter().map(|x| x.1).fold(0.0, f64::max) / 1_048_576.0) as u32);
                    }
                }
                let first = before.is_none();
                before = Some((idle, all, times));
                if !first && !each(s) {
                    return;
                }
            }
            std::thread::sleep(EVERY.saturating_sub(t0.elapsed()).max(Duration::from_millis(500)));
        }
    }
}

/// Measures from now on, on a thread of its own.
pub fn start() {
    #[cfg(windows)]
    std::thread::spawn(|| {
        win::run(|s| {
            keep(s);
            true
        })
    });
    #[cfg(not(windows))]
    let _ = (keep as fn(Sample), whose as fn(&[(u32, u32, String)], u32) -> _, gpu_use as fn(&[(String, f64)], &HashSet<u32>, &HashSet<u32>) -> _, Instant::now);
}

/// A few measurements, for tools/capture-check.
#[cfg(windows)]
#[allow(dead_code)]
pub fn some(n: usize) -> Vec<Sample> {
    let mut v = Vec::new();
    win::run(|s| {
        keep(s);
        v.push(s);
        v.len() < n
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_what_the_network_lost() {
        let l = "[W] Detected missing or corrupt frame(s) from 10 to 12\n[I] x\n[W] Detected missing or corrupt frame(s) from 65535 to 0\n";
        assert_eq!(lost_frames(l), 3);
        assert_eq!(lost_frames(""), 0);
    }

    #[test]
    fn tells_the_programs_apart() {
        let p = |a: u32, b: u32, n: &str| (a, b, n.to_string());
        let l = [p(0, 0, "Idle"), p(10, 4, "Gamefa.exe"), p(11, 10, "msedgewebview2.exe"), p(12, 11, "msedgewebview2.exe"), p(13, 10, "chiaki.exe"), p(20, 4, "other.exe")];
        let (app, game) = whose(&l, 10);
        assert_eq!((app, game), (HashSet::from([10, 11, 12]), HashSet::from([13])));
    }

    #[test]
    fn the_busiest_engine_is_the_number() {
        let e = |pid: u32, t: &str, v: f64| (format!("pid_{pid}_luid_0x0_0x1_phys_0_eng_0_engtype_{t}"), v);
        let v = [e(10, "3D", 5.0), e(13, "3D", 30.0), e(99, "3D", 20.0), e(13, "VideoDecode", 40.0)];
        let (all, app, game) = gpu_use(&v, &HashSet::from([10]), &HashSet::from([13]));
        assert_eq!((all, app, game), (55.0, 5.0, 40.0));
    }
}
