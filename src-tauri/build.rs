use std::{fs, path::Path};

/// The pages and files shared with the other apps live in the core (`core/web`, the
/// vi-translator-client-core submodule): copied into the window's files (`ui/`, git-ignored there)
/// before Tauri bundles that folder, so the window, the TV and the Live page load the same ones.
fn copy_shared(from: &Path, to: &Path) {
    println!("cargo:rerun-if-changed={}", from.display());
    for entry in fs::read_dir(from).unwrap_or_else(|e| panic!("{}: {e} (git submodule update --init?)", from.display())) {
        let entry = entry.unwrap();
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            fs::create_dir_all(&dst).unwrap();
            copy_shared(&src, &dst);
        } else if fs::read(&src).ok() != fs::read(&dst).ok() {
            fs::copy(&src, &dst).unwrap_or_else(|e| panic!("{} -> {}: {e}", src.display(), dst.display()));
        }
    }
}

fn main() {
    copy_shared(Path::new("../core/web"), Path::new("../ui"));
    // Gamefa 0.2.16 ("no message, it does not run"): these are loaded when first used, not before the program's first line:
    // DirectML (ONNX Runtime's library names it, the app never uses it; old on Windows 10 before 2004) and Media
    // Foundation (not on Windows' "N" editions). Without this such a Windows stopped the program before it could say why.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
        for dll in ["DirectML.dll", "mf.dll", "mfplat.dll", "mfreadwrite.dll"] {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
    }
    // F228: a library of our own (ORT_LIB_PATH, gamefa-vi.yml): what ort-sys names for its downloaded one is named here
    println!("cargo:rerun-if-env-changed=ORT_LIB_PATH");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") && std::env::var_os("ORT_LIB_PATH").is_some() {
        for lib in ["dxguid", "DXCORE", "DXGI", "D3D12", "DirectML"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
    tauri_build::build()
}
