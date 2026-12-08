use crate::{
    citation,
    search::{
        Article, Criteria, DEFAULT_RATE_COOLDOWN, Page, SearchClient, SearchError, SearchKey, Sort,
    },
};
use ratatui::{text::Line, widgets::ListState};
use std::{
    collections::HashMap,
    io,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Query,
    Start,
    End,
    Sort,
    List,
    Body,
}

impl Focus {
    pub fn cycle(self, backward: bool) -> Self {
        use Focus::*;
        match (self, backward) {
            (Query, false) | (End, true) => Start,
            (Start, false) | (Sort, true) => End,
            (End, false) | (List, true) => Sort,
            (Sort, false) | (Body, true) => List,
            (List, false) | (Query, true) => Body,
            (Body, false) | (Start, true) => Query,
        }
    }
}

#[derive(Default)]
pub struct Input {
    value: String,
    cursor: usize,
}

impl Input {
    pub fn insert(&mut self, text: &str) {
        self.value.insert_str(self.cursor, text);
        let after = self.cursor + text.len();
        self.cursor = self
            .value
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|&index| index >= after)
            .unwrap_or(self.value.len());
    }

    pub fn left(&mut self) {
        self.cursor = self.value[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index);
    }

    pub fn right(&mut self) {
        self.cursor += self.value[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(0, str::len);
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.value.len();
    }

    pub fn backspace(&mut self) {
        let end = self.cursor;
        self.left();
        self.value.drain(self.cursor..end);
        self.align_cursor();
    }

    pub fn delete(&mut self) {
        let start = self.cursor;
        self.right();
        self.value.drain(start..self.cursor);
        self.cursor = start;
        self.align_cursor();
    }

    fn align_cursor(&mut self) {
        if let Some((index, _)) = self
            .value
            .grapheme_indices(true)
            .find(|&(index, _)| index >= self.cursor)
        {
            self.cursor = index;
        } else {
            self.end();
        }
    }

    pub fn visible(&self, width: u16, focused: bool) -> (&str, u16) {
        let width = usize::from(width);
        if width == 0 {
            return ("", 0);
        }
        let mut start = 0;
        let mut cursor_col = 0;
        if focused {
            start = self.cursor;
            for (index, grapheme) in self.value[..self.cursor].grapheme_indices(true).rev() {
                let next_col = cursor_col + grapheme.width();
                if next_col >= width {
                    break;
                }
                cursor_col = next_col;
                start = index;
            }
        }

        let mut end = start;
        let mut displayed = 0;
        for (index, grapheme) in self.value[start..].grapheme_indices(true) {
            displayed += grapheme.width();
            if displayed > width {
                break;
            }
            end = start + index + grapheme.len();
        }
        (&self.value[start..end], cursor_col as u16)
    }
}

#[derive(Default)]
pub struct Document {
    pub width: u16,
    pub lines: Vec<Line<'static>>,
    pub offset: usize,
    pub viewport: usize,
}

impl Document {
    pub fn layout(&mut self, width: u16, viewport: u16) {
        self.width = width;
        self.viewport = usize::from(viewport);
        self.offset = self.offset.min(self.max_offset());
    }

    fn max_offset(&self) -> usize {
        self.lines.len().saturating_sub(self.viewport.max(1))
    }

    pub fn scroll(&mut self, by: isize) {
        self.offset = self.offset.saturating_add_signed(by).min(self.max_offset());
    }

    pub fn visible(&self) -> impl Iterator<Item = Line<'static>> + '_ {
        self.lines
            .iter()
            .skip(self.offset)
            .take(self.viewport)
            .cloned()
    }
}

pub struct Popup {
    pub title: &'static str,
    pub values: Vec<(&'static str, String)>,
    pub selected: usize,
    pub document: Document,
    pub notice: Option<&'static str>,
}

impl Popup {
    pub fn value(&self) -> Option<&str> {
        self.values
            .get(self.selected)
            .map(|(_, value)| value.as_str())
    }

    pub fn cycle(&mut self, backward: bool) {
        if !self.values.is_empty() {
            let step = if backward { self.values.len() - 1 } else { 1 };
            self.selected = (self.selected + step) % self.values.len();
            self.document = Document::default();
            self.notice = None;
        }
    }
}

type SearchResult = (SearchKey, Result<Page, SearchError>);

pub struct App {
    pub query: Input,
    pub start: Input,
    pub end: Input,
    pub sort: Sort,
    pub focus: Focus,
    pub selection: ListState,
    pub body: Document,
    pub popup: Option<Popup>,
    pub osc52: bool,
    pub status: String,
    pub error: bool,
    pub shown: Option<(SearchKey, Arc<Page>)>,
    pub list_step: usize,
    cache: HashMap<SearchKey, Arc<Page>>,
    active: Option<SearchKey>,
    wanted: Option<SearchKey>,
    limited: Option<(Instant, Duration)>,
    sender: Sender<SearchKey>,
    receiver: Receiver<SearchResult>,
}

impl App {
    pub fn new(client: SearchClient, osc52: bool) -> io::Result<Self> {
        let (sender, inputs) = mpsc::channel::<SearchKey>();
        let (outputs, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("jojo-search".into())
            .spawn(move || {
                while let Ok(key) = inputs.recv() {
                    let response = client.search(&key);
                    if outputs.send((key, response)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            query: Input::default(),
            start: Input::default(),
            end: Input::default(),
            sort: Sort::default(),
            focus: Focus::Query,
            selection: ListState::default(),
            body: Document::default(),
            popup: None,
            osc52,
            status: "输入关键词后按 Enter 搜索本地《红旗》".into(),
            error: false,
            shown: None,
            list_step: 1,
            cache: HashMap::new(),
            active: None,
            wanted: None,
            limited: None,
            sender,
            receiver,
        })
    }

    pub fn input(&mut self) -> Option<&mut Input> {
        match self.focus {
            Focus::Query => Some(&mut self.query),
            Focus::Start => Some(&mut self.start),
            Focus::End => Some(&mut self.end),
            _ => None,
        }
    }

    pub fn tell(&mut self, status: impl Into<String>, error: bool) {
        self.status = status.into();
        self.error = error;
    }

    pub fn busy(&self) -> bool {
        self.wanted.is_some()
    }

    pub fn selected(&self) -> Option<&Article> {
        self.shown
            .as_ref()?
            .1
            .results
            .get(self.selection.selected()?)
    }

    pub fn move_selection(&mut self, by: isize) {
        if let Some((_, page)) = &self.shown
            && let Some(current) = self.selection.selected()
        {
            let next = current
                .saturating_add_signed(by)
                .min(page.results.len() - 1);
            if next != current {
                self.selection.select(Some(next));
                self.body = Document::default();
            }
        }
    }

    pub fn submit(&mut self) {
        let criteria = Criteria::new(
            &self.query.value,
            &self.start.value,
            &self.end.value,
            self.sort,
        );
        match criteria {
            Ok(criteria) => {
                self.focus = Focus::List;
                self.request(SearchKey { criteria, page: 1 });
            }
            Err(error) => self.tell(error, true),
        }
    }

    pub fn paginate(&mut self, forward: bool) {
        let Some((key, page)) = &self.shown else {
            return;
        };
        let page = match forward {
            true if page.has_next(key.page) => key.page + 1,
            false if key.page > 1 => key.page - 1,
            _ => return,
        };
        self.request(SearchKey {
            criteria: key.criteria.clone(),
            page,
        });
    }

    fn request(&mut self, key: SearchKey) {
        if let Some(page) = self.cache.get(&key).cloned() {
            self.wanted = None;
            self.show(key, page, true);
            return;
        }
        self.wanted = Some(key);
        if self.active.is_some() {
            self.tell("正在搜索…", false);
        } else {
            self.start_request();
        }
    }

    fn start_request(&mut self) {
        let Some(key) = self.wanted.as_ref() else {
            return;
        };
        if let Some((started, duration)) = self.limited {
            let wait = duration.saturating_sub(started.elapsed());
            if !wait.is_zero() {
                self.wanted = None;
                self.tell(SearchError::Limited(Some(wait)).to_string(), true);
                return;
            }
            self.limited = None;
        }
        self.active = Some(key.clone());
        if self.sender.send(key.clone()).is_ok() {
            self.tell(format!("正在搜索第 {} 页…", key.page), false);
        } else {
            self.active = None;
            self.wanted = None;
            self.tell("搜索线程已停止", true);
        }
    }

    fn show(&mut self, key: SearchKey, page: Arc<Page>, cached: bool) {
        let status = if page.results.is_empty() {
            "本页没有结果"
        } else if cached {
            "已读取缓存"
        } else {
            "方向键选文章，Enter 阅读"
        };
        self.selection =
            ListState::default().with_selected((!page.results.is_empty()).then_some(0));
        self.body = Document::default();
        self.shown = Some((key, page));
        self.tell(status, false);
    }

    pub fn receive(&mut self) -> bool {
        let (key, result) = match self.receiver.try_recv() {
            Ok(update) => update,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                if self.active.take().is_some() {
                    self.wanted = None;
                    self.tell("搜索线程已停止", true);
                    return true;
                }
                return false;
            }
        };
        self.active = None;
        let current = self.wanted.as_ref() == Some(&key);
        if current {
            self.wanted = None;
        }
        match result {
            Ok(page) => {
                let page = Arc::new(page);
                self.cache.insert(key.clone(), Arc::clone(&page));
                if current {
                    self.show(key, page, false);
                }
            }
            Err(error) => {
                let error = if let SearchError::Limited(wait) = error {
                    let wait = wait.unwrap_or(DEFAULT_RATE_COOLDOWN);
                    self.limited = Some((Instant::now(), wait));
                    SearchError::Limited(Some(wait))
                } else {
                    error
                };
                if current {
                    self.tell(error.to_string(), true);
                }
            }
        }
        self.start_request();
        true
    }

    pub fn open_popup(&mut self, links: bool) {
        let Some(article) = self.selected() else {
            return;
        };
        let (title, values) = if links {
            let values = [
                ("原报", citation::original_url(article)),
                ("PDF", citation::pdf_url(article)),
            ]
            .into_iter()
            .filter_map(|(label, url)| url.map(|url| (label, url)))
            .collect();
            ("原报链接", values)
        } else {
            ("Markdown 引用", vec![("引用", citation::markdown(article))])
        };
        self.popup = Some(Popup {
            title,
            values,
            selected: 0,
            document: Document::default(),
            notice: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Reply, Server};
    use serde_json::json;

    fn settle(app: &mut App) {
        let started = Instant::now();
        while app.busy() {
            assert!(started.elapsed() < Duration::from_secs(3), "{}", app.status);
            app.receive();
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn caches_requests_and_retains_page_during_browse_and_failure() {
        let server = Server::start(vec![
            Reply::ok(json!([{"title":"甲"},{"title":"乙"}]), 20),
            Reply::ok(json!([{"title":"第二页"}]), 20),
            Reply::status(429),
        ]);
        let mut app = App::new(server.client(Duration::from_secs(2)), false).unwrap();
        app.query.insert("苏联");
        app.submit();
        app.submit();
        settle(&mut app);
        assert_eq!(server.request()["page"], 1);
        app.move_selection(1);
        app.focus = Focus::Body;
        app.body.scroll(1);
        app.open_popup(true);
        app.open_popup(false);
        app.popup = None;
        assert_eq!(app.selected().unwrap().title.as_deref(), Some("乙"));

        app.paginate(true);
        app.paginate(true);
        settle(&mut app);
        assert_eq!(server.request()["page"], 2);
        assert!(server.requests.try_recv().is_err());
        app.paginate(false);
        assert!(!app.busy());
        assert_eq!(app.shown.as_ref().unwrap().0.page, 1);

        app.query.insert(" 人民");
        app.submit();
        settle(&mut app);
        let retry = server.request();
        assert_eq!(retry["query"], "苏联 人民");
        assert!(retry.get("startDate").is_none());
        assert!(retry.get("endDate").is_none());
        assert!(app.error && app.status.contains("429"));
        assert!(app.status.contains("30 秒"));
        app.submit();
        assert!(!app.busy());
        assert!(server.requests.try_recv().is_err());
        assert_eq!(app.shown.as_ref().unwrap().0.criteria.query(), "苏联");
        app.paginate(true);
        assert_eq!(app.shown.as_ref().unwrap().0.page, 2);
        assert!(!app.busy());
    }

    #[test]
    fn newer_search_supersedes_old_response() {
        let server = Server::start(vec![
            Reply {
                delay: Duration::from_millis(80),
                ..Reply::ok(json!([{"title":"旧"}]), 1)
            },
            Reply::ok(json!([{"title":"新"}]), 1),
        ]);
        let mut app = App::new(server.client(Duration::from_secs(2)), false).unwrap();
        app.query.insert("甲");
        app.submit();
        assert_eq!(server.request()["query"], "甲");
        app.query.insert("乙");
        app.submit();
        assert!(app.shown.is_none());
        settle(&mut app);
        assert_eq!(server.request()["query"], "甲乙");
        assert_eq!(app.selected().unwrap().title.as_deref(), Some("新"));
        assert!(server.requests.try_recv().is_err());
    }

    #[test]
    fn edits_chinese_and_combining_characters_within_visible_columns() {
        let mut input = Input::default();
        input.insert("中文");
        assert_eq!(input.visible(3, true), ("文", 2));
        input.left();
        input.insert("e\u{0301}");
        assert_eq!(input.value, "中e\u{0301}文");
        input.backspace();
        input.delete();
        assert_eq!(input.value, "中");
        assert_eq!(input.visible(3, true), ("中", 2));
    }
}
