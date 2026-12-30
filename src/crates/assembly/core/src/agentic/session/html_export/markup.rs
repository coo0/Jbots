//! Build markup only from known Markdown events. Never pass through raw HTML,
//! model-supplied attributes, CSS, SVG or executable URL schemes.
use super::document::{esc, Document};
use crate::service::session::DialogTurnData;
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::{
    io::{self, Write},
    sync::LazyLock,
};
use syntect::{
    html::{ClassStyle, ClassedHTMLGenerator},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};

static SYNTAX: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

fn math(source: &str, display: MathDisplay) -> Option<String> {
    let converter = LatexToMathML::new(MathCoreConfig::default()).ok()?;
    let rendered = converter.convert_with_local_counter(source, display).ok()?;
    let xml = roxmltree::Document::parse(&rendered).ok()?;
    // Restrict even generated MathML to presentation elements and attributes.
    for node in xml.descendants().filter(|n| n.is_element()) {
        if !matches!(
            node.tag_name().name(),
            "math"
                | "mrow"
                | "mi"
                | "mn"
                | "mo"
                | "ms"
                | "mtext"
                | "mspace"
                | "msqrt"
                | "mroot"
                | "mfrac"
                | "msub"
                | "msup"
                | "msubsup"
                | "mover"
                | "munder"
                | "munderover"
                | "mmultiscripts"
                | "mprescripts"
                | "mtable"
                | "mtr"
                | "mtd"
                | "mstyle"
                | "mpadded"
                | "mphantom"
                | "menclose"
                | "none"
        ) || node.attributes().any(|a| {
            !matches!(
                a.name(),
                "display"
                    | "stretchy"
                    | "mathvariant"
                    | "accent"
                    | "accentunder"
                    | "displaystyle"
                    | "scriptlevel"
                    | "width"
                    | "height"
                    | "depth"
                    | "lspace"
                    | "rspace"
                    | "linethickness"
                    | "columnalign"
                    | "rowalign"
                    | "columnspacing"
                    | "rowspacing"
                    | "movablelimits"
                    | "largeop"
                    | "minsize"
                    | "maxsize"
                    | "symmetric"
                    | "form"
                    | "fence"
                    | "separator"
            )
        }) {
            return None;
        }
    }
    Some(rendered)
}

fn highlight(lang: &str, source: &str) -> Option<String> {
    // Very long dumps still remain complete, without regex-highlighting them.
    if lang.is_empty() || source.len() > 128 * 1024 || source.lines().any(|line| line.len() > 4096)
    {
        return None;
    }
    let syntax = SYNTAX.find_syntax_by_token(lang)?;
    let mut generator =
        ClassedHTMLGenerator::new_with_class_style(syntax, &SYNTAX, ClassStyle::Spaced);
    for line in LinesWithEndings::from(source) {
        generator
            .parse_html_for_line_which_includes_newline(line)
            .ok()?;
    }
    Some(generator.finalize())
}

impl Document<'_> {
    pub(super) fn code(&mut self, lang: &str, source: &str) -> io::Result<()> {
        let lang = lang.split_whitespace().next().unwrap_or("");
        if !lang.is_empty() {
            write!(self.out, "<small>{}</small>", esc(lang))?;
        }
        write!(self.out, "<pre><code>")?;
        if matches!(lang, "diff" | "patch") {
            for line in source.split_inclusive('\n') {
                let class = match line.as_bytes().first() {
                    Some(b'+') => "added",
                    Some(b'-') => "removed",
                    _ => "",
                };
                write!(self.out, r#"<span class="{class}">{}</span>"#, esc(line))?;
            }
        } else if let Some(code) = highlight(lang, source) {
            write!(self.out, "{code}")?;
        } else {
            for line in source.split_inclusive('\n') {
                write!(self.out, "{}", esc(line))?;
            }
        }
        write!(self.out, "</code></pre>")
    }

    pub(super) fn markdown(
        &mut self,
        source: &str,
        turn: Option<&DialogTurnData>,
    ) -> io::Result<()> {
        let mut events = Parser::new_ext(
            source,
            Options::ENABLE_TABLES
                | Options::ENABLE_STRIKETHROUGH
                | Options::ENABLE_MATH
                | Options::ENABLE_TASKLISTS,
        );
        let mut header = false;
        while let Some(event) = events.next() {
            let tag = match event {
                Event::Start(Tag::CodeBlock(kind)) => {
                    let mut code = String::new();
                    for e in events.by_ref() {
                        match e {
                            Event::End(TagEnd::CodeBlock) => break,
                            Event::Text(s) => code.push_str(&s),
                            _ => {}
                        }
                    }
                    let language = match &kind {
                        CodeBlockKind::Fenced(s) => s.as_ref(),
                        _ => "",
                    };
                    self.code(language, &code)?;
                    continue;
                }
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let mut alt = String::new();
                    let mut depth = 1;
                    for e in events.by_ref() {
                        match e {
                            Event::Start(Tag::Image { .. }) => depth += 1,
                            Event::End(TagEnd::Image) => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            Event::Text(s) | Event::Code(s) => alt.push_str(&s),
                            _ => {}
                        }
                    }
                    self.image(&dest_url, &alt)?;
                    continue;
                }
                Event::Start(Tag::Link { dest_url, .. }) => {
                    if let Ok(url) = url::Url::parse(&dest_url) {
                        if matches!(url.scheme(), "http" | "https")
                            && url.username().is_empty()
                            && url.password().is_none()
                        {
                            write!(
                                self.out,
                                r#"<a href="{}" target="_blank" rel="noopener noreferrer">"#,
                                esc(url.as_str())
                            )?;
                            continue;
                        }
                    }
                    "<a>"
                }
                Event::End(TagEnd::Link) => "</a>",
                Event::Text(s) => {
                    if let Some(turn) = turn {
                        if let Some(raw) = s
                            .trim()
                            .strip_prefix("visualize")
                            .and_then(|t| t.strip_suffix(''))
                        {
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) {
                                if let Some(uri) = value["path"].as_str() {
                                    if self.options.images {
                                        self.figure(turn, uri)?;
                                    }
                                    continue;
                                }
                            }
                        }
                    }
                    write!(self.out, "{}", esc(&s))?;
                    continue;
                }
                Event::Html(s) | Event::InlineHtml(s) => {
                    write!(self.out, "{}", esc(&s))?;
                    continue;
                }
                Event::Code(s) => {
                    write!(self.out, "<code>{}</code>", esc(&s))?;
                    continue;
                }
                Event::InlineMath(ref s) | Event::DisplayMath(ref s) => {
                    let display = if matches!(event, Event::DisplayMath(_)) {
                        MathDisplay::Block
                    } else {
                        MathDisplay::Inline
                    };
                    if let Some(rendered) = math(s, display) {
                        write!(self.out, "{rendered}")?;
                    } else {
                        write!(self.out, "<code>{}</code>", esc(s))?;
                        self.missing += 1;
                    }
                    continue;
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    write!(self.out, "<{level}>")?;
                    continue;
                }
                Event::End(TagEnd::Heading(level)) => {
                    write!(self.out, "</{level}>")?;
                    continue;
                }
                Event::Start(Tag::Paragraph) => "<p>",
                Event::End(TagEnd::Paragraph) => "</p>",
                Event::Start(Tag::BlockQuote(_)) => "<blockquote>",
                Event::End(TagEnd::BlockQuote) => "</blockquote>",
                Event::Start(Tag::Strong) => "<strong>",
                Event::End(TagEnd::Strong) => "</strong>",
                Event::Start(Tag::Emphasis) => "<em>",
                Event::End(TagEnd::Emphasis) => "</em>",
                Event::Start(Tag::Strikethrough) => "<del>",
                Event::End(TagEnd::Strikethrough) => "</del>",
                Event::Start(Tag::List(Some(start))) => {
                    write!(self.out, "<ol start=\"{start}\">")?;
                    continue;
                }
                Event::Start(Tag::List(None)) => "<ul>",
                Event::End(TagEnd::List(true)) => "</ol>",
                Event::End(TagEnd::List(false)) => "</ul>",
                Event::Start(Tag::Item) => "<li>",
                Event::End(TagEnd::Item) => "</li>",
                Event::Start(Tag::Table(_)) => "<table>",
                Event::End(TagEnd::Table) => "</tbody></table>",
                Event::Start(Tag::TableHead) => {
                    header = true;
                    "<thead><tr>"
                }
                Event::End(TagEnd::TableHead) => {
                    header = false;
                    "</tr></thead><tbody>"
                }
                Event::Start(Tag::TableRow) => "<tr>",
                Event::End(TagEnd::TableRow) => "</tr>",
                Event::Start(Tag::TableCell) => {
                    if header {
                        "<th>"
                    } else {
                        "<td>"
                    }
                }
                Event::End(TagEnd::TableCell) => {
                    if header {
                        "</th>"
                    } else {
                        "</td>"
                    }
                }
                Event::SoftBreak | Event::HardBreak => "<br>",
                Event::Rule => "<hr>",
                Event::TaskListMarker(true) => "☑ ",
                Event::TaskListMarker(false) => "☐ ",
                _ => continue,
            };
            self.out.write_all(tag.as_bytes())?;
        }
        Ok(())
    }
}
