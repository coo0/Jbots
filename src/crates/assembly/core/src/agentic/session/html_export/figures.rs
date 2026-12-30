//! Read the sealed revision, never the current workspace file or live bindings.
use super::document::{esc, Document};
use crate::agentic::inline_figure::figure_uri;
use crate::service::session::DialogTurnData;
use serde_json::Value;
use std::{
    io::{self, Write},
    sync::LazyLock,
};

fn data(source: &str) -> Vec<Value> {
    if let Ok(value) = serde_json::from_str(source) {
        return vec![value];
    }
    // Only deserialize JSON. No source tags, bindings or scripts enter the document.
    static SCRIPT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?is)<script\b[^>]*\btype\s*=\s*["']application/json["'][^>]*>(.*?)</script\s*>"#,
        )
        .unwrap()
    });
    SCRIPT
        .captures_iter(source)
        .filter_map(|c| serde_json::from_str(&c[1]).ok())
        .collect()
}

impl Document<'_> {
    pub(super) fn figure(&mut self, turn: &DialogTurnData, path: &str) -> io::Result<()> {
        let Some(uri) = figure_uri(path, None) else {
            return self.unavailable("");
        };
        if !self.shown.insert(uri.clone()) {
            return Ok(());
        }
        let Some(saved) = turn
            .published_figures
            .get(&uri)
            .or_else(|| turn.published_figures.get(path))
            .or_else(|| {
                turn.published_figures
                    .get(&uri.replace("/visualizations/v2/", "/visualizations/v1/"))
            })
            .and_then(Option::as_ref)
        else {
            return self.unavailable("");
        };
        let mut rendered = false;
        write!(self.out, "<figure>")?;
        for payload in data(&saved.source) {
            if let Some(title) = payload["title"].as_str() {
                write!(self.out, "<figcaption>{}</figcaption>", esc(title))?;
            }
            for chart in payload["charts"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(&payload))
            {
                if let Some(rows) = chart["rows"].as_array().filter(|rows| !rows.is_empty()) {
                    self.snapshot(chart, rows)?;
                    rendered = true;
                } else if let Some(summary) = chart["summary"]
                    .as_str()
                    .or_else(|| chart["description"].as_str())
                {
                    write!(self.out, "<p>{}</p>", esc(summary))?;
                }
            }
        }
        if !rendered {
            self.missing += 1;
            write!(
                self.out,
                r#"<span class="notice">{}</span>"#,
                esc(&self.options.labels.static_only)
            )?;
        }
        write!(self.out, "</figure>")
    }

    // A static plot for simple single-series charts, plus the complete data
    // table (also useful for multi-series, unsupported kinds and printing).
    fn snapshot(&mut self, chart: &Value, rows: &[Value]) -> io::Result<()> {
        let spec = chart.get("spec").unwrap_or(chart);
        let kind = spec["type"]
            .as_str()
            .or_else(|| chart["kind"].as_str())
            .unwrap_or("");
        let y = spec["y"]
            .as_str()
            .or_else(|| {
                spec["y"]
                    .as_array()
                    .filter(|a| a.len() == 1)?
                    .first()?
                    .as_str()
            })
            .or_else(|| {
                if spec.get("y").is_none() {
                    rows.first()?
                        .as_object()?
                        .iter()
                        .find(|(_, v)| v.is_number())
                        .map(|(name, _)| name.as_str())
                } else {
                    None
                }
            });
        if let Some(key) = y.filter(|_| matches!(kind, "bar" | "area" | "line" | "sparkline")) {
            self.plot(kind, key, spec["x"].as_str(), rows)?;
        }
        let columns = rows
            .iter()
            .filter_map(Value::as_object)
            .flat_map(|r| r.keys())
            .collect::<std::collections::BTreeSet<_>>();
        // A sparse untrusted payload can have a unique key per row. Avoid
        // expanding it into a quadratic number of mostly empty cells.
        if columns.is_empty() || columns.len().saturating_mul(rows.len()) > 100_000 {
            write!(self.out, "<pre>")?;
            for row in rows {
                writeln!(self.out, "{}", esc(&row.to_string()))?;
            }
            return write!(self.out, "</pre>");
        }
        write!(self.out, "<table><thead><tr>")?;
        for col in &columns {
            write!(self.out, "<th>{}</th>", esc(col))?;
        }
        write!(self.out, "</tr></thead><tbody>")?;
        for row in rows {
            write!(self.out, "<tr>")?;
            for col in &columns {
                let value = &row[*col];
                let value = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                write!(self.out, "<td>{}</td>", esc(&value))?;
            }
            write!(self.out, "</tr>")?;
        }
        write!(self.out, "</tbody></table>")
    }

    fn plot(
        &mut self,
        kind: &str,
        key: &str,
        axis: Option<&str>,
        rows: &[Value],
    ) -> io::Result<()> {
        let Some(series) = rows
            .iter()
            .map(|r| r[key].as_f64())
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(());
        };
        let min = series.iter().copied().fold(0.0, f64::min);
        let max = series.iter().copied().fold(0.0, f64::max);
        let range = max - min;
        if !range.is_finite() || range <= 0.0 {
            return Ok(());
        }
        let step = 600.0 / series.len() as f64;
        let zero = 30.0 + 140.0 * (max / range);
        let pos = |i: usize, value: f64| {
            (
                10.0 + step * (i as f64 + 0.5),
                30.0 + 140.0 * ((max - value) / range),
            )
        };
        write!(
            self.out,
            r#"<svg viewBox="0 0 620 206" role="img" aria-label="{}"><path stroke="currentColor" opacity=".25" d="M10 {zero}h600"/>"#,
            esc(key)
        )?;
        if kind != "bar" {
            write!(
                self.out,
                r#"<polyline fill="none" stroke="currentColor" stroke-width="3" points=""#
            )?;
            for (i, value) in series.iter().enumerate() {
                let (x, y) = pos(i, *value);
                write!(self.out, "{x:.2},{y:.2} ")?;
            }
            write!(self.out, "\"/>")?;
        }
        let axis = axis.or_else(|| {
            rows.first()?
                .as_object()?
                .keys()
                .find(|k| k.as_str() != key)
                .map(String::as_str)
        });
        for (i, value) in series.iter().enumerate() {
            let (x, y) = pos(i, *value);
            if kind == "bar" {
                write!(
                    self.out,
                    r#"<rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="3" fill="currentColor"/>"#,
                    x - step * 0.34,
                    zero.min(y),
                    step * 0.68,
                    (y - zero).abs()
                )?;
            } else if series.len() <= 40 {
                write!(
                    self.out,
                    r#"<circle cx="{x:.2}" cy="{y:.2}" r="4" fill="currentColor"/>"#
                )?;
            }
            if step >= 72.0 {
                let label = axis
                    .map(|k| &rows[i][k])
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string())
                    })
                    .unwrap_or_default();
                let text = value.to_string();
                for (caption, baseline) in [(label, 196.0), (text, zero.min(y) - 9.0)] {
                    if (caption.chars().count() as f64) * 17.0 < step {
                        write!(
                            self.out,
                            r#"<text x="{x:.2}" y="{baseline:.2}" text-anchor="middle" fill="currentColor">{}</text>"#,
                            esc(&caption)
                        )?;
                    }
                }
            }
        }
        write!(self.out, "</svg>")
    }
}
