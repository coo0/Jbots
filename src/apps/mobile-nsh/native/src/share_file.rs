//! One private file per share. NSH's writeFile replaces the whole file and
//! accepts at most 8 MiB, so downloads need an append-only handle instead.

use base64::{engine::general_purpose::STANDARD, Engine};
use nsh_core::prelude::*;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_CHUNK: usize = 1024 * 1024;

struct PendingShare {
    file: File,
    path: PathBuf,
    size: u64,
    written: u64,
    ready: bool,
}

fn is_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
}

impl PendingShare {
    fn create(data: &Path, name: &str, size: u64) -> Result<Self, String> {
        if name.trim().is_empty()
            || matches!(name, "." | "..")
            || name.contains(['/', '\\', ':', '\0'])
        {
            return Err("Invalid file export name".into());
        }
        let root = data.join("file-exports");
        if let Err(error) = fs::create_dir(&root) {
            if !is_directory(&root) {
                return Err(error.to_string());
            }
        }
        // Never accept a directory from the caller or reuse a previous share.
        let directory = root.join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir(&directory).map_err(|e| e.to_string())?;
        let path = directory.join(name);
        let file = File::create_new(&path).map_err(|error| {
            let _ = fs::remove_dir(&directory);
            error.to_string()
        })?;
        Ok(Self {
            file,
            path,
            size,
            written: 0,
            ready: false,
        })
    }

    fn append(&mut self, offset: u64, next: u64, encoded: &str) -> Result<(), String> {
        if offset != self.written
            || next <= offset
            || next > self.size
            || next - offset > MAX_CHUNK as u64
            || encoded.len() > MAX_CHUNK.div_ceil(3) * 4
        {
            return Err("Invalid share file range".into());
        }
        let bytes = STANDARD.decode(encoded).map_err(|e| e.to_string())?;
        if bytes.len() as u64 != next - offset {
            return Err("Incomplete share file chunk".into());
        }
        self.file.write_all(&bytes).map_err(|e| e.to_string())?;
        self.written = next;
        Ok(())
    }

    fn finish(mut self) -> Result<String, String> {
        let directory = self.path.parent().unwrap();
        let meta = self.path.symlink_metadata().map_err(|e| e.to_string())?;
        if self.written != self.size
            || !meta.is_file()
            || meta.len() != self.size
            || !is_directory(directory)
            || !is_directory(directory.parent().unwrap())
        {
            return Err("Incomplete share file".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let opened = self.file.metadata().map_err(|e| e.to_string())?;
            if meta.dev() != opened.dev() || meta.ino() != opened.ino() || meta.nlink() != 1 {
                return Err("Share file replaced".into());
            }
        }
        self.file.sync_all().map_err(|e| e.to_string())?;
        self.ready = true;
        Ok(directory
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned())
    }
}

impl Drop for PendingShare {
    fn drop(&mut self) {
        let directory = self.path.parent().unwrap();
        if !self.ready && is_directory(directory) && is_directory(directory.parent().unwrap()) {
            let _ = fs::remove_file(&self.path);
            let _ = fs::remove_dir(directory);
        }
    }
}

/// A staged file in the app's share directory. Only finish releases its name.
#[class]
pub(crate) struct ShareFile {
    pending: Option<PendingShare>,
}

#[class]
impl ShareFile {
    /// Creates a private share with a single file name and expected byte count.
    pub(crate) async fn start(file_name: String, size: u64) -> Result<Instance<Self>, String> {
        let data = data_dir().ok_or("Missing app data directory")?;
        let pending = blocking(move || PendingShare::create(&data, &file_name, size))
            .await
            .map_err(|e| e.to_string())??;
        Ok(Instance::new(Self {
            pending: Some(pending),
        }))
    }

    /// Appends exactly [offset, next) in order, up to 1 MiB of decoded data.
    pub(crate) async fn append(
        this: Instance<Self>,
        offset: u64,
        next: u64,
        base64: String,
    ) -> Result<(), String> {
        let mut file = this
            .with_mut(|s| s.pending.take())
            .ok_or("Share writer closed")?;
        let pending = blocking(move || {
            file.append(offset, next, &base64)?;
            Ok::<_, String>(file)
        })
        .await
        .map_err(|e| e.to_string())??;
        this.with_mut(|s| s.pending = Some(pending));
        Ok(())
    }

    /// Closes the complete file and returns its directory name under file-exports.
    pub(crate) async fn finish(this: Instance<Self>) -> Result<String, String> {
        let file = this
            .with_mut(|s| s.pending.take())
            .ok_or("Share writer closed")?;
        blocking(move || file.finish())
            .await
            .map_err(|e| e.to_string())?
    }

    /// Discards the staged download, including any already-written bytes.
    pub(crate) async fn abort(this: Instance<Self>) {
        if let Some(file) = this.with_mut(|s| s.pending.take()) {
            let _ = blocking(move || drop(file)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("obf-share-{:032x}", rand::random::<u128>()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn downloads_beyond_single_write_limit_isolate_repeated_names() {
        let data = app_dir();
        let root = data.join("file-exports");
        let size = (MAX_CHUNK * 9) as u64;
        let mut first = PendingShare::create(&data, "app.dmg", size).unwrap();
        let mut offset = 0;
        for i in 0..9 {
            let next = offset + MAX_CHUNK as u64;
            first
                .append(offset, next, &STANDARD.encode(vec![i; MAX_CHUNK]))
                .unwrap();
            offset = next;
        }
        let id = first.finish().unwrap();
        let empty = PendingShare::create(&data, "app.dmg", 0)
            .unwrap()
            .finish()
            .unwrap();
        assert_ne!(id, empty);
        let saved = fs::read(root.join(id).join("app.dmg")).unwrap();
        assert_eq!(saved.len() as u64, size);
        assert_eq!(saved.last(), Some(&8));
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn invalid_partial_and_abandoned_files_are_discarded() {
        let data = app_dir();
        for name in ["", ".", "..", "../secret", r"a\b", "C:name", "a\0b"] {
            assert!(PendingShare::create(&data, name, 4).is_err());
        }
        let mut file = PendingShare::create(&data, "file.zip", 4).unwrap();
        assert!(file.append(1, 3, "YWI=").is_err());
        assert!(file.append(0, 0, "").is_err());
        assert!(file.append(0, 1, "YWI=").is_err());
        assert!(file.append(0, 2, "!!!!").is_err());
        assert!(file.append(0, 5, "YWJjZGU=").is_err());
        file.append(0, 2, "YWI=").unwrap();
        assert!(file.finish().is_err());
        let mut aborted = PendingShare::create(&data, "file.zip", 1 << 30).unwrap();
        assert!(aborted
            .append(
                0,
                MAX_CHUNK as u64 + 1,
                &STANDARD.encode(vec![0; MAX_CHUNK + 1])
            )
            .is_err());
        drop(aborted);
        assert_eq!(fs::read_dir(data.join("file-exports")).unwrap().count(), 0);
        fs::remove_dir_all(data).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_neither_written_nor_shared() {
        use std::os::unix::fs::symlink;
        let data = app_dir();
        let root = data.join("file-exports");
        let other = data.join("other");
        fs::create_dir(&other).unwrap();
        symlink(&other, &root).unwrap();
        assert!(PendingShare::create(&data, "file", 0).is_err());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
        fs::remove_file(root).unwrap();
        let file = PendingShare::create(&data, "file", 0).unwrap();
        fs::remove_file(&file.path).unwrap();
        symlink(&other, &file.path).unwrap();
        assert!(file.finish().is_err());
        assert!(other.is_dir());
        fs::remove_dir_all(data).unwrap();
    }
}
