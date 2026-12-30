//! Controller-local file and folder dialogs (`Backend.pickDirectory`,
//! `Backend.pickFileDialog`, `Backend.saveTextFile`, `Backend.saveBinaryFile`).
//!
//! NSH shows the dialogs itself: a sheet of the window on macOS, an owned shell
//! dialog on Windows and GTK's file dialog (the portal's, where there is one)
//! on Linux. The Rust API needs no `picker` or `fs` capability, so exported
//! bytes are written here and never through a grant to the shared UI.

use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(not(target_env = "ohos"))]
use std::sync::atomic::{AtomicU64, Ordering};

use base64::{engine::general_purpose::STANDARD, Engine};
use nsh_core::prelude::{file_dialog, FileDialog, FileFilter};

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PickDirectoryOptions {
    title: Option<String>,
    default_path: Option<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct FileDialogFilter {
    name: Option<String>,
    extensions: Vec<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct FileDialogOptions {
    mode: Option<String>,
    title: Option<String>,
    default_path: Option<String>,
    multiple: bool,
    directory: bool,
    filters: Vec<FileDialogFilter>,
}

impl FileDialogOptions {
    fn is_save(&self) -> bool {
        self.mode.as_deref() == Some("save")
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveTextFileOptions {
    title: String,
    file_name: String,
    text: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveBinaryFileOptions {
    title: String,
    file_name: String,
    base64: String,
}

pub(crate) async fn save_text_file(options_json: &str) -> Result<bool, String> {
    let request: SaveTextFileOptions = serde_json::from_str(options_json)
        .map_err(|error| format!("Invalid Save dialog options: {error}"))?;
    save_file(request.title, request.file_name, request.text.into_bytes()).await
}

pub(crate) async fn save_binary_file(options_json: &str) -> Result<bool, String> {
    let request: SaveBinaryFileOptions = serde_json::from_str(options_json)
        .map_err(|error| format!("Invalid Save dialog options: {error}"))?;
    const MAX_BYTES: usize = 64 * 1024 * 1024;
    if request.base64.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err("The file exceeds the 64 MiB export limit".into());
    }
    let bytes = STANDARD
        .decode(request.base64)
        .map_err(|error| format!("Invalid file data: {error}"))?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err("File data is empty or exceeds the 64 MiB export limit".into());
    }
    save_file(request.title, request.file_name, bytes).await
}

async fn save_destination(title: String, file_name: String) -> Result<Option<PathBuf>, String> {
    if file_name.trim().is_empty()
        || matches!(file_name.as_str(), "." | "..")
        || file_name.contains(['/', '\\', ':', '\0'])
    {
        return Err("Save dialog requires a file name".into());
    }
    let filters = match file_name.rsplit_once('.').map(|(_, ext)| ext) {
        Some(ext @ ("md" | "html" | "zip")) => vec![FileDialogFilter {
            name: Some(if ext == "md" {
                "Markdown".into()
            } else {
                ext.to_uppercase()
            }),
            extensions: vec![ext.into()],
        }],
        _ => Vec::new(),
    };
    let options = FileDialogOptions {
        mode: Some("save".into()),
        title: Some(title),
        default_path: Some(file_name),
        filters,
        ..FileDialogOptions::default()
    };
    #[cfg(target_env = "ohos")]
    let selected: Option<PathBuf> = serde_json::from_str(&show(options).await?)
        .map_err(|error| format!("Invalid picker response: {error}"))?;
    #[cfg(not(target_env = "ohos"))]
    let selected = dialog(&options).save_file().await?;
    Ok(selected)
}

async fn save_file(title: String, file_name: String, bytes: Vec<u8>) -> Result<bool, String> {
    let Some(path) = save_destination(title, file_name).await? else {
        return Ok(false);
    };
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("openbitfun-save-file".into())
        .spawn(move || {
            let _ = sender.send(write_selected_document(&path, &bytes));
        })
        .map_err(|error| format!("Failed to start document writer: {error}"))?;
    receiver
        .await
        .map_err(|_| "Document writer closed without an answer".to_string())?
        .map(|()| true)
        .map_err(|error| format!("Failed to save the document: {error}"))
}

fn write_selected_document(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(not(target_env = "ohos"))]
    static NEXT_EXPORT: AtomicU64 = AtomicU64::new(0);
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid selected path",
        ));
    }
    #[cfg(target_env = "ohos")]
    {
        // The system picker grants access only to the selected document.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()
    }
    #[cfg(not(target_env = "ohos"))]
    {
        // Write beside the chosen file and replace it only after the new bytes are complete.
        let temporary = path.with_file_name(format!(
            ".openbitfun-export-{}-{}.tmp",
            std::process::id(),
            NEXT_EXPORT.fetch_add(1, Ordering::Relaxed),
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let result = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = result.and_then(|()| std::fs::rename(&temporary, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }
}

/// Resolves with the JSON of the chosen absolute path, or `null` when cancelled.
pub(crate) async fn pick_directory(options_json: &str) -> Result<String, String> {
    let options: PickDirectoryOptions = parse_options(options_json, "folder picker")?;
    show(FileDialogOptions {
        title: options.title,
        default_path: options.default_path,
        directory: true,
        ..FileDialogOptions::default()
    })
    .await
}

/// Resolves with JSON (`string | string[] | null`).
pub(crate) async fn pick_file_dialog(options_json: &str) -> Result<String, String> {
    show(parse_options(options_json, "file dialog")?).await
}

fn parse_options<T: Default + serde::de::DeserializeOwned>(
    json: &str,
    kind: &str,
) -> Result<T, String> {
    if json.trim().is_empty() {
        return Ok(T::default());
    }
    serde_json::from_str(json).map_err(|error| format!("invalid {kind} options: {error}"))
}

#[cfg(target_env = "ohos")]
async fn show(options: FileDialogOptions) -> Result<String, String> {
    let args = serde_json::json!({
        "op": "picker",
        "directory": options.directory,
        "multiple": options.multiple,
        "save": options.is_save(),
        "defaultPath": options.default_path,
        "extensions": normalized_extensions(&options.filters),
    });
    crate::ohos::call(args.to_string()).await
}

#[cfg(target_env = "ohos")]
fn normalized_extensions(filters: &[FileDialogFilter]) -> Vec<String> {
    let mut extensions = Vec::new();
    for filter in filters {
        for raw in &filter.extensions {
            let cleaned = raw.trim().trim_start_matches("*.").trim_start_matches('.');
            if !cleaned.is_empty() && cleaned != "*" && !extensions.iter().any(|e| e == cleaned) {
                extensions.push(cleaned.to_string());
            }
        }
    }
    extensions
}

#[cfg(not(target_env = "ohos"))]
async fn show(options: FileDialogOptions) -> Result<String, String> {
    let dialog = dialog(&options);
    if options.is_save() {
        return path_json(dialog.save_file().await?);
    }
    if options.multiple {
        let paths = if options.directory {
            dialog.open_folders().await?
        } else {
            dialog.open_files().await?
        };
        return paths_json(paths);
    }
    path_json(if options.directory {
        dialog.open_folder().await?
    } else {
        dialog.open_file().await?
    })
}

fn path_json(path: Option<PathBuf>) -> Result<String, String> {
    let path = path.map(|path| path.to_string_lossy().into_owned());
    serde_json::to_string(&path).map_err(|error| error.to_string())
}

/// A cancelled dialog answers without paths; the contract calls that `null`.
fn paths_json(paths: Vec<PathBuf>) -> Result<String, String> {
    let paths: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    serde_json::to_string(&(!paths.is_empty()).then_some(paths)).map_err(|error| error.to_string())
}

fn dialog(options: &FileDialogOptions) -> FileDialog {
    let mut dialog = file_dialog();
    dialog.title = options.title.clone().filter(|title| !title.is_empty());
    let (directory, name) = split_default_path(options.default_path.as_deref().unwrap_or_default());
    dialog.directory = directory;
    if options.is_save() {
        dialog.file_name = name;
    }
    if options.directory {
        return dialog;
    }
    dialog.filters(file_filters(&options.filters, options.is_save()))
}

/// Maps the UI's filters to NSH's. `*` offers every file, which NSH's filters
/// cannot say: they match extensions literally. Only the Windows open dialog
/// takes the pattern as it is (`*.*`); elsewhere the dialog offers any file.
fn file_filters(filters: &[FileDialogFilter], save: bool) -> Vec<FileFilter> {
    let any = |extension: &String| matches!(extension.trim(), "*" | "*.*" | ".*");
    let offers_any = filters.iter().any(|f| f.extensions.iter().any(any));
    let keeps_any = cfg!(windows) && !save;
    if offers_any && !keeps_any {
        return Vec::new();
    }
    filters
        .iter()
        .map(|filter| {
            let name = filter.name.as_deref().filter(|name| !name.is_empty());
            let mut mapped = FileFilter::new(name.unwrap_or("Files"), &filter.extensions);
            if filter.extensions.iter().any(any) {
                mapped.extensions = vec!["*".into()];
            }
            mapped
        })
        .collect()
}

/// The folder a dialog starts in and the file name it suggests.
fn split_default_path(path: &str) -> (Option<PathBuf>, Option<String>) {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    let path = Path::new(trimmed);
    let usable = |folder: &Path| folder.is_absolute() && folder.is_dir();
    if usable(path) {
        return (Some(path.to_path_buf()), None);
    }
    let directory = path
        .parent()
        .filter(|parent| usable(parent))
        .map(Path::to_path_buf);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    (directory, name)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use nsh_core::file_dialog::{FileRequest, OpenDialogKind};
    use nsh_core::{ApproxTextEngine, Command, EventKind, EventPayload, MountBatch, MountItem};
    use nsh_engine::{Bundle, EngineConfig, MountSink};

    use super::*;

    enum Seen {
        Dialog(u32, Box<FileRequest>),
        Error(String),
    }

    struct Sink(mpsc::Sender<Seen>);

    impl MountSink for Sink {
        fn submit(&self, batch: MountBatch) {
            for item in batch.items {
                if let MountItem::Command {
                    command: Command::FileRequest { id, request },
                    ..
                } = item
                {
                    let _ = self.0.send(Seen::Dialog(id, request));
                }
            }
        }

        fn report_error(&self, message: &str) {
            let _ = self.0.send(Seen::Error(message.to_owned()));
        }
    }

    /// Runs `call` (a `Backend` call) in the desktop's JS engine, answers the
    /// dialog it shows with `paths`, and returns the request and the outcome.
    fn answer_dialog(call: &str, paths: Vec<PathBuf>) -> (FileRequest, String) {
        let bundle = Bundle::source(format!(
            r#"import {{ host }} from "nsh";
               import {{ Backend }} from "openbitfun/native";
               {call}.then(value => host.post("done", String(value)),
                           error => host.post("done", "rejected: " + error.message));"#
        ))
        .with_capabilities_json(Some(r#"{"host":["done"]}"#))
        .unwrap();
        let mut config = EngineConfig::new(bundle);
        config.ui_sets = vec![nsh_base::registry(), crate::registry()];
        config.environment.file_requests = true;
        let (done, outcome) = mpsc::channel();
        config.host.handle("done", move |call| {
            let _ = done.send(call.data().as_str().unwrap().to_owned());
        });
        let (seen, requests) = mpsc::channel();
        let engine = nsh_engine::Engine::start(config, || ApproxTextEngine, Sink(seen)).unwrap();
        let (id, request) = match requests.recv_timeout(Duration::from_secs(10)).unwrap() {
            Seen::Dialog(id, request) => (id, *request),
            Seen::Error(error) => panic!("the engine reported: {error}"),
        };
        engine.control().dispatch_event(
            nsh_core::ROOT_ID,
            EventKind::FileRequest,
            EventPayload::file_answer(id, paths),
        );
        let outcome = outcome.recv_timeout(Duration::from_secs(10)).unwrap();
        (request, outcome)
    }

    fn filter(name: &str, extensions: &[&str]) -> FileDialogFilter {
        FileDialogFilter {
            name: Some(name.into()),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
        }
    }

    #[test]
    fn the_directory_picker_shows_a_folder_dialog_and_resolves_its_path() {
        let start = tempfile::tempdir().unwrap();
        let options = serde_json::json!({ "title": "Open Workspace", "defaultPath": start.path() });
        let call = format!(
            "Backend.pickDirectory({})",
            serde_json::json!(options.to_string())
        );
        let (request, outcome) = answer_dialog(&call, vec!["/work/my project".into()]);
        let FileRequest::OpenDialog(dialog) = request else {
            panic!("expected an open dialog")
        };
        assert_eq!(dialog.kind, OpenDialogKind::Folders);
        assert!(!dialog.multiple);
        assert_eq!(dialog.title.as_deref(), Some("Open Workspace"));
        assert_eq!(dialog.directory.as_deref(), Some(start.path()));
        assert_eq!(outcome, r#""/work/my project""#);
    }

    #[test]
    fn a_cancelled_dialog_resolves_null() {
        assert_eq!(
            answer_dialog(r#"Backend.pickDirectory("")"#, Vec::new()).1,
            "null"
        );
        let (request, outcome) = answer_dialog(
            r#"Backend.pickFileDialog('{"mode":"open","multiple":true}')"#,
            Vec::new(),
        );
        assert_eq!(outcome, "null");
        let FileRequest::OpenDialog(dialog) = request else {
            panic!("expected an open dialog")
        };
        assert!(dialog.multiple && dialog.filters.is_empty());
        assert_eq!(dialog.kind, OpenDialogKind::Files);
    }

    #[test]
    fn a_multiple_selection_resolves_every_path() {
        let (request, outcome) = answer_dialog(
            r#"Backend.pickFileDialog('{"multiple":true,"filters":[{"name":"Images","extensions":["*.PNG",".jpg"]}]}')"#,
            vec!["/a.png".into(), "/b.jpg".into()],
        );
        assert_eq!(outcome, r#"["/a.png","/b.jpg"]"#);
        let FileRequest::OpenDialog(dialog) = request else {
            panic!("expected an open dialog")
        };
        assert_eq!(dialog.filters, [FileFilter::new("Images", ["png", "jpg"])]);
    }

    #[test]
    fn an_export_is_written_to_the_chosen_file_and_a_cancelled_one_is_not() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("报告.md");
        std::fs::write(&target, "old").unwrap();
        let options = serde_json::json!({
            "title": "Export", "fileName": "Report.md", "text": "# 你好\n",
        });
        let call = format!(
            "Backend.saveTextFile({})",
            serde_json::json!(options.to_string())
        );
        let (request, outcome) = answer_dialog(&call, vec![target.clone()]);
        let FileRequest::SaveDialog(dialog) = request else {
            panic!("expected a save dialog")
        };
        assert_eq!(dialog.file_name.as_deref(), Some("Report.md"));
        assert_eq!(dialog.filters, [FileFilter::new("Markdown", ["md"])]);
        assert_eq!(outcome, "true");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "# 你好\n");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);

        let call =
            r#"Backend.saveBinaryFile('{"title":"Export","fileName":"a.png","base64":"AAEC"}')"#;
        let (request, outcome) = answer_dialog(call, Vec::new());
        assert!(matches!(request, FileRequest::SaveDialog(d) if d.filters.is_empty()));
        assert_eq!(outcome, "false");
        let image = folder.path().join("a.png");
        assert_eq!(answer_dialog(call, vec![image.clone()]).1, "true");
        assert_eq!(std::fs::read(&image).unwrap(), [0, 1, 2]);
    }

    #[test]
    fn default_paths_split_into_an_existing_folder_and_a_name() {
        let folder = tempfile::tempdir().unwrap();
        let base = folder.path();
        let split = |path: &Path| split_default_path(path.to_str().unwrap());
        assert_eq!(split(base), (Some(base.into()), None));
        assert_eq!(
            split(&base.join("deck.pptx")),
            (Some(base.into()), Some("deck.pptx".into()))
        );
        assert_eq!(
            split(&base.join("gone/deck.pptx")),
            (None, Some("deck.pptx".into()))
        );
        assert_eq!(
            split_default_path("deck.pptx"),
            (None, Some("deck.pptx".into()))
        );
        assert_eq!(split_default_path("  "), (None, None));
    }

    #[test]
    fn filters_accept_dots_and_any_file() {
        let typed = [filter("PowerPoint", &[".PPTX", "*.pdf", "pptx"])];
        assert_eq!(
            file_filters(&typed, true),
            [FileFilter::new("PowerPoint", ["pptx", "pdf"])]
        );
        let any = [filter("Images", &["png"]), filter("All files", &["*"])];
        assert!(file_filters(&any, true).is_empty());
        let open = file_filters(&any, false);
        if cfg!(windows) {
            assert_eq!(open.len(), 2);
            assert_eq!(open[1].extensions, ["*"]);
        } else {
            assert!(open.is_empty());
        }
    }

    #[test]
    fn invalid_exports_are_refused_before_a_dialog_shows() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for name in ["", " ", ".", "..", "a/b.md", "a\\b.md", "C:x"] {
            let options = serde_json::json!({ "title": "", "fileName": name, "text": "" });
            let refused = runtime.block_on(save_text_file(&options.to_string()));
            assert_eq!(refused, Err("Save dialog requires a file name".into()));
        }
        let empty = r#"{"title":"","fileName":"a.png","base64":""}"#;
        assert!(runtime.block_on(save_binary_file(empty)).is_err());
        assert!(runtime.block_on(pick_directory("{")).is_err());
    }
}

#[cfg(not(target_env = "ohos"))]
#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum StreamAction {
    Start {
        title: String,
        file_name: String,
        size: u64,
    },
    Write {
        id: String,
        offset: u64,
        base64: String,
    },
    Finish {
        id: String,
    },
    Abort {
        id: String,
    },
}

#[cfg(not(target_env = "ohos"))]
struct PendingSave {
    file: tempfile::NamedTempFile,
    destination: PathBuf,
    size: u64,
    written: u64,
}

#[cfg(not(target_env = "ohos"))]
impl PendingSave {
    fn new(destination: PathBuf, size: u64) -> Result<Self, String> {
        if !destination.is_absolute() || size == 0 {
            return Err("Invalid save request".into());
        }
        let parent = destination.parent().ok_or("Missing destination parent")?;
        let file = tempfile::Builder::new()
            .prefix(".openbitfun-")
            .rand_bytes(24)
            .tempfile_in(parent)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            file,
            destination,
            size,
            written: 0,
        })
    }

    fn append(&mut self, offset: u64, data: &str) -> Result<(), String> {
        if offset != self.written || data.is_empty() || data.len() > 2 * 1024 * 1024 {
            return Err("Invalid save chunk".into());
        }
        let bytes = STANDARD.decode(data).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > self.size - offset {
            return Err("Save exceeds expected length".into());
        }
        self.file.write_all(&bytes).map_err(|e| e.to_string())?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    fn finish(self) -> Result<(), String> {
        if self.written != self.size {
            return Err("Incomplete save".into());
        }
        self.file.as_file().sync_all().map_err(|e| e.to_string())?;
        self.file
            .persist(self.destination)
            .map_err(|e| e.error.to_string())?;
        Ok(())
    }
}

/// One writer per active dialog. Dropping a window or losing a peer leaves
/// the original destination untouched, even if the abort message never comes.
#[cfg(not(target_env = "ohos"))]
pub(crate) async fn save_file_stream(options_json: &str) -> Result<String, String> {
    use std::sync::{mpsc, LazyLock, Mutex};
    use tokio::sync::oneshot;
    type Request = (StreamAction, oneshot::Sender<Result<(), String>>);
    static SAVES: LazyLock<Mutex<std::collections::HashMap<String, mpsc::Sender<Request>>>> =
        LazyLock::new(Default::default);
    let action: StreamAction = serde_json::from_str(options_json).map_err(|e| e.to_string())?;
    let id = match &action {
        StreamAction::Start {
            title,
            file_name,
            size,
        } => {
            let Some(path) = save_destination(title.clone(), file_name.clone()).await? else {
                return Ok(String::new());
            };
            let mut save = PendingSave::new(path, *size)?;
            let id = save
                .file
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let key = id.clone();
            let (tx, rx) = mpsc::channel::<Request>();
            std::thread::Builder::new()
                .name("openbitfun-stream-save".into())
                .spawn(move || {
                    while let Ok((op, reply)) = rx.recv_timeout(std::time::Duration::from_secs(180))
                    {
                        match op {
                            StreamAction::Write { offset, base64, .. } => {
                                let result = save.append(offset, &base64);
                                let failed = result.is_err();
                                if reply.send(result).is_err() || failed {
                                    break;
                                }
                            }
                            StreamAction::Finish { .. } => {
                                let _ = reply.send(save.finish());
                                break;
                            }
                            _ => {
                                let _ = reply.send(Ok(()));
                                break;
                            }
                        }
                    }
                    SAVES.lock().unwrap().remove(&key);
                })
                .map_err(|e| e.to_string())?;
            SAVES.lock().unwrap().insert(id.clone(), tx);
            return Ok(id);
        }
        StreamAction::Write { id, .. }
        | StreamAction::Finish { id }
        | StreamAction::Abort { id } => id,
    };
    let tx = SAVES
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .ok_or("Save expired")?;
    let (sender, receiver) = oneshot::channel();
    tx.send((action, sender))
        .map_err(|_| "Save writer closed")?;
    receiver.await.map_err(|_| "Save writer closed")??;
    Ok(String::new())
}

#[cfg(all(test, not(target_env = "ohos")))]
#[test]
fn stream_save_verifies_offsets_and_preserves_previous_file_until_complete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.zip");
    std::fs::write(&path, b"old").unwrap();
    let mut save = PendingSave::new(path.clone(), 4).unwrap();
    assert!(save.append(1, "YWI=").is_err());
    save.append(0, "YWI=").unwrap();
    assert!(save.finish().is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    let mut save = PendingSave::new(path.clone(), 4).unwrap();
    save.append(0, "YWI=").unwrap();
    save.append(2, "Y2Q=").unwrap();
    save.finish().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"abcd");
}
