mod evidence;
mod query;
#[cfg(test)]
mod tests;

pub use evidence::{Evidence, Excerpt};
pub use query::{Field, Filters, Operator, Request, Term};

use crate::search::{Article, JournalCitation, MAX_PAGE, PAGE_SIZE, Page, SearchError, SearchKey};
use evidence::Markers;
use query::{Bindings, Query};
use reqwest::Url;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, functions::FunctionFlags, params_from_iter,
};
use std::{
    collections::VecDeque,
    fs,
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub fn database_path() -> PathBuf {
    if let Some(value) = std::env::var_os("REDFLAG_DATABASE").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|parent| parent.join("redflag.sqlite3")))
        .unwrap_or_else(|| PathBuf::from("redflag.sqlite3"))
}

pub fn search(path: &Path, key: &SearchKey) -> Result<Page, SearchError> {
    let db = open(path)?;
    (|| {
        let snapshot = db.unchecked_transaction()?;
        let query = Query::new(key, &Filters::default());
        let total = query.count(&snapshot)?;
        let results = if u64::from(offset(key.page)) >= total {
            Vec::new()
        } else {
            let ids = query.page_ids(&snapshot, key.page, PAGE_SIZE)?;
            classic_results(&snapshot, path, &query, &ids)?
        };
        Ok(Page {
            total,
            results,
            local: true,
        })
    })()
    .map_err(sql_error)
}

fn open(path: &Path) -> Result<Connection, SearchError> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| SearchError::Local(format!("无法打开 {}（{error}）", path.display())))
}

fn article_columns(body: &str) -> String {
    format!(
        "a.id, a.article_id, a.resource_id, a.title, {body}, a.year, a.issue, a.authors, a.pdf_page, a.printed_page, a.scan_url, a.pdf_end_page"
    )
}

fn scan_projection(db: &Connection) -> rusqlite::Result<(&'static str, &'static str)> {
    let has_filename: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('issue') WHERE name = 'scan_filename')",
        [],
        |row| row.get(0),
    )?;
    Ok(if has_filename {
        (
            "i.scan_filename",
            "LEFT JOIN issue i ON i.id = a.resource_id",
        )
    } else {
        ("NULL", "")
    })
}

pub fn article(path: &Path, id: &str) -> Result<Option<Article>, SearchError> {
    let db = open(path)?;
    let snapshot = db.unchecked_transaction().map_err(sql_error)?;
    let (filename, issue_join) = scan_projection(&snapshot).map_err(sql_error)?;
    let scans = scans_directory(path);
    let sql = format!(
        "SELECT {}, NULL, {filename} FROM article a {issue_join} WHERE a.id = ?1",
        article_columns("a.body")
    );
    snapshot
        .query_row(&sql, [id], |row| decode(row, scans.as_deref()))
        .optional()
        .map_err(sql_error)
}

fn offset(page: u32) -> u32 {
    (page - 1) * PAGE_SIZE
}

fn sql_error(error: rusqlite::Error) -> SearchError {
    SearchError::Local(error.to_string())
}

fn page_cte(args: &mut Bindings, ids: &[i64]) -> String {
    let rows = ids
        .iter()
        .enumerate()
        .map(|(order, id)| {
            let arg = args.bind(*id);
            format!("({arg}, {order})")
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("WITH page_ids(rid, position) AS (VALUES {rows})")
}

const PAGE_ROWS: &str = "FROM page_ids p CROSS JOIN article a ON a.rowid = p.rid";

fn classic_results(
    db: &Connection,
    path: &Path,
    query: &Query,
    ids: &[i64],
) -> rusqlite::Result<Vec<Article>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = Bindings::default();
    let mut cte = page_cte(&mut args, ids);
    let (join, snippet) = if let Some(expr) = &query.display_fts {
        let arg = args.bind(expr.clone());
        cte.push_str(&format!(
            ", excerpts AS MATERIALIZED (SELECT p.rid, snippet(article_fts, 1, '<mark>', '</mark>', '…', 30) text \
             FROM page_ids p CROSS JOIN article_fts ON article_fts.rowid = p.rid WHERE article_fts MATCH {arg})"
        ));
        ("LEFT JOIN excerpts e ON e.rid = p.rid", "e.text".to_owned())
    } else if let Some(term) = query.short_terms.first() {
        let text = &term.text;
        let arg = args.bind(text.clone());
        let hit = if text.bytes().any(|ch| ch.is_ascii_alphabetic()) {
            format!("instr(lower(a.body), lower({arg}))")
        } else {
            format!("instr(a.body, {arg})")
        };
        (
            "",
            format!("CASE WHEN {hit} > 0 THEN substr(a.body, max(1, {hit} - 36), 100) END"),
        )
    } else {
        ("", "NULL".to_owned())
    };
    let (filename, issue_join) = scan_projection(db)?;
    let scans = scans_directory(path);
    let mut stmt = db.prepare(&format!(
        "{cte} SELECT {}, {snippet}, {filename} {PAGE_ROWS} {join} {issue_join} ORDER BY p.position",
        article_columns("a.body")
    ))?;
    stmt.query_map(params_from_iter(&args.0), |row| {
        decode(row, scans.as_deref())
    })?
    .collect()
}

pub struct Hit {
    pub article: Article,
    pub excerpt: Excerpt,
}

pub struct SearchPage {
    pub total: Option<u64>,
    pub has_more: bool,
    pub hits: Vec<Hit>,
}

fn mcp_results(
    db: &Connection,
    path: &Path,
    query: Query,
    ids: &[i64],
) -> rusqlite::Result<Vec<Hit>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = Bindings::default();
    let mut cte = page_cte(&mut args, ids);
    let markers = Markers::new();
    let fallback = if query.short_terms.is_empty() {
        "redflag_excerpt(NULL, NULL, NULL, NULL, NULL, NULL, NULL)"
    } else {
        "redflag_excerpt(a.title, a.authors, a.body, NULL, NULL, NULL, NULL)"
    };
    let (join, excerpt) = if let Some(expr) = query.display_fts {
        let arg = args.bind(expr);
        let start = args.bind(markers.open.clone());
        let end = args.bind(markers.close.clone());
        cte.push_str(&format!(
            ", excerpts AS MATERIALIZED (SELECT p.rid, redflag_excerpt(article_fts.title, article_fts.authors, article_fts.body, \
             highlight(article_fts, 0, {start}, {end}), highlight(article_fts, 2, {start}, {end}), \
             highlight(article_fts, 1, {start}, {end}), snippet(article_fts, 1, {start}, {end}, '…', 30)) excerpt \
             FROM page_ids p CROSS JOIN article_fts ON article_fts.rowid = p.rid WHERE article_fts MATCH {arg})"
        ));
        (
            "LEFT JOIN excerpts e ON e.rid = p.rid",
            format!("coalesce(e.excerpt, {fallback})"),
        )
    } else {
        ("", fallback.to_owned())
    };
    evidence::register(db, query.short_terms, markers)?;
    let (filename, issue_join) = scan_projection(db)?;
    let scans = scans_directory(path);
    let mut stmt = db.prepare(&format!(
        "{cte} SELECT {}, NULL, {filename}, {excerpt} \
         {PAGE_ROWS} {join} {issue_join} ORDER BY p.position",
        article_columns("NULL")
    ))?;
    stmt.query_map(params_from_iter(&args.0), |row| {
        let excerpt = serde_json::from_str(&row.get::<_, String>(14)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                14,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
        Ok(Hit {
            article: decode(row, scans.as_deref())?,
            excerpt,
        })
    })?
    .collect()
}

#[derive(PartialEq, Eq)]
struct FileVersion {
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

impl FileVersion {
    fn get(path: &Path) -> Result<Self, SearchError> {
        (|| {
            let meta = fs::metadata(path)?;
            Ok(Self {
                len: meta.len(),
                modified: meta.modified()?,
                created: meta.created().ok(),
            })
        })()
        .map_err(|error: std::io::Error| {
            SearchError::Local(format!("无法检查 {}（{error}）", path.display()))
        })
    }
}

#[derive(PartialEq, Eq)]
struct CorpusVersion {
    file: FileVersion,
    revision: Option<String>,
    scan_layout: Option<String>,
}

#[derive(PartialEq, Eq)]
struct CountKey {
    query: String,
    dates: (Option<String>, Option<String>),
    filters: Filters,
}

impl From<&Request> for CountKey {
    fn from(request: &Request) -> Self {
        let (start, end) = request.key.criteria.dates();
        Self {
            query: request.key.criteria.query().into(),
            dates: (start.map(str::to_owned), end.map(str::to_owned)),
            filters: request.filters.clone(),
        }
    }
}

const CACHE_TTL: Duration = Duration::from_secs(15 * 60);

pub struct LocalSearch {
    path: PathBuf,
    version: Option<CorpusVersion>,
    totals: VecDeque<(CountKey, u64)>,
    pages: VecDeque<(Request, Instant, Arc<SearchPage>)>,
}

impl LocalSearch {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            version: None,
            totals: VecDeque::new(),
            pages: VecDeque::new(),
        }
    }

    pub fn search(&mut self, request: &Request) -> Result<Arc<SearchPage>, SearchError> {
        let file = FileVersion::get(&self.path)?;
        let db = open(&self.path)?;
        db.create_scalar_function(
            "issue_has_number",
            2,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| Ok(query::issue_has_number(&ctx.get::<String>(0)?, ctx.get(1)?)),
        )
        .map_err(sql_error)?;
        let snapshot = db.unchecked_transaction().map_err(sql_error)?;
        let (revision, scan_layout) = snapshot
            .query_row(
                "SELECT (SELECT value FROM corpus WHERE key = 'revision'),
                        (SELECT value FROM corpus WHERE key = 'scan_layout_version')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(sql_error)?;
        let version = CorpusVersion {
            file,
            revision,
            scan_layout,
        };
        if FileVersion::get(&self.path)? != version.file {
            return Err(SearchError::Local("语料库刚刚更新，请重试查询".into()));
        }
        if self.version.as_ref() != Some(&version) {
            self.version = Some(version);
            self.totals.clear();
            self.pages.clear();
        }
        self.pages
            .retain(|(_, inserted, _)| inserted.elapsed() < CACHE_TTL);
        if let Some((_, _, page)) = self.pages.iter().find(|(key, _, _)| key == request) {
            return Ok(Arc::clone(page));
        }

        let query = Query::new(&request.key, &request.filters);
        let page = request.key.page;
        let start = u64::from(offset(page));
        let total = if request.include_total {
            let key = CountKey::from(request);
            let value = match self.totals.iter().find(|(stored, _)| stored == &key) {
                Some((_, value)) => *value,
                None => {
                    let value = query.count(&snapshot).map_err(sql_error)?;
                    if self.totals.len() == 64 {
                        self.totals.pop_front();
                    }
                    self.totals.push_back((key, value));
                    value
                }
            };
            Some(value)
        } else {
            None
        };
        let mut ids = if total.is_some_and(|count| start >= count) {
            Vec::new()
        } else {
            let limit = PAGE_SIZE + u32::from(total.is_none());
            query.page_ids(&snapshot, page, limit).map_err(sql_error)?
        };
        let has_more = page < MAX_PAGE
            && total.map_or(ids.len() > PAGE_SIZE as usize, |count| {
                start + u64::from(PAGE_SIZE) < count
            });
        ids.truncate(PAGE_SIZE as usize);
        let hits = mcp_results(&snapshot, &self.path, query, &ids).map_err(sql_error)?;
        let result = Arc::new(SearchPage {
            total,
            has_more,
            hits,
        });
        if self.pages.len() == 32 {
            self.pages.pop_front();
        }
        self.pages
            .push_back((request.clone(), Instant::now(), Arc::clone(&result)));
        Ok(result)
    }
}

fn scans_directory(database: &Path) -> Option<PathBuf> {
    std::path::absolute(database)
        .ok()?
        .parent()
        .map(|parent| parent.join("scans"))
}

fn safe_scan_filename(name: &str) -> bool {
    name.ends_with(".pdf")
        && !name.contains("..")
        && !name
            .chars()
            .any(|ch| ch.is_control() || "/\\:<>|\"?*".contains(ch))
        && Path::new(name)
            .components()
            .eq([Component::Normal(name.as_ref())])
}

fn scan_url(
    scans: &Path,
    filename: Option<&str>,
    resource: &str,
    page: Option<u32>,
) -> Option<String> {
    let named = filename
        .filter(|name| safe_scan_filename(name))
        .map(|name| scans.join(name));
    let file = named.filter(|path| path.is_file()).or_else(|| {
        if resource.len() != 36 || uuid::Uuid::parse_str(resource).is_err() {
            return None;
        }
        let path = scans.join(format!("{resource}.pdf"));
        path.is_file().then_some(path)
    })?;
    let mut url = Url::from_file_path(file).ok()?;
    if let Some(page) = page {
        url.set_fragment(Some(&format!("page={page}")));
    }
    Some(url.into())
}

fn decode(row: &Row<'_>, scans: Option<&Path>) -> rusqlite::Result<Article> {
    let id: String = row.get(0)?;
    let article_id: String = row.get(1)?;
    let resource: String = row.get(2)?;
    let pdf_page: Option<u32> = row.get(8)?;
    let filename: Option<String> = row.get(13)?;
    let local_scan_url =
        scans.and_then(|folder| scan_url(folder, filename.as_deref(), &resource, pdf_page));
    let journal = JournalCitation {
        year: row.get(5)?,
        issue: row.get(6)?,
        authors: row.get(7)?,
        pdf_page,
        pdf_end_page: row.get(11)?,
        printed_page: row.get(9)?,
        source_url: format!("https://banned-historical-archives.github.io/articles/{article_id}"),
        scan_url: row.get(10)?,
        local_scan_url,
    };
    Ok(Article {
        title: row.get(3)?,
        content: row.get(4)?,
        date: None,
        source: Some("红旗".into()),
        dataset_id: Some("hq".into()),
        item_id: Some(id),
        document_id: Some(resource),
        title_highlights: None,
        highlights: row.get::<_, Option<String>>(12)?.map(|text| vec![text]),
        metadata: None,
        journal: Some(journal),
    })
}
