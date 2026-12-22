use anyhow::Context;

pub fn read_key(path: &str) -> anyhow::Result<[u8; 32]> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .with_context(|| format!("cannot read the mesh issuer key file {path}"))?
            .permissions()
            .mode();
        anyhow::ensure!(
            mode & 0o077 == 0,
            "the mesh issuer key file {path} must not be readable by group or others (chmod 600)"
        );
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read the mesh issuer key file {path}"))?;
    let text = text.trim();
    anyhow::ensure!(
        text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "the mesh issuer key file must hold exactly 64 hex characters"
    );
    let mut key = [0u8; 32];
    for (index, chunk) in text.as_bytes().chunks(2).enumerate() {
        let pair = std::str::from_utf8(chunk)?;
        key[index] = u8::from_str_radix(pair, 16)?;
    }
    Ok(key)
}
