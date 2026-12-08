use chrono::{Datelike, NaiveDate};
use reqwest::{StatusCode, blocking::Client, header::RETRY_AFTER};
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fmt,
    path::PathBuf,
    time::{Duration, SystemTime},
};

pub const PAGE_SIZE: u32 = 10;
pub const MAX_PAGE: u32 = 10_000 / PAGE_SIZE;
pub const DEFAULT_RATE_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Hash,
    PartialEq,
    Deserialize,
    Serialize,
    schemars::JsonSchema,
    clap::ValueEnum,
)]
pub enum Sort {
    #[default]
    #[serde(rename = "match")]
    #[value(name = "match")]
    Match,
    #[serde(rename = "timeAsc")]
    #[value(name = "timeAsc")]
    TimeAsc,
    #[serde(rename = "timeDesc")]
    #[value(name = "timeDesc")]
    TimeDesc,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Match => "相关度",
            Self::TimeAsc => "日期升序",
            Self::TimeDesc => "日期降序",
        }
    }

    pub fn cycle(self, backward: bool) -> Self {
        match (self, backward) {
            (Self::Match, false) | (Self::TimeDesc, true) => Self::TimeAsc,
            (Self::TimeAsc, false) | (Self::Match, true) => Self::TimeDesc,
            _ => Self::Match,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Criteria {
    query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_date: Option<String>,
    sort: Sort,
}

impl Criteria {
    pub fn new(query: &str, start: &str, end: &str, sort: Sort) -> Result<Self, &'static str> {
        Self::with_query(Some(query), start, end, sort)
    }

    pub(crate) fn with_query(
        query: Option<&str>,
        start: &str,
        end: &str,
        sort: Sort,
    ) -> Result<Self, &'static str> {
        let query = query.map(str::trim);
        if query == Some("") {
            return Err("请输入关键词");
        }
        let dates = match (start.trim(), end.trim()) {
            ("", "") => (None, None),
            ("", _) | (_, "") => return Err("请同时填写起始日期和结束日期"),
            (start, end) => {
                let start = parse_date(start, "%Y-%m-%d").ok_or("起始日期须为有效的 YYYY-MM-DD")?;
                let end = parse_date(end, "%Y-%m-%d").ok_or("结束日期须为有效的 YYYY-MM-DD")?;
                if start > end {
                    return Err("起始日期不能晚于结束日期");
                }
                (Some(start.to_string()), Some(end.to_string()))
            }
        };
        Ok(Self {
            query: query.unwrap_or_default().to_owned(),
            start_date: dates.0,
            end_date: dates.1,
            sort,
        })
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn dates(&self) -> (Option<&str>, Option<&str>) {
        (self.start_date.as_deref(), self.end_date.as_deref())
    }

    pub fn sort(&self) -> Sort {
        self.sort
    }
}

fn parse_date(value: &str, format: &str) -> Option<NaiveDate> {
    let date = NaiveDate::parse_from_str(value, format).ok()?;
    (date.year() > 0 && date.year() <= 9999 && date.format(format).to_string() == value)
        .then_some(date)
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SearchKey {
    pub criteria: Criteria,
    pub page: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Article {
    #[serde(default, deserialize_with = "optional_field")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "optional_field")]
    pub content: Option<String>,
    #[serde(default, deserialize_with = "optional_field")]
    pub date: Option<String>,
    #[serde(default, deserialize_with = "optional_field")]
    pub source: Option<String>,
    #[serde(default, deserialize_with = "optional_field")]
    pub dataset_id: Option<String>,
    #[serde(default, deserialize_with = "optional_field")]
    pub item_id: Option<String>,
    #[serde(default, deserialize_with = "optional_field")]
    pub document_id: Option<String>,
    #[serde(default, deserialize_with = "highlights")]
    pub title_highlights: Option<Vec<String>>,
    #[serde(default, deserialize_with = "highlights")]
    pub highlights: Option<Vec<String>>,
    #[serde(default, deserialize_with = "optional_field")]
    pub metadata: Option<Metadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal: Option<JournalCitation>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
pub struct JournalCitation {
    pub year: u16,
    pub issue: String,
    pub authors: String,
    pub pdf_page: Option<u32>,
    #[serde(skip)]
    pub pdf_end_page: Option<u32>,
    pub printed_page: Option<u32>,
    pub source_url: String,
    pub scan_url: Option<String>,
    pub local_scan_url: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Metadata {
    page: Option<Value>,
    #[serde(default, deserialize_with = "optional_field")]
    pub pdf: Option<String>,
}

fn optional_field<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

fn highlights<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let values: Option<Vec<Value>> = optional_field(deserializer)?;
    Ok(values.map(|items| {
        items
            .into_iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text),
                _ => None,
            })
            .collect()
    }))
}

impl Article {
    pub fn date(&self) -> Option<NaiveDate> {
        let date = self.date.as_deref()?.trim();
        parse_date(date, "%Y-%m-%d").or_else(|| parse_date(date, "%Y%m%d"))
    }

    pub fn edition(&self) -> Option<u32> {
        let page = self.metadata.as_ref()?.page.as_ref()?;
        let page = match page {
            Value::Number(n) => u32::try_from(n.as_u64()?).ok()?,
            Value::String(s) => {
                let s = s.trim();
                if !s.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                s.parse().ok()?
            }
            _ => return None,
        };
        (page > 0).then_some(page)
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Page {
    pub total: u64,
    #[serde(deserialize_with = "article_rows")]
    pub results: Vec<Article>,
    #[serde(skip)]
    pub local: bool,
}

fn article_rows<'de, D>(deserializer: D) -> Result<Vec<Article>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Vec::<Value>::deserialize(deserializer)?;
    let had_rows = !raw.is_empty();
    let rows = raw
        .into_iter()
        .filter(Value::is_object)
        .map(|row| serde_json::from_value(row).map_err(serde::de::Error::custom))
        .collect::<Result<Vec<_>, _>>()?;
    if had_rows && rows.is_empty() {
        return Err(serde::de::Error::custom(
            "results contained no article objects",
        ));
    }
    Ok(rows)
}

impl Page {
    pub fn has_next(&self, page: u32) -> bool {
        page < MAX_PAGE
            && !self.results.is_empty()
            && u64::from(page.saturating_mul(PAGE_SIZE)) < self.total
    }

    pub fn last_page(&self, current: u32) -> u64 {
        self.total
            .div_ceil(u64::from(PAGE_SIZE))
            .min(u64::from(MAX_PAGE))
            .max(u64::from(current))
    }
}

#[derive(Debug)]
pub enum SearchError {
    InvalidPage,
    Http(StatusCode),
    Limited(Option<Duration>),
    Timeout,
    Network(reqwest::Error),
    Response(reqwest::Error),
    Local(String),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPage => write!(f, "页码须在 1–{MAX_PAGE} 之间"),
            Self::Http(StatusCode::BAD_REQUEST) => write!(f, "服务拒绝了查询参数（HTTP 400）"),
            Self::Http(code) if code.is_server_error() => {
                write!(f, "搜索服务暂不可用（HTTP {code}）")
            }
            Self::Http(code) => write!(f, "请求失败（HTTP {code}）"),
            Self::Limited(Some(wait)) => {
                write!(
                    f,
                    "服务限流（HTTP 429），约 {} 秒后可重试",
                    wait.as_secs()
                        .saturating_add(u64::from(wait.subsec_nanos() != 0))
                )
            }
            Self::Limited(None) => write!(f, "服务限流（HTTP 429），请稍后手动重试"),
            Self::Timeout => write!(f, "搜索请求超时，请手动重试"),
            Self::Network(error) => write!(f, "无法连接搜索服务（{error}）"),
            Self::Response(error) => write!(f, "搜索响应格式无效（{error}）"),
            Self::Local(error) => write!(f, "本地《红旗》数据库：{error}"),
        }
    }
}

impl std::error::Error for SearchError {}

pub enum SearchClient {
    Local(PathBuf),
    #[cfg_attr(not(test), allow(dead_code))]
    Online {
        http: Client,
        endpoint: String,
    },
}

impl SearchClient {
    pub fn local() -> Self {
        Self::Local(crate::local::database_path())
    }

    #[cfg(test)]
    pub(crate) fn new(endpoint: &str, timeout: Duration) -> Result<Self, reqwest::Error> {
        let http = Client::builder()
            .connect_timeout(timeout.min(Duration::from_secs(5)))
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .user_agent(concat!("jojo-tui/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self::Online {
            http,
            endpoint: endpoint.to_owned(),
        })
    }

    pub fn search(&self, key: &SearchKey) -> Result<Page, SearchError> {
        if !(1..=MAX_PAGE).contains(&key.page) {
            return Err(SearchError::InvalidPage);
        }
        let (http, endpoint) = match self {
            Self::Local(path) => return crate::local::search(path, key),
            Self::Online { http, endpoint } => (http, endpoint),
        };

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Request<'a> {
            #[serde(flatten)]
            criteria: &'a Criteria,
            dataset_ids: [&'static str; 1],
            types: [&'static str; 1],
            page: u32,
            size: u32,
        }

        let response = http
            .post(endpoint)
            .json(&Request {
                criteria: &key.criteria,
                dataset_ids: ["rmrb"],
                types: ["newspaper"],
                page: key.page,
                size: PAGE_SIZE,
            })
            .send()
            .map_err(|error| {
                if error.is_timeout() {
                    SearchError::Timeout
                } else {
                    SearchError::Network(error.without_url())
                }
            })?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let retry = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|header| header.to_str().ok())
                .and_then(|value| retry_after(value, SystemTime::now()));
            return Err(SearchError::Limited(retry));
        }
        if !status.is_success() {
            return Err(SearchError::Http(status));
        }
        #[derive(Deserialize)]
        struct Envelope {
            data: Page,
        }
        response
            .json::<Envelope>()
            .map(|body| body.data)
            .map_err(|error| {
                if error.is_timeout() {
                    SearchError::Timeout
                } else {
                    SearchError::Response(error.without_url())
                }
            })
    }
}

fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value.parse().ok().map(Duration::from_secs);
    }
    let deadline = httpdate::parse_http_date(value).ok()?;
    Some(deadline.duration_since(now).unwrap_or_default())
}
