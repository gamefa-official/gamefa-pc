//! Gamefa PC 0.1.51: this computer's own key for gtr's /pack (gtr 0.36.0). An RSA key made here once, kept sealed for this
//! Windows user and computer (gamefa_vault), registered with gtr's /device with a proof made with a secret of the build
//! (GAMEFA_PC_DEV_SECRET at compile time, never in the source); /pack&dev=<id> then comes for this key only: "GFP1", an
//! 8-byte nonce start, then pieces of 1 MB (+16), each AES-256-GCM with the nonce start and its number, the AES key in
//! the X-Pack-Key header wrapped with RSA-OAEP (SHA-256, MGF1 SHA-1).
use aes_gcm::aead::{Aead, OsRng, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey};
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use std::path::Path;
use std::time::{Duration, SystemTime};

const SECRET: Option<&str> = option_env!("GAMEFA_PC_DEV_SECRET");
const CHUNK: usize = 1 << 20;

fn key(data: &Path) -> Option<RsaPrivateKey> {
    let f = data.join("gamefa-dev.key");
    if let Some(k) = std::fs::read(&f)
        .ok()
        .and_then(|b| crate::gamefa_vault::open(data, &b))
        .and_then(|d| RsaPrivateKey::from_pkcs8_der(&d).ok())
    {
        return Some(k);
    }
    let k = RsaPrivateKey::new(&mut OsRng, 2048).ok()?;
    let der = k.to_pkcs8_der().ok()?;
    let sealed = crate::gamefa_vault::seal(data, der.as_bytes())?;
    crate::config::write_atomic(&f, &sealed).ok()?;
    // (a new key: gtr must know it again)
    let _ = std::fs::remove_file(data.join("gamefa-dev.id"));
    Some(k)
}

/// "&dev=<id>" for /pack, registered first when needed; "" when there is none (gtr then answers as before).
pub fn param(http: &reqwest::blocking::Client, data: &Path, token: &str) -> String {
    id(http, data, token).map(|i| format!("&dev={i}")).unwrap_or_default()
}

fn id(http: &reqwest::blocking::Client, data: &Path, token: &str) -> Option<String> {
    let secret = SECRET.filter(|s| !s.is_empty())?;
    let k = key(data)?;
    if let Some(i) = std::fs::read_to_string(data.join("gamefa-dev.id")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return Some(i);
    }
    // (refused or failed: tried again a day later; 0.1.64 (owner 2026-12-04: «این دستگاه برای نقشه ثبت نشد» long after
    // gtr took his device cap off): 10 minutes, so a refusal fixed on the server is not kept for a day)
    let fail = data.join("gamefa-dev.fail");
    if let Ok(t) = std::fs::metadata(&fail).and_then(|m| m.modified()) {
        if SystemTime::now().duration_since(t).unwrap_or_default() < Duration::from_secs(600) {
            return None;
        }
    }
    let pubder = RsaPublicKey::from(&k).to_public_key_der().ok()?;
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(pubder.as_bytes());
    mac.update(token.as_bytes());
    let proof: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let body = serde_json::json!({
        "key": token, "platform": "pc", "proof": proof,
        "pub": base64::engine::general_purpose::STANDARD.encode(pubder.as_bytes()),
    });
    let got = http
        .post(format!("{}/device", crate::gamefa_net::base()))
        .timeout(Duration::from_secs(20))
        .json(&body)
        .send()
        .ok()
        .filter(|r| r.status().is_success())
        .and_then(|r| r.json::<serde_json::Value>().ok())
        .and_then(|j| j["id"].as_str().map(str::to_string))
        .filter(|i| !i.is_empty());
    match got {
        Some(i) => {
            let _ = std::fs::remove_file(&fail);
            let _ = crate::config::write_atomic(&data.join("gamefa-dev.id"), i.as_bytes());
            Some(i)
        }
        None => {
            let _ = std::fs::write(&fail, b"");
            None
        }
    }
}

/// Gamefa PC 0.1.61 (the map, as the phone's): this computer's registered id for gtr's /map/ (X-Gtr-Dev).
pub fn dev_id(http: &reqwest::blocking::Client, data: &Path, token: &str) -> Option<String> {
    id(http, data, token)
}

/// The map's key from /map/key: unwrapped with this computer's key (RSA-OAEP, SHA-256, MGF1 SHA-1, as the pack's).
pub fn unwrap(data: &Path, wrapped_b64: &str) -> Option<Vec<u8>> {
    let k = key(data)?;
    let wrapped = base64::engine::general_purpose::STANDARD.decode(wrapped_b64.trim()).ok()?;
    k.decrypt(Oaep::new_with_mgf_hash::<sha2::Sha256, sha1::Sha1>(), &wrapped).ok()
}

/// A /map/ answer ("GFM1", a 12-byte nonce, AES-256-GCM with the path after /map/ as aad) opened with the map's key.
pub fn map_open(map_key: &[u8], path: &str, raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 16 + 16 || &raw[..4] != b"GFM1" {
        return None;
    }
    let aes = Aes256Gcm::new_from_slice(map_key).ok()?;
    aes.decrypt(Nonce::from_slice(&raw[4..16]), Payload { msg: &raw[16..], aad: path.as_bytes() }).ok()
}

/// gtr no longer knows this id (409): registered again next time.
pub fn forget(data: &Path) {
    let _ = std::fs::remove_file(data.join("gamefa-dev.id"));
}

/// The pack's own bytes from an answer made for this computer's key.
pub fn open(data: &Path, wrapped_b64: &str, raw: &[u8]) -> Option<Vec<u8>> {
    let k = key(data)?;
    let wrapped = base64::engine::general_purpose::STANDARD.decode(wrapped_b64.trim()).ok()?;
    let aes_key = k.decrypt(Oaep::new_with_mgf_hash::<sha2::Sha256, sha1::Sha1>(), &wrapped).ok()?;
    let aes = Aes256Gcm::new_from_slice(&aes_key).ok()?;
    if raw.len() < 12 + 16 || &raw[..4] != b"GFP1" {
        return None;
    }
    let pre = &raw[4..12];
    let mut out = Vec::with_capacity(raw.len());
    let (mut pos, mut i) = (12usize, 0u32);
    while pos < raw.len() {
        let n = (CHUNK + 16).min(raw.len() - pos);
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(pre);
        nonce[8..].copy_from_slice(&i.to_be_bytes());
        out.extend(aes.decrypt(Nonce::from_slice(&nonce), Payload { msg: &raw[pos..pos + n], aad: b"gfp1" }).ok()?);
        pos += n;
        i += 1;
    }
    Some(out)
}
