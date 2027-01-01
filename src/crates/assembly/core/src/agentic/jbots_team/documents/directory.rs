//! Match the native Team workspace's Linux x86-64 descriptor boundary. Pin the
//! parent before creating or replacing a file; never follow links out of it.
use super::{valid_stem, Document, TeamError, TeamResult, MAX_BYTES};
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::os::{
    fd::AsRawFd,
    unix::fs::{MetadataExt, OpenOptionsExt},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

fn storage(error: io::Error) -> TeamError {
    if error.kind() == io::ErrorKind::NotFound {
        TeamError::NotFound("team directory")
    } else {
        TeamError::Storage(error.to_string())
    }
}

pub(super) struct Directory {
    folder: File,
    path: PathBuf,
}

impl Directory {
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    pub(super) fn open(_: &Path, _: &Path, _: bool) -> TeamResult<Self> {
        Err(TeamError::Unavailable(
            "secure team documents require Linux x86_64",
        ))
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn open(root: &Path, child: &Path, create: bool) -> TeamResult<Self> {
        use std::{os::unix::fs::DirBuilderExt, path::Component};
        if !root.is_absolute() || child.is_absolute() {
            return Err(TeamError::Denied("team document root"));
        }
        let mut folder = File::open("/").map_err(storage)?;
        let pinned = |f: &File| PathBuf::from(format!("/proc/self/fd/{}", f.as_raw_fd()));
        for (base, init) in [(root, true), (child, false)] {
            for component in base.components() {
                if component == Component::RootDir && init {
                    continue;
                }
                let Component::Normal(name) = component else {
                    return Err(TeamError::Denied("team directory"));
                };
                let path = pinned(&folder).join(name);
                if create && !init {
                    match fs::DirBuilder::new().mode(0o700).create(&path) {
                        Ok(()) => (),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                        Err(e) => return Err(storage(e)),
                    }
                }
                folder = OpenOptions::new()
                    .read(true)
                    .custom_flags(0o200000 | 0o400000) // O_DIRECTORY | O_NOFOLLOW
                    .open(path)
                    .map_err(storage)?;
            }
        }
        Ok(Self {
            path: pinned(&folder),
            folder,
        })
    }

    pub(super) fn files(&self) -> TeamResult<Vec<String>> {
        let mut files = vec![];
        for item in fs::read_dir(&self.path).map_err(storage)? {
            let filename = item.map_err(storage)?.file_name();
            let Some(name) = filename.to_str() else {
                continue;
            };
            if name.strip_suffix(".md").is_some_and(valid_stem) {
                if files.len() >= 64 {
                    return Err(TeamError::Invalid("too many shared team documents"));
                }
                files.push(format!("shared/{name}"));
            }
        }
        files.sort();
        Ok(files)
    }

    fn target(&self, path: &str) -> TeamResult<PathBuf> {
        let name = path.rsplit('/').next().unwrap_or_default();
        if !name.strip_suffix(".md").is_some_and(valid_stem) {
            return Err(TeamError::Invalid("team document name"));
        }
        Ok(self.path.join(name))
    }

    pub(super) fn read(&self, path: &str) -> TeamResult<Option<Document>> {
        let mut opts = OpenOptions::new();
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        opts.custom_flags(0o400000 | 0o4000); // O_NOFOLLOW | O_NONBLOCK; never block on a FIFO.
        let file = match opts.read(true).open(self.target(path)?) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(storage(e)),
        };
        let metadata = file.metadata().map_err(storage)?;
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if metadata.nlink() != 1 {
            return Err(TeamError::Denied("team document link"));
        }
        if !metadata.is_file() || metadata.len() > MAX_BYTES as u64 {
            return Err(TeamError::Invalid("team document size or type"));
        }
        let mut content = String::new();
        file.take((MAX_BYTES + 1) as u64)
            .read_to_string(&mut content)
            .map_err(storage)?;
        Document::new(path, content).map(Some)
    }

    pub(super) fn seed(&self, path: &str, content: &str) -> TeamResult<Document> {
        match self.read(path)? {
            Some(doc) => Ok(doc),
            None => match self.save(path, content, None) {
                Err(TeamError::Conflict(_)) => self
                    .read(path)?
                    .ok_or(TeamError::Conflict("team initialization changed")),
                other => other,
            },
        }
    }

    pub(super) fn save(
        &self,
        path: &str,
        content: &str,
        expected: Option<&str>,
    ) -> TeamResult<Document> {
        let doc = Document::new(path, content.into())?;
        let target = self.target(path)?;
        let temp = self.path.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        // Serialize JBots edits without a project lock file. Editor changes since
        // the preview are checked against the digest just before replacement.
        fs2::FileExt::try_lock_exclusive(&self.folder)
            .map_err(|_| TeamError::Conflict("team documents busy"))?;
        let mut opts = OpenOptions::new();
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        opts.mode(0o600);
        let mut file = opts
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(storage)?;
        let result = (|| {
            file.write_all(content.as_bytes()).map_err(storage)?;
            file.sync_all().map_err(storage)?;
            if let Some(expected) = expected {
                if self.read(path)?.as_ref().map(|doc| doc.digest.as_str()) != Some(expected) {
                    return Err(TeamError::Conflict(
                        "team document changed; reload before editing",
                    ));
                }
                fs::rename(&temp, &target).map_err(storage)?;
            } else {
                // No-clobber even if an external editor creates the file now.
                fs::hard_link(&temp, &target).map_err(|e| {
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        TeamError::Conflict("team document already exists")
                    } else {
                        storage(e)
                    }
                })?;
                fs::remove_file(&temp).map_err(storage)?;
            }
            self.folder.sync_all().map_err(storage)?;
            Ok(doc)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
