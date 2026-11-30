//! Gamefa PC: files this app keeps for itself, sealed (AES-256-GCM) with a random key of this computer; that key is
//! kept in `gamefa-vault.key`, itself protected by Windows for this user on this computer (DPAPI), so a copied file
//! is no use anywhere else. A sealed file: "GFV1", the nonce (12 bytes), then the GCM text.
use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use std::path::Path;
use std::sync::OnceLock;

const MAGIC: &[u8; 4] = b"GFV1";
const AAD: &[u8] = b"gamefa-pack";

#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;
    #[repr(C)]
    struct Blob {
        cb: u32,
        pb: *mut u8,
    }
    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(din: *const Blob, desc: *const u16, ent: *const Blob, res: *mut c_void, prompt: *mut c_void, flags: u32, out: *mut Blob) -> i32;
        fn CryptUnprotectData(din: *const Blob, desc: *mut *mut u16, ent: *const Blob, res: *mut c_void, prompt: *mut c_void, flags: u32, out: *mut Blob) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h: *mut c_void) -> *mut c_void;
    }
    const UI_FORBIDDEN: u32 = 1;
    const ENTROPY: &[u8] = b"gamefa-pc vault v1";

    fn call(data: &[u8], protect: bool) -> Option<Vec<u8>> {
        let din = Blob { cb: data.len() as u32, pb: data.as_ptr() as *mut u8 };
        let ent = Blob { cb: ENTROPY.len() as u32, pb: ENTROPY.as_ptr() as *mut u8 };
        let mut out = Blob { cb: 0, pb: std::ptr::null_mut() };
        let ok = unsafe {
            if protect {
                CryptProtectData(&din, std::ptr::null(), &ent, std::ptr::null_mut(), std::ptr::null_mut(), UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&din, std::ptr::null_mut(), &ent, std::ptr::null_mut(), std::ptr::null_mut(), UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 || out.pb.is_null() {
            return None;
        }
        let v = unsafe { std::slice::from_raw_parts(out.pb, out.cb as usize).to_vec() };
        unsafe {
            LocalFree(out.pb as *mut c_void);
        }
        Some(v)
    }
    pub fn protect(d: &[u8]) -> Option<Vec<u8>> {
        call(d, true)
    }
    pub fn unprotect(d: &[u8]) -> Option<Vec<u8>> {
        call(d, false)
    }
}

#[cfg(not(windows))]
mod dpapi {
    // (the Windows app only; elsewhere, for the tests, the key file as it is)
    pub fn protect(d: &[u8]) -> Option<Vec<u8>> {
        Some(d.to_vec())
    }
    pub fn unprotect(d: &[u8]) -> Option<Vec<u8>> {
        Some(d.to_vec())
    }
}

static KEY: OnceLock<Option<[u8; 32]>> = OnceLock::new();

/// This computer's key (made and kept the first time).
fn key(data: &Path) -> Option<[u8; 32]> {
    *KEY.get_or_init(|| {
        let f = data.join("gamefa-vault.key");
        if let Some(k) = std::fs::read(&f).ok().and_then(|b| dpapi::unprotect(&b)).filter(|k| k.len() == 32) {
            let mut a = [0u8; 32];
            a.copy_from_slice(&k);
            return Some(a);
        }
        // (none yet, or not this user's or this computer's: a new one; what was sealed before is made again)
        let k = Aes256Gcm::generate_key(&mut OsRng);
        let mut a = [0u8; 32];
        a.copy_from_slice(&k);
        let p = dpapi::protect(&a)?;
        crate::config::write_atomic(&f, &p).ok()?;
        Some(a)
    })
}

pub fn seal(data: &Path, plain: &[u8]) -> Option<Vec<u8>> {
    let k = key(data)?;
    let c = Aes256Gcm::new_from_slice(&k).ok()?;
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ct = c.encrypt(&nonce, Payload { msg: plain, aad: AAD }).ok()?;
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Some(out)
}

pub fn open(data: &Path, sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 4 + 12 + 16 || &sealed[..4] != MAGIC {
        return None;
    }
    let k = key(data)?;
    let c = Aes256Gcm::new_from_slice(&k).ok()?;
    c.decrypt(Nonce::from_slice(&sealed[4..16]), Payload { msg: &sealed[16..], aad: AAD }).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn seals_and_opens() {
        let d = std::env::temp_dir().join(format!("gfv-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let s = super::seal(&d, b"{\"lines\":[]}").unwrap();
        assert!(!s.windows(5).any(|w| w == b"lines"));
        assert_eq!(super::open(&d, &s).unwrap(), b"{\"lines\":[]}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
