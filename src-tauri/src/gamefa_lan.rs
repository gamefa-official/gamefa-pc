//! F240 (0.2.71, owner 2026-12-25: "I was connected to another network and did not notice; the app did not warn that the
//! computer and the PS5 must be on one network"): before the game starts, the linked PS5 is looked for on this network.
//! Before, the game inside the app opened full screen and said it had opened, and the separate window waited 40 seconds.

use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::Duration;
use vi_translator_core::net::{LanAddr, lan_addrs};

/// Remote Play's own port on the PS5 (session requests).
const SESSION_PORT: u16 = 9295;

#[derive(Debug, PartialEq)]
pub enum Away {
    /// this computer is on no home network
    NoNetwork,
    /// on another network than the PS5 was linked on: this computer's address
    Other(Ipv4Addr),
    /// the PS5's old address would be on this network, and nothing answers there: another modem with the same addresses,
    /// or the PS5 fully off
    Silent(Ipv4Addr),
}

/// What it means that the PS5 (last at `ps5`) did not answer, from this computer's addresses (the likeliest first).
fn why_away(mine: &[LanAddr], ps5: &str) -> Away {
    let Some(first) = mine.iter().find(|a| !a.ip.is_link_local()) else { return Away::NoNetwork };
    match ps5.parse::<Ipv4Addr>() {
        Ok(p) => match mine.iter().find(|a| a.contains(p)) {
            Some(a) => Away::Silent(a.ip),
            None => Away::Other(first.ip),
        },
        Err(_) => Away::Silent(first.ip),
    }
}

/// The PS5's Remote Play port opens (a computer whose firewall drops the search's answers still plays).
pub fn port_open(ps5: &str) -> bool {
    ps5.parse::<Ipv4Addr>().is_ok_and(|p| TcpStream::connect_timeout(&SocketAddrV4::new(p, SESSION_PORT).into(), Duration::from_millis(1200)).is_ok())
}

/// None: a PS5 answers here, go on. Usually under a second; about four when nothing answers.
pub fn away(ps5: &str) -> Option<Away> {
    for _ in 0..4 {
        if !crate::gamefa_ps5::discover(Some(ps5), Duration::from_millis(700)).is_empty() {
            return None;
        }
    }
    if port_open(ps5) {
        return None;
    }
    let w = why_away(&lan_addrs(), ps5);
    crate::capture::say(&format!("[ps5 network] no answer: {w:?}, the PS5 was at {ps5}"));
    Some(w)
}

/// An address inside a Persian sentence, left to right.
fn ltr(a: impl std::fmt::Display) -> String {
    format!("\u{2066}{a}\u{2069}")
}

impl Away {
    /// Under «شروع بازی»: what is wrong, then what to do, one item a line.
    pub fn text(&self, ps5: &str) -> String {
        match self {
            Away::NoNetwork => "کامپیوتر به هیچ مودم یا وای‌فایی وصل نیست. آن را به همان مودم یا وای‌فایی وصل کنید که PS5 به آن وصل است و دوباره امتحان کنید.".into(),
            Away::Other(me) => format!(
                "⚠️ کامپیوتر و PS5 روی یک شبکه نیستند؛ بازی باز نشد.\n\
                 آدرس کامپیوتر الان {} است، ولی PS5 قبلاً در شبکهٔ دیگری بود ({}).\n\
                 ۱) کامپیوتر را به همان مودم یا وای‌فایی وصل کنید که PS5 به آن وصل است (نه هات‌اسپات گوشی یا «شبکهٔ مهمان»).\n\
                 ۲) اگر PS5 را هم به این شبکه آورده‌اید، روشنش کنید و مطمئن شوید به همین شبکه وصل است.\n\
                 ۳) VPN کامپیوتر خاموش باشد. بعد دوباره امتحان کنید.",
                ltr(me),
                ltr(ps5)
            ),
            Away::Silent(me) => format!(
                "⚠️ PS5 در این شبکه پیدا نشد؛ بازی باز نشد.\n\
                 ۱) اول نگاه کنید کامپیوتر و PS5 به یک مودم یا وای‌فای وصل باشند؛ شاید کامپیوتر الان روی شبکهٔ دیگری است (آدرس کامپیوتر: {}).\n\
                 ۲) PS5 روشن یا در حالت استراحت باشد (نه کاملاً خاموش). اگر تازه روشنش کرده‌اید، یک دقیقه صبر کنید.\n\
                 ۳) VPN کامپیوتر خاموش باشد. بعد دوباره امتحان کنید.",
                ltr(me)
            ),
        }
    }

    /// One line, for the app's own status.
    pub fn line(&self) -> &'static str {
        match self {
            Away::NoNetwork => "کامپیوتر به هیچ شبکه‌ای وصل نیست؛ آن را به همان مودم PS5 وصل کنید.",
            Away::Other(_) => "کامپیوتر و PS5 روی یک شبکه نیستند؛ هر دو را به یک مودم یا وای‌فای وصل کنید.",
            Away::Silent(_) => "PS5 در این شبکه پیدا نشد: روشن باشد و کامپیوتر و PS5 به یک مودم یا وای‌فای وصل باشند.",
        }
    }
}

/// Checked before «شروع بازی» of all three buttons; the error is what the player reads. Blocking.
pub fn before_start(ps5: &str) -> Result<(), String> {
    away(ps5).map_or(Ok(()), |w| Err(w.text(ps5)))
}

/// For the game inside the app when its search found no PS5: the status line, None when the PS5 can still be reached.
pub fn no_ps5(ps5: &str) -> Option<&'static str> {
    (!port_open(ps5)).then(|| why_away(&lan_addrs(), ps5).line())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str, ip: [u8; 4], prefix: u8) -> LanAddr {
        LanAddr { name: name.into(), ip: ip.into(), prefix }
    }

    #[test]
    fn f240_another_network_is_told_from_a_silent_ps5() {
        let home = at("Wi-Fi", [192, 168, 1, 20], 24);
        let hotspot = at("Wi-Fi", [192, 168, 43, 5], 24);
        let vpn = at("OpenVPN TAP", [10, 8, 0, 2], 24);
        assert_eq!(why_away(&[hotspot.clone(), vpn.clone()], "192.168.1.12"), Away::Other([192, 168, 43, 5].into()));
        // (the cable on the phone's network, the Wi-Fi still on the PS5's: the same network)
        assert_eq!(why_away(&[hotspot, home.clone()], "192.168.1.12"), Away::Silent([192, 168, 1, 20].into()));
        assert_eq!(why_away(&[home, vpn], "192.168.1.12"), Away::Silent([192, 168, 1, 20].into()));
        assert_eq!(why_away(&[], "192.168.1.12"), Away::NoNetwork);
        assert_eq!(why_away(&[at("Ethernet", [169, 254, 7, 7], 16)], "192.168.1.12"), Away::NoNetwork);
    }

    #[test]
    fn f240_the_player_reads_one_network_first() {
        let t = Away::Other([192, 168, 43, 5].into()).text("192.168.1.12");
        assert!(t.lines().next().unwrap().contains("روی یک شبکه نیستند") && t.contains("192.168.43.5") && t.contains("192.168.1.12"), "{t}");
        let t = Away::Silent([192, 168, 1, 20].into()).text("192.168.1.12");
        assert!(t.lines().nth(1).unwrap().contains("به یک مودم") && !t.contains("  "), "{t}");
    }

    #[test]
    fn f240_nothing_there_is_said_soon() {
        // (a test network's address no one has: RFC 5737)
        let t = std::time::Instant::now();
        assert!(before_start("192.0.2.1").is_err());
        assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    }
}
