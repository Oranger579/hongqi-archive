use crate::{
    citation,
    local::{Evidence, Field, Filters, Operator, Request, SearchPage, Term},
    search::{Article, Criteria, MAX_PAGE, PAGE_SIZE, Page, SearchKey, Sort},
};
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

const MAX_CHARS: usize = 12_000;
const SNIPPET_CHARS: usize = 320;
const MAX_TERM_CHARS: usize = 512;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchInput {
    /// 连续字面短语，去除首尾空白后最多 512 个字符。与 terms 同时传入时，此短语也必须命中。
    query: Option<String>,
    /// 多词查询。每项为连续短语，或 {text, field}，字段可为 title、authors、body。
    #[serde(default)]
    terms: Vec<TermInput>,
    /// terms 全部命中（all，默认）或任一命中（any）。
    #[serde(default)]
    operator: Operator,
    /// 排除任一命中的文章。语法同 terms。
    #[serde(default)]
    exclude: Vec<TermInput>,
    /// 与 end_date 成对使用，格式 YYYY-MM-DD。筛选只取年份。
    start_date: Option<String>,
    /// 与 start_date 成对使用，格式 YYYY-MM-DD。筛选只取年份。
    end_date: Option<String>,
    /// 最早卷期年份，含该年。与旧日期参数取交集。
    #[schemars(range(min = 1, max = 9999))]
    year_from: Option<u16>,
    /// 最晚卷期年份，含该年。与旧日期参数取交集。
    #[schemars(range(min = 1, max = 9999))]
    year_to: Option<u16>,
    /// 库内精确期序。增刊从 101 起。
    issue_order: Option<u32>,
    /// 正刊期号，匹配合刊任一成员。
    #[schemars(range(min = 1, max = 99))]
    issue_number: Option<u32>,
    /// 卷期标签完全匹配，例如第十七、十八期。
    issue_label: Option<String>,
    /// 指定某份扫描资源的 UUID。
    resource_id: Option<String>,
    /// 默认返回精确总数。设为 false 时 total 为 null，可用 has_more 翻页。
    #[serde(default = "yes")]
    include_total: bool,
    #[serde(default)]
    sort: Sort,
    #[serde(default = "first_page")]
    #[schemars(range(min = 1, max = MAX_PAGE))]
    page: u32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum TermInput {
    Bare(String),
    Scoped(Term),
}

fn search_text<'a>(text: &'a str, name: &str) -> Result<&'a str, ToolError> {
    let text = text.trim();
    if text.is_empty()
        || text.contains('\0')
        || text.chars().take(MAX_TERM_CHARS + 1).count() > MAX_TERM_CHARS
    {
        return Err(ToolError::invalid(format!(
            "{name} 须包含 1–{MAX_TERM_CHARS} 个字符，且不能含 NUL"
        )));
    }
    Ok(text)
}

fn read_terms(terms: Vec<TermInput>) -> Result<Vec<Term>, ToolError> {
    terms
        .into_iter()
        .map(|term| {
            let mut term = match term {
                TermInput::Bare(text) => Term { text, field: None },
                TermInput::Scoped(term) => term,
            };
            term.text = search_text(&term.text, "terms 和 exclude 的词条")?.to_owned();
            Ok(term)
        })
        .collect()
}

fn yes() -> bool {
    true
}

fn first_page() -> u32 {
    1
}

impl SearchInput {
    pub fn key(self) -> Result<Request, ToolError> {
        let query = self
            .query
            .as_deref()
            .map(|text| search_text(text, "query"))
            .transpose()?;
        let criteria = Criteria::with_query(
            query,
            self.start_date.as_deref().unwrap_or_default(),
            self.end_date.as_deref().unwrap_or_default(),
            self.sort,
        )
        .map_err(ToolError::invalid)?;
        if self.start_date.is_some() != self.end_date.is_some()
            || self
                .start_date
                .as_ref()
                .is_some_and(|date| date.trim().is_empty())
            || self
                .end_date
                .as_ref()
                .is_some_and(|date| date.trim().is_empty())
        {
            return Err(ToolError::invalid("日期须成对传入且格式为 YYYY-MM-DD"));
        }
        if !(1..=MAX_PAGE).contains(&self.page) {
            return Err(ToolError::invalid(format!("page 须在 1–{MAX_PAGE} 之间")));
        }
        if self.terms.len() + self.exclude.len() > 32 {
            return Err(ToolError::invalid("terms 和 exclude 合计最多 32 项"));
        }
        if [self.year_from, self.year_to]
            .into_iter()
            .flatten()
            .any(|year| !(1..=9999).contains(&year))
            || matches!((self.year_from, self.year_to), (Some(from), Some(to)) if from > to)
        {
            return Err(ToolError::invalid(
                "年份须在 1–9999 之间，year_from 不能晚于 year_to",
            ));
        }
        if self.issue_order == Some(0)
            || self
                .issue_number
                .is_some_and(|number| !(1..=99).contains(&number))
        {
            return Err(ToolError::invalid(
                "issue_order 须为正整数，issue_number 须在 1–99 之间",
            ));
        }
        let issue_label = self.issue_label.map(|label| label.trim().to_owned());
        if issue_label
            .as_deref()
            .is_some_and(|label| label.is_empty() || label.contains('\0'))
        {
            return Err(ToolError::invalid("issue_label 不能为空或含 NUL"));
        }
        let resource_id = self
            .resource_id
            .map(|id| {
                uuid::Uuid::parse_str(id.trim())
                    .map(|id| id.to_string())
                    .map_err(|_| ToolError::invalid("resource_id 须为扫描资源 UUID"))
            })
            .transpose()?;
        let filters = Filters {
            terms: read_terms(self.terms)?,
            operator: self.operator,
            exclude: read_terms(self.exclude)?,
            year_from: self.year_from,
            year_to: self.year_to,
            issue_order: self.issue_order,
            issue_number: self.issue_number,
            issue_label,
            resource_id,
        };
        if criteria.query().is_empty()
            && criteria.dates().0.is_none()
            && filters.terms.is_empty()
            && filters.exclude.is_empty()
            && [filters.year_from, filters.year_to] == [None, None]
            && filters.issue_order.is_none()
            && filters.issue_number.is_none()
            && filters.issue_label.is_none()
            && filters.resource_id.is_none()
        {
            return Err(ToolError::invalid("请提供 query、terms 或卷期筛选条件"));
        }
        Ok(Request {
            key: SearchKey {
                criteria,
                page: self.page,
            },
            filters,
            include_total: self.include_total,
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArticleInput {
    /// search_periodicals 返回的文章 ID。红旗本地库的 ID 可跨会话使用。
    pub article_id: String,
    /// 清洗后正文从零开始的 Unicode 标量偏移。可使用 read_offset 或 next_offset。正文非空时，offset 大于或等于 total_chars 即越界。
    #[serde(default)]
    offset: usize,
    /// 本次最多返回的 Unicode 字符数。
    #[serde(default = "default_chars")]
    #[schemars(range(min = 1, max = MAX_CHARS))]
    max_chars: usize,
}

fn default_chars() -> usize {
    6_000
}

#[derive(Clone, Debug, Serialize)]
pub struct ToolError {
    code: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_seconds: Option<u64>,
}

impl ToolError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retry_after_seconds: None,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_query", message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new("upstream_unavailable", message)
    }

    pub fn limited(wait: Duration) -> Self {
        let seconds = wait
            .as_secs()
            .saturating_add(u64::from(wait.subsec_nanos() != 0));
        Self {
            code: "rate_limited",
            message: if seconds == 0 {
                "JOJO 搜索限流，请显式重试".into()
            } else {
                format!("JOJO 搜索限流，请约 {seconds} 秒后显式重试")
            },
            retry_after_seconds: Some(seconds),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
struct Provenance {
    dataset_id: Option<String>,
    item_id: Option<String>,
    document_id: Option<String>,
    source: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, JsonSchema)]
struct Metadata {
    title: String,
    publication: String,
    date: Option<String>,
    edition: Option<u32>,
    original_url: Option<String>,
    pdf_url: Option<String>,
    citation_markdown: String,
    provenance: Provenance,
    #[serde(skip_serializing_if = "Option::is_none")]
    journal: Option<crate::search::JournalCitation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pdf_start_page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pdf_end_page: Option<u32>,
}

impl Metadata {
    fn from_article(article: &Article) -> Self {
        fn clean(value: Option<&str>) -> Option<String> {
            let value = citation::single_line(value?, "");
            (!value.is_empty()).then_some(value)
        }

        Self {
            title: citation::title(article),
            publication: citation::publication(article),
            date: article.date().map(|date| date.to_string()),
            edition: article.edition(),
            original_url: citation::original_url(article),
            pdf_url: citation::pdf_url(article),
            citation_markdown: citation::markdown_without_missing_date(article),
            journal: article.journal.clone(),
            pdf_start_page: article
                .journal
                .as_ref()
                .and_then(|journal| journal.pdf_page),
            pdf_end_page: article
                .journal
                .as_ref()
                .and_then(|journal| journal.pdf_end_page),
            provenance: Provenance {
                dataset_id: clean(article.dataset_id.as_deref()),
                item_id: clean(article.item_id.as_deref()),
                document_id: clean(article.document_id.as_deref()),
                source: clean(article.source.as_deref()),
            },
        }
    }
}

#[derive(Serialize, JsonSchema)]
struct ArticleFields {
    article_id: String,
    #[serde(flatten)]
    metadata: Metadata,
}

#[derive(Serialize, JsonSchema)]
struct Summary {
    #[serde(flatten)]
    article: ArticleFields,
    snippet: String,
    matched_fields: Vec<Field>,
    snippet_source: Option<Field>,
    matches: Vec<Evidence>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum SearchStatus {
    Ok,
    NoResults,
    PageOutOfRange,
    EmptyPage,
}

#[derive(Serialize, JsonSchema)]
pub struct SearchOutput {
    backend: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<&'static str>,
    page: u32,
    page_size: u32,
    total: Option<u64>,
    total_exact: bool,
    has_more: bool,
    status: SearchStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'static str>,
    search_arguments: SearchArguments,
    results: Vec<Summary>,
}

#[derive(Serialize, JsonSchema)]
struct SearchArguments {
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_date: Option<String>,
    sort: Sort,
    page: u32,
    #[serde(skip_serializing_if = "is_true")]
    include_total: bool,
    #[serde(flatten)]
    filters: Filters,
}

fn is_true(value: &bool) -> bool {
    *value
}

impl From<&Request> for SearchArguments {
    fn from(request: &Request) -> Self {
        let key = &request.key;
        let query = key.criteria.query();
        let (start, end) = key.criteria.dates();
        Self {
            query: (!query.is_empty()).then(|| query.to_owned()),
            start_date: start.map(str::to_owned),
            end_date: end.map(str::to_owned),
            sort: key.criteria.sort(),
            page: key.page,
            include_total: request.include_total,
            filters: request.filters.clone(),
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct ArticleOutput {
    #[serde(flatten)]
    article: ArticleFields,
    content: String,
    content_available: bool,
    next_offset: Option<usize>,
    has_more: bool,
    total_chars: usize,
    range_start: Option<usize>,
    range_end: Option<usize>,
    status: ArticleStatus,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ArticleStatus {
    Ok,
    EndOfArticle,
    MissingContent,
    OffsetOutOfRange,
}
pub struct Record {
    pub id: String,
    metadata: Metadata,
    content: String,
}

fn clean_content(article: &Article) -> String {
    let content = citation::plain_text(article.content.as_deref().unwrap_or_default());
    if content.trim().is_empty() {
        String::new()
    } else {
        content
    }
}

impl Record {
    pub fn from_local_article(article: &Article) -> Option<Self> {
        article.journal.as_ref()?;
        Some(Self {
            id: article.item_id.clone()?,
            metadata: Metadata::from_article(article),
            content: clean_content(article),
        })
    }

    fn fields(&self) -> ArticleFields {
        ArticleFields {
            article_id: self.id.clone(),
            metadata: self.metadata.clone(),
        }
    }

    pub fn read(&self, input: ArticleInput) -> Result<ArticleOutput, ToolError> {
        if !(1..=MAX_CHARS).contains(&input.max_chars) {
            return Err(ToolError::invalid(format!(
                "max_chars 须在 1–{MAX_CHARS} 之间"
            )));
        }
        let total_chars = self.content.chars().count();
        let range = (input.offset < total_chars).then(|| {
            input.offset
                ..input
                    .offset
                    .saturating_add(input.max_chars)
                    .min(total_chars)
        });
        let content = range
            .as_ref()
            .map(|range| {
                let mut chars = self.content.char_indices();
                let bytes = chars
                    .nth(range.start)
                    .map_or(self.content.len(), |(byte, _)| byte)
                    ..chars
                        .nth(range.len() - 1)
                        .map_or(self.content.len(), |(byte, _)| byte);
                self.content[bytes].to_owned()
            })
            .unwrap_or_default();
        let next_offset = range
            .as_ref()
            .filter(|range| range.end < total_chars)
            .map(|range| range.end);
        let status = if total_chars == 0 {
            ArticleStatus::MissingContent
        } else if range.is_none() {
            ArticleStatus::OffsetOutOfRange
        } else if next_offset.is_none() {
            ArticleStatus::EndOfArticle
        } else {
            ArticleStatus::Ok
        };
        Ok(ArticleOutput {
            article: self.fields(),
            content,
            content_available: range.is_some(),
            next_offset,
            has_more: next_offset.is_some(),
            total_chars,
            range_start: range.as_ref().map(|range| range.start),
            range_end: range.as_ref().map(|range| range.end),
            status,
        })
    }
}

pub struct StoredPage {
    pub output: Arc<SearchOutput>,
    pub articles: Vec<Arc<Record>>,
}

impl StoredPage {
    pub fn new<'a>(
        request: &Request,
        result: Page,
        cached: impl Iterator<Item = &'a Arc<Record>> + Clone,
    ) -> Self {
        let has_more = result.has_next(request.key.page);
        let local = result.local;
        let mut articles = Vec::<Arc<Record>>::new();
        let mut results = Vec::new();
        for article in result.results.into_iter().take(PAGE_SIZE as usize) {
            let metadata = Metadata::from_article(&article);
            let content = clean_content(&article);
            let matches_article =
                |record: &&Arc<Record>| record.metadata == metadata && record.content == content;
            let record = cached
                .clone()
                .find(matches_article)
                .cloned()
                .or_else(|| articles.iter().find(matches_article).cloned())
                .unwrap_or_else(|| {
                    Arc::new(
                        Record::from_local_article(&article).unwrap_or_else(|| Record {
                            id: uuid::Uuid::new_v4().to_string(),
                            metadata,
                            content,
                        }),
                    )
                });
            let snippet = summary_text(&article, &record.content);
            results.push(Summary {
                article: record.fields(),
                snippet,
                matched_fields: Vec::new(),
                snippet_source: None,
                matches: Vec::new(),
            });
            articles.push(record);
        }
        Self {
            output: Arc::new(SearchOutput::new(
                request,
                local,
                Some(result.total),
                has_more,
                results,
            )),
            articles,
        }
    }
}

impl SearchOutput {
    pub fn from_local(request: &Request, page: &SearchPage) -> Self {
        let results = page
            .hits
            .iter()
            .map(|hit| Summary {
                article: ArticleFields {
                    article_id: hit
                        .article
                        .item_id
                        .clone()
                        .expect("local search result has an ID"),
                    metadata: Metadata::from_article(&hit.article),
                },
                snippet: limit_snippet(&citation::single_line(&hit.excerpt.snippet, "")),
                matched_fields: hit.excerpt.matched_fields.clone(),
                snippet_source: hit.excerpt.snippet_source,
                matches: hit.excerpt.matches.clone(),
            })
            .collect();
        Self::new(request, true, page.total, page.has_more, results)
    }

    fn new(
        request: &Request,
        local: bool,
        total: Option<u64>,
        has_more: bool,
        results: Vec<Summary>,
    ) -> Self {
        let page = request.key.page;
        let (status, message) = if !results.is_empty() {
            (SearchStatus::Ok, None)
        } else if total == Some(0) || page == 1 {
            (
                SearchStatus::NoResults,
                Some("未找到文章。可缩小词条限制、改用 operator=any 或扩大卷期范围。"),
            )
        } else if total.is_some() {
            (
                SearchStatus::PageOutOfRange,
                Some("该页超出范围。可按 total 和 page_size 确定末页。"),
            )
        } else {
            (
                SearchStatus::EmptyPage,
                Some("该页为空。可回到前页，或用 include_total=true 查询总数。"),
            )
        };
        Self {
            backend: if local { "redflag_sqlite" } else { "jojo" },
            coverage: local
                .then_some("1958–1976 年，按和谐历史档案馆已录入篇目。日期范围筛选到卷期年份。"),
            page,
            page_size: PAGE_SIZE,
            total,
            total_exact: total.is_some(),
            has_more,
            status,
            message,
            search_arguments: request.into(),
            results,
        }
    }
}

fn summary_text(article: &Article, content: &str) -> String {
    let snippet = article
        .highlights
        .iter()
        .flatten()
        .map(|value| citation::single_line(&value.replace("<mark>", "").replace("</mark>", ""), ""))
        .find(|value| !value.is_empty());
    limit_snippet(snippet.as_deref().unwrap_or(content))
}

fn limit_snippet(text: &str) -> String {
    let mut chars = text
        .split_whitespace()
        .enumerate()
        .flat_map(|(index, word)| (index != 0).then_some(' ').into_iter().chain(word.chars()));
    let mut output: String = chars.by_ref().take(SNIPPET_CHARS).collect();
    if chars.next().is_some() {
        output.pop();
        output.push('…');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn search(args: Value) -> Result<Request, ToolError> {
        serde_json::from_value::<SearchInput>(args).unwrap().key()
    }

    #[test]
    fn validates_query_terms_and_issue_label_before_sqlite() {
        let max = "海".repeat(MAX_TERM_CHARS);
        let accepted = search(json!({"query":format!(" {max}  "), "terms":[max]})).unwrap();
        assert_eq!(
            accepted.key.criteria.query(),
            accepted.filters.terms[0].text
        );
        assert_eq!(
            accepted.key.criteria.query().chars().count(),
            MAX_TERM_CHARS
        );
        for invalid in [
            "海".repeat(MAX_TERM_CHARS + 1),
            "海\0风".to_owned(),
            "  ".to_owned(),
        ] {
            for args in [
                json!({"query":invalid}),
                json!({"terms":[invalid]}),
                json!({"query":"海风","exclude":[{"text":invalid,"field":"title"}]}),
            ] {
                assert_eq!(search(args).unwrap_err().code, "invalid_query");
            }
        }
        assert_eq!(
            search(json!({"issue_label":"第一\0期"})).unwrap_err().code,
            "invalid_query"
        );
        let issue = search(json!({"issue_label":" 第一 期 "})).unwrap();
        assert_eq!(issue.filters.issue_label.as_deref(), Some("第一 期"));
    }

    fn local_article(content: &str) -> Value {
        json!({
            "itemId":"hq:test",
            "title":"测试文章",
            "content":content,
            "journal":{"year":1964,"issue":"第一期","authors":"","source_url":"https://example.org/article"}
        })
    }

    #[test]
    fn treats_cleaned_whitespace_as_missing_in_direct_reads_and_cached_records() {
        let value = local_article("\x1b[31m \r\n\t\u{3000}");
        let article = serde_json::from_value(value.clone()).unwrap();
        let cold = Arc::new(Record::from_local_article(&article).unwrap());
        let request = search(json!({"query":"测试文章"})).unwrap();
        let page = serde_json::from_value(json!({"total":1,"results":[value]})).unwrap();
        let stored = StoredPage::new(&request, page, std::iter::once(&cold));
        assert!(Arc::ptr_eq(&cold, &stored.articles[0]));
        let output = stored.articles[0]
            .read(ArticleInput {
                article_id: cold.id.clone(),
                offset: 0,
                max_chars: 8,
            })
            .unwrap();
        assert!(matches!(output.status, ArticleStatus::MissingContent));
        assert_eq!(output.total_chars, 0);
        assert!(output.content.is_empty());
        assert!(!output.content_available);
    }

    #[test]
    fn rejects_offsets_at_or_beyond_length_and_marks_last_nonempty_chunk() {
        let article = serde_json::from_value(local_article("甲🦀")).unwrap();
        let record = Record::from_local_article(&article).unwrap();
        let read = |offset| {
            record
                .read(ArticleInput {
                    article_id: record.id.clone(),
                    offset,
                    max_chars: 1,
                })
                .unwrap()
        };
        let last = read(1);
        assert!(matches!(last.status, ArticleStatus::EndOfArticle));
        assert!(last.content_available);
        assert_eq!(last.content, "🦀");
        assert_eq!((last.range_start, last.range_end), (Some(1), Some(2)));
        assert!(!last.has_more);
        assert_eq!(last.next_offset, None);
        for offset in [2, 3, usize::MAX] {
            let result = read(offset);
            assert!(matches!(result.status, ArticleStatus::OffsetOutOfRange));
            assert_eq!(result.total_chars, 2);
            assert!(!result.content_available);
            assert!(result.content.is_empty());
            assert_eq!(
                (result.range_start, result.range_end, result.next_offset),
                (None, None, None)
            );
        }
    }
}
