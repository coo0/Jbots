use super::{write_private, RecordSealer, SealedRecord, SecretStore};
use std::path::PathBuf;

/// JBots has a separate namespace and must never consume an upstream account,
/// including a plaintext record from a build with no access to the JVM.
pub(crate) trait NasSealer: RecordSealer {
    fn alias(&self) -> &str;
    fn forget_key(&self) -> Result<(), String>;
}

pub(crate) struct NasStore<S> {
    pub(crate) sealer: Option<S>,
    pub(crate) path: PathBuf,
}

fn nas_write_error(error: std::io::Error, stage: &str) -> String {
    let code = match error.kind() {
        std::io::ErrorKind::PermissionDenied => "nas_denied",
        std::io::ErrorKind::StorageFull => "nas_full",
        _ => stage,
    };
    format!("unavailable: identity storage failed ({code})")
}

impl<S: NasSealer> NasStore<S> {
    fn keystore(&self) -> Result<&S, String> {
        self.sealer.as_ref().ok_or_else(|| {
            "unsupported: JBots requires Android Keystore access; plaintext storage is disabled (nas_vm)".into()
        })
    }

    fn verified_seal(&self, bytes: &[u8]) -> Result<SealedRecord, String> {
        let sealer = self.keystore()?;
        let sealed = sealer.seal(bytes).map_err(|error| match error.as_str() {
            "nas_key" => "unavailable: Android Keystore key unavailable (nas_key)",
            _ => "unavailable: Android Keystore could not seal the JBots identity (nas_seal)",
        })?;
        if sealer.open(&sealed).as_deref() != Ok(bytes) {
            return Err(
                "unavailable: Android Keystore could not verify the new JBots identity (nas_verify)".into(),
            );
        }
        Ok(sealed)
    }

    // Called only after explicit confirmation, under the controller startup lock.
    // Android may disallow hard links. Verify an independent encrypted copy. Neither
    // temporary errors nor a now-readable record authorize a new identity.
    pub(crate) fn recover(&self, replacement: S, bytes: &[u8]) -> Result<(), String> {
        match self.load() {
            Err(e)
                if ["(nas_missing_key)", "(nas_bad_tag)", "(nas_invalidated)"]
                    .iter()
                    .any(|suffix| e.ends_with(suffix)) =>
            {
                ()
            }
            Err(e) => return Err(e),
            Ok(_) => return Err("unavailable: identity changed; retry sign-in".into()),
        }
        if self.keystore()?.alias() == replacement.alias() {
            return Err("unavailable: expected a fresh device key (nas_key)".into());
        }
        let next = Self {
            sealer: Some(replacement),
            path: self.path.clone(),
        };
        let sealed = next.verified_seal(bytes)?;
        let archive = self
            .path
            .with_extension(format!("{}.sealed", crate::crypto::new_device_id()));
        let original = std::fs::read(&self.path).map_err(|e| nas_write_error(e, "nas_archive"))?;
        write_private(&archive, &original).map_err(|e| nas_write_error(e, "nas_archive"))?;
        if std::fs::read(&archive).map_err(|e| nas_write_error(e, "nas_archive"))? != original {
            return Err("unavailable: archive verification failed (nas_archive)".into());
        }
        write_private(&self.path, &sealed.to_bytes()).map_err(|e| nas_write_error(e, "nas_replace"))
    }
}

impl<S: NasSealer> SecretStore for NasStore<S> {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        let sealer = self.keystore()?;
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                return Err("unavailable: cannot read the JBots identity file (nas_read)".into())
            }
        };
        let sealed = SealedRecord::parse(&bytes)
            .map_err(|_| "unavailable: invalid sealed JBots identity (nas_format)")?;
        if sealed.version != SealedRecord::VERSION || sealed.alias != sealer.alias() {
            return Err(
                "unsupported: unrecognized JBots identity format or key (nas_format)".into(),
            );
        }
        sealed
            .parts()
            .map_err(|_| "unavailable: malformed sealed identity (nas_format)")?;
        sealer.open(&sealed).map(Some).map_err(|error| {
            let code = match error.as_str() {
                "nas_missing_key" | "nas_bad_tag" | "nas_invalidated" | "nas_key_read"
                | "nas_decrypt_init" | "nas_decrypt_final" => error.as_str(),
                _ => "nas_open",
            };
            format!("unavailable: cannot open saved JBots identity ({code})")
        })
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        // A restored backup, missing key or unreadable record is not a fresh install.
        self.load()?;
        let sealed = self.verified_seal(bytes)?;
        write_private(&self.path, &sealed.to_bytes()).map_err(|e| nas_write_error(e, "nas_write"))
    }

    fn save_signed_out(&self, bytes: &[u8]) -> Result<(), String> {
        // Revoke even backed-up ciphertext. Attempt both actions even when one fails.
        let revoked = self.keystore().and_then(NasSealer::forget_key);
        let removed = std::fs::remove_file(&self.path).or_else(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(error)
            }
        });
        if revoked.is_err() || removed.is_err() {
            return Err("unavailable: local sign-out cleanup incomplete; check Android Keystore and storage (nas_cleanup)".into());
        }
        self.save(bytes)
    }

    fn kind(&self) -> &'static str {
        if self.sealer.is_some() {
            "android_keystore"
        } else {
            "unavailable"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nas_write_reports_only_observed_io_failures() {
        use std::io::ErrorKind;
        for (kind, expected) in [
            (ErrorKind::PermissionDenied, "(nas_denied)"),
            (ErrorKind::StorageFull, "(nas_full)"),
            (ErrorKind::Other, "(nas_archive)"),
        ] {
            assert!(nas_write_error(kind.into(), "nas_archive").ends_with(expected));
        }
    }
}
