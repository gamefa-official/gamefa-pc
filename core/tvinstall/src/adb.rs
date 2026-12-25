//! Android TVs and boxes: with "USB debugging" on, most of them open Android's debug bridge on the home network too (port 5555).
//! The oldest way of it (no features named, no TLS), which every one of them still speaks: the TV asks "Allow debugging?" once,
//! the APK goes up, Android's own installer puts it on, and the app gets the leave to draw over the console's picture, which
//! many TVs have no page for.

use crate::{Fail, Get, Says, fail};
use base64::Engine;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use rsa::traits::PublicKeyParts;
use rsa::{BoxedUint, Pkcs1v15Sign, PrivateKey};
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

pub const PORT: u16 = 5555;

#[derive(Clone, Copy)]
pub struct App {
    pub file: &'static str,
    pub package: &'static str,
}

/// the TV app that works with the phone or computer beside it
pub const BESIDE: App = App { file: "gamefatv.apk", package: "com.gamefa.tv" };
/// the one that needs neither
pub const ALONE: App = App { file: "gamefatv2.apk", package: "com.gamefa.translator.tv" };

const CNXN: u32 = 0x4e58_4e43;
const AUTH: u32 = 0x4854_5541;
const STLS: u32 = 0x534c_5453;
const OPEN: u32 = 0x4e45_504f;
const OKAY: u32 = 0x5941_4b4f;
const WRTE: u32 = 0x4554_5257;
const CLSE: u32 = 0x4553_4c43;
/// what this side takes at once; a TV's own limit is kept too (4096 on the oldest)
const MOST: usize = 256 << 10;

pub fn install(dir: &Path, to: SocketAddr, app: &App, get: &Get, says: &Says) -> Result<(), Fail> {
    says.step("connect");
    let key = key(dir)?;
    let mut tv = Bridge::connect(to, &key, says)?;
    let sdk = tv.shell("getprop ro.build.version.sdk; getprop ro.product.manufacturer; getprop ro.product.model; getprop ro.product.cpu.abi", 20, says)?;
    says.log(format!("tv: {}", sdk.split_whitespace().collect::<Vec<_>>().join(" ")));
    if app.package == ALONE.package && sdk.lines().next().and_then(|l| l.trim().parse::<u32>().ok()).is_some_and(|v| v < 26) {
        return fail("android_old", sdk.lines().next().unwrap_or(""));
    }
    // (downloaded before the upload on a connection already allowed: a wait for the player's OK is over by now)
    let apk = get.bytes(says)?;
    says.step("upload");
    let file = "/data/local/tmp/gamefa.apk";
    tv.push(&apk, file, says)?;
    says.step("install");
    let mut said = tv.shell(&format!("pm install -r '{file}' 2>&1"), 300, says)?;
    if !said.contains("Success") && said.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
        let _ = tv.shell(&format!("rm -f '{file}'"), 10, says);
        return fail("android_other", said.trim());
    }
    if !said.contains("Success") && said.contains("INSTALL_FAILED_VERSION_DOWNGRADE") {
        // (a newer one is there already: nothing to do but the rest)
        said = "Success".into();
    }
    let _ = tv.shell(&format!("rm -f '{file}'"), 10, says);
    if !said.contains("Success") {
        let low = said.to_uppercase();
        let code = match () {
            _ if low.contains("STORAGE") || low.contains("SPACE") => "space",
            _ if low.contains("OLDER_SDK") => "android_old",
            _ if low.contains("USER_RESTRICTED") || low.contains("ABORTED") || low.contains("VERIFICATION") => "android_blocked",
            _ => "android_install",
        };
        return fail(code, said.trim());
    }
    says.step("start");
    let said = tv.shell(&format!("appops set {} SYSTEM_ALERT_WINDOW allow 2>&1", app.package), 20, says).unwrap_or_default();
    says.log(format!("overlay: {}", said.trim()));
    let _ = tv.shell(&format!("monkey -p {} -c android.intent.category.LEANBACK_LAUNCHER 1 2>&1", app.package), 20, says);
    Ok(())
}

/// This app's own key for the TVs' debug bridges, made here once.
fn key(dir: &Path) -> Result<PrivateKey, Fail> {
    let file = dir.join("adb.key");
    if let Some(k) = std::fs::read_to_string(&file).ok().and_then(|t| PrivateKey::from_pkcs8_pem(&t).ok()) {
        return Ok(k);
    }
    let k = PrivateKey::new(&mut getrandom::SysRng, 2048).or_else(|e| fail("inner", e))?;
    let pem = k.to_pkcs8_pem(LineEnding::LF).or_else(|e| fail("inner", e))?;
    crate::lg::save(&file, pem.as_bytes());
    Ok(k)
}

/// Android's own form of a public key: 64 words, -1/n[0] mod 2^32, n, 2^4096 mod n (little endian), the exponent; and a name.
fn public(k: &PrivateKey) -> Vec<u8> {
    let little = |n: &BoxedUint| {
        let mut b = n.to_le_bytes().to_vec();
        b.resize(256, 0);
        b
    };
    let n = little(k.n().as_ref());
    let low = u32::from_le_bytes([n[0], n[1], n[2], n[3]]);
    // (Newton: each round doubles the bits that are right)
    let mut inverse = 1u32;
    for _ in 0..5 {
        inverse = inverse.wrapping_mul(2u32.wrapping_sub(low.wrapping_mul(inverse)));
    }
    let mut b = Vec::with_capacity(524);
    b.extend_from_slice(&64u32.to_le_bytes());
    b.extend_from_slice(&inverse.wrapping_neg().to_le_bytes());
    b.extend_from_slice(&n);
    b.extend_from_slice(&rr(&n));
    b.extend_from_slice(&65537u32.to_le_bytes());
    let mut out = base64::engine::general_purpose::STANDARD.encode(b).into_bytes();
    out.extend_from_slice(b" gamefa@gamefa\0");
    out
}

/// 2^4096 mod n, by doubling (n: 256 bytes, little endian).
fn rr(n: &[u8]) -> Vec<u8> {
    let less = |a: &[u8], b: &[u8]| a.iter().rev().cmp(b.iter().rev()) == std::cmp::Ordering::Less;
    let mut x = vec![0u8; 257];
    x[0] = 1;
    let mut m = n.to_vec();
    m.push(0);
    for _ in 0..4096 {
        let mut carry = 0;
        for b in x.iter_mut() {
            let v = (*b as u16) << 1 | carry;
            *b = v as u8;
            carry = v >> 8;
        }
        if !less(&x, &m) {
            let mut borrow = 0i16;
            for (a, b) in x.iter_mut().zip(&m) {
                let v = *a as i16 - *b as i16 - borrow;
                borrow = (v < 0) as i16;
                *a = v as u8;
            }
        }
    }
    x.truncate(256);
    x
}

struct Bridge {
    s: TcpStream,
    /// what the TV takes at once
    most: usize,
    next: u32,
}

struct Msg {
    cmd: u32,
    a: u32,
    b: u32,
    data: Vec<u8>,
}

fn io<T>(r: std::io::Result<T>) -> Result<T, Fail> {
    r.or_else(|e| fail("android_lost", e))
}

impl Bridge {
    fn connect(to: SocketAddr, key: &PrivateKey, says: &Says) -> Result<Bridge, Fail> {
        let s = match TcpStream::connect_timeout(&to, Duration::from_secs(6)) {
            Ok(s) => s,
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => return fail("android_debug", e),
            Err(e) => return fail("no_answer", e),
        };
        io(s.set_read_timeout(Some(Duration::from_millis(500))))?;
        io(s.set_write_timeout(Some(Duration::from_secs(60))))?;
        let _ = s.set_nodelay(true);
        let mut t = Bridge { s, most: 4096, next: 0 };
        t.send(CNXN, 0x0100_0000, MOST as u32, b"host::\0")?;
        let mut tokens = 0;
        let mut until = Instant::now() + Duration::from_secs(12);
        loop {
            let m = match t.read(until, says) {
                Err(e) if e.code == "android_silent" => return fail(if tokens > 1 { "android_allow" } else { "android_silent" }, e.detail),
                // (the TV closes it when "Allow debugging?" is refused)
                Err(e) if e.code == "android_lost" && tokens > 1 => return fail("android_allow", e.detail),
                r => r?,
            };
            match m.cmd {
                CNXN => {
                    t.most = (m.b as usize).clamp(4096, MOST);
                    says.log(format!("bridge: {}", String::from_utf8_lossy(&m.data).chars().take(120).collect::<String>()));
                    return Ok(t);
                }
                // (Android 11's "Wireless debugging": a code and TLS first; "USB debugging" is the one wanted)
                STLS => return fail("android_wireless", ""),
                AUTH => {
                    tokens += 1;
                    match tokens {
                        1 => {
                            // the token stands for a SHA-1 already made
                            let sign = key.sign(Pkcs1v15Sign::new::<sha1::Sha1>(), &m.data).or_else(|e| fail("inner", e))?;
                            t.send(AUTH, 2, 0, &sign)?;
                        }
                        2 => {
                            t.send(AUTH, 3, 0, &public(key))?;
                            says.step("android_allow");
                            until = Instant::now() + Duration::from_secs(90);
                        }
                        _ => return fail("android_allow", "asked again"),
                    }
                }
                _ => {}
            }
        }
    }

    fn send(&mut self, cmd: u32, a: u32, b: u32, data: &[u8]) -> Result<(), Fail> {
        let sum = data.iter().fold(0u32, |s, b| s.wrapping_add(*b as u32));
        let mut m = Vec::with_capacity(24 + data.len());
        for v in [cmd, a, b, data.len() as u32, sum, !cmd] {
            m.extend_from_slice(&v.to_le_bytes());
        }
        m.extend_from_slice(data);
        io(self.s.write_all(&m))
    }

    fn fill(&mut self, b: &mut [u8], until: Instant, says: &Says) -> Result<(), Fail> {
        let mut at = 0;
        while at < b.len() {
            says.stopped()?;
            match self.s.read(&mut b[at..]) {
                Ok(0) => return fail("android_lost", "closed"),
                Ok(n) => at += n,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if Instant::now() >= until {
                        return fail("android_silent", "timeout");
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return fail("android_lost", e),
            }
        }
        Ok(())
    }

    fn read(&mut self, until: Instant, says: &Says) -> Result<Msg, Fail> {
        let mut h = [0u8; 24];
        self.fill(&mut h, until, says)?;
        let v = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
        let (cmd, a, b, n) = (v(0), v(4), v(8), v(12) as usize);
        if v(20) != !cmd || n > 1 << 20 {
            return fail("android_not", format!("{cmd:08x} {n}"));
        }
        let mut data = vec![0u8; n];
        self.fill(&mut data, until, says)?;
        Ok(Msg { cmd, a, b, data })
    }

    /// Opens a service: this side's number and the TV's.
    fn open(&mut self, service: &str, until: Instant, says: &Says) -> Result<(u32, u32), Fail> {
        self.next += 1;
        let me = self.next;
        self.send(OPEN, me, 0, format!("{service}\0").as_bytes())?;
        loop {
            let m = self.read(until, says)?;
            match m.cmd {
                OKAY if m.b == me => return Ok((me, m.a)),
                CLSE if m.b == me => return fail("android_service", service.split(':').next().unwrap_or("")),
                _ => {}
            }
        }
    }

    fn shell(&mut self, command: &str, seconds: u64, says: &Says) -> Result<String, Fail> {
        let until = Instant::now() + Duration::from_secs(seconds);
        let (me, tv) = self.open(&format!("shell:{command}"), until, says)?;
        let mut out = Vec::new();
        loop {
            let m = self.read(until, says)?;
            if m.b != me {
                continue;
            }
            match m.cmd {
                WRTE => {
                    if out.len() < 256 << 10 {
                        out.extend_from_slice(&m.data);
                    }
                    self.send(OKAY, me, tv, b"")?;
                }
                CLSE => {
                    let _ = self.send(CLSE, me, tv, b"");
                    return Ok(String::from_utf8_lossy(&out).replace('\r', ""));
                }
                _ => {}
            }
        }
    }

    fn push(&mut self, bytes: &[u8], file: &str, says: &Says) -> Result<(), Fail> {
        let quiet = || Instant::now() + Duration::from_secs(60);
        let (me, tv) = self.open("sync:", quiet(), says)?;
        let word = |id: &[u8; 4], n: u32| [&id[..], &n.to_le_bytes()].concat();
        let name = format!("{file},{}", 0o100644);
        let mut first = word(b"SEND", name.len() as u32);
        first.extend_from_slice(name.as_bytes());
        // (its own packets of 64 KB at most, inside messages the TV takes)
        let mut wait: Vec<u8> = first;
        let mut sent = 0;
        let mut parts = bytes.chunks(64 << 10);
        let mut last = false;
        loop {
            while wait.len() < self.most && !last {
                match parts.next() {
                    Some(p) => {
                        wait.extend_from_slice(&word(b"DATA", p.len() as u32));
                        wait.extend_from_slice(p);
                    }
                    None => {
                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(1);
                        wait.extend_from_slice(&word(b"DONE", now));
                        last = true;
                    }
                }
            }
            if wait.is_empty() {
                break;
            }
            says.stopped()?;
            let now: Vec<u8> = wait.drain(..wait.len().min(self.most)).collect();
            self.send(WRTE, me, tv, &now)?;
            sent += now.len();
            says.percent((sent * 100 / (bytes.len() + bytes.len() / 8192 + 64)).min(100) as u8);
            // each message is taken before the next; a "FAIL" may come in between
            loop {
                let m = self.read(quiet(), says)?;
                match m.cmd {
                    OKAY if m.b == me => break,
                    WRTE if m.b == me && m.data.starts_with(b"FAIL") => return fail(if String::from_utf8_lossy(&m.data).contains("space") { "space" } else { "android_upload" }, String::from_utf8_lossy(&m.data[4..])),
                    CLSE if m.b == me => return fail("android_upload", "closed"),
                    _ => {}
                }
            }
        }
        let mut said = Vec::new();
        while said.len() < 4 {
            let m = self.read(quiet(), says)?;
            match m.cmd {
                WRTE if m.b == me => {
                    said.extend_from_slice(&m.data);
                    self.send(OKAY, me, tv, b"")?;
                }
                CLSE if m.b == me => break,
                _ => {}
            }
        }
        if !said.starts_with(b"OKAY") {
            return fail(if String::from_utf8_lossy(&said).contains("space") { "space" } else { "android_upload" }, String::from_utf8_lossy(&said));
        }
        let _ = self.send(CLSE, me, tv, b"");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A TV's side of the bridge, written from the protocol: checks the key both ways, takes one file, runs stand-in commands.
    struct Fake {
        refuse: bool,
        wireless: bool,
        most: u32,
        pm: &'static str,
        known: Mutex<Vec<Vec<u8>>>,
        files: Mutex<Vec<u8>>,
        ran: Mutex<Vec<String>>,
    }

    fn fake(refuse: bool, wireless: bool, most: u32, pm: &'static str) -> (SocketAddr, Arc<Fake>) {
        let f = Arc::new(Fake { refuse, wireless, most, pm, known: Mutex::default(), files: Mutex::default(), ran: Mutex::default() });
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let g = f.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let g = g.clone();
                std::thread::spawn(move || serve(s.unwrap(), &g));
            }
        });
        (at, f)
    }

    fn serve(s: TcpStream, f: &Fake) -> Option<()> {
        let says = crate::quiet();
        s.set_read_timeout(Some(Duration::from_millis(200))).ok()?;
        let mut t = Bridge { s, most: f.most as usize, next: 0 };
        let far = || Instant::now() + Duration::from_secs(10);
        t.read(far(), &says).ok().filter(|m| m.cmd == CNXN)?;
        if f.wireless {
            t.send(STLS, 0x0100_0000, 0, b"").ok()?;
            return None;
        }
        let token = [7u8; 20];
        t.send(AUTH, 1, 0, &token).ok()?;
        let signed = t.read(far(), &says).ok()?;
        assert_eq!((signed.cmd, signed.a, signed.data.len()), (AUTH, 2, 256));
        let ok = f.known.lock().unwrap().iter().any(|k| check(k, &token, &signed.data));
        if !ok {
            t.send(AUTH, 1, 0, &token).ok()?;
            let key = t.read(far(), &says).ok()?;
            assert_eq!((key.cmd, key.a), (AUTH, 3));
            if f.refuse {
                return None;
            }
            let b = base64::engine::general_purpose::STANDARD.decode(key.data.split(|b| *b == b' ').next().unwrap()).unwrap();
            assert_eq!(b.len(), 524);
            assert!(check(&b, &token, &signed.data), "the key sent is the one that signed");
            f.known.lock().unwrap().push(b);
        }
        t.send(CNXN, 0x0100_0000, f.most, b"device::ro.product.name=x;").ok()?;
        loop {
            let m = t.read(far(), &says).ok()?;
            if m.cmd != OPEN {
                continue;
            }
            let what = String::from_utf8_lossy(&m.data).trim_end_matches('\0').to_string();
            t.send(OKAY, 9, m.a, b"").ok()?;
            if what == "sync:" {
                let mut all = Vec::new();
                loop {
                    let w = t.read(far(), &says).ok()?;
                    assert!(w.data.len() <= f.most as usize, "never more than the TV takes");
                    all.extend_from_slice(&w.data);
                    t.send(OKAY, 9, m.a, b"").ok()?;
                    // whole when DONE follows the last packet
                    if let Some(file) = whole(&all) {
                        *f.files.lock().unwrap() = file;
                        break;
                    }
                }
                t.send(WRTE, 9, m.a, b"OKAY\0\0\0\0").ok()?;
                continue;
            }
            let cmd = what.trim_start_matches("shell:").to_string();
            let said = if cmd.starts_with("getprop") { "30\nTCL\nSmart TV\narmeabi-v7a\n" } else if cmd.starts_with("pm ") { f.pm } else { "" };
            f.ran.lock().unwrap().push(cmd);
            if !said.is_empty() {
                t.send(WRTE, 9, m.a, said.as_bytes()).ok()?;
            }
            t.send(CLSE, 9, m.a, b"").ok()?;
        }
    }

    fn whole(all: &[u8]) -> Option<Vec<u8>> {
        let n = |at: usize| Some(u32::from_le_bytes(all.get(at..at + 4)?.try_into().ok()?) as usize);
        assert_eq!(&all[..4], b"SEND");
        let mut at = 8 + n(4)?;
        let mut file = Vec::new();
        loop {
            match all.get(at..at + 4)? {
                b"DATA" => {
                    let len = n(at + 4)?;
                    file.extend_from_slice(all.get(at + 8..at + 8 + len)?);
                    at += 8 + len;
                }
                b"DONE" => return all.get(at + 4..at + 8).map(|_| file),
                x => panic!("{x:?}"),
            }
        }
    }

    /// The signature against the key in Android's form.
    fn check(key: &[u8], token: &[u8], sign: &[u8]) -> bool {
        let n = BoxedUint::from_le_slice(&key[8..264], 2048).unwrap();
        let k = rsa::PublicKey::new(n, BoxedUint::from(65537u32)).unwrap();
        k.verify(Pkcs1v15Sign::new::<sha1::Sha1>(), token, sign).is_ok()
    }

    fn file(bytes: Vec<u8>) -> Get {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).as_bytes());
                let _ = s.write_all(&bytes);
            }
        });
        Get(vec![format!("http://{at}/x.apk")])
    }

    fn apk() -> Vec<u8> {
        let mut b = b"PK\x03\x04".to_vec();
        b.extend((0..300_000u32).map(|i| (i * 7 % 251) as u8));
        b
    }

    #[test]
    fn installs_on_old_and_new_tvs() {
        let dir = tempfile::tempdir().unwrap();
        for most in [4096, 1 << 20] {
            let (at, tv) = fake(false, false, most, "Success\n");
            let says = crate::quiet();
            assert_eq!(install(dir.path(), at, &BESIDE, &file(apk()), &says), Ok(()), "{:?}", says.seen().log);
            assert_eq!(*tv.files.lock().unwrap(), apk(), "the whole file, unchanged");
            let ran = tv.ran.lock().unwrap().clone();
            assert!(ran.iter().any(|c| c == "appops set com.gamefa.tv SYSTEM_ALERT_WINDOW allow 2>&1"), "{ran:?}");
            // known by now: not asked again
            assert_eq!(install(dir.path(), at, &BESIDE, &file(apk()), &crate::quiet()), Ok(()));
            assert_eq!(tv.known.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn says_what_went_wrong() {
        let dir = tempfile::tempdir().unwrap();
        let code = |at, app: &App| install(dir.path(), at, app, &file(apk()), &crate::quiet()).unwrap_err().code;
        assert_eq!(code(fake(true, false, 4096, "").0, &BESIDE), "android_allow");
        assert_eq!(code(fake(false, true, 4096, "").0, &BESIDE), "android_wireless");
        assert_eq!(code(fake(false, false, 4096, "Failure [INSTALL_FAILED_INSUFFICIENT_STORAGE]").0, &BESIDE), "space");
        assert_eq!(code(fake(false, false, 4096, "Failure [INSTALL_FAILED_UPDATE_INCOMPATIBLE: x]").0, &BESIDE), "android_other");
        let shut = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(code(shut, &ALONE), "android_debug");
    }

    #[test]
    fn stops_when_told() {
        let dir = tempfile::tempdir().unwrap();
        let says = crate::quiet();
        says.cancel.cancel();
        assert_eq!(install(dir.path(), fake(false, false, 4096, "Success").0, &BESIDE, &file(apk()), &says).unwrap_err().code, "stopped");
    }
}
