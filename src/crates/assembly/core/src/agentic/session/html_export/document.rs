use super::super::transcript_render::{
    transcript_display_user_content, transcript_tool_result, transcript_value_string,
};
use super::{blocks, Block, Options, Scope, STANDARD};
use crate::agentic::image_analysis::attachments::{session_image_name, snapshot_filename};
use crate::service::session::{DialogTurnData, ToolItemData, ToolItemIdentityExt};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufWriter, Read, Seek, Write},
    path::PathBuf,
};
use zip::{write::SimpleFileOptions, ZipWriter};

pub(super) struct Document<'a> {
    pub out: BufWriter<File>,
    pub options: &'a Options,
    pub missing: usize,
    pub shown: HashSet<String>,
    directory: PathBuf,
    workspace_id: Option<&'a str>,
    archive: Option<ZipWriter<File>>,
    assets: HashSet<String>,
}

pub(super) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

// The composer echoes attachment tags into original_text. Never publish an
// absolute attachment path in the question or in the table of contents.
fn question(turn: &DialogTurnData) -> String {
    let mut body = transcript_display_user_content(turn);
    if let Some(files) = turn
        .user_message
        .metadata
        .as_ref()
        .and_then(|m| m["fileAttachments"].as_array())
    {
        for file in files {
            for key in ["relativePath", "path"] {
                if let Some(path) = file[key].as_str().filter(|s| !s.is_empty()) {
                    let encoded = if path.contains(char::is_whitespace) || path.contains('"') {
                        serde_json::to_string(path).unwrap_or_default()
                    } else {
                        path.to_owned()
                    };
                    for prefix in ["#file:", "#dir:"] {
                        body = body.replace(&format!("{prefix}{encoded}"), "");
                    }
                }
            }
        }
    }
    body
}

pub(super) fn render(
    directory: PathBuf,
    workspace_id: Option<&str>,
    title: &str,
    turns: &[DialogTurnData],
    options: &Options,
) -> io::Result<(File, usize)> {
    let mut doc = Document {
        out: BufWriter::new(tempfile::tempfile()?),
        directory,
        workspace_id,
        options,
        missing: 0,
        shown: HashSet::new(),
        assets: HashSet::new(),
        archive: if options.zip {
            Some(ZipWriter::new(tempfile::tempfile()?))
        } else {
            None
        },
    };
    let label = &options.labels;
    let title = esc(title);
    let selected = if options.scope == Scope::Final {
        let last = turns
            .iter()
            .rfind(|turn| !blocks(turn, options).is_empty())
            .ok_or_else(|| io::Error::other("No visible answer to export"))?;
        std::slice::from_ref(last)
    } else {
        turns
    };
    let src = if options.zip { "'self'" } else { "data:" };
    write!(
        doc.out,
        r#"<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src {src}; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{title}</title><style>{}</style></head><body>"#,
        include_str!("reader.css"),
    )?;
    if selected.len() > 1 {
        write_contents(&mut doc.out, selected, &label.contents)?;
    }
    write!(
        doc.out,
        r#"<main><header><div class="meta">OpenBitFun · <time>{}</time>"#,
        chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
    )?;
    if selected.len() > 1 {
        write!(doc.out, " · {} {}", esc(&label.turns), selected.len())?;
    }
    write!(doc.out, "</div><h1>{title}</h1></header>")?;
    for turn in selected {
        doc.turn(turn)?;
    }
    write!(doc.out, "</main></body></html>")?;
    let mut html = doc.out.into_inner()?;
    html.rewind()?;
    if let Some(mut zip) = doc.archive {
        zip.start_file("index.html", SimpleFileOptions::default().large_file(true))?;
        io::copy(&mut html, &mut zip)?;
        html = zip.finish()?;
        html.rewind()?;
    }
    Ok((html, doc.missing))
}

// One list for both layouts. On narrow screens following a turn link
// moves :target away from the drawer and closes it without a script.
fn write_contents(out: &mut impl Write, turns: &[DialogTurnData], label: &str) -> io::Result<()> {
    let label = esc(label);
    write!(
        out,
        r##"<aside class="toc">
<input type="checkbox" id="toc-visible" checked aria-controls="contents">
<label for="toc-visible" title="{label}"><span>{label}</span></label>
<a class="toc-open" id="toc-open" href="#contents">{label}</a>
<nav id="contents" aria-label="{label}" tabindex="-1">
<a class="toc-close" href="#toc-open">{label}</a>"##
    )?;
    for turn in turns {
        let snippet = question(turn).chars().take(72).collect::<String>();
        write!(
            out,
            r##"<a class="turn-link" href="#turn-{}"><span>{:02}</span><span>{}</span></a>"##,
            turn.turn_index,
            turn.turn_index + 1,
            esc(&snippet)
        )?;
    }
    write!(out, "</nav></aside>")
}

impl Document<'_> {
    fn turn(&mut self, turn: &DialogTurnData) -> io::Result<()> {
        self.shown.clear();
        let options = self.options;
        let labels = &options.labels;
        write!(self.out, r#"<article id="turn-{}">"#, turn.turn_index)?;
        if options.scope != Scope::Final {
            write!(
                self.out,
                r#"<section class="question"><div class="meta">{} · {:02}</div>"#,
                esc(&labels.user),
                turn.turn_index + 1
            )?;
            self.markdown(&question(turn), None)?;
            if let Some(metadata) = &turn.user_message.metadata {
                let images = metadata["images"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if options.images {
                    for image in images {
                        let data = ["data_url", "dataUrl"]
                            .into_iter()
                            .filter_map(|k| image[k].as_str())
                            .find(|s| s.starts_with("data:image/"));
                        let path = ["image_path", "imagePath"]
                            .into_iter()
                            .filter_map(|k| image[k].as_str())
                            .find(|s| !s.is_empty());
                        if let Some(bytes) = data
                            .and_then(|s| self.pixels(s, false))
                            .or_else(|| path.and_then(|s| self.pixels(s, true)))
                        {
                            self.write_image(bytes, "")?;
                        } else {
                            self.unavailable("")?;
                        }
                    }
                }
                if let Some(files) = metadata["fileAttachments"].as_array() {
                    for file in files {
                        let name = file["name"]
                            .as_str()
                            .unwrap_or("")
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or("");
                        // Whiteboard attachments include a frozen PNG when available.
                        if name.ends_with(".excalidraw")
                            && metadata["whiteboardContext"].is_object()
                            && (!options.images
                                || images.iter().any(|img| {
                                    img["id"]
                                        .as_str()
                                        .is_some_and(|id| id.starts_with("board-image-"))
                                }))
                        {
                            continue;
                        }
                        self.unavailable(name)?;
                    }
                }
            }
            write!(self.out, "</section>")?;
        }
        let mut first = true;
        let mut entries = blocks(turn, options).into_iter().peekable();
        while let Some(block) = entries.next() {
            match block {
                Block::Assistant(text) => {
                    if first && options.scope != Scope::Final {
                        write!(
                            self.out,
                            r#"<div class="meta">{}</div>"#,
                            esc(&labels.assistant)
                        )?;
                    }
                    first = false;
                    self.markdown(text, Some(turn))?;
                }
                Block::Thinking(text) => write!(
                    self.out,
                    "<details><summary>{}</summary><pre>{}</pre></details>",
                    esc(&labels.thinking),
                    esc(text)
                )?,
                Block::Tool(tool) if matches!(entries.peek(), Some(Block::Tool(_))) => {
                    write!(
                        self.out,
                        "<details><summary>{}</summary>",
                        esc(&labels.tools)
                    )?;
                    self.tool(tool)?;
                    while let Some(Block::Tool(next)) =
                        entries.next_if(|entry| matches!(entry, Block::Tool(_)))
                    {
                        self.tool(next)?;
                    }
                    write!(self.out, "</details>")?;
                }
                Block::Tool(tool) => self.tool(tool)?,
            }
        }
        if options.images {
            for uri in turn.published_figures.keys() {
                self.figure(turn, uri)?;
            }
        }
        write!(self.out, "</article>")
    }

    fn tool(&mut self, tool: &ToolItemData) -> io::Result<()> {
        let result = tool.tool_result.as_ref();
        let status = tool.status.as_deref().unwrap_or_else(|| match result {
            Some(r) if r.success => "completed",
            Some(_) => "failed",
            None => "—",
        });
        let details = self.options.details;
        let name = esc(tool.effective_name());
        let summary = format!(r#"<b>{name}</b> <small>{}</small>"#, esc(status));
        if details {
            write!(
                self.out,
                r#"<details class="tool"><summary>{summary}</summary>"#
            )?;
            if !tool.effective_input().is_null() {
                self.code("json", &transcript_value_string(tool.effective_input()))?;
            }
            if let Some(text) =
                transcript_tool_result(tool).or_else(|| result.and_then(|r| r.error.clone()))
            {
                let lang = if text.contains("\n@@ ") || text.starts_with("diff --git ") {
                    "diff"
                } else {
                    ""
                };
                self.code(lang, &text)?;
            }
            write!(self.out, "</details>")?;
        } else {
            write!(self.out, r#"<div class="tool">{summary}</div>"#)?;
        }
        if let Some(result) = result {
            if let Some(reference) = result.result["source_image_reference"].as_str() {
                self.image(reference, "")?;
            } else if let Some(images) = result
                .image_attachments
                .as_ref()
                .filter(|_| self.options.images)
            {
                for img in images {
                    match STANDARD.decode(&img.data_base64) {
                        Ok(bytes) => self.write_image(bytes, "")?,
                        Err(_) => self.unavailable("")?,
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn unavailable(&mut self, label: &str) -> io::Result<()> {
        self.missing += 1;
        write!(
            self.out,
            r#"<span class="notice">{} {}</span>"#,
            esc(&self.options.labels.missing),
            esc(label)
        )
    }

    // Resolve only content-addressed, frozen session images. A Markdown path,
    // URL, symlink or arbitrary file on the controller is never a read grant.
    fn pixels(&self, source: &str, recorded_upload: bool) -> Option<Vec<u8>> {
        if let Some(data) = source.strip_prefix("data:image/") {
            return STANDARD.decode(data.split_once(";base64,")?.1).ok();
        }
        let (mut path, name) = if let Some(name) = session_image_name(source) {
            (self.directory.clone(), name)
        } else if recorded_upload {
            // User uploads can be workspace-runtime snapshots, unlike tool
            // images. Never follow an arbitrary Markdown link to this store.
            let sessions = self.directory.parent()?;
            if sessions.file_name()? != "sessions" {
                return None;
            }
            let runtime = sessions.parent()?;
            let name = if let Ok(uri) = openbitfun_agent_tools::parse_openbitfun_runtime_uri(source)
            {
                if uri.workspace_scope != "current"
                    && Some(uri.workspace_scope.as_str()) != self.workspace_id
                {
                    return None;
                }
                uri.relative_path
                    .strip_prefix("attachments/images/")?
                    .to_owned()
            } else {
                std::path::Path::new(source)
                    .strip_prefix(runtime.join("attachments/images"))
                    .ok()?
                    .to_str()?
                    .to_owned()
            };
            if !snapshot_filename(&name) {
                return None;
            }
            (runtime.to_path_buf(), name)
        } else {
            return None;
        };
        for part in ["attachments", "images", &name] {
            path.push(part);
            if path.symlink_metadata().ok()?.is_symlink() {
                return None;
            }
        }
        if !path.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(&path).ok()?.read_to_end(&mut bytes).ok()?;
        (format!("{:x}", Sha256::digest(&bytes)) == name.split_once('.')?.0).then_some(bytes)
    }

    pub(super) fn image(&mut self, source: &str, alt: &str) -> io::Result<()> {
        if !self.options.images {
            return Ok(());
        }
        let Some(bytes) = self.pixels(source, false) else {
            return self.unavailable(alt);
        };
        self.write_image(bytes, alt)
    }

    fn write_image(&mut self, bytes: Vec<u8>, alt: &str) -> io::Result<()> {
        let (extension, mime) = match image::guess_format(&bytes) {
            Ok(image::ImageFormat::Png) => ("png", "image/png"),
            Ok(image::ImageFormat::Jpeg) => ("jpg", "image/jpeg"),
            Ok(image::ImageFormat::Gif) => ("gif", "image/gif"),
            Ok(image::ImageFormat::WebP) => ("webp", "image/webp"),
            Ok(image::ImageFormat::Bmp) => ("bmp", "image/bmp"),
            _ => return self.unavailable(alt),
        };
        if image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()?
            .into_dimensions()
            .is_err()
        {
            return self.unavailable(alt);
        }
        write!(self.out, r#"<img loading="lazy" alt="{}" src=""#, esc(alt))?;
        if let Some(zip) = self.archive.as_mut() {
            let path = format!("assets/{:x}.{extension}", Sha256::digest(&bytes));
            if self.assets.insert(path.clone()) {
                zip.start_file(
                    &path,
                    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
                )?;
                zip.write_all(&bytes)?;
            }
            write!(self.out, "{path}")?;
        } else {
            write!(self.out, "data:{mime};base64,")?;
            let mut encoder = base64::write::EncoderWriter::new(&mut self.out, &STANDARD);
            encoder.write_all(&bytes)?;
            encoder.finish()?;
        }
        write!(self.out, "\">")
    }
}
