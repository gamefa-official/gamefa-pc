//! PS5 Remote Play's side that isn't chiaki-ng, written once for every app: the PSN sign-in that
//! gives the account ID registering needs (the player signs in on Sony's own page, in the app's
//! web view or a browser; the app keeps only the account ID: no password, and the token is
//! dropped), the linked PS5's keys as the apps keep them, the PIN the PS5 shows to link, and why
//! linking failed from chiaki's log of it.
//!
//! Finding the PS5, linking and streaming are chiaki-ng's: each app builds it its own way (the
//! desktop with cc, Android with the NDK's CMake, iOS with Xcode's toolchain) and calls it directly.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

// Sony's Remote Play app for PCs, as chiaki-ng signs in with it (gui/include/psnaccountid.h)
const CLIENT_ID: &str = "ba495a24-818c-472b-b12d-ff231c1b5745";
const CLIENT_SECRET: &str = "mvaiZkRsAsI1IBkY";
/// Where Sony's page sends the player back with the sign-in's code (never loaded: the app takes the
/// code from the address).
pub const REDIRECT: &str = "https://remoteplay.dl.playstation.net/remoteplay/redirect";
const SCOPE: &str = "psn:clientapp referenceDataService:countryConfig.read pushNotification:webSocket.desktop.connect sessionManager:remotePlaySession.system.update";
const TOKEN_URL: &str = "https://auth.api.sonyentertainmentnetwork.com/2.0/oauth/token";

/// What went wrong asking PSN (its text, for the player).
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // (without the address: it holds the token)
        Error(format!("PSN: {}", e.without_url()))
    }
}

// ---------------------------------------------------------------------------------------- signing in

/// `s` escaped for a URL's query (RFC 3986's unreserved characters as they are).
pub fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Sony's sign-in page for Remote Play (it asks to sign in every time: prompt=always).
pub fn login_url() -> String {
    format!(
        "https://auth.api.sonyentertainmentnetwork.com/2.0/oauth/authorize?service_entity=urn:service-entity:psn&response_type=code\
         &client_id={CLIENT_ID}&redirect_uri={}&scope={}&request_locale=en_US&ui=pr&service_logo=ps&layout_type=popup\
         &smcid=remoteplay&prompt=always&PlatformPrivacyWs1=minimal",
        enc(REDIRECT),
        enc(SCOPE)
    )
}

/// A query parameter of `address`, decoded (none when it isn't there or is empty).
pub fn query_param(address: &str, name: &str) -> Option<String> {
    let query = address.trim().split_once('?')?.1;
    let query = query.split('#').next().unwrap_or_default();
    query.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| unescape(v)).filter(|v| !v.is_empty())
}

/// A query value's %XX escapes (and + for a space) undone.
fn unescape(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => match b.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
                Some(x) => {
                    out.push(x);
                    i += 3;
                    continue;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Is this where Sony's page sends the player back?
pub fn is_redirect(address: &str) -> bool {
    address.trim().starts_with(REDIRECT)
}

/// The sign-in code in the address Sony's page (or a browser) ended on (…/remoteplay/redirect?code=…).
pub fn code_in(address: &str) -> Option<String> {
    query_param(address, "code")
}

/// Why Sony's page sent the player back without a code ("no code" when it didn't say).
pub fn refusal_in(address: &str) -> String {
    query_param(address, "error_description").or_else(|| query_param(address, "error")).unwrap_or_else(|| "no code".into())
}

/// The account's number (decimal) as Remote Play's account ID: 8 bytes, little-endian.
pub fn account_id_of(user_id: &str) -> Option<[u8; 8]> {
    user_id.trim().parse::<u64>().ok().map(u64::to_le_bytes)
}

/// An account ID as the apps keep and show it: base64 (12 characters).
pub fn account_id_text(id: [u8; 8]) -> String {
    B64.encode(id)
}

/// A PSN account ID typed or pasted (base64 of 8 bytes, 12 characters): its bytes.
pub fn parse_account_id(id: &str) -> Option<[u8; 8]> {
    B64.decode(id.trim()).ok()?.try_into().ok()
}

pub fn valid_account_id(id: &str) -> bool {
    parse_account_id(id).is_some()
}

/// The signed-in PSN account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: [u8; 8],
    /// its online name, if Sony said
    pub online_id: String,
}

fn client() -> Result<reqwest::blocking::Client, Error> {
    let b = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(20));
    #[cfg(target_os = "android")]
    let b = b.tls_certs_only(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|c| reqwest::Certificate::from_der(c.as_ref()).ok()));
    Ok(b.build()?)
}

/// The account for the code Sony's page sent back: the code gives a token, the token's details the
/// account's number. Blocking (two requests).
pub fn account_from_code(code: &str) -> Result<Account, Error> {
    let client = client()?;
    let form = format!("grant_type=authorization_code&code={}&scope={}&redirect_uri={}", enc(code), enc(SCOPE), enc(REDIRECT));
    let r = client
        .post(TOKEN_URL)
        .basic_auth(CLIENT_ID, Some(CLIENT_SECRET))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .send()?;
    let st = r.status();
    let text = r.text()?;
    let t: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let Some(token) = t["access_token"].as_str() else {
        // (Sony's error, never a token: there is none)
        return Err(Error(format!("PSN answered {}: {}", st.as_u16(), text.chars().take(200).collect::<String>())));
    };
    let r = client.get(format!("{TOKEN_URL}/{}", enc(token))).basic_auth(CLIENT_ID, Some(CLIENT_SECRET)).send()?;
    let st = r.status();
    let info: serde_json::Value = serde_json::from_str(&r.text()?).unwrap_or_default();
    let user_id = info["user_id"].as_str().map(str::to_string).or_else(|| info["user_id"].as_u64().map(|n| n.to_string()));
    let id = user_id.as_deref().and_then(account_id_of).ok_or_else(|| Error(format!("PSN gave no account number ({})", st.as_u16())))?;
    Ok(Account { id, online_id: info["online_id"].as_str().unwrap_or_default().to_string() })
}

// ---------------------------------------------------------------------------------------- linking

/// The PS5 an app is linked with: Remote Play's keys for it, kept across runs (the desktop's
/// ps5.json and Android's settings keep it as this JSON).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Console {
    pub host: String,
    #[serde(default)]
    pub nickname: String,
    /// base64 of the 16-byte keys and the 6-byte MAC address
    pub regist_key: String,
    pub rp_key: String,
    pub mac: String,
}

impl Console {
    /// The console as linking gave it.
    pub fn new(host: &str, nickname: &str, mac: &[u8], regist_key: &[u8], rp_key: &[u8]) -> Self {
        Console { host: host.to_string(), nickname: nickname.to_string(), regist_key: B64.encode(regist_key), rp_key: B64.encode(rp_key), mac: B64.encode(mac) }
    }

    /// The registration key and Remote Play key (none if damaged).
    pub fn keys(&self) -> Option<([u8; 16], [u8; 16])> {
        let rk: [u8; 16] = B64.decode(&self.regist_key).ok()?.try_into().ok()?;
        let rp: [u8; 16] = B64.decode(&self.rp_key).ok()?.try_into().ok()?;
        Some((rk, rp))
    }

    pub fn mac_bytes(&self) -> Vec<u8> {
        B64.decode(&self.mac).unwrap_or_default()
    }

    /// The number it wakes up for.
    pub fn credential(&self) -> Option<u64> {
        credential(&B64.decode(&self.regist_key).ok()?)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }
}

/// The number a PS5 wakes up for: its registration key, hex text padded with zero bytes.
pub fn credential(regist_key: &[u8]) -> Option<u64> {
    let end = regist_key.iter().position(|b| *b == 0).unwrap_or(regist_key.len());
    u64::from_str_radix(std::str::from_utf8(&regist_key[..end]).ok()?, 16).ok()
}

/// A digit in any of the scripts players type in (Arabic-Indic and Persian too), as 0–9.
fn digit(c: char) -> Option<u32> {
    match c {
        '0'..='9' => c.to_digit(10),
        '\u{0660}'..='\u{0669}' => Some(c as u32 - 0x0660),
        '\u{06F0}'..='\u{06F9}' => Some(c as u32 - 0x06F0),
        _ => None,
    }
}

/// The 8-digit PIN the PS5 shows to link (Settings › System › Remote Play › Link Device), as typed:
/// "1234 5678" and "1234-5678" too, in any script's digits. None if it isn't 8 digits.
pub fn pin_of(typed: &str) -> Option<u32> {
    let mut n = 0u32;
    let mut count = 0;
    for c in typed.chars() {
        if c.is_whitespace() || c == '-' {
            continue;
        }
        n = n * 10 + digit(c)?;
        count += 1;
        if count > 8 {
            return None;
        }
    }
    (count == 8).then_some(n)
}

/// Why linking failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkFailure {
    /// the PS5 answered but refused the PIN (wrong, or an old one: it changes each time Link Device opens)
    WrongPin,
    /// no PSN account ID, or the PS5 refused it
    Account,
    /// the PS5 isn't on its Link Device screen (closed, or timed out)
    ScreenClosed,
    /// no PS5 answered at that address (off, another network, a wrong address)
    NotFound,
    /// something else (the log has it)
    Other,
}

/// Why linking failed, from chiaki's log of it (its only event for a failure is "failed").
pub fn link_failure<S: AsRef<str>>(log: &[S]) -> LinkFailure {
    let all = log.iter().map(|l| l.as_ref().to_ascii_lowercase()).collect::<Vec<_>>().join("\n");
    let has = |s: &[&str]| s.iter().any(|x| all.contains(&x.to_ascii_lowercase()));
    // RP-Application-Reason 0x80108b09: "Regist failed, probably invalid PIN"
    if has(&["0x80108b09", "invalid PIN"]) {
        LinkFailure::WrongPin
    // 0x80108b02: "Invalid PSN ID"
    } else if has(&["0x80108b02", "Invalid PSN ID"]) {
        LinkFailure::Account
    } else if has(&["refused the registration search"]) {
        LinkFailure::ScreenClosed
    } else if has(&["getaddrinfo", "timed out waiting for search response", "failed to connect", "connect failed", "Regist search failed", "failed to send search"]) {
        LinkFailure::NotFound
    // (any other HTTP refusal once the PS5 answered: most often the PIN)
    } else if has(&["Regist received HTTP code"]) {
        LinkFailure::WrongPin
    } else {
        LinkFailure::Other
    }
}

/// What a link failure means for the player (English; the app translates it).
pub fn link_failure_text(f: LinkFailure) -> &'static str {
    match f {
        LinkFailure::WrongPin => "The PS5 didn't accept the PIN. Open Link Device on the PS5 again and type the new PIN.",
        LinkFailure::Account => "The PS5 didn't accept the PSN account. Sign in to PlayStation Network again.",
        LinkFailure::ScreenClosed => "The PS5's Link Device screen is closed. Open it again (Settings › System › Remote Play › Link Device).",
        LinkFailure::NotFound => "No PS5 answered at that address. Check that it's on and on this network.",
        LinkFailure::Other => "The PS5 did not accept the PIN or the account.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_number_becomes_eight_little_endian_bytes() {
        assert_eq!(account_id_of("1"), Some([1, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(account_id_of(" 4848584848484848484 "), Some(4848584848484848484u64.to_le_bytes()));
        assert_eq!(account_id_of("x"), None);
        // 0x0102030405060708, and numbers above 2^63 too
        assert_eq!(account_id_of("72623859790382856"), Some([8, 7, 6, 5, 4, 3, 2, 1]));
        assert_eq!(account_id_of("18446744073709551615"), Some([255; 8]));
        assert_eq!(account_id_text([1, 0, 0, 0, 0, 0, 0, 0]), "AQAAAAAAAAA=");
    }

    #[test]
    fn the_code_comes_from_the_address_the_browser_ended_on() {
        assert_eq!(code_in("https://remoteplay.dl.playstation.net/remoteplay/redirect?code=v3.AbC&cid=x").as_deref(), Some("v3.AbC"));
        assert_eq!(code_in("https://remoteplay.dl.playstation.net/remoteplay/redirect?cid=x&code=a%2Bb#f").as_deref(), Some("a+b"));
        assert_eq!(code_in(" https://remoteplay.dl.playstation.net/remoteplay/redirect?error=x "), None);
        assert_eq!(code_in("https://remoteplay.dl.playstation.net/remoteplay/redirect?code="), None);
        assert_eq!(code_in("not an address"), None);
        assert_eq!(refusal_in("https://x/redirect?error=access_denied&error_description=The+user+said+no"), "The user said no");
        assert_eq!(refusal_in("https://x/redirect"), "no code");
        assert!(is_redirect("https://remoteplay.dl.playstation.net/remoteplay/redirect?code=1"));
        assert!(!is_redirect("https://my.account.sony.com/"));
    }

    #[test]
    fn account_ids_are_eight_bytes_in_base64() {
        assert!(valid_account_id("AQAAAAAAAAA="));
        assert!(valid_account_id(" AQAAAAAAAAA= "));
        assert!(!valid_account_id("AQAA"));
        assert_eq!(parse_account_id("AQAAAAAAAAA="), Some([1, 0, 0, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn sony_s_address_is_escaped() {
        assert_eq!(enc("a b:c/d"), "a%20b%3Ac%2Fd");
        assert!(login_url().contains("redirect_uri=https%3A%2F%2Fremoteplay.dl.playstation.net%2Fremoteplay%2Fredirect"));
        assert!(login_url().contains("prompt=always"));
    }

    #[test]
    fn the_wake_up_number_is_the_key_in_hex() {
        let mut k = [0u8; 16];
        k[..8].copy_from_slice(b"1a2b3c4d");
        assert_eq!(credential(&k), Some(0x1a2b3c4d));
        assert_eq!(credential(&[0u8; 16]), None);
        let c = Console::new("192.168.1.20", "PS5-123", &[1, 2, 3, 4, 5, 6], &k, &[7; 16]);
        assert_eq!(c.credential(), Some(0x1a2b3c4d));
        assert_eq!(c.keys(), Some((k, [7; 16])));
        assert_eq!(c.mac_bytes(), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_console_keeps_the_apps_json() {
        // (as the desktop's ps5.json and Android's settings have kept it)
        let j = r#"{"host":"192.168.1.20","nickname":"PS5-123","mac":"AQIDBAUG","regist_key":"MWEyYjNjNGQAAAAAAAAAAA==","rp_key":"BwcHBwcHBwcHBwcHBwcHBw=="}"#;
        let c = Console::from_json(j).unwrap();
        assert_eq!(c.host, "192.168.1.20");
        assert_eq!(c.credential(), Some(0x1a2b3c4d));
        assert_eq!(Console::from_json(&c.to_json()), Some(c));
        assert_eq!(Console::from_json("{}"), None);
    }

    #[test]
    fn the_pin_is_eight_digits() {
        assert_eq!(pin_of("12345678"), Some(12345678));
        assert_eq!(pin_of("0123 4567"), Some(1234567));
        assert_eq!(pin_of("9999-9999"), Some(99999999));
        assert_eq!(pin_of("١٢٣٤ ٥٦٧٨"), Some(12345678));
        assert_eq!(pin_of("۱۲۳۴۵۶۷۸"), Some(12345678));
        assert_eq!(pin_of("123456"), None);
        assert_eq!(pin_of("123456789"), None);
        assert_eq!(pin_of("1234.567"), None);
        assert_eq!(pin_of(""), None);
    }

    #[test]
    fn why_linking_failed_comes_from_chiaki_s_log() {
        let f = |l: &[&str]| link_failure(l);
        assert_eq!(
            f(&[
                "[I] Regist successfully received response",
                "[E] Regist received HTTP code 403",
                "[E] Reported Application Reason: 0x80108b09 (Regist failed, probably invalid PIN)",
            ]),
            LinkFailure::WrongPin
        );
        assert_eq!(f(&["[E] Reported Application Reason: 0x80108b02 (Invalid PSN ID)"]), LinkFailure::Account);
        assert_eq!(
            f(&[
                "[E] Regist failed to receive search response: Connection refused",
                "[E] The console refused the registration search, keep its Link Device (PS5) or Add Device (PS4) screen with the code open while registering",
            ]),
            LinkFailure::ScreenClosed
        );
        assert_eq!(f(&["[E] Regist timed out waiting for search response", "[E] Regist search failed"]), LinkFailure::NotFound);
        assert_eq!(f(&["[E] Regist failed to getaddrinfo on 1.2.3"]), LinkFailure::NotFound);
        assert_eq!(f(&["[E] Regist received HTTP code 500"]), LinkFailure::WrongPin);
        assert_eq!(f(&[]), LinkFailure::Other);
    }
}
