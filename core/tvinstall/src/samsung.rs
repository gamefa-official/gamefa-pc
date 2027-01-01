//! Samsung TVs (Tizen): "Developer mode" with this device's address in it opens the TV's debug port, 26101. The package is signed
//! here first: TVs before Tizen 7 (to about 2022) take the Tizen kit's own open certificate, newer ones a certificate Samsung
//! gives a Samsung account for that very TV. All of that is EasyTizen's (Apache-2.0, vendor/easytizen-core).

use crate::{Fail, Get, Says, fail};
use easytizen_core::diagnostics::Diagnosis;
use easytizen_core::discovery::{CheckOptions, TvCheck, check_connection};
use easytizen_core::samsung_ca::{self, CaError, api::CaClient, oauth};
use easytizen_core::sdb::{self, InstallFailure, InstallStage, InstallVerdict};
use easytizen_core::sign::{SigningIdentity, sign_wgt};
use easytizen_core::tizen_cert;
use std::io::Cursor;
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct App {
    pub file: &'static str,
    id: &'static str,
    package: &'static str,
    /// the oldest Tizen it runs on
    from: u32,
}
/// shows what this phone or computer sends
pub const BESIDE: App = App { file: "Gamefa-Samsung.wgt", id: "GamefaTV01.Gamefa", package: "GamefaTV01", from: 2 };
/// does all of it on the TV (its page is for a 2021 TV on)
pub const ALONE: App = App { file: "Gamefa-Samsung-Alone.wgt", id: "GamefaTV02.GamefaAlone", package: "GamefaTV02", from: 6 };
const NAME: &str = "Gamefa";
/// Samsung's own package with the kit's certificate files, and our copy (each file is checked against its known sum)
const KIT: &str = "https://dl.gamefa.net/tools/certificate-generator_0.1.4_ubuntu-64.zip";

pub fn install(dir: &Path, ip: Ipv4Addr, app: &App, get: &Get, says: &Says) -> Result<(), Fail> {
    install_on(dir, ip, &CheckOptions::default(), app, get, says)
}

pub fn install_on(dir: &Path, ip: Ipv4Addr, at: &CheckOptions, app: &App, get: &Get, says: &Says) -> Result<(), Fail> {
    says.step("connect");
    let c = check_connection(ip, at, &says.cancel);
    says.stopped()?;
    says.log(format!("tv: {}", serde_json::to_string(&c.samsung).unwrap_or_default().chars().take(250).collect::<String>()));
    if !c.sdb_ok {
        let (me, there) = (crate::my_address(ip), c.samsung.as_ref().and_then(|s| s.developer_ip).map(|ip| ip.to_string()));
        let r = fail(why(&c), format!("{:?} port {:?} here {me:?} {}", c.diagnosis, c.sdb_port, c.technical.clone().unwrap_or_default()));
        return r.map_err(|e| Fail { more: if e.code == "samsung_host" { crate::text::addresses(there.as_deref(), me) } else { String::new() }, ..e });
    }
    let id = c.identity.clone();
    let duid = id.as_ref().and_then(|i| i.duid.clone());
    let version = id.as_ref().and_then(|i| i.platform_version.clone());
    says.log(format!("tizen {version:?}, model {:?}, id {}", id.as_ref().and_then(|i| i.model.clone()), duid.is_some()));
    let tizen = version.as_deref().and_then(|v| v.split('.').next()).and_then(|v| v.parse::<u32>().ok());
    if tizen.is_some_and(|v| v < app.from) {
        return fail("samsung_old", format!("tizen {version:?}, {} wants {}", app.file, app.from));
    }
    let new = tizen.is_some_and(|v| v >= 7);
    let package = get.bytes(says)?;

    // (a certificate Samsung gave for this TV before is used again)
    let mut account = new || duid.as_ref().is_some_and(|d| kept(dir, d).is_some());
    loop {
        let (author, distributor) = if account { samsungs(dir, duid.as_deref(), says)? } else { kits(dir, says)? };
        says.step("sign");
        let (from, to) = (dir.join("gamefa.wgt"), dir.join("gamefa-signed.wgt"));
        std::fs::write(&from, &package).or_else(|e| fail("inner", e))?;
        let signed = sign_wgt(&from, &to, &author, &distributor, &says.cancel, &mut |_| {}).or_else(|e| fail("samsung_sign", e)).and_then(|_| std::fs::read(&to).or_else(|e| fail("inner", e)));
        let _ = std::fs::remove_file(&from);
        let _ = std::fs::remove_file(&to);
        let signed = signed?;
        let mut removed = false;
        let verdict = loop {
            let r = sdb::install_wgt(
                ip,
                at.sdb_port,
                &mut Cursor::new(&signed),
                signed.len() as u64,
                app.id,
                Some(app.package),
                true,
                Duration::from_secs(12),
                &says.cancel,
                &mut |stage, part| {
                    says.step(match stage {
                        InstallStage::Connecting => "connect",
                        InstallStage::Uploading => "upload",
                        InstallStage::Installing => "install",
                        InstallStage::Verifying | InstallStage::Launching => "start",
                    });
                    if matches!(stage, InstallStage::Uploading | InstallStage::Installing) {
                        says.percent((part * 100.0) as u8);
                    }
                },
            );
            says.stopped()?;
            let r = r.or_else(|e| fail("samsung_lost", e))?;
            says.log(format!("installer: {:?} listed {:?} started {:?}: {}", r.verdict, r.in_app_list, r.launched, r.log.trim().chars().take(200).collect::<String>()));
            // (Gamefa put there before with another certificate: the TV wants that one gone first)
            if r.verdict == InstallVerdict::Failed(InstallFailure::AuthorMismatch) && !removed {
                removed = true;
                let said = sdb::uninstall_app(ip, at.sdb_port, app.id, Duration::from_secs(12), &says.cancel).or_else(|e| fail("samsung_lost", e))?;
                says.log(format!("removed the old one: {}", said.trim()));
                continue;
            }
            break r;
        };
        return match verdict.verdict {
            InstallVerdict::Installed => Ok(()),
            // (this TV wants Samsung's own certificate after all)
            InstallVerdict::Failed(InstallFailure::CertificateRejected) if !account => {
                account = true;
                continue;
            }
            InstallVerdict::Failed(InstallFailure::CertificateRejected) => {
                // (made anew the next time)
                if let Some(d) = &duid {
                    let _ = std::fs::remove_file(dir.join(file(d)));
                }
                fail("samsung_certificate", verdict.log.trim())
            }
            InstallVerdict::Failed(InstallFailure::NoSpace) => fail("space", verdict.log.trim()),
            InstallVerdict::Failed(_) => fail("samsung_install", verdict.log.trim()),
        };
    }
}

fn why(c: &TvCheck) -> &'static str {
    match c.diagnosis {
        Some(Diagnosis::DevModeOff) => "samsung_dev_mode",
        Some(Diagnosis::HostIpMismatch) => "samsung_host",
        Some(Diagnosis::PortClosed) => "samsung_port",
        Some(Diagnosis::NoNetwork) => "no_network",
        Some(Diagnosis::OtherNetwork) => "other_network",
        // (it lets this device in and closes at once: another address is in its developer mode)
        _ if c.sdb_port == easytizen_core::connectivity::Probe::Open => "samsung_host",
        _ => "no_answer",
    }
}

type Pair = (SigningIdentity, SigningIdentity);

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Both keystores and their password in one file of this app's own folder.
fn put(path: &Path, author: &[u8], distributor: &[u8], password: &str) {
    use base64::Engine;
    let b = |d: &[u8]| base64::engine::general_purpose::STANDARD.encode(d);
    crate::lg::save(path, serde_json::json!({ "a": b(author), "d": b(distributor), "p": password, "at": now() }).to_string().as_bytes());
}

fn take(path: &Path) -> Option<Pair> {
    use base64::Engine;
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let b = |k: &str| base64::engine::general_purpose::STANDARD.decode(v[k].as_str()?).ok();
    let p = v["p"].as_str()?;
    Some((SigningIdentity::from_p12(&b("a")?, p).ok()?, SigningIdentity::from_p12(&b("d")?, p).ok()?))
}

fn file(duid: &str) -> String {
    format!("samsung-{}.json", duid.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>())
}

/// Samsung's certificate for this TV, while it lasts.
fn kept(dir: &Path, duid: &str) -> Option<Pair> {
    take(&dir.join(file(duid))).filter(|(a, d)| a.info.not_after.min(d.info.not_after) > now() + 86400)
}

fn password() -> Result<String, Fail> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).or_else(|e| fail("inner", e))?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

/// The kit's open certificate: no account, any TV before Tizen 7. (The kit's own authority ends on 1 January 2027; those TVs
/// do not look at the dates: the other half ended in 2022 and is still taken.)
fn kits(dir: &Path, says: &Says) -> Result<Pair, Fail> {
    let place = dir.join("samsung-kit.json");
    if let Some(p) = take(&place) {
        return Ok(p);
    }
    says.step("samsung_kit");
    let read = |b: Vec<u8>| tizen_cert::read_package(&b, &tizen_cert::SDK_PINS).or_else(|e| fail("samsung_kit", e));
    let signers = match Get(vec![KIT.into()]).bytes(says).and_then(read) {
        Ok(s) => s,
        Err(e) if e.code == "stopped" => return Err(e),
        Err(_) => tizen_cert::download_package(Duration::from_secs(120)).or_else(|e| fail("samsung_kit", e)).and_then(read)?,
    };
    let p = password()?;
    let made = signers.create_profile(NAME, &p, now()).or_else(|e| fail("samsung_kit", e))?;
    put(&place, &made.author_p12, &made.distributor_p12, &p);
    take(&place).ok_or(Fail { code: "samsung_kit", detail: "kept badly".into(), more: String::new() })
}

/// The certificate Samsung gives an account for this TV: the player signs in on Samsung's own page, in the browser; the answer
/// comes back to this device only, is used at once and never kept.
fn samsungs(dir: &Path, duid: Option<&str>, says: &Says) -> Result<Pair, Fail> {
    let Some(duid) = duid else { return fail("samsung_id", "") };
    if let Some(p) = kept(dir, duid) {
        return Ok(p);
    }
    let session = oauth::OAuthSession::start().or_else(|e| fail("samsung_login", e))?;
    says.step("samsung_login");
    says.open(&session.sign_in_url());
    let token = session.wait(oauth::AUTH_TIMEOUT, &says.cancel);
    says.open("");
    let token = match token {
        Ok(t) => t,
        Err(CaError::Cancelled) => return fail("stopped", ""),
        Err(e) => return fail("samsung_login", e),
    };
    says.step("samsung_ask");
    let ask = CaClient::default();
    let p = password()?;
    let not = |e: CaError| Fail { code: if e == CaError::RateLimited { "samsung_busy" } else { "samsung_ask" }, detail: e.to_string(), more: String::new() };
    let author = samsung_ca::issue_author(&ask, &token, NAME, &p).map_err(not)?;
    says.stopped()?;
    let distributor = samsung_ca::issue_distributor(&ask, &token, &[duid.to_string()], &p).map_err(not)?;
    let place = dir.join(file(duid));
    put(&place, &author, &distributor, &p);
    take(&place).ok_or(Fail { code: "samsung_ask", detail: "kept badly".into(), more: String::new() })
}

#[cfg(all(test, feature = "mock-tv"))]
mod tests {
    use super::*;
    use easytizen_core::sdb::mock::{MockFaults, MockTv};
    use std::io::{Read, Write};
    use std::process::Command;

    const DUID: &str = "MOCKDUID1234ABCD";

    /// A keystore made with openssl; `duid`: named in it, as Samsung's own does for one TV.
    fn p12(dir: &Path, duid: Option<&str>) -> Vec<u8> {
        let at = |n: &str| dir.join(n).to_str().unwrap().to_string();
        let mut args = vec!["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", "/CN=Gamefa test"];
        let san = format!("subjectAltName=URI:URN:tizen:privilege=public,URI:URN:tizen:deviceid={}", duid.unwrap_or(""));
        args.extend(["-addext", &san]);
        let (key, cert, out) = (at("k.pem"), at("c.pem"), at("o.p12"));
        assert!(Command::new("openssl").args(&args).args(["-keyout", &key, "-out", &cert]).output().unwrap().status.success());
        assert!(Command::new("openssl").args(["pkcs12", "-export", "-inkey", &key, "-in", &cert, "-out", &out, "-passout", "pass:pw"]).output().unwrap().status.success());
        std::fs::read(out).unwrap()
    }

    /// The real TV package when it is here (GF_WGT), else a small one.
    fn package() -> Get {
        let body = std::env::var("GF_WGT").ok().map(|f| std::fs::read(f).unwrap()).unwrap_or_else(|| {
            let d = tempfile::tempdir().unwrap();
            let xml = r#"<?xml version="1.0" encoding="UTF-8"?><widget xmlns:tizen="http://tizen.org/ns/widgets" xmlns="http://www.w3.org/ns/widgets" id="http://gamefa.com/tv" version="1.0.2"><tizen:application id="GamefaTV01.Gamefa" package="GamefaTV01" required_version="2.3"/><content src="index.html"/><name>Gamefa</name></widget>"#;
            std::fs::write(d.path().join("config.xml"), xml).unwrap();
            std::fs::write(d.path().join("index.html"), "x").unwrap();
            let out = Command::new("python3").current_dir(d.path()).args(["-I", "-c", "import zipfile;z=zipfile.ZipFile('a.wgt','w');z.write('config.xml');z.write('index.html')"]).output().unwrap();
            assert!(out.status.success());
            std::fs::read(d.path().join("a.wgt")).unwrap()
        });
        served(body)
    }

    fn served(body: Vec<u8>) -> Get {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = s.write_all(&body);
            }
        });
        Get(vec![format!("http://{at}/Gamefa-Samsung.wgt")])
    }

    fn on(dir: &Path, tv: &MockTv) -> (Result<(), Fail>, crate::State) {
        let says = crate::quiet();
        let at = CheckOptions { sdb_port: tv.port, api_port: 9, ..Default::default() };
        (install_on(dir, Ipv4Addr::LOCALHOST, &at, &BESIDE, &package(), &says), says.seen())
    }

    #[test]
    fn installs_with_the_certificate_kept_for_this_tv() {
        let dir = tempfile::tempdir().unwrap();
        let (a, d) = (p12(dir.path(), None), p12(dir.path(), Some(DUID)));
        put(&dir.path().join(file(DUID)), &a, &d, "pw");
        for faults in [MockFaults::default(), MockFaults { refuse_tmp_dir: true, ..Default::default() }, MockFaults { installed_with_other_signature: true, ..Default::default() }] {
            let old = faults.installed_with_other_signature;
            let tv = MockTv::start_with(Ipv4Addr::LOCALHOST, 0, DUID, faults).unwrap();
            if old {
                // (put there before with another certificate: taken off first)
                tv.state.lock().unwrap().installed.push(BESIDE.id.into());
            }
            let (r, s) = on(dir.path(), &tv);
            assert_eq!(r, Ok(()), "{:?}", s.log);
            let t = tv.state.lock().unwrap();
            assert_eq!(t.installed, [BESIDE.id]);
            assert!(old == t.shell_commands.iter().any(|c| c.contains("vd_appuninstall")), "{:?}", t.shell_commands);
            assert!(!s.log.iter().any(|l| l.contains("pw") || l.contains(DUID)), "nothing secret in the report: {:?}", s.log);
        }
    }

    /// GF_ALONE: the TV's own app («بدون گوشی»), signed and put on the TV like the other, both side by side.
    #[test]
    fn the_app_that_needs_no_phone_stands_beside_the_other() {
        let dir = tempfile::tempdir().unwrap();
        let (a, d) = (p12(dir.path(), None), p12(dir.path(), Some(DUID)));
        put(&dir.path().join(file(DUID)), &a, &d, "pw");
        let tv = MockTv::start(Ipv4Addr::LOCALHOST, 0, DUID).unwrap();
        assert_eq!(on(dir.path(), &tv).0, Ok(()));
        let says = crate::quiet();
        let at = CheckOptions { sdb_port: tv.port, api_port: 9, ..Default::default() };
        let get = std::env::var("GF_ALONE").ok().map(|f| served(std::fs::read(f).unwrap())).unwrap_or_else(package);
        assert_eq!(install_on(dir.path(), Ipv4Addr::LOCALHOST, &at, &ALONE, &get, &says), Ok(()), "{:?}", says.seen().log);
        assert_eq!(tv.state.lock().unwrap().installed, [BESIDE.id, ALONE.id]);
    }

    #[test]
    fn says_what_went_wrong() {
        let dir = tempfile::tempdir().unwrap();
        let tv = MockTv::start_with(Ipv4Addr::LOCALHOST, 0, DUID, MockFaults { close_on_connect: true, ..Default::default() }).unwrap();
        let e = on(dir.path(), &tv).0.unwrap_err();
        assert_eq!(e.code, "samsung_host");
        // F331: with the address to be typed
        assert!(e.more.ends_with("127.0.0.1") && e.detail.contains("here Some(127.0.0.1)"), "{e:?}");
        let (me, text) = (Some(Ipv4Addr::new(192, 168, 1, 23)), crate::text::addresses);
        assert!(text(Some("192.168.254.251"), me).contains("192.168.254.251\n") && text(Some("192.168.254.251"), me).ends_with("192.168.1.23"));
        assert!(text(Some("192.168.1.23"), me).contains("درست است") && text(None, None).is_empty());
        // F334: the TV has it backwards: told so, with what to type this time
        let back = text(Some("23.1.168.192"), me);
        assert!(back.contains("برعکس وارد کنید: 23.1.168.192\n") && back.contains("آن را 192.168.1.23 می‌نویسد"), "{back}");
        // another TV's certificate: refused, and thrown away so that the next try asks for a new one
        let tv = MockTv::start(Ipv4Addr::LOCALHOST, 0, DUID).unwrap();
        let (a, d) = (p12(dir.path(), None), p12(dir.path(), Some("ANOTHERTV0001")));
        put(&dir.path().join(file(DUID)), &a, &d, "pw");
        assert_eq!(on(dir.path(), &tv).0.unwrap_err().code, "samsung_certificate");
        assert!(kept(dir.path(), DUID).is_none());
    }

    /// GF_KIT: Samsung's certificate package, read as the first installation does (its files checked against their sums).
    #[test]
    fn the_kits_certificate() {
        let Ok(kit) = std::env::var("GF_KIT") else { return };
        let signers = tizen_cert::read_package(&std::fs::read(kit).unwrap(), &tizen_cert::SDK_PINS).unwrap();
        let made = signers.create_profile(NAME, "pw", now()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        put(&dir.path().join("x"), &made.author_p12, &made.distributor_p12, "pw");
        let (a, d) = take(&dir.path().join("x")).unwrap();
        // F325: the kit's own authority ends on 2027-01-01: what is made after that is still signed, inside the authority's dates
        for later in [now() + 30 * 86_400, 1_798_761_600 + 3600, 1_830_297_600] {
            let made = signers.create_profile(NAME, "pw", later).unwrap();
            put(&dir.path().join("y"), &made.author_p12, &made.distributor_p12, "pw");
            let (a, d) = take(&dir.path().join("y")).unwrap();
            println!("made at {later}: author {:?}..{:?}", a.info.not_before, a.info.not_after);
            std::fs::write(dir.path().join("in.wgt"), package().bytes(&crate::quiet()).unwrap()).unwrap();
            sign_wgt(&dir.path().join("in.wgt"), &dir.path().join("out.wgt"), &a, &d, &crate::quiet().cancel, &mut |_| {}).unwrap();
        }
        // (the kit's distributor half ended in October 2022 and is what everyone's packages still carry: those TVs do not
        // look at the dates)
        assert!(a.info.not_after != d.info.not_after);
    }
}
