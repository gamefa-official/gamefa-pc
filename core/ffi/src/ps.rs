//! PS5 Remote Play's shared side for the phone apps (`vi-translator-psn`, as the desktop app uses
//! it): the PSN sign-in that gives the account ID, the linked PS5's keys, the Link Device PIN and
//! why linking failed. chiaki-ng itself (finding the PS5, linking, waking, streaming) stays each
//! app's own build, called directly: these calls are what goes around it.

use vi_translator_psn as psn;

use crate::{CoreError, failed};

/// Sony's sign-in page for Remote Play, to open in the app's web view (or a browser).
#[uniffi::export]
pub fn psn_login_url() -> String {
    psn::login_url()
}

/// Is this the address Sony's page sends back to? (Never load it: take the code from it.)
#[uniffi::export]
pub fn psn_is_redirect(address: String) -> bool {
    psn::is_redirect(&address)
}

/// The sign-in code in the address Sony's page (or a browser) ended on, if there is one.
#[uniffi::export]
pub fn psn_code_in(address: String) -> Option<String> {
    psn::code_in(&address)
}

/// Why Sony's page sent back no code (its error_description or error; "no code").
#[uniffi::export]
pub fn psn_refusal_in(address: String) -> String {
    psn::refusal_in(&address)
}

/// The signed-in PSN account: what the app keeps (no password, no token).
#[derive(uniffi::Record, Clone, Debug)]
pub struct PsnAccount {
    /// Remote Play's account ID: 8 bytes, base64 (12 characters)
    pub account_id: String,
    /// its online name, if Sony said ("" if not)
    pub online_id: String,
}

/// The account for the code Sony's page sent back (two requests to Sony; the token is dropped).
#[uniffi::export]
pub fn psn_account(code: String) -> Result<PsnAccount, CoreError> {
    let a = psn::account_from_code(&code).map_err(failed)?;
    Ok(PsnAccount { account_id: psn::account_id_text(a.id), online_id: a.online_id })
}

/// An account's number (decimal, as Sony's account pages show it) as the account ID (base64).
#[uniffi::export]
pub fn psn_account_id_of(user_id: String) -> Option<String> {
    psn::account_id_of(&user_id).map(psn::account_id_text)
}

/// Is this a PSN account ID (8 bytes in base64), typed or pasted?
#[uniffi::export]
pub fn ps_valid_account_id(id: String) -> bool {
    psn::valid_account_id(&id)
}

/// The 8-digit PIN the PS5 shows to link, as typed ("1234 5678", "1234-5678", any script's digits);
/// none if it isn't 8 digits.
#[uniffi::export]
pub fn ps_pin_of(typed: String) -> Option<u32> {
    psn::pin_of(&typed)
}

/// Why linking failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PsLinkFailureKind {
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

/// Why linking failed, from chiaki's log lines of it (its only event for a failure is "failed").
#[uniffi::export]
pub fn ps_link_failure(log: Vec<String>) -> PsLinkFailureKind {
    match psn::link_failure(&log) {
        psn::LinkFailure::WrongPin => PsLinkFailureKind::WrongPin,
        psn::LinkFailure::Account => PsLinkFailureKind::Account,
        psn::LinkFailure::ScreenClosed => PsLinkFailureKind::ScreenClosed,
        psn::LinkFailure::NotFound => PsLinkFailureKind::NotFound,
        psn::LinkFailure::Other => PsLinkFailureKind::Other,
    }
}

/// The number a PS5 wakes up for (chiaki's wake-up call): its registration key, which is hex text.
#[uniffi::export]
pub fn ps_credential(regist_key: Vec<u8>) -> Option<u64> {
    psn::credential(&regist_key)
}

/// The PS5 the app is linked with: Remote Play's keys for it, as linking gave them.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct PsLinkedConsole {
    pub host: String,
    pub nickname: String,
    /// 6 bytes
    pub mac: Vec<u8>,
    /// 16 bytes each
    pub regist_key: Vec<u8>,
    pub rp_key: Vec<u8>,
}

/// The console as the apps keep it (the desktop's ps5.json and Android's settings: base64 keys).
#[uniffi::export]
pub fn ps_console_json(console: PsLinkedConsole) -> String {
    psn::Console::new(&console.host, &console.nickname, &console.mac, &console.regist_key, &console.rp_key).to_json()
}

/// A console kept as `ps_console_json` writes it; none if it's damaged.
#[uniffi::export]
pub fn ps_console_from_json(json: String) -> Option<PsLinkedConsole> {
    let c = psn::Console::from_json(&json)?;
    let (regist_key, rp_key) = c.keys()?;
    Some(PsLinkedConsole { mac: c.mac_bytes(), host: c.host, nickname: c.nickname, regist_key: regist_key.to_vec(), rp_key: rp_key.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_comes_back_as_it_was_kept() {
        let mut k = vec![0u8; 16];
        k[..8].copy_from_slice(b"0123abcd");
        let c = PsLinkedConsole { host: "192.168.1.20".into(), nickname: "PS5-123".into(), mac: vec![1, 2, 3, 4, 5, 6], regist_key: k.clone(), rp_key: vec![9; 16] };
        let j = ps_console_json(c.clone());
        assert!(j.contains("\"regist_key\":\"MDEyM2FiY2QAAAAAAAAAAA==\""), "{j}");
        assert_eq!(ps_console_from_json(j), Some(c));
        assert_eq!(ps_console_from_json("{\"host\":\"x\",\"regist_key\":\"AA==\",\"rp_key\":\"AA==\",\"mac\":\"\"}".into()), None);
        assert_eq!(ps_credential(k), Some(0x0123abcd));
    }

    #[test]
    fn sign_in_and_linking_helpers() {
        assert_eq!(psn_account_id_of("1".into()).as_deref(), Some("AQAAAAAAAAA="));
        assert!(ps_valid_account_id("AQAAAAAAAAA=".into()));
        assert_eq!(ps_pin_of("1234 5678".into()), Some(12345678));
        assert_eq!(psn_code_in(format!("{}?code=abc", psn::REDIRECT)).as_deref(), Some("abc"));
        assert!(psn_login_url().starts_with("https://auth.api.sonyentertainmentnetwork.com/"));
        assert_eq!(ps_link_failure(vec!["[E] Regist search failed".into()]), PsLinkFailureKind::NotFound);
    }
}
