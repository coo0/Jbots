//! Offline transcript exports. Only an opaque, session-bound handle crosses the
//! wire for large files. The destination is selected exclusively by the reader.
mod document;
mod figures;
mod markup;

use super::transcript_render::{effective_attempt_index, is_effective_attempt};
use crate::service::session::{DialogTurnData, ToolItemData};
use crate::util::errors::{OpenBitFunError, OpenBitFunResult};
use base64::{engine::general_purpose::STANDARD, Engine};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::PathBuf,
    sync::LazyLock,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ExportOperation {
    Start { options: Options },
    Read { id: Uuid, offset: u64 },
    Release { id: Uuid },
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExportResponse {
    Inline {
        html: String,
        missing: usize,
    },
    File {
        id: Uuid,
        size: u64,
        missing: usize,
    },
    Chunk {
        offset: u64,
        next: u64,
        base64: String,
    },
    Released,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Scope {
    #[default]
    Full,
    Answers,
    Final,
}

#[derive(Debug, Deserialize)]
pub struct Options {
    scope: Scope,
    images: bool,
    tools: bool,
    #[serde(default)]
    details: bool,
    #[serde(default)]
    thinking: bool,
    zip: bool,
    labels: Labels,
}

/// Localized by the requesting surface. Treated as plain text, including
/// when the controller and the owner have different locales.
#[derive(Debug, Default, Deserialize)]
struct Labels {
    user: String,
    assistant: String,
    thinking: String,
    missing: String,
    static_only: String,
    contents: String,
    turns: String,
    tools: String,
}

enum Block<'a> {
    Thinking(&'a str),
    Assistant(&'a str),
    Tool(&'a ToolItemData),
}

fn blocks<'a>(turn: &'a DialogTurnData, options: &Options) -> Vec<Block<'a>> {
    let mut output = Vec::new();
    for round in &turn.model_rounds {
        let attempt = effective_attempt_index(round);
        let visible = |index, child| is_effective_attempt(index, attempt) && child != Some(true);
        let mut entries = Vec::new();
        if options.scope == Scope::Full && options.thinking {
            for item in &round.thinking_items {
                if visible(item.attempt_index, item.is_subagent_item)
                    && !item.content.trim().is_empty()
                {
                    entries.push((item.order_index, Block::Thinking(&item.content)));
                }
            }
        }
        for item in &round.text_items {
            if visible(item.attempt_index, item.is_subagent_item) && !item.content.trim().is_empty()
            {
                entries.push((item.order_index, Block::Assistant(&item.content)));
            }
        }
        if options.scope == Scope::Full && options.tools {
            for item in &round.tool_items {
                if visible(item.attempt_index, item.is_subagent_item) {
                    entries.push((item.order_index, Block::Tool(item)));
                }
            }
        }
        entries.sort_by_key(|(index, _)| index.unwrap_or(usize::MAX));
        if options.scope != Scope::Full && !entries.is_empty() {
            output.clear();
        }
        output.extend(entries.into_iter().map(|(_, block)| block));
    }
    output
}

const CHUNK: u64 = 512 * 1024;
const IDLE: Duration = Duration::from_secs(15 * 60);
struct ExportFile {
    file: File,
    size: u64,
    touched: Instant,
}
static FILES: LazyLock<DashMap<(PathBuf, Uuid), ExportFile>> = LazyLock::new(DashMap::new);

fn io_error(e: impl ToString) -> OpenBitFunError {
    OpenBitFunError::io(e.to_string())
}

pub(crate) async fn start(
    directory: PathBuf,
    workspace_id: Option<String>,
    title: String,
    turns: Vec<DialogTurnData>,
    options: Options,
) -> OpenBitFunResult<ExportResponse> {
    let zip = options.zip;
    let root = directory.clone();
    let (mut file, missing) = tokio::task::spawn_blocking(move || {
        document::render(root, workspace_id.as_deref(), &title, &turns, &options)
    })
    .await
    .map_err(io_error)?
    .map_err(io_error)?;
    let size = file.metadata().map_err(io_error)?.len();
    if !zip && size <= CHUNK {
        let mut html = String::new();
        file.read_to_string(&mut html).map_err(io_error)?;
        return Ok(ExportResponse::Inline { html, missing });
    }
    let id = Uuid::new_v4();
    let key = (directory, id);
    FILES.insert(
        key.clone(),
        ExportFile {
            file,
            size,
            touched: Instant::now(),
        },
    );
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(IDLE).await;
            FILES.remove_if(&key, |_, v| v.touched.elapsed() >= IDLE);
            if !FILES.contains_key(&key) {
                break;
            }
        }
    });
    Ok(ExportResponse::File { id, size, missing })
}

pub(crate) async fn transfer(
    directory: PathBuf,
    op: ExportOperation,
) -> OpenBitFunResult<ExportResponse> {
    tokio::task::spawn_blocking(move || match op {
        ExportOperation::Release { id } => {
            FILES.remove(&(directory, id));
            Ok(ExportResponse::Released)
        }
        ExportOperation::Read { id, offset } => {
            let mut entry = FILES
                .get_mut(&(directory, id))
                .ok_or_else(|| OpenBitFunError::NotFound("Export expired or unavailable".into()))?;
            if offset >= entry.size {
                return Err(OpenBitFunError::validation("Invalid export offset"));
            }
            let mut bytes = vec![0; (entry.size - offset).min(CHUNK) as usize];
            entry.file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
            entry.file.read_exact(&mut bytes).map_err(io_error)?;
            entry.touched = Instant::now();
            Ok(ExportResponse::Chunk {
                offset,
                next: offset + bytes.len() as u64,
                base64: STANDARD.encode(bytes),
            })
        }
        ExportOperation::Start { .. } => Err(io_error(io::ErrorKind::InvalidInput)),
    })
    .await
    .map_err(io_error)?
}

#[cfg(test)]
mod tests;
