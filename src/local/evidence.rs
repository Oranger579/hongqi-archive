use super::{Field, Term};
use crate::citation;
use rmcp::schemars::{self, JsonSchema};
use rusqlite::{Connection, functions::FunctionFlags};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct Evidence {
    /// 与 get_article 的 offset 相同，以清洗后正文的 Unicode 标量值计。
    read_offset: usize,
    /// 以此值作为 get_article 的 max_chars 可读取整个证据窗口。
    max_chars: usize,
    /// 正文命中的起点，以 Unicode 标量值计。
    match_start: usize,
    /// 正文命中的排他终点，以 Unicode 标量值计。
    match_end: usize,
    text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Excerpt {
    pub matched_fields: Vec<Field>,
    pub snippet_source: Option<Field>,
    pub snippet: String,
    pub matches: Vec<Evidence>,
}

pub(super) struct Markers {
    pub open: String,
    pub close: String,
}

impl Markers {
    pub fn new() -> Self {
        let id = uuid::Uuid::new_v4();
        Self {
            open: format!("[{id}:start]"),
            close: format!("[{id}:end]"),
        }
    }

    fn ranges(&self, marked: &str) -> Vec<Range<usize>> {
        let mut spans = Vec::new();
        let mut remaining = marked;
        let mut offset = 0;
        while let Some((before, rest)) = remaining.split_once(&self.open) {
            let Some((matched, after)) = rest.split_once(&self.close) else {
                break;
            };
            let start = offset + before.len();
            offset = start + matched.len();
            spans.push(start..offset);
            remaining = after;
        }
        spans
    }
}

pub(super) fn register(
    db: &Connection,
    terms: Vec<Term>,
    markers: Markers,
) -> rusqlite::Result<()> {
    db.create_scalar_function(
        "redflag_excerpt",
        7,
        FunctionFlags::SQLITE_UTF8,
        move |ctx| {
            let text = |index| {
                ctx.get_raw(index)
                    .as_str_or_null()
                    .map(|text| text.unwrap_or_default())
                    .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))
            };
            let raw = [text(0)?, text(1)?, text(2)?];
            let highlighted = [text(3)?, text(4)?, text(5)?];
            let excerpt = excerpt(raw, highlighted, text(6)?, &terms, &markers);
            serde_json::to_string(&excerpt)
                .map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))
        },
    )
}

fn excerpt(
    raw: [&str; 3],
    highlighted: [&str; 3],
    fts_snippet: &str,
    terms: &[Term],
    markers: &Markers,
) -> Excerpt {
    let mut matched_fields = Vec::new();
    let mut matches = Vec::new();
    for (index, field) in Field::ALL.into_iter().enumerate() {
        let mut spans = markers.ranges(highlighted[index]);
        for term in terms
            .iter()
            .filter(|term| term.field.is_none_or(|scope| scope == field))
        {
            let (text, query);
            let (haystack, needle) = if term.text.bytes().any(|ch| ch.is_ascii_alphabetic()) {
                text = raw[index].to_ascii_lowercase();
                query = term.text.to_ascii_lowercase();
                (text.as_str(), query.as_str())
            } else {
                (raw[index], term.text.as_str())
            };
            spans.extend(
                haystack
                    .match_indices(needle)
                    .take(6)
                    .map(|(start, hit)| start..start + hit.len()),
            );
        }
        if !spans.is_empty() {
            matched_fields.push(field);
            if field == Field::Body {
                matches = evidence_windows(raw[index], spans);
            }
        }
    }

    let (snippet_source, snippet) = if let Some(window) = matches.first() {
        let text = if fts_snippet.contains(&markers.open) {
            fts_snippet
                .replace(&markers.open, "")
                .replace(&markers.close, "")
        } else {
            window.text.clone()
        };
        (Some(Field::Body), text)
    } else if matched_fields.contains(&Field::Title) {
        (Some(Field::Title), raw[0].to_owned())
    } else if matched_fields.contains(&Field::Authors) {
        (Some(Field::Authors), raw[1].to_owned())
    } else {
        (None, String::new())
    };
    Excerpt {
        matched_fields,
        snippet_source,
        snippet,
        matches,
    }
}

fn evidence_windows(body: &str, mut spans: Vec<Range<usize>>) -> Vec<Evidence> {
    spans.sort_unstable_by_key(|span| (span.start, span.end));
    let clean = citation::plain_text(body);
    let mut char_bytes: Vec<_> = clean.char_indices().map(|(byte, _)| byte).collect();
    let total_chars = char_bytes.len();
    char_bytes.push(clean.len());
    let mut last_window_end = 0;
    let mut windows = Vec::new();
    for span in spans {
        if !body.is_char_boundary(span.start) || !body.is_char_boundary(span.end) {
            continue;
        }
        // The reader strips terminal sequences and normalizes CR/LF and tabs.
        let start = citation::plain_text(&body[..span.start]).chars().count();
        if start < last_window_end {
            continue;
        }
        let end = citation::plain_text(&body[..span.end])
            .chars()
            .count()
            .min(total_chars);
        if end <= start {
            continue;
        }
        let read_offset = start.saturating_sub(36);
        let window_end = (end + 45).min(total_chars).min(read_offset + 12_000);
        windows.push(Evidence {
            read_offset,
            max_chars: window_end - read_offset,
            match_start: start,
            match_end: end,
            text: clean[char_bytes[read_offset]..char_bytes[window_end]].to_owned(),
        });
        if windows.len() == 3 {
            break;
        }
        last_window_end = window_end;
    }
    windows
}
