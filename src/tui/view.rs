use super::app::{App, Focus, Input, Popup};
use crate::{citation, search::Article};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, HighlightSpacing, List, ListItem, Paragraph, Wrap},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Gray;
const HIT: Color = Color::Yellow;
const MIN_WIDTH: u16 = 28;
const MIN_HEIGHT: u16 = 14;

pub fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        frame.render_widget(
            Paragraph::new("请放大终端 · Ctrl+C 退出").wrap(Wrap { trim: false }),
            area,
        );
        return;
    }
    if let Some(popup) = &mut app.popup {
        draw_popup(frame, popup, area, app.osc52);
        return;
    }

    let [heading, query, filters, content, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(2),
        Constraint::Length(if area.width < 58 { 4 } else { 3 }),
    ])
    .areas(area);
    let mut header = vec![
        Span::styled(
            " 红旗档案 ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled("《红旗》1958–1976", Style::default().fg(MUTED)),
    ];
    if app.busy() {
        header.push(Span::styled("  正在搜索", Style::default().fg(HIT)));
    } else if app.error {
        header.push(Span::styled(
            "  请查看状态栏",
            Style::default().fg(Color::LightRed),
        ));
    }
    frame.render_widget(Line::from(header), heading);
    field(
        frame,
        query,
        "关键词",
        &app.query,
        app.focus == Focus::Query,
    );
    let [start, end, sort] = Layout::horizontal([
        Constraint::Ratio(1, 3),
        Constraint::Ratio(1, 3),
        Constraint::Ratio(1, 3),
    ])
    .areas(filters);
    field(
        frame,
        start,
        "起始日期",
        &app.start,
        app.focus == Focus::Start,
    );
    field(frame, end, "结束日期", &app.end, app.focus == Focus::End);
    frame.render_widget(
        Paragraph::new(app.sort.label()).block(panel("排序 ←→", app.focus == Focus::Sort)),
        sort,
    );

    if area.width >= 86 {
        let [list, body] =
            Layout::horizontal([Constraint::Percentage(39), Constraint::Percentage(61)])
                .areas(content);
        results(frame, app, list);
        article(frame, app, body);
    } else if app.focus == Focus::Body {
        article(frame, app, content);
    } else {
        results(frame, app, content);
    }
    draw_footer(frame, app, footer);
}

fn panel(label: &str, focused: bool) -> Block<'_> {
    let color = if focused { ACCENT } else { Color::DarkGray };
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(color))
        .title(label)
}

fn field(frame: &mut Frame<'_>, area: Rect, label: &str, input: &Input, focused: bool) {
    let block = panel(label, focused);
    let inner = block.inner(area);
    let (value, cursor) = input.visible(inner.width, focused);
    frame.render_widget(Paragraph::new(value).block(block), area);
    if focused && inner.width > 0 && inner.height > 0 {
        frame.set_cursor_position((inner.x + cursor, inner.y));
    }
}

fn results(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let label = app.shown.as_ref().map_or_else(
        || "结果".into(),
        |(key, _)| format!("结果 · {}", citation::single_line(key.criteria.query(), "")),
    );
    let block = panel(&label, app.focus == Focus::List);
    let inner = block.inner(area);
    let Some((_, page)) = &app.shown else {
        frame.render_widget(Paragraph::new("按 / 搜索").block(block), area);
        return;
    };
    if page.results.is_empty() {
        frame.render_widget(Paragraph::new("本页没有结果").block(block), area);
        return;
    }
    let lines = inner.height.clamp(1, 3);
    app.list_step = usize::from((inner.height / lines).max(1));
    let width = usize::from(inner.width.saturating_sub(2));
    let items = page.results.iter().map(|article| {
        let title = article
            .title_highlights
            .as_ref()
            .and_then(|values| values.iter().find(|value| !value.trim().is_empty()))
            .map(|value| marked(value, Style::default().add_modifier(Modifier::BOLD)))
            .filter(|line| {
                line.spans
                    .iter()
                    .any(|span| !span.content.trim().is_empty())
            })
            .unwrap_or_else(|| {
                Line::from(Span::styled(
                    citation::title(article),
                    Style::default().add_modifier(Modifier::BOLD),
                ))
            });
        let mut item = vec![truncate(title, width)];
        if lines >= 2 {
            item.push(truncate(
                Line::styled(article_metadata(article), Style::default().fg(MUTED)),
                width,
            ));
        }
        if lines >= 3 {
            let snippet = article
                .highlights
                .as_ref()
                .and_then(|values| values.iter().find(|value| !value.trim().is_empty()))
                .map(|value| marked(value, Style::default().fg(MUTED)))
                .unwrap_or_else(|| {
                    Line::styled(
                        citation::single_line(
                            article
                                .content
                                .as_deref()
                                .unwrap_or_default()
                                .lines()
                                .next()
                                .unwrap_or_default(),
                            "",
                        ),
                        Style::default().fg(MUTED),
                    )
                });
            item.push(truncate(snippet, width));
        }
        ListItem::new(Text::from(item))
    });
    frame.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_symbol("› ")
            .highlight_spacing(HighlightSpacing::Always)
            .highlight_style(Style::default().bg(Color::Indexed(236))),
        area,
        &mut app.selection,
    );
}

fn article_metadata(article: &Article) -> String {
    format!(
        "{}  {}  {}",
        citation::date_label(article),
        citation::publication(article),
        citation::edition_label(article)
    )
}

fn article(frame: &mut Frame<'_>, app: &mut App, area: Rect) {
    let block = panel("正文", app.focus == Focus::Body);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if app.body.width != inner.width {
        let Some(article) = app.selected() else {
            frame.render_widget(Paragraph::new("选择一篇文章后阅读"), inner);
            return;
        };
        let width = usize::from(inner.width);
        let body = citation::plain_text(article.content.as_deref().unwrap_or_default());
        let body = if body.trim().is_empty() {
            "暂无可检索正文"
        } else {
            &body
        };
        let mut lines = wrap(
            &citation::title(article),
            width,
            Style::default().add_modifier(Modifier::BOLD),
        );
        lines.extend(wrap(
            &article_metadata(article),
            width,
            Style::default().fg(MUTED),
        ));
        lines.push(Line::default());
        lines.extend(wrap(body, width, Style::default()));
        app.body.lines = lines;
    }
    app.body.layout(inner.width, inner.height);
    frame.render_widget(
        Paragraph::new(Text::from(app.body.visible().collect::<Vec<_>>())),
        inner,
    );
}

fn draw_footer(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let page = app.shown.as_ref().map_or_else(
        || "未搜索".into(),
        |(key, result)| {
            format!(
                "{}/{} 页 · {} 条",
                key.page,
                result.last_page(key.page),
                result.total
            )
        },
    );
    let status_style = Style::default().fg(if app.error {
        Color::LightRed
    } else if app.busy() {
        HIT
    } else {
        ACCENT
    });
    let status = if area.width < 58 {
        vec![
            truncate(
                Line::styled(&app.status, status_style),
                usize::from(area.width),
            ),
            Line::styled(page, Style::default().fg(MUTED)),
            Line::from("/ 搜索 Tab 切换 Enter"),
            Line::from("[ ] 翻页 o 原报 y 引用 q 退出"),
        ]
    } else {
        vec![
            truncate(
                Line::from(vec![
                    Span::styled(page, Style::default().fg(MUTED)),
                    Span::raw("  ·  "),
                    Span::styled(&app.status, status_style),
                ]),
                usize::from(area.width),
            ),
            Line::from("/ 搜索  Tab 切换  Enter 提交/阅读  ↑↓ 浏览  [ ] 翻页"),
            Line::from("o 原报  y 引用  Esc 返回  q 退出"),
        ]
    };
    frame.render_widget(Paragraph::new(Text::from(status)), area);
}

fn draw_popup(frame: &mut Frame<'_>, popup: &mut Popup, area: Rect, osc52: bool) {
    let width = area.width.saturating_sub(4).min(108);
    let height = area.height.saturating_sub(4).min(18);
    let area = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let block = panel(popup.title, true);
    let [label, content, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(3),
    ])
    .areas(block.inner(area));
    frame.render_widget(block, area);
    let Some((name, value)) = popup.values.get(popup.selected) else {
        frame.render_widget(
            Paragraph::new("此条目暂无可用原报或 PDF 链接").wrap(Wrap { trim: false }),
            content,
        );
        frame.render_widget(Paragraph::new("Esc 返回"), help);
        return;
    };
    let caption = if popup.values.len() > 1 {
        format!(
            "{name}  {}/{}  Tab 切换",
            popup.selected + 1,
            popup.values.len()
        )
    } else {
        (*name).into()
    };
    frame.render_widget(Line::styled(caption, Style::default().fg(ACCENT)), label);
    if popup.document.width != content.width {
        popup.document.lines = wrap(value, usize::from(content.width), Style::default());
    }
    popup.document.layout(content.width, content.height);
    frame.render_widget(
        Paragraph::new(Text::from(popup.document.visible().collect::<Vec<_>>())),
        content,
    );
    let mut keys = String::from("↑↓ 滚动  Esc 返回\np 到主屏幕选取");
    if osc52 {
        keys.push_str("  c 请求复制");
    }
    if let Some(notice) = popup.notice {
        keys.push('\n');
        keys.push_str(notice);
    }
    frame.render_widget(Paragraph::new(keys).wrap(Wrap { trim: false }), help);
}

// Only the explicit highlight markers have presentation semantics.
fn marked(value: &str, base: Style) -> Line<'static> {
    let value = citation::single_line(value, "");
    let mut rest = value.as_str();
    let mut style = base;
    let mut spans = Vec::new();
    while let Some(index) = rest.find('<') {
        let end = if rest[index..].starts_with("<mark>") {
            Some((6, base.fg(HIT)))
        } else if rest[index..].starts_with("</mark>") {
            Some((7, base))
        } else {
            None
        };
        if let Some((length, next_style)) = end {
            spans.push(Span::styled(rest[..index].to_owned(), style));
            style = next_style;
            rest = &rest[index + length..];
        } else {
            spans.push(Span::styled(rest[..=index].to_owned(), style));
            rest = &rest[index + 1..];
        }
    }
    spans.push(Span::styled(rest.to_owned(), style));
    Line::from(spans)
}

fn truncate(line: Line<'_>, width: usize) -> Line<'_> {
    if line.width() <= width {
        return line;
    }
    if width == 0 {
        return Line::default();
    }
    let mut available = width - 1;
    let mut spans = Vec::new();
    for span in line.spans {
        let mut end = 0;
        for (index, grapheme) in span.content.grapheme_indices(true) {
            let width = grapheme.width();
            if width > available {
                break;
            }
            available -= width;
            end = index + grapheme.len();
        }
        let finished = end == span.content.len();
        spans.push(Span::styled(span.content[..end].to_owned(), span.style));
        if !finished {
            break;
        }
    }
    spans.push(Span::raw("…"));
    Line::from(spans)
}

fn wrap(value: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for paragraph in value.split('\n') {
        let mut start = 0;
        let mut columns = 0;
        for (index, grapheme) in paragraph.grapheme_indices(true) {
            let size = grapheme.width();
            if columns > 0 && columns + size > width {
                lines.push(Line::styled(paragraph[start..index].to_owned(), style));
                start = index;
                columns = 0;
            }
            columns += size;
        }
        lines.push(Line::styled(paragraph[start..].to_owned(), style));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Reply, Server};
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::json;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn highlights_known_tags_and_truncates_by_terminal_width() {
        let line = marked("甲<mark>中文</mark><b>乙</b>", Style::default());
        assert!(
            line.spans
                .iter()
                .any(|span| span.content == "中文" && span.style.fg == Some(HIT))
        );
        let line = truncate(line, 5);
        assert_eq!(line.to_string(), "甲中…");
        assert_eq!(
            marked("<b>乙</b>", Style::default()).to_string(),
            "<b>乙</b>"
        );
    }

    #[test]
    fn renders_wide_and_narrow_with_scrollable_body_and_link() {
        let article = format!("第一段\n\n{}\n末尾标记", "长文内容填满终端。".repeat(80));
        let server = Server::start(vec![Reply::ok(
            json!([{
                "title": "赫鲁晓夫讲话",
                "titleHighlights": ["<mark>赫鲁晓夫</mark>讲话"],
                "date": "1955-08-24",
                "content": article,
                "metadata": {"page": 4}
            }]),
            1,
        )]);
        let mut app = App::new(server.client(Duration::from_secs(2)), false).unwrap();
        app.query.insert("赫鲁晓夫");
        app.submit();
        let started = Instant::now();
        while app.busy() {
            app.receive();
            assert!(started.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(2));
        }
        let mut wide = Terminal::new(TestBackend::new(100, 24)).unwrap();
        wide.draw(|frame| draw(frame, &mut app)).unwrap();
        assert!(screen(&wide).contains("结果"));
        assert!(screen(&wide).contains("正文"));
        assert!(screen(&wide).contains("第一段"));

        let mut narrow = Terminal::new(TestBackend::new(38, 18)).unwrap();
        narrow.draw(|frame| draw(frame, &mut app)).unwrap();
        assert!(!screen(&narrow).contains("┌正文"));
        app.focus = Focus::Body;
        narrow.draw(|frame| draw(frame, &mut app)).unwrap();
        assert!(screen(&narrow).contains("第一段"));
        assert!(app.body.lines.len() > app.body.viewport);
        app.body.scroll(isize::MAX);
        narrow.draw(|frame| draw(frame, &mut app)).unwrap();
        assert!(screen(&narrow).contains("末尾标记"));

        app.open_popup(true);
        narrow.draw(|frame| draw(frame, &mut app)).unwrap();
        assert!(screen(&narrow).contains("原报链接"));
        assert_eq!(
            app.popup.as_ref().unwrap().value(),
            Some("https://reader.jojokanbao.cn/archive/rmrb/19550824#page-4")
        );
        assert!(app.popup.as_ref().unwrap().document.lines.len() > 1);
        assert_eq!(server.request()["query"], "赫鲁晓夫");
        assert!(server.requests.try_recv().is_err());
    }

    fn screen(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        let width = usize::from(buffer.area.width);
        buffer
            .content
            .chunks(width)
            .map(|row| {
                row.iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>()
                    .replace(' ', "")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
