//! 64-bit Android with PaddleOCR (feature `paddle`: ONNX Runtime, C++): its C++ library is linked in
//! (`ORT_CXX_STDLIB=c++_static`, with its ABI library here), so the app needs no libc++_shared.so.

fn main() {
    println!("cargo:rerun-if-env-changed=ORT_CXX_STDLIB");
    let target = std::env::var("TARGET").unwrap_or_default();
    if std::env::var_os("CARGO_FEATURE_PADDLE").is_some() && target.contains("android") {
        if std::env::var("ORT_CXX_STDLIB").as_deref() != Ok("c++_static") {
            panic!("Android with PaddleOCR: build with ORT_CXX_STDLIB=c++_static (ONNX Runtime's C++ library linked in; else the library needs a libc++_shared.so the app doesn't ship)");
        }
        println!("cargo:rustc-link-lib=c++abi");
    }
}
