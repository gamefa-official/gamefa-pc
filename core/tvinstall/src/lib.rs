//! Gamefa's app put on a television from the phone or computer beside it (owner 2026-12-25: "we support every way, the player
//! picks"). LG and Samsung TVs in their makers' developer mode, Android TVs with USB debugging: over the home network only, no
//! maker's tools, no computer needed. The apps start one job, ask its state again and again, and show the Persian text it says.

pub mod adb;
pub mod lg;
pub mod samsung;
pub mod text;

use easytizen_core::cancel::CancelToken;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Why it did not work: a code (its Persian text is in `text`), and what the TV or the network said, for the support report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub code: &'static str,
    pub detail: String,
    /// said to the player under the code's text: the addresses it is about
    pub more: String,
}

pub fn fail<T>(code: &'static str, detail: impl std::fmt::Display) -> Result<T, Fail> {
    Err(Fail { code, detail: detail.to_string().chars().take(600).collect(), more: String::new() })
}

/// What a job reports while it works.
pub struct Says {
    pub cancel: CancelToken,
    state: Arc<Mutex<State>>,
}

impl Says {
    pub fn step(&self, code: &'static str) {
        let mut s = lock(&self.state);
        if s.stage != code {
            s.stage = code.into();
            s.say = text::stage(code).into();
            s.log.push(code.into());
        }
        s.percent = None;
    }

    pub fn percent(&self, p: u8) {
        lock(&self.state).percent = Some(p.min(100));
    }

    /// a line for the support report (never a password or a key)
    pub fn log(&self, line: impl Into<String>) {
        let line: String = line.into().chars().take(300).collect();
        lock(&self.state).log.push(line);
    }

    /// a page the player has to open (Samsung's sign-in); empty: done with it
    pub fn open(&self, url: &str) {
        lock(&self.state).open = url.into();
    }

    pub fn stopped(&self) -> Result<(), Fail> {
        if self.cancel.is_cancelled() { fail("stopped", "") } else { Ok(()) }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default, Clone, Serialize)]
pub struct State {
    pub stage: String,
    /// what it is doing, in Persian
    pub say: String,
    pub percent: Option<u8>,
    pub open: String,
    pub done: bool,
    pub ok: bool,
    /// a failure's code and its Persian explanation with what to do
    pub code: String,
    pub error: String,
    pub detail: String,
    pub log: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Ask {
    /// "lg", "samsung", "android", or "lg_renew" (LG's developer mode kept for another 1000 hours)
    pub kind: String,
    pub address: String,
    /// the code LG's Developer Mode app shows
    #[serde(default)]
    pub passphrase: String,
    /// "beside" (the TV app that works with this phone or computer) or "alone" (Android, Samsung: the one that needs neither)
    #[serde(default)]
    pub app: String,
}

/// One installation, running on a thread of its own.
pub struct Job {
    cancel: CancelToken,
    state: Arc<Mutex<State>>,
}

impl Job {
    /// `dir`: a folder of the app's own, for the keys made for the TVs. `ask`: see `Ask`, as JSON.
    pub fn start(dir: &str, ask: &str) -> Job {
        let job = Job { cancel: CancelToken::new(), state: Arc::default() };
        let says = Says { cancel: job.cancel.clone(), state: job.state.clone() };
        let (dir, ask) = (PathBuf::from(dir), ask.to_string());
        std::thread::spawn(move || {
            // (a crash inside is a failure with a text like any other, never an app that waits forever)
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&dir, &ask, &says))).unwrap_or_else(|_| fail("inner", "panic"));
            let mut s = lock(&says.state);
            s.done = true;
            s.open.clear();
            match r {
                Ok(()) => {
                    s.ok = true;
                    s.percent = Some(100);
                    s.say = text::stage("done").into();
                }
                Err(e) => {
                    s.error = format!("{}{}{}", text::error(e.code), if e.more.is_empty() { "" } else { "\n" }, e.more);
                    s.code = e.code.into();
                    s.log.push(format!("failed: {} {}", e.code, e.detail));
                    s.detail = e.detail;
                }
            }
        });
        job
    }

    pub fn state(&self) -> String {
        serde_json::to_string(&*lock(&self.state)).unwrap_or_default()
    }

    pub fn stop(&self) {
        self.cancel.cancel();
    }
}

fn run(dir: &Path, ask: &str, says: &Says) -> Result<(), Fail> {
    let ask: Ask = serde_json::from_str(ask).or_else(|e| fail("inner", e))?;
    let ip = address(&ask.address)?;
    std::fs::create_dir_all(dir).or_else(|e| fail("inner", e))?;
    says.log(format!("{} {}", ask.kind, ask.app));
    match ask.kind.as_str() {
        "lg" => lg::install(dir, ip, &ask.passphrase, &Get::app("Gamefa-LG.ipk"), says),
        "lg_renew" => lg::renew(dir, ip, says),
        "samsung" => {
            let app = if ask.app == "alone" { samsung::ALONE } else { samsung::BESIDE };
            samsung::install(dir, ip, &app, &Get::app(app.file), says)
        }
        "android" => {
            let app = if ask.app == "alone" { adb::ALONE } else { adb::BESIDE };
            adb::install(dir, SocketAddr::new(IpAddr::V4(ip), adb::PORT), &app, &Get::app(app.file), says)
        }
        k => fail("inner", k),
    }
}

/// An address on the home network, as typed (Persian digits too).
pub fn address(typed: &str) -> Result<Ipv4Addr, Fail> {
    let plain: String = typed
        .trim()
        .chars()
        .map(|c| match c {
            '۰'..='۹' => (b'0' + (c as u32 - '۰' as u32) as u8) as char,
            '٠'..='٩' => (b'0' + (c as u32 - '٠' as u32) as u8) as char,
            c => c,
        })
        .collect();
    match plain.parse::<Ipv4Addr>() {
        Ok(ip) if ip.is_private() || ip.is_link_local() || ip.is_loopback() || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])) => Ok(ip),
        _ => fail("address", plain),
    }
}

/// Where the TV app comes from: the newest version, as the site gives it.
pub struct Get(pub Vec<String>);

impl Get {
    fn app(file: &str) -> Get {
        Get(vec![format!("https://dl.gamefa.net/{file}"), format!("https://dl.gamefa.com/user4/gamefa-app/{file}")])
    }

    /// The file, kept in memory (the TV apps are 0.2 to 60 MB).
    pub fn bytes(&self, says: &Says) -> Result<Vec<u8>, Fail> {
        says.step("download");
        let mut why = String::new();
        for url in &self.0 {
            says.stopped()?;
            match self.one(url, says) {
                Ok(b) if b.starts_with(b"PK\x03\x04") || b.starts_with(b"!<arch>\n") => return Ok(b),
                Ok(b) => why = format!("not the app: {} bytes", b.len()),
                Err(e) if e.code == "stopped" => return Err(e),
                Err(e) => why = e.detail,
            }
            says.log(format!("download: {why}"));
        }
        fail("download", why)
    }

    fn one(&self, url: &str, says: &Says) -> Result<Vec<u8>, Fail> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(20)))
            .timeout_global(Some(Duration::from_secs(900)))
            .build()
            .into();
        let mut r = agent.get(url).header("User-Agent", "Gamefa").call().or_else(|e| fail("download", e))?;
        let size: usize = r.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut body = r.body_mut().as_reader().take(200 << 20);
        let (mut all, mut part) = (Vec::with_capacity(size.min(200 << 20)), vec![0u8; 64 << 10]);
        loop {
            says.stopped()?;
            let n = body.read(&mut part).or_else(|e| fail("download", e))?;
            if n == 0 {
                break;
            }
            all.extend_from_slice(&part[..n]);
            if size > 0 {
                says.percent((all.len() * 100 / size) as u8);
            }
        }
        if size > 0 && all.len() != size { fail("download", format!("{} of {size} bytes", all.len())) } else { Ok(all) }
    }
}

/// A plain page of a device on the home network.
pub(crate) fn lan_get(url: &str, within: Duration) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(within)).proxy(None).build().into();
    agent.get(url).call().map_err(|e| e.to_string())?.body_mut().with_config().limit(256 << 10).read_to_vec().map_err(|e| e.to_string())
}

/// "open", "refused" (the TV is there, that service is not) or "silent".
pub(crate) fn port(ip: Ipv4Addr, port: u16, within: Duration) -> &'static str {
    match TcpStream::connect_timeout(&SocketAddr::from((ip, port)), within) {
        Ok(_) => "open",
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => "refused",
        Err(_) => "silent",
    }
}

/// This device's own address on the way to `ip`: what a Samsung TV has to be told.
pub fn my_address(ip: Ipv4Addr) -> Option<Ipv4Addr> {
    easytizen_core::connectivity::local_ip_towards(ip)
}

/// This device's address on the home network.
pub fn my_lan_address() -> Option<Ipv4Addr> {
    // (the way out to the internet; only asked of the system, nothing is sent)
    home_address(lan(), my_address(Ipv4Addr::new(1, 1, 1, 1)))
}

/// F331 (#2149, 2027-01-01): a phone on the home's Wi-Fi with its own hotspot on has two addresses, and the hotspot's (192.168.254.251) was
/// the one to be typed on the TV, which then let nobody in. First the one the internet is reached by, then a Wi-Fi or cable, a hotspot last.
fn home_address(all: Vec<(Ipv4Addr, String)>, route: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    const OWN: [&str; 9] = ["swlan", "softap", "ap", "p2p", "rndis", "usb", "ncm", "bt-pan", "br"];
    all.into_iter()
        .min_by_key(|(ip, name)| {
            let n = name.to_lowercase();
            let net = match ip.octets() {
                [192, 168, ..] => 0,
                [10, ..] => 1,
                _ => 2,
            };
            // (wlan0 before wlan1: some phones' hotspot is the second)
            (route != Some(*ip), OWN.iter().any(|s| n.starts_with(s)), net, n)
        })
        .map(|(ip, _)| ip)
}

/// F328 (#2144, 2027-01-01): is this address one a TV at home can reach? A phone without Wi-Fi showed its SIM's address (10.151.45.41) as the one
/// to be typed on the TV. Operators give private addresses too, and each phone maker names that interface its own way: on a phone an address of
/// theirs (10…, 172.16-31…) counts only on an interface that is surely Wi-Fi, a hotspot or a cable; 192.168… is never an operator's.
fn at_home(ip: Ipv4Addr, name: &str, phone: bool) -> bool {
    const AWAY: [&str; 18] =
        ["tun", "ppp", "rmnet", "ccmni", "docker", "veth", "utun", "wg", "tap", "pdp", "ipsec", "vmnet", "virbr", "v4-", "clat", "seth", "ccemni", "dummy"];
    const HOME: [&str; 12] = ["wlan", "swlan", "wifi", "ap", "softap", "eth", "usb", "rndis", "ncm", "bt-pan", "p2p", "br"];
    let n = name.to_lowercase();
    ip.is_private() && !AWAY.iter().any(|s| n.starts_with(s)) && (!phone || ip.octets()[0] == 192 || HOME.iter().any(|s| n.starts_with(s)))
}

fn lan() -> Vec<(Ipv4Addr, String)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if at_home(a.ip, &i.name, cfg!(target_os = "android")) => Some((a.ip, i.name)),
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Found {
    pub address: String,
    pub name: String,
    /// its developer mode answers already
    pub ready: bool,
}

/// The TVs of this kind on the home network (about 3 seconds).
pub fn find(kind: &str) -> Vec<Found> {
    // (the port that tells the kind; the one that has to be open for an installation)
    let (known, wanted): (&[u16], u16) = match kind {
        "lg" => (&[3000, 3001, 9922], 9922),
        "samsung" => (&[8001, 26101], 26101),
        _ => (&[5555, 6466, 8009], adb::PORT),
    };
    let mut hosts: Vec<Ipv4Addr> = Vec::new();
    for (ip, _) in lan() {
        let [a, b, c, me] = ip.octets();
        hosts.extend((1..255).filter(|d| *d != me).map(|d| Ipv4Addr::new(a, b, c, d)));
    }
    hosts.sort();
    hosts.dedup();
    let left = Mutex::new(hosts.into_iter());
    let found = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..64 {
            s.spawn(|| {
                loop {
                    let Some(ip) = lock(&left).next() else { return };
                    let ready = port(ip, wanted, Duration::from_millis(500)) == "open";
                    if ready || known.iter().any(|p| *p != wanted && port(ip, *p, Duration::from_millis(300)) == "open") {
                        lock(&found).push(Found { address: ip.to_string(), name: name(kind, ip), ready });
                    }
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap_or_else(|e| e.into_inner());
    found.retain(|f| !f.name.is_empty());
    found.sort_by_key(|f| (!f.ready, f.address.parse::<Ipv4Addr>().ok()));
    found
}

pub fn find_json(kind: &str) -> String {
    serde_json::to_string(&find(kind)).unwrap_or_default()
}

/// Every kind of TV with its ways (`text::guide`, this device's address at home in it): [{name, ways: […]}].
pub fn ways_json(port: u16) -> String {
    let me = my_lan_address().map(|ip| ip.to_string()).unwrap_or_default();
    let way = |w: &&str| serde_json::from_str::<serde_json::Value>(&text::guide(w, &me, port)).unwrap_or_default();
    // (Hisense: only where the phone itself has the game's picture to give)
    let hisense = cfg!(any(target_os = "android", test)).then_some(&text::HISENSE);
    let all: Vec<_> = text::BRANDS.iter().chain(hisense).map(|(name, ways)| serde_json::json!({ "name": name, "ways": ways.iter().map(way).collect::<Vec<_>>() })).collect();
    serde_json::to_string(&all).unwrap_or_default()
}

/// The TV's own name; empty: not this kind of TV at all.
fn name(kind: &str, ip: Ipv4Addr) -> String {
    let read = |url: String| lan_get(&url, Duration::from_millis(1500)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let text = |v: Option<&serde_json::Value>| v.and_then(|v| v.as_str()).unwrap_or("").trim().chars().take(60).collect::<String>();
    match kind {
        "lg" => "LG".into(),
        "samsung" => {
            let v = read(format!("http://{ip}:8001/api/v2/"));
            let d = v.as_ref().map(|v| &v["device"]);
            let n = text(d.map(|d| &d["name"]));
            if n.is_empty() { "Samsung".into() } else { n }
        }
        _ => {
            let n = text(read(format!("http://{ip}:8008/setup/eureka_info")).as_ref().map(|v| &v["name"]));
            if n.is_empty() { "Android TV".into() } else { n }
        }
    }
}

#[cfg(test)]
pub(crate) fn quiet() -> Says {
    Says { cancel: CancelToken::new(), state: Arc::default() }
}

#[cfg(test)]
impl Says {
    pub(crate) fn seen(&self) -> State {
        lock(&self.state).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sims_address_is_not_the_homes() {
        // F328 (#2144): what was shown to a player with the phone's Wi-Fi off
        for (ip, name, home) in [
            ("10.151.45.41", "rmnet_data2", false),
            ("10.151.45.41", "seth_lte0", false),
            ("10.151.45.41", "pdp0", false),
            ("10.151.45.41", "x_new_name0", false),
            ("100.72.1.9", "rmnet1", false),
            ("10.0.0.7", "wlan0", true),
            ("172.20.10.2", "wlan1", true),
            ("192.168.1.9", "wlan0", true),
            ("192.168.43.1", "ap0", true),
            ("192.168.60.157", "swlan0", true),
            ("192.168.1.9", "x_new_name0", true),
            ("10.8.0.2", "tun0", false),
        ] {
            assert_eq!(super::at_home(ip.parse().unwrap(), name, true), home, "{ip} {name}");
        }
        // F331 (#2149): the home's Wi-Fi and the phone's own hotspot, in any order, with or without the internet by it
        let two = |a: (&str, &str), b: (&str, &str), route: &str| {
            let l = |x: (&str, &str)| (x.0.parse().unwrap(), x.1.to_string());
            super::home_address(vec![l(a), l(b)], route.parse().ok()).unwrap().to_string()
        };
        let (home, own) = (("192.168.1.23", "wlan0"), ("192.168.254.251", "swlan0"));
        for route in ["192.168.1.23", "10.151.45.41", ""] {
            assert_eq!((two(home, own, route), two(own, home, route)), ("192.168.1.23".into(), "192.168.1.23".into()), "{route}");
        }
        assert_eq!(two(("192.168.43.1", "wlan1"), ("10.0.0.7", "wlan0"), "10.0.0.7"), "10.0.0.7");
        assert_eq!(two(("192.168.56.1", "VirtualBox"), ("192.168.1.5", "Ethernet"), "192.168.1.5"), "192.168.1.5");
        assert_eq!(super::home_address(vec![("192.168.43.1".parse().unwrap(), "ap0".into())], "10.151.45.41".parse().ok()).unwrap().to_string(), "192.168.43.1");
        assert_eq!(super::home_address(vec![], None), None);
        // a computer names its cards as it likes
        assert!(super::at_home("10.0.0.7".parse().unwrap(), "Ethernet 2", false) && super::at_home("10.0.0.7".parse().unwrap(), "en0", false));
    }

    #[test]
    fn only_home_addresses() {
        assert_eq!(address(" ۱۹۲.۱۶۸.۱.۷ ").unwrap(), Ipv4Addr::new(192, 168, 1, 7));
        for bad in ["8.8.8.8", "", "tv", "192.168.1", "192.168.1.300", "192.168.1.7:80"] {
            assert_eq!(address(bad).unwrap_err().code, "address", "{bad}");
        }
    }

    #[test]
    fn a_job_ends_with_a_persian_text() {
        let dir = tempfile::tempdir().unwrap();
        let j = Job::start(dir.path().to_str().unwrap(), r#"{"kind":"lg","address":"8.8.8.8"}"#);
        for _ in 0..100 {
            if j.state().contains("\"done\":true") { break }
            std::thread::sleep(Duration::from_millis(20));
        }
        let v: serde_json::Value = serde_json::from_str(&j.state()).unwrap();
        assert_eq!((v["done"].as_bool(), v["ok"].as_bool(), v["code"].as_str()), (Some(true), Some(false), Some("address")));
        assert!(v["error"].as_str().unwrap().contains("آدرس"));
    }

    #[test]
    fn guides() {
        let v: serde_json::Value = serde_json::from_str(&ways_json(8791)).unwrap();
        let ways: Vec<_> = v.as_array().unwrap().iter().flat_map(|b| b["ways"].as_array().unwrap()).collect();
        assert_eq!(ways.iter().map(|w| w["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["lg_web", "lg", "samsung", "android", "vidaa"]);
        for w in ways {
            assert!(w["steps"].as_array().unwrap().len() >= 5 && !w["who"].as_str().unwrap().is_empty() && !w["trial"].as_str().unwrap().is_empty(), "{w}");
        }
        assert!(text::guide("samsung", "192.168.1.9", 8791).contains(": 192.168.1.9"));
        assert!(text::guide("lg_web", "192.168.1.9", 8795).contains("http://192.168.1.9:8795"));
        // (not at home: never half an address)
        assert!(!text::guide("lg_web", "", 8791).contains("http://"));
    }

    #[test]
    fn every_code_used_has_its_text() {
        let src = [include_str!("lib.rs"), include_str!("lg.rs"), include_str!("adb.rs"), include_str!("samsung.rs")].concat();
        for (mark, of) in [("fail(\"", text::error as fn(&str) -> &'static str), ("step(\"", text::stage)] {
            for p in src.split(mark).skip(1) {
                let code = p.split('"').next().unwrap();
                if code.chars().all(|c| c.is_ascii_lowercase() || c == '_') && !code.is_empty() {
                    assert!(!of(code).is_empty(), "{mark}{code}");
                }
            }
        }
    }
}
