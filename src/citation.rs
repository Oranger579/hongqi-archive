use crate::search::Article;
use chrono::Datelike;
use reqwest::Url;

pub fn original_url(article: &Article) -> Option<String> {
    if let Some(journal) = &article.journal {
        return Some(journal.source_url.clone());
    }
    let date = article.date()?.format("%Y%m%d");
    let mut url = format!("https://reader.jojokanbao.cn/archive/rmrb/{date}");
    if let Some(page) = article.edition() {
        url.push_str(&format!("#page-{page}"));
    }
    Some(url)
}

pub fn pdf_url(article: &Article) -> Option<String> {
    if let Some(journal) = &article.journal {
        return journal
            .local_scan_url
            .clone()
            .or_else(|| journal.scan_url.clone());
    }
    let value = article.metadata.as_ref()?.pdf.as_deref()?.trim();
    if value
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

pub fn title(article: &Article) -> String {
    single_line(article.title.as_deref().unwrap_or_default(), "标题未提供")
}

pub fn publication(article: &Article) -> String {
    single_line(article.source.as_deref().unwrap_or_default(), "人民日报")
}

pub fn date_label(article: &Article) -> String {
    if let Some(journal) = &article.journal {
        return format!("{}年{}", journal.year, journal.issue);
    }
    article.date().map_or_else(
        || "日期未提供".into(),
        |date| format!("{}年{}月{}日", date.year(), date.month(), date.day()),
    )
}

pub fn edition_label(article: &Article) -> String {
    if let Some(journal) = &article.journal {
        if let Some(page) = journal.printed_page {
            return format!("第{page}页");
        }
        return journal
            .pdf_page
            .map_or_else(|| "扫描页码未提供".into(), |page| format!("扫描第{page}页"));
    }
    article
        .edition()
        .map_or_else(|| "版次未提供".into(), |edition| format!("第{edition}版"))
}

pub fn markdown(article: &Article) -> String {
    render_markdown(article, Some(date_label(article)))
}

pub fn markdown_without_missing_date(article: &Article) -> String {
    render_markdown(article, article.date().map(|_| date_label(article)))
}

fn render_markdown(article: &Article, date: Option<String>) -> String {
    if let Some(journal) = &article.journal {
        let author = single_line(&journal.authors, "");
        let mut value = if author.is_empty() {
            String::new()
        } else {
            format!("{}，", escape_markdown(&author))
        };
        value.push_str(&format!(
            "《{}》，《红旗》，{}",
            escape_markdown(&title(article)),
            date_label(article)
        ));
        if let Some(page) = journal.printed_page {
            value.push_str(&format!("，第{page}页"));
        }
        value.push('。');
        if let Some(url) = &journal.scan_url {
            value.push_str(&format!("[原刊扫描](<{url}>)"));
        }
        return value;
    }
    let mut fields = vec![
        format!("《{}》", escape_markdown(&title(article))),
        format!("《{}》", escape_markdown(&publication(article))),
    ];
    fields.extend(date);
    if let Some(edition) = article.edition() {
        fields.push(format!("第{edition}版"));
    }
    let mut citation = fields.join("，");
    citation.push('。');
    if let Some(url) = original_url(article) {
        citation.push_str(&format!("[原报]({url})"));
    } else if let Some(url) = pdf_url(article) {
        citation.push_str(&format!("[PDF](<{url}>)"));
    }
    citation
}

fn escape_markdown(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        if "\\`*_[]<>~&".contains(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

pub fn single_line(value: &str, fallback: &str) -> String {
    let clean = plain_text(value);
    let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        fallback.into()
    } else {
        line
    }
}

pub fn plain_text(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    strip_csi(&mut chars);
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    let osc = chars.next() == Some(']');
                    strip_control_string(&mut chars, osc);
                }
                Some('\x20'..='\x2f') => {
                    while matches!(chars.peek(), Some('\x20'..='\x2f')) {
                        chars.next();
                    }
                    if matches!(chars.peek(), Some('\x30'..='\x7e')) {
                        chars.next();
                    }
                }
                Some('\x30'..='\x7e') => {
                    chars.next();
                }
                _ => {}
            },
            '\u{009b}' => strip_csi(&mut chars),
            '\u{009d}' => strip_control_string(&mut chars, true),
            '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => {
                strip_control_string(&mut chars, false);
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                output.push('\n');
            }
            '\n' => output.push('\n'),
            '\t' => output.push_str("    "),
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => {}
            ch if !ch.is_control() => output.push(ch),
            _ => {}
        }
    }
    output
}

fn strip_csi(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while matches!(chars.peek(), Some('\x20'..='\x3f')) {
        chars.next();
    }
    if matches!(chars.peek(), Some('\x40'..='\x7e')) {
        chars.next();
    }
}

fn strip_control_string(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, osc: bool) {
    while let Some(ch) = chars.next() {
        if ch == '\u{009c}' || (osc && ch == '\x07') {
            break;
        }
        if ch == '\x1b' && chars.peek() == Some(&'\\') {
            chars.next();
            break;
        }
    }
}
