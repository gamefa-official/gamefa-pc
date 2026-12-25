//! LG TVs (webOS): the Developer Mode app of LG's own store opens a secure shell on port 9922 and, with its "Key Server" on,
//! gives its key at port 9991, locked with the code it shows. The app goes up there and LG's own installer puts it on: the same
//! steps as LG's command line tool (ares-cli, Apache-2.0).

use crate::{Fail, Get, Says, fail, lan_get, port};
use russh::client;
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PrivateKeyWithHashAlg};
use russh::{ChannelMsg, cipher, kex, mac};
use std::borrow::Cow;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const APP: &str = "com.gamefa.tv";
const KEYS: u16 = 9991;
const SHELL: u16 = 9922;
const USER: &str = "prisoner";
const LUNA: &str = "/usr/bin/luna-send-pub";
const FOLDER: &str = "/media/developer/temp";
/// where the Developer Mode app keeps its session
const SESSION: &str = "/var/luna/preferences/devmode_enabled";

/// Where and as whom (a stand-in TV in the tests).
#[derive(Clone)]
pub struct Tv {
    pub ip: Ipv4Addr,
    pub keys: u16,
    pub shell: u16,
    pub user: String,
    pub folder: String,
}

impl Tv {
    fn at(ip: Ipv4Addr) -> Tv {
        Tv { ip, keys: KEYS, shell: SHELL, user: USER.into(), folder: FOLDER.into() }
    }
}

struct Trust;
impl client::Handler for Trust {
    type Error = russh::Error;
    // (the TV's own key is new after each developer mode session: there is nothing to compare it with; the player's own network)
    async fn check_server_key(&mut self, _: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

fn wait<T>(f: impl Future<Output = Result<T, Fail>>) -> Result<T, Fail> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().or_else(|e| fail("inner", e))?.block_on(f)
}

pub fn install(dir: &Path, ip: Ipv4Addr, passphrase: &str, app: &Get, says: &Says) -> Result<(), Fail> {
    install_on(dir, &Tv::at(ip), passphrase, app, says)
}

pub fn install_on(dir: &Path, tv: &Tv, passphrase: &str, app: &Get, says: &Says) -> Result<(), Fail> {
    says.step("connect");
    let key = key(dir, tv, passphrase, says)?;
    let package = app.bytes(says)?;
    wait(async {
        says.step("connect");
        let shell = connect(tv, &key).await?;
        let (_, about) = shell.run(&format!("{LUNA} -n 1 luna://com.webos.service.tv.systemproperty/getSystemInfo '{{\"keys\":[\"modelName\",\"firmwareVersion\",\"sdkVersion\"]}}'"), None, 15, says).await?;
        says.log(format!("tv: {}", about.trim()));
        let file = format!("{}/gamefa.ipk", tv.folder);
        says.step("upload");
        let (code, said) = shell.run(&format!("/bin/mkdir -p {0} && /bin/cat > {file} && /bin/ls -l {file}", tv.folder), Some(&package), 300, says).await?;
        if code != 0 || !said.split_whitespace().any(|w| w == package.len().to_string()) {
            return fail("lg_upload", format!("{code} {said}"));
        }
        says.step("install");
        let ask = serde_json::json!({ "id": APP, "ipkUrl": file, "subscribe": true });
        let (_, said) = shell.run_until(&format!("{LUNA} -i luna://com.webos.appInstallService/dev/install '{ask}'"), None, 240, says, finished).await?;
        let _ = shell.run(&format!("/bin/rm -f {file}"), None, 10, says).await;
        says.log(format!("installer: {}", said.trim().chars().rev().take(280).collect::<String>().chars().rev().collect::<String>()));
        match state(&said) {
            Some(true) => {}
            Some(false) => return fail(if said.to_lowercase().contains("space") { "space" } else { "lg_install" }, said.trim()),
            None => return fail("lg_silent", said.trim()),
        }
        // (kept for `renew`: LG's session ends after its hours, and the app with it)
        if let Ok((0, token)) = shell.run(&format!("/bin/cat {SESSION}"), None, 10, says).await {
            if let Some(t) = session(&token) {
                save(&place(dir, tv.ip, "session"), t.as_bytes());
            }
        }
        says.step("start");
        let _ = shell.run(&format!("{LUNA} -n 1 luna://com.webos.applicationManager/launch '{{\"id\":\"{APP}\"}}'"), None, 15, says).await;
        Ok(())
    })
}

/// LG's developer mode counts down (1000 hours); its own "Extend" button does this too: LG is told to begin the hours again.
pub fn renew(dir: &Path, ip: Ipv4Addr, says: &Says) -> Result<(), Fail> {
    says.step("renew");
    let tv = Tv::at(ip);
    // (a fresh one from the TV when it answers)
    if let Ok(key) = key(dir, &tv, "", says) {
        let _ = wait(async {
            let shell = connect(&tv, &key).await?;
            if let (0, said) = shell.run(&format!("/bin/cat {SESSION}"), None, 10, says).await? {
                if let Some(t) = session(&said) {
                    save(&place(dir, ip, "session"), t.as_bytes());
                }
            }
            Ok(())
        });
    }
    let Some(t) = std::fs::read_to_string(place(dir, ip, "session")).ok().and_then(|t| session(&t)) else { return fail("lg_no_session", "") };
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
    let said = agent
        .get(format!("https://developer.lge.com/secure/ResetDevModeSession.dev?sessionToken={t}"))
        .call()
        .and_then(|mut r| r.body_mut().read_to_string())
        // (never the address: the token is in it)
        .or_else(|_| fail("lg_renew", "LG's server did not answer"))?;
    if said.contains("success") { Ok(()) } else { fail("lg_renew", said) }
}

/// The session's token among what the file says: letters and digits only.
fn session(said: &str) -> Option<String> {
    said.split_whitespace().find(|w| (16..=256).contains(&w.len()) && w.chars().all(|c| c.is_ascii_alphanumeric())).map(str::to_string)
}

/// Is the installer done? Its answers are JSON objects, one after another.
fn finished(said: &str) -> bool {
    state(said).is_some()
}

fn state(said: &str) -> Option<bool> {
    let mut last = None;
    for part in said.split("\"state\"").skip(1).chain(said.split("\"statusValue\"").skip(1).filter(|_| false)) {
        let v = part.trim_start_matches([' ', ':']).trim_start_matches('"').split('"').next().unwrap_or("").to_lowercase();
        if v.contains("fail") {
            return Some(false);
        }
        if v.starts_with("installed") || v.starts_with("success") {
            last = Some(true);
        }
    }
    // (refused before it began)
    if last.is_none() && said.contains("\"returnValue\"") && said.replace(' ', "").contains("\"returnValue\":false") {
        return Some(false);
    }
    last
}

fn place(dir: &Path, ip: Ipv4Addr, what: &str) -> PathBuf {
    dir.join(format!("lg-{ip}.{what}"))
}

/// A file only this app may read.
pub(crate) fn save(path: &Path, b: &[u8]) {
    let _ = std::fs::write(path, b);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

/// The TV's key, opened with the code its Developer Mode app shows; the one kept from last time while the TV still takes it.
fn key(dir: &Path, tv: &Tv, passphrase: &str, says: &Says) -> Result<russh::keys::PrivateKey, Fail> {
    let kept = place(dir, tv.ip, "key");
    let open = |pem: &str, pass: &str| russh::keys::decode_secret_key(pem, (!pass.is_empty()).then_some(pass)).ok();
    let typed: String = passphrase.trim().to_string();
    let answer = lan_get(&format!("http://{}:{}/webos_rsa", tv.ip, tv.keys), Duration::from_secs(6));
    says.log(format!("key server: {}", answer.as_ref().map(|b| format!("{} bytes", b.len())).unwrap_or_else(|e| e.clone())));
    if let Ok(pem) = answer.map(|b| String::from_utf8_lossy(&b).to_string()) {
        if pem.contains("PRIVATE KEY") {
            if typed.is_empty() {
                // (updating: the code kept with the key)
                if let Some((p, k)) = std::fs::read_to_string(&kept).ok().and_then(|t| t.split_once('\n').map(|(p, k)| (p.to_string(), k.to_string()))) {
                    if let Some(key) = open(&k, &p) {
                        return Ok(key);
                    }
                }
                return fail("lg_code_empty", "");
            }
            // (the code is capital letters and digits; typed small on a phone's keyboard, or with the letter O for a zero)
            for t in [typed.clone(), typed.to_uppercase(), typed.to_uppercase().replace('O', "0"), typed.to_uppercase().replace('0', "O")] {
                if let Some(key) = open(&pem, &t) {
                    save(&kept, format!("{t}\n{pem}").as_bytes());
                    return Ok(key);
                }
            }
            return fail("lg_code", "");
        }
    }
    let shell = port(tv.ip, tv.shell, Duration::from_secs(3));
    says.log(format!("shell port: {shell}"));
    if shell == "open" {
        if let Some((p, k)) = std::fs::read_to_string(&kept).ok().and_then(|t| t.split_once('\n').map(|(p, k)| (p.to_string(), k.to_string()))) {
            if let Some(key) = open(&k, &p) {
                return Ok(key);
            }
        }
        return fail("lg_key_server", "");
    }
    if shell == "refused" || port(tv.ip, 3000, Duration::from_secs(2)) != "silent" || port(tv.ip, 3001, Duration::from_secs(2)) != "silent" {
        return fail("lg_dev_mode", shell);
    }
    fail("no_answer", shell)
}

struct Shell {
    to: client::Handle<Trust>,
}

async fn connect(tv: &Tv, key: &russh::keys::PrivateKey) -> Result<Shell, Fail> {
    let mut config = client::Config::default();
    config.inactivity_timeout = Some(Duration::from_secs(120));
    // (what TVs of 2018 to 2026 know, the newest first)
    config.preferred = russh::Preferred {
        kex: Cow::Owned(vec![
            kex::CURVE25519,
            kex::CURVE25519_PRE_RFC_8731,
            kex::ECDH_SHA2_NISTP256,
            kex::ECDH_SHA2_NISTP384,
            kex::ECDH_SHA2_NISTP521,
            kex::DH_G16_SHA512,
            kex::DH_G14_SHA256,
            kex::DH_GEX_SHA256,
            kex::DH_G14_SHA1,
            kex::DH_G1_SHA1,
        ]),
        key: Cow::Owned(vec![
            Algorithm::Ed25519,
            Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 },
            Algorithm::Ecdsa { curve: EcdsaCurve::NistP384 },
            Algorithm::Ecdsa { curve: EcdsaCurve::NistP521 },
            Algorithm::Rsa { hash: Some(HashAlg::Sha512) },
            Algorithm::Rsa { hash: Some(HashAlg::Sha256) },
            Algorithm::Rsa { hash: None },
        ]),
        cipher: Cow::Owned(vec![cipher::CHACHA20_POLY1305, cipher::AES_256_GCM, cipher::AES_256_CTR, cipher::AES_192_CTR, cipher::AES_128_CTR, cipher::AES_256_CBC, cipher::AES_128_CBC]),
        mac: Cow::Owned(vec![mac::HMAC_SHA512_ETM, mac::HMAC_SHA256_ETM, mac::HMAC_SHA512, mac::HMAC_SHA256, mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]),
        ..Default::default()
    };
    let mut to = match tokio::time::timeout(Duration::from_secs(15), client::connect(Arc::new(config), (tv.ip, tv.shell), Trust)).await {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => return fail("lg_shell", e),
        Err(_) => return fail("lg_shell", "timeout"),
    };
    // (an old TV knows only the first way of signing with an RSA key; a new one refuses it)
    let best = tokio::time::timeout(Duration::from_secs(4), to.best_supported_rsa_hash()).await.ok().and_then(Result::ok).flatten().flatten();
    let mut ways = vec![best, None, Some(HashAlg::Sha256)];
    ways.dedup();
    for hash in ways {
        let k = PrivateKeyWithHashAlg::new(Arc::new(key.clone()), hash);
        match tokio::time::timeout(Duration::from_secs(12), to.authenticate_publickey(&tv.user, k)).await {
            Ok(Ok(r)) if r.success() => return Ok(Shell { to }),
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return fail("lg_refused", e),
            Err(_) => return fail("lg_refused", "timeout"),
        }
    }
    fail("lg_refused", "key")
}

impl Shell {
    async fn run(&self, command: &str, input: Option<&[u8]>, seconds: u64, says: &Says) -> Result<(u32, String), Fail> {
        self.run_until(command, input, seconds, says, |_| false).await
    }

    /// The command's exit code (0 when `enough` ended it) and what it printed.
    async fn run_until(&self, command: &str, input: Option<&[u8]>, seconds: u64, says: &Says, enough: impl Fn(&str) -> bool) -> Result<(u32, String), Fail> {
        let work = async {
            let mut ch = self.to.channel_open_session().await.or_else(|e| fail("lg_shell", e))?;
            ch.exec(true, command).await.or_else(|e| fail("lg_shell", e))?;
            if let Some(b) = input {
                let mut sent = 0;
                for part in b.chunks(32 << 10) {
                    says.stopped()?;
                    ch.data(part).await.or_else(|e| fail("lg_shell", e))?;
                    sent += part.len();
                    says.percent((sent * 100 / b.len().max(1)) as u8);
                }
                ch.eof().await.or_else(|e| fail("lg_shell", e))?;
            }
            let (mut out, mut code) = (Vec::new(), None);
            loop {
                says.stopped()?;
                match tokio::time::timeout(Duration::from_millis(500), ch.wait()).await {
                    Err(_) => continue,
                    Ok(None) => break,
                    Ok(Some(ChannelMsg::Data { data })) | Ok(Some(ChannelMsg::ExtendedData { data, .. })) => {
                        if out.len() < 256 << 10 {
                            out.extend_from_slice(&data);
                        }
                        if enough(&String::from_utf8_lossy(&out)) {
                            code = Some(0);
                            let _ = ch.close().await;
                            break;
                        }
                    }
                    Ok(Some(ChannelMsg::ExitStatus { exit_status })) => code = Some(exit_status),
                    Ok(Some(_)) => {}
                }
            }
            Ok((code.unwrap_or(255), String::from_utf8_lossy(&out).to_string()))
        };
        match tokio::time::timeout(Duration::from_secs(seconds), work).await {
            Ok(r) => r,
            Err(_) => fail("lg_silent", format!("{seconds}s: {}", command.split_whitespace().next().unwrap_or(""))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installers_answers() {
        let begun = r#"{"id":"com.gamefa.tv","details":{"packageId":"com.gamefa.tv","state":"installing"},"statusValue":25}"#;
        assert_eq!(state(begun), None);
        assert_eq!(state(&format!("{begun}\n{}", r#"{"details":{"state": "installed","packageId":"com.gamefa.tv"},"statusValue":30}"#)), Some(true));
        assert_eq!(state(&format!("{begun}\n{}", r#"{"details":{"state":"install failed","reason":"FAILED_IPKG_INSTALL"},"statusValue":26}"#)), Some(false));
        assert_eq!(state(r#"{"returnValue":false,"errorText":"Denied method call"}"#), Some(false));
        assert_eq!(state(r#"{"subscribed":true,"returnValue":true}"#), None);
        assert_eq!(session("ab12cd34ef56ab12cd34\n"), Some("ab12cd34ef56ab12cd34".into()));
        assert_eq!(session("rm -rf / ; x"), None);
    }

    /// The whole way with a real secure shell server on this computer: `GF_SSHD=<port of sshd>,<port of the key page>,<user>,<folder>`
    /// (test/lg-tv.sh starts them). The TV's own commands are stand-ins there.
    #[test]
    fn installs_on_a_stand_in_tv() {
        let Ok(at) = std::env::var("GF_SSHD") else { return };
        let v: Vec<&str> = at.split(',').collect();
        let tv = Tv { ip: Ipv4Addr::LOCALHOST, keys: v[1].parse().unwrap(), shell: v[0].parse().unwrap(), user: v[2].into(), folder: v[3].into() };
        let dir = tempfile::tempdir().unwrap();
        let app = Get(vec![format!("http://127.0.0.1:{}/app.ipk", v[1])]);
        let says = crate::quiet();
        assert_eq!(install_on(dir.path(), &tv, "WRONG1", &app, &says).unwrap_err().code, "lg_code");
        assert_eq!(install_on(dir.path(), &tv, "", &app, &says).unwrap_err().code, "lg_code_empty");
        // (typed in small letters)
        let r = install_on(dir.path(), &tv, " ab12cd ", &app, &says);
        assert_eq!(r, Ok(()), "{:?}", says.seen().log);
        assert_eq!(says.seen().stage, "start");
        // the next time without the code
        assert_eq!(install_on(dir.path(), &tv, "", &app, &says), Ok(()));
        assert!(!says.seen().log.iter().any(|l| l.to_uppercase().contains("AB12CD")), "no code in the report");
    }
}
