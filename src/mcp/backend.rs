use super::model::{ArticleInput, ArticleOutput, Record, SearchOutput, StoredPage, ToolError};
use crate::{
    local::{LocalSearch, Request},
    search::{DEFAULT_RATE_COOLDOWN, Page, SearchClient, SearchError},
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::watch;

const CACHE_PAGES: usize = 32;
const CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const QUEUE_SIZE: usize = 16;

type Answer = Result<Arc<SearchOutput>, ToolError>;
type Pending = watch::Sender<Option<Answer>>;

#[derive(Default)]
struct State {
    pages: VecDeque<(Request, Instant, StoredPage)>,
    pending: HashMap<Request, Pending>,
    limited: Option<(Instant, Duration)>,
}

impl State {
    fn expire(&mut self) {
        self.pages
            .retain(|(_, inserted, _)| inserted.elapsed() < CACHE_TTL);
    }

    fn cooldown(&mut self) -> Option<ToolError> {
        let (start, duration) = self.limited?;
        let remaining = duration.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            self.limited = None;
            None
        } else {
            Some(ToolError::limited(remaining))
        }
    }

    fn remember(&mut self, key: Request, result: Page) -> Arc<SearchOutput> {
        self.expire();
        let entries = self
            .pages
            .iter()
            .rev()
            .flat_map(|(_, _, page)| page.articles.iter());
        let page = StoredPage::new(&key, result, entries);
        let output = Arc::clone(&page.output);
        if self.pages.len() == CACHE_PAGES {
            self.pages.pop_front();
        }
        self.pages.push_back((key, Instant::now(), page));
        output
    }
}

#[derive(Clone)]
pub struct Backend {
    state: Arc<Mutex<State>>,
    jobs: mpsc::SyncSender<Request>,
    local_path: Option<PathBuf>,
}

impl Backend {
    pub fn start_local(path: PathBuf) -> io::Result<(Self, JoinHandle<()>)> {
        Self::start_worker(Some(path), || {
            unreachable!("local search has no HTTP client")
        })
    }

    #[cfg(test)]
    pub fn start(
        create: impl FnOnce() -> Result<SearchClient, reqwest::Error> + Send + 'static,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        Self::start_worker(None, create)
    }

    fn start_worker(
        local_path: Option<PathBuf>,
        create: impl FnOnce() -> Result<SearchClient, reqwest::Error> + Send + 'static,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        let state = Arc::new(Mutex::new(State::default()));
        let (jobs, input) = mpsc::sync_channel(QUEUE_SIZE);
        let worker_state = Arc::clone(&state);
        let local = local_path.clone().map(LocalSearch::new);
        let worker = thread::Builder::new()
            .name("redflag-mcp-search".into())
            .spawn(move || {
                worker(&worker_state, input, local, create);
            })?;
        Ok((
            Self {
                state,
                jobs,
                local_path,
            },
            worker,
        ))
    }

    pub async fn search(&self, key: Request) -> Answer {
        let mut listener = {
            let mut state = self.state.lock().expect("search state poisoned");
            state.expire();
            if let Some((_, _, page)) = state.pages.iter().find(|(stored, _, _)| stored == &key) {
                return Ok(Arc::clone(&page.output));
            }
            if let Some(error) = state.cooldown() {
                return Err(error);
            }
            if let Some(pending) = state.pending.get(&key) {
                pending.subscribe()
            } else {
                let (sender, listener) = watch::channel(None);
                state.pending.insert(key.clone(), sender);
                if self.jobs.try_send(key.clone()).is_err() {
                    state.pending.remove(&key);
                    return Err(ToolError::unavailable("搜索队列暂不可用，请稍后显式重试"));
                }
                listener
            }
        };

        let answer = listener
            .wait_for(Option::is_some)
            .await
            .map_err(|_| ToolError::unavailable("搜索线程已停止"))?;
        answer
            .as_ref()
            .expect("worker returned a search answer")
            .clone()
    }

    pub fn article(&self, input: ArticleInput) -> Result<ArticleOutput, ToolError> {
        if let Some(path) = &self.local_path {
            let article = crate::local::article(path, &input.article_id)
                .map_err(|error| ToolError::new("local_database_error", error.to_string()))?;
            let record = article.as_ref().and_then(Record::from_local_article).ok_or_else(|| {
                ToolError::new("article_not_found", "当前语料库中没有此文章 ID。同一份红旗语料的 ID 可跨会话使用，请核对出处或重新检索。")
            })?;
            return record.read(input);
        }
        let record = {
            let mut state = self.state.lock().expect("search state poisoned");
            state.expire();
            state
                .pages
                .iter()
                .rev()
                .flat_map(|(_, _, page)| &page.articles)
                .find(|record| record.id == input.article_id)
                .cloned()
        };
        let record = record.ok_or_else(|| {
            ToolError::new(
                "article_not_found",
                "文章 ID 不在本次会话缓存中。请用此前返回的 search_arguments 重新搜索，并按出处匹配文章以取得新 ID",
            )
        })?;
        record.read(input)
    }
}

fn worker(
    state: &Mutex<State>,
    jobs: mpsc::Receiver<Request>,
    mut local: Option<LocalSearch>,
    create: impl FnOnce() -> Result<SearchClient, reqwest::Error>,
) {
    let mut create = Some(create);
    let mut client = None;
    while let Ok(key) = jobs.recv() {
        {
            let mut state = state.lock().expect("search state poisoned");
            if state
                .pending
                .get(&key)
                .is_none_or(|pending| pending.receiver_count() == 0)
            {
                state.pending.remove(&key);
                continue;
            }
            if let Some(error) = state.cooldown() {
                respond(&mut state, &key, Err(error));
                continue;
            }
        }

        if let Some(local) = &mut local {
            let answer = local
                .search(&key)
                .map(|page| Arc::new(SearchOutput::from_local(&key, &page)))
                .map_err(|error| ToolError::new("local_database_error", error.to_string()));
            respond(
                &mut state.lock().expect("search state poisoned"),
                &key,
                answer,
            );
            continue;
        }

        let client = client.get_or_insert_with(|| create.take().expect("one client factory")());
        let result = match client {
            Ok(client) => client.search(&key.key),
            Err(error) => {
                let mut state = state.lock().expect("search state poisoned");
                respond(
                    &mut state,
                    &key,
                    Err(ToolError::unavailable(format!(
                        "无法初始化搜索客户端（{error}）"
                    ))),
                );
                continue;
            }
        };
        let mut state = state.lock().expect("search state poisoned");
        let answer = match result {
            Ok(result) => Ok(state.remember(key.clone(), result)),
            Err(SearchError::Limited(retry)) => {
                let wait = retry.unwrap_or(DEFAULT_RATE_COOLDOWN);
                state.limited = Some((Instant::now(), wait));
                Err(ToolError::limited(wait))
            }
            Err(error) => {
                let code = match &error {
                    SearchError::InvalidPage => "invalid_query",
                    SearchError::Http(status) if *status == reqwest::StatusCode::BAD_REQUEST => {
                        "invalid_query"
                    }
                    SearchError::Timeout => "upstream_timeout",
                    SearchError::Response(_) => "upstream_invalid_response",
                    SearchError::Local(_) => "local_database_error",
                    _ => "upstream_unavailable",
                };
                Err(ToolError::new(code, error.to_string()))
            }
        };
        respond(&mut state, &key, answer);
    }
}

fn respond(state: &mut State, key: &Request, answer: Answer) {
    if let Some(pending) = state.pending.remove(key) {
        pending.send_replace(Some(answer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{Criteria, SearchKey, Sort};

    #[test]
    fn cache_evicts_oldest_pages_and_expires_lookups() {
        let (backend, worker) =
            Backend::start(|| panic!("cached articles must not use JOJO")).unwrap();
        let mut ids = Vec::new();
        {
            let mut state = backend.state.lock().unwrap();
            for page in 1..=(CACHE_PAGES as u32 + 1) {
                let key = Request {
                    key: SearchKey {
                        criteria: Criteria::new("苏联", "", "", Sort::Match).unwrap(),
                        page,
                    },
                    filters: Default::default(),
                    include_total: true,
                };
                let result = serde_json::from_value(serde_json::json!({
                    "total": 400, "results": [{"title": format!("article-{page}")}]
                }))
                .unwrap();
                state.remember(key, result);
                ids.push(state.pages.back().unwrap().2.articles[0].id.clone());
            }
            assert_eq!(state.pages.len(), CACHE_PAGES);
            state.pages.back_mut().unwrap().1 = Instant::now().checked_sub(CACHE_TTL).unwrap();
        }

        let read = |index: usize| {
            let input = serde_json::from_value(serde_json::json!({
                "article_id": ids[index], "offset": 0, "max_chars": 1
            }))
            .unwrap();
            backend.article(input)
        };
        assert!(read(0).is_err());
        assert!(read(1).is_ok());
        assert!(read(CACHE_PAGES).is_err());
        drop(backend);
        worker.join().unwrap();
    }
}
