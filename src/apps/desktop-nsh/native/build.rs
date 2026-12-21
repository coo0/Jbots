use std::{env, fs, path::PathBuf};

fn main() {
    const TRAY: &str = "OPENBITFUN_PRODUCT_TRAY_PNG";
    const MARK: &str = "OPENBITFUN_PRODUCT_MARK_PNG";
    const ICON: &str = "OPENBITFUN_PRODUCT_ICON_PNG";
    for key in [TRAY, MARK, ICON] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    if env::var_os("CARGO_FEATURE_RUNNER").is_none() {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let mark = read_png(MARK);
    let icon = if mark.is_empty() {
        Vec::new()
    } else {
        read_png(ICON)
    };
    for (name, bytes) in [("tray", read_png(TRAY)), ("mark", mark), ("icon", icon)] {
        fs::write(out.join(format!("product-{name}.png")), bytes).expect("stage product artwork");
    }
}

fn read_png(key: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Some(path) = env::var_os(key).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(path);
        assert!(path.is_absolute(), "{key} must be an absolute PNG path");
        println!("cargo:rerun-if-changed={}", path.display());
        bytes =
            fs::read(&path).unwrap_or_else(|error| panic!("{key}: {}: {error}", path.display()));
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() <= 1024 * 1024,
            "{key} must be a PNG of at most 1 MiB"
        );
    }
    bytes
}
