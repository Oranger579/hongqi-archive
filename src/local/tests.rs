use super::*;
use crate::search::{Criteria, Sort};
use rusqlite::params;

struct Fixture(PathBuf);

fn fixture_schema() -> &'static str {
    include_str!("../../import_redflag.py")
        .split_once("SCHEMA = \"\"\"")
        .unwrap()
        .1
        .split_once("\"\"\"")
        .unwrap()
        .0
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self(
            std::env::temp_dir().join(format!("redflag-test-{}.sqlite3", uuid::Uuid::new_v4())),
        );
        let db = Connection::open(&fixture.0).unwrap();
        db.execute_batch(fixture_schema()).unwrap();
        db.execute("INSERT INTO corpus VALUES ('revision', 'fixture-v1')", [])
            .unwrap();
        db.execute_batch(
            "INSERT INTO issue (id, year, label, issue_order, scan_source)
            VALUES ('regular', 1964, '第十五、六期', 15, NULL),
            ('supplement', 1964, '增刊第一号', 101, NULL);",
        )
        .unwrap();
        for row in [
            ("one", "独见题名", "", "无关的正文"),
            ("two", "另一题名", "独见作者", "无关的正文"),
            (
                "three",
                "甲",
                "",
                "\x1b[31m甲🦀\t甲\r\n全民国家在这里，苏联以及A\"B。",
            ),
            ("four", "乙", "", "全民国家和赫鲁晓夫"),
            ("five", "丙", "", "苏联和赫鲁晓夫以及uS"),
            ("six", "增刊空篇", "", ""),
        ] {
            let (issue, order, resource) = if row.0 == "six" {
                ("增刊第一号", 101, "supplement")
            } else {
                ("第十五、六期", 15, "regular")
            };
            db.execute("INSERT INTO article VALUES (?1, ?1, ?7, ?2, ?4, 1964, ?5, ?6, ?3, 3, 5, NULL, NULL)",
                params![row.0, row.1, row.2, row.3, issue, order, resource]).unwrap();
        }
        db.execute(
            "INSERT INTO article_fts(article_fts) VALUES ('rebuild')",
            [],
        )
        .unwrap();
        fixture
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

const SCAN_TEST_RESOURCE: &str = "df78068b-6767-4c57-a5ba-5f2608fdba3c";
const SCAN_TEST_NAME: &str = "1964年第01期.pdf";

struct ScanFixture(PathBuf);

impl ScanFixture {
    fn new() -> Self {
        fs::create_dir_all("target").unwrap();
        let dir = Path::new("target").join(format!("redflag-scan-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let fixture = Self(dir);
        fs::create_dir(fixture.0.join("scans")).unwrap();
        let db = Connection::open(fixture.database()).unwrap();
        db.execute("PRAGMA foreign_keys = ON", []).unwrap();
        db.execute_batch(fixture_schema()).unwrap();
        db.execute(
            "INSERT INTO issue VALUES (?1, 1964, '第一期', 1, NULL, ?2)",
            params![SCAN_TEST_RESOURCE, SCAN_TEST_NAME],
        )
        .unwrap();
        db.execute(
            "INSERT INTO article VALUES ('local-id', 'upstream-id', ?1, '标题', '测试正文', 1964,
            '第一期', 1, '', 3, 5, NULL, 'https://example.org/archive.pdf#page=3')",
            [SCAN_TEST_RESOURCE],
        )
        .unwrap();
        db.execute(
            "INSERT INTO article_fts(article_fts) VALUES ('rebuild')",
            [],
        )
        .unwrap();
        fixture
    }

    fn database(&self) -> PathBuf {
        self.0.join("fixture.sqlite3")
    }

    fn add_scan(&self, filename: &str) -> PathBuf {
        let path = self.0.join("scans").join(filename);
        fs::write(&path, b"%PDF-test").unwrap();
        std::path::absolute(path).unwrap()
    }
}

impl Drop for ScanFixture {
    fn drop(&mut self) {
        let scans = self.0.join("scans");
        if let Ok(entries) = fs::read_dir(&scans) {
            for entry in entries.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        }
        let _ = fs::remove_dir(scans);
        let _ = fs::remove_file(self.0.join("evil.pdf"));
        let _ = fs::remove_file(self.database());
        let _ = fs::remove_dir(&self.0);
    }
}

fn check_local_pdf(article: &Article, path: &Path) {
    let journal = article.journal.as_ref().unwrap();
    let url = Url::parse(journal.local_scan_url.as_deref().unwrap()).unwrap();
    assert_eq!(url.scheme(), "file");
    assert_eq!(url.fragment(), Some("page=3"));
    assert_eq!(url.to_file_path().unwrap(), path);
    assert_eq!(
        journal.scan_url.as_deref(),
        Some("https://example.org/archive.pdf#page=3")
    );
}

#[test]
fn chinese_scan_names_produce_file_urls_in_all_local_entry_points() {
    let fixture = ScanFixture::new();
    let path = fixture.add_scan(SCAN_TEST_NAME);
    assert_eq!(
        scans_directory(Path::new("redflag.sqlite3")).unwrap(),
        std::env::current_dir().unwrap().join("scans")
    );
    let database = fixture.database();
    assert!(database.is_relative());
    let req = request(Some("测试正文"), Filters::default());
    check_local_pdf(&search(&database, &req.key).unwrap().results[0], &path);
    let mcp = LocalSearch::new(database.clone()).search(&req).unwrap();
    check_local_pdf(&mcp.hits[0].article, &path);
    check_local_pdf(&article(&database, "local-id").unwrap().unwrap(), &path);
}

#[test]
fn rejects_unsafe_scan_paths_and_falls_back_to_resource_uuid() {
    let fixture = ScanFixture::new();
    let database = fixture.database();
    let db = Connection::open(&database).unwrap();
    for invalid in [
        "../evil.pdf",
        "foo\\evil.pdf",
        "foo..bar.pdf",
        "E:evil.pdf",
        "evil\0.pdf",
        "evil\n.pdf",
        "",
    ] {
        assert!(!safe_scan_filename(invalid), "{invalid:?}");
    }
    fs::write(fixture.0.join("evil.pdf"), b"%PDF-test").unwrap();
    db.execute("UPDATE issue SET scan_filename = '../evil.pdf'", [])
        .unwrap();
    let read = || article(&database, "local-id").unwrap().unwrap();
    assert!(read().journal.unwrap().local_scan_url.is_none());
    let fallback = fixture.add_scan(&format!("{SCAN_TEST_RESOURCE}.pdf"));
    check_local_pdf(&read(), &fallback);
    for filename in [Some("未下载.pdf"), Some(""), None] {
        db.execute("UPDATE issue SET scan_filename = ?1", [filename])
            .unwrap();
        check_local_pdf(&read(), &fallback);
    }
    db.execute("ALTER TABLE issue DROP COLUMN scan_filename", [])
        .unwrap();
    check_local_pdf(&read(), &fallback);
    let req = request(Some("测试正文"), Filters::default());
    check_local_pdf(&search(&database, &req.key).unwrap().results[0], &fallback);
    let mcp = LocalSearch::new(database).search(&req).unwrap();
    check_local_pdf(&mcp.hits[0].article, &fallback);
}

fn request(query: Option<&str>, filters: Filters) -> Request {
    Request {
        key: SearchKey {
            criteria: Criteria::with_query(query, "", "", Sort::Match).unwrap(),
            page: 1,
        },
        filters,
        include_total: true,
    }
}

fn term(text: &str, field: Option<Field>) -> Term {
    Term {
        text: text.into(),
        field,
    }
}

fn ids(page: &SearchPage) -> Vec<&str> {
    page.hits
        .iter()
        .map(|hit| hit.article.item_id.as_deref().unwrap())
        .collect()
}

#[test]
fn local_search_labels_fields_and_uses_clean_text_coordinates() {
    let fixture = Fixture::new();
    let mut search = LocalSearch::new(fixture.0.clone());
    for (query, field) in [("独见题名", Field::Title), ("独见作者", Field::Authors)] {
        let result = search
            .search(&request(Some(query), Filters::default()))
            .unwrap();
        let hit = &result.hits[0];
        assert_eq!(hit.excerpt.matched_fields, [field]);
        assert_eq!(hit.excerpt.snippet_source, Some(field));
        assert_eq!(hit.excerpt.snippet, query);
        assert!(hit.article.content.is_none());
        assert!(hit.excerpt.matches.is_empty());
    }
    let result = search
        .search(&request(Some("全民国家"), Filters::default()))
        .unwrap();
    let hit = result
        .hits
        .iter()
        .find(|hit| hit.article.item_id.as_deref() == Some("three"))
        .unwrap();
    let clean = crate::citation::plain_text(
        article(&fixture.0, "three")
            .unwrap()
            .unwrap()
            .content
            .as_deref()
            .unwrap(),
    );
    let evidence = &serde_json::to_value(&hit.excerpt.matches).unwrap()[0];
    assert_eq!(evidence["match_start"], 8); // 甲, 🦀, 4 spaces, 甲, newline, then 全民国家
    let start = evidence["read_offset"].as_u64().unwrap() as usize;
    let len = evidence["max_chars"].as_u64().unwrap() as usize;
    assert_eq!(
        evidence["text"],
        clean.chars().skip(start).take(len).collect::<String>()
    );
}

#[test]
fn boolean_queries_handle_mixed_terms_fields_exclusion_and_literal_quotes() {
    let fixture = Fixture::new();
    let mut local = LocalSearch::new(fixture.0.clone());
    let mut req = request(
        None,
        Filters {
            terms: vec![term("全民国家", None), term("苏联", Some(Field::Body))],
            ..Filters::default()
        },
    );
    assert_eq!(ids(&local.search(&req).unwrap()), ["three"]);
    req.filters.operator = Operator::Any;
    let page = local.search(&req).unwrap();
    assert_eq!(page.total, Some(3));
    assert_eq!(page.hits.len(), 3);
    assert!(
        page.hits
            .iter()
            .all(|hit| hit.excerpt.matched_fields == [Field::Body])
    );
    req.filters.exclude = vec![
        term("赫鲁晓夫", Some(Field::Body)),
        term("苏联", Some(Field::Title)),
    ];
    assert_eq!(ids(&local.search(&req).unwrap()), ["three"]);

    req.key.criteria = Criteria::new("全民国家", "", "", Sort::Match).unwrap();
    req.filters.terms = vec![term("赫鲁晓夫", None), term("苏联", None)];
    req.filters.exclude.clear();
    assert_eq!(local.search(&req).unwrap().total, Some(2));

    assert_eq!(
        ids(&local
            .search(&request(Some("A\"B"), Filters::default()))
            .unwrap()),
        ["three"]
    );
    assert_eq!(
        ids(&local
            .search(&request(Some("Us"), Filters::default()))
            .unwrap()),
        ["five"]
    );
    let scoped = request(
        None,
        Filters {
            terms: vec![term("独见作者", Some(Field::Title))],
            ..Filters::default()
        },
    );
    assert_eq!(local.search(&scoped).unwrap().total, Some(0));
}

#[test]
fn filters_combined_issues_and_invalidates_cross_page_total_on_revision_change() {
    let fixture = Fixture::new();
    let mut local = LocalSearch::new(fixture.0.clone());
    let mut req = request(
        None,
        Filters {
            issue_number: Some(16),
            year_from: Some(1964),
            ..Filters::default()
        },
    );
    assert_eq!(local.search(&req).unwrap().total, Some(5));
    assert_eq!(local.totals.len(), 1);
    req.key.page = 2;
    let empty = local.search(&req).unwrap();
    assert_eq!(empty.total, Some(5));
    assert!(empty.hits.is_empty());
    assert_eq!(local.totals.len(), 1);

    {
        let db = Connection::open(&fixture.0).unwrap();
        db.execute_batch(
            "UPDATE corpus SET value='fixture-v2' WHERE key='revision';
            DELETE FROM article WHERE id='one';
            INSERT INTO article_fts(article_fts) VALUES ('rebuild');",
        )
        .unwrap();
    }
    req.key.page = 1;
    assert_eq!(local.search(&req).unwrap().total, Some(4));
    assert_eq!(local.totals.len(), 1);
    req.filters.issue_number = None;
    req.filters.issue_order = Some(101);
    assert_eq!(ids(&local.search(&req).unwrap()), ["six"]);
    assert!(!query::issue_has_number("增刊第一号", 1));
    assert!(query::issue_has_number("第十七、十八期", 18));
    assert!(query::issue_has_number("第二十一、二十二期", 22));
}

#[test]
fn matches_all_three_chinese_zero_variants_in_issue_numbers() {
    for zero in ['〇', '零', '○'] {
        let label = format!("第二{zero}、一期");
        assert!(query::issue_has_number(&label, 20));
        assert!(query::issue_has_number(&label, 21));
        assert!(!query::issue_has_number(&label, 2));
        assert!(!query::issue_has_number(&label, 1));
        assert!(query::issue_has_number(&format!("第二十{zero}期"), 20));
    }
}

#[test]
fn classic_results_without_text_returns_body_without_a_snippet() {
    let fixture = Fixture::new();
    let db = open(&fixture.0).unwrap();
    let req = request(
        None,
        Filters {
            year_from: Some(1964),
            ..Filters::default()
        },
    );
    let query = Query::new(&req.key, &req.filters);
    let ids = query.page_ids(&db, 1, 1).unwrap();
    let rows = classic_results(&db, &fixture.0, &query, &ids).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0]
            .content
            .as_deref()
            .is_some_and(|content| !content.is_empty())
    );
    assert!(rows[0].highlights.is_none());
}

#[test]
fn real_archive_legacy_order_matches_original_sql_in_deep_pages() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("redflag.sqlite3");
    if !path.is_file() {
        eprintln!("实库未部署，跳过旧版排序对照");
        return;
    }
    let db = open(&path).unwrap();
    let mut local = LocalSearch::new(path.clone());
    for (query, page, sort, order) in [
        (
            "毛主席",
            101,
            Sort::Match,
            "bm25(article_fts, 6.0, 1.0, 4.0), a.year, a.issue_order",
        ),
        (
            "无产阶级",
            201,
            Sort::Match,
            "bm25(article_fts, 6.0, 1.0, 4.0), a.year, a.issue_order",
        ),
        (
            "毛主席",
            101,
            Sort::TimeDesc,
            "a.year DESC, a.issue_order DESC",
        ),
    ] {
        let sql = format!("SELECT a.id, snippet(article_fts, 1, '<mark>', '</mark>', '…', 30)
            FROM article_fts JOIN article a ON a.rowid = article_fts.rowid WHERE article_fts MATCH ?1
              AND a.year BETWEEN 1958 AND 1976 ORDER BY {order}, a.pdf_page, a.id LIMIT 10 OFFSET ?2");
        let mut stmt = db.prepare(&sql).unwrap();
        let expected: Vec<(String, String)> = stmt
            .query_map(params![format!("\"{query}\""), offset(page)], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let req = Request {
            key: SearchKey {
                criteria: Criteria::new(query, "", "", sort).unwrap(),
                page,
            },
            filters: Filters::default(),
            include_total: true,
        };
        let classic = search(&path, &req.key).unwrap();
        let classic_rows: Vec<_> = classic
            .results
            .iter()
            .map(|row| {
                (
                    row.item_id.clone().unwrap(),
                    row.highlights.as_ref().unwrap()[0].clone(),
                )
            })
            .collect();
        assert_eq!(classic_rows, expected);
        let actual = local.search(&req).unwrap();
        assert_eq!(
            ids(&actual),
            expected
                .iter()
                .map(|row| row.0.as_str())
                .collect::<Vec<_>>()
        );
        assert!(actual.hits.iter().all(|hit| hit.article.content.is_none()));
    }
}
