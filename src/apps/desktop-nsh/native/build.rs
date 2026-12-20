use std::{env, fs, path::PathBuf};

fn main() {
    const KEY: &str = "OPENBITFUN_PRODUCT_TRAY_PNG";
    println!("cargo:rerun-if-env-changed={KEY}");
    if env::var_os("CARGO_FEATURE_RUNNER").is_none() {
        return;
    }

    let mut bytes = Vec::new();
    if let Some(path) = env::var_os(KEY).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(path);
        assert!(path.is_absolute(), "{KEY} must be an absolute PNG path");
        println!("cargo:rerun-if-changed={}", path.display());
        bytes =
            fs::read(&path).unwrap_or_else(|error| panic!("{KEY}: {}: {error}", path.display()));
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() <= 1024 * 1024,
            "{KEY} must be a PNG of at most 1 MiB"
        );
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    fs::write(out.join("product-tray.png"), bytes).expect("stage native product tray icon");
}
