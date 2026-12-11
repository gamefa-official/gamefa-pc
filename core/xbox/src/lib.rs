//! Xbox Remote Play ("xHome") for VI Translator, without Microsoft's web player: the steps
//! xbox.com's player takes, as the open-source XStreaming and Greenlight players document them.
//! Written once for every app: the desktop uses it all, the phone apps (through the core's FFI)
//! everything but the WebRTC peer, which they make with the system's libwebrtc.
//!
//! - [`auth`]: Microsoft's device code sign-in (a short code typed at microsoft.com/link on any
//!   device; no password page in the app), and the Xbox tokens made from it.
//! - [`home`]: the account's consoles and a stream session's steps on Microsoft's servers (start,
//!   wait for the console, the WebRTC offer and network candidates, keep-alive, stop).
//! - [`focus`]: the stream paused while the console shows Home (so games keep HDR and Atmos).
//! - [`session`]: those steps in order, up to the console being ready for the peer, and the swap of
//!   network candidates (each app's peer then connects).
//! - [`input`]: the data channels' messages and the input channel's binary packets.
//! - [`transport`] (feature `transport`): the stream itself over WebRTC (webrtc-rs), its H.264
//!   access units and Opus packets handed to the app.
//! - [`play`] (feature `desktop`): the desktop's player: the picture decoded (OpenH264), the sound on
//!   the speakers and this computer's controllers sent to the console (SDL).
//!
//! Tokens are never logged; the caller keeps only Microsoft's refresh token.

pub mod auth;
pub mod focus;
pub mod home;
pub mod input;
pub mod session;
#[cfg(feature = "transport")]
pub mod transport;
#[cfg(feature = "desktop")]
pub mod play;

/// What the player is told when a stream can't start or ends (English; each app translates it, and
/// the phone apps say "Setup" where the desktop says "Source").
pub mod messages {
    pub const NO_PICTURE: &str = "The Xbox sent no picture. Check that Remote Play works on this network, then try again.";
    pub const NAT_FAILED: &str = "Couldn't reach the Xbox over the network (Remote Play needs the router to allow it: UPnP, or the Xbox's ports open).";
    pub const ENDED: &str = "The Xbox ended the stream.";
    pub const NOT_LISTED: &str = "This Xbox isn't on your Microsoft account's list any more. Choose it again in Source.";
    pub const NOT_READY: &str = "The Xbox didn't get ready to stream. Check that it's on or asleep (not off), then try again.";
    pub const SIGNED_OUT: &str = "Signed out of Microsoft. Sign in again in Source.";
    pub const REFUSED_SIGN_IN: &str = "Microsoft refused the sign-in for Remote Play. Sign in again in Source.";
    // (Gamefa, F145 2026-12-11: Microsoft's own reason for a refused account, the XErr number of its answer)
    pub const NO_PROFILE: &str = "This Microsoft account has no Xbox profile yet. Sign in once on xbox.com (or on the Xbox) with it, then try again.";
    pub const NO_COUNTRY: &str = "Xbox isn't available in this Microsoft account's country. Change the account's country, or use the one that plays on the Xbox.";
    pub const CHILD: &str = "This is a child account: an adult has to add it to a Microsoft family (or use an adult's account).";
    pub const BANNED: &str = "Xbox doesn't let this Microsoft account sign in (banned).";
    pub const TERMS: &str = "This Microsoft account hasn't accepted Xbox's terms. Sign in on xbox.com with it and accept them, then try again.";
}

/// What the XErr number in Microsoft's refusal means for the player, when it is a known one.
pub fn account_problem(body: &str) -> Option<&'static str> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let x = v.get("XErr")?;
    let n = x.as_u64().or_else(|| x.as_str()?.parse().ok())?;
    Some(match n {
        2148916233 => messages::NO_PROFILE,
        2148916235 => messages::NO_COUNTRY,
        2148916236 | 2148916237 | 2148916238 | 2148916229 => messages::CHILD,
        2148916227 => messages::BANNED,
        2148916234 => messages::TERMS,
        _ => return None,
    })
}

/// What went wrong talking to Microsoft or the console.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Microsoft no longer takes the saved sign-in: sign in again.
    SignedOut,
    /// An HTTP answer that wasn't 2xx: its status, the host, and its body (shown shortened).
    Http { code: u16, host: String, body: String },
    /// The chosen console isn't on the account's list any more.
    NotListed,
    /// The console didn't get ready to stream in time (off, not asleep).
    NotReady,
    /// The console refused the stream: its own error text, if it gave one ([`home::failure`] says
    /// what it means).
    Refused(Option<String>),
    /// Stopped by the app before the stream was ready.
    Cancelled,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::SignedOut => write!(f, "signed out of Microsoft"),
            Error::Http { code, host, body } => write!(f, "HTTP {code} from {host}: {}", body.chars().take(300).collect::<String>()),
            Error::NotListed => f.write_str(messages::NOT_LISTED),
            Error::NotReady => f.write_str(messages::NOT_READY),
            Error::Refused(e) => f.write_str(&home::failure(e.as_deref())),
            Error::Cancelled => f.write_str("stopped"),
            Error::Other(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // (without the address: reqwest's text names the URL, never a token, but keep it short)
        Error::Other(format!("network: {}", e.without_url()))
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Other(format!("unexpected answer: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// What it means for the player (English; the app translates it).
    pub fn describe(&self) -> String {
        match self {
            Error::SignedOut => messages::SIGNED_OUT.into(),
            Error::Http { code: 401 | 403, body, .. } => account_problem(body).unwrap_or(messages::REFUSED_SIGN_IN).into(),
            e => e.to_string(),
        }
    }
}

/// One HTTP client for Microsoft's services. On Android HTTPS is checked against Mozilla's root
/// certificates, as the core's own downloads are (the system's check needs a JNI setup).
pub(crate) fn client() -> Result<reqwest::Client> {
    let b = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).connect_timeout(std::time::Duration::from_secs(15));
    #[cfg(target_os = "android")]
    let b = b.tls_certs_only(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|c| reqwest::Certificate::from_der(c.as_ref()).ok()));
    Ok(b.build()?)
}

/// Sends `r`; the body as text if 2xx, else [`Error::Http`].
pub(crate) async fn send(r: reqwest::RequestBuilder) -> Result<String> {
    let r = r.header("Accept", "application/json").send().await?;
    let code = r.status().as_u16();
    let host = r.url().host_str().unwrap_or_default().to_string();
    let body = r.text().await?;
    if !(200..300).contains(&code) {
        // (the whole body: an OAuth error is read from it; shown shortened)
        return Err(Error::Http { code, host, body });
    }
    Ok(body)
}

/// `application/x-www-form-urlencoded` of `pairs`.
pub(crate) fn form(pairs: &[(&str, &str)]) -> String {
    let enc = |s: &str| {
        let mut o = String::new();
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                o.push(b as char);
            } else {
                o.push_str(&format!("%{b:02X}"));
            }
        }
        o
    };
    pairs.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_are_escaped() {
        assert_eq!(form(&[("a", "x y"), ("scope", "service::http://P")]), "a=x%20y&scope=service%3A%3Ahttp%3A%2F%2FP");
    }

    #[test]
    fn errors_say_what_to_do() {
        assert_eq!(Error::SignedOut.describe(), messages::SIGNED_OUT);
        assert_eq!(Error::Http { code: 403, host: "h".into(), body: String::new() }.describe(), messages::REFUSED_SIGN_IN);
        assert_eq!(Error::Http { code: 401, host: "h".into(), body: r#"{"Identity":"0","XErr":2148916235,"Message":""}"#.into() }.describe(), messages::NO_COUNTRY);
        assert_eq!(Error::NotListed.describe(), messages::NOT_LISTED);
        assert!(Error::Refused(Some("The user has disabled streaming".into())).describe().contains("Remote features"));
        assert!(Error::Http { code: 500, host: "h".into(), body: "x".into() }.describe().starts_with("HTTP 500"));
    }
}
