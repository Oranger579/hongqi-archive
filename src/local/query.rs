use crate::search::{PAGE_SIZE, SearchKey, Sort};
use rmcp::schemars::{self, JsonSchema};
use rusqlite::{Connection, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Title,
    Authors,
    Body,
}

impl Field {
    pub const ALL: [Self; 3] = [Self::Title, Self::Authors, Self::Body];

    fn column(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Authors => "authors",
            Self::Body => "body",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Term {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<Field>,
}

impl Term {
    fn uses_fts(&self) -> bool {
        self.text.chars().take(3).count() == 3
    }

    fn fts(&self) -> String {
        let phrase = format!("\"{}\"", self.text.replace('"', "\"\""));
        match self.field {
            Some(field) => format!("{} : {phrase}", field.column()),
            None => phrase,
        }
    }

    fn substring(&self, sql: &mut Bindings, title_tests: &mut Vec<String>) -> String {
        let arg = sql.bind(self.text.clone());
        let ascii_letters = self.text.bytes().any(|c| c.is_ascii_alphabetic());
        let fields = self.field.as_slice();
        let fields = if fields.is_empty() {
            &Field::ALL
        } else {
            fields
        };
        let tests = fields.iter().map(|field| {
            let column = field.column();
            let test = if ascii_letters {
                format!("instr(lower(a.{column}), lower({arg})) > 0")
            } else {
                format!("instr(a.{column}, {arg}) > 0")
            };
            if *field == Field::Title {
                title_tests.push(test.clone());
            }
            test
        });
        format!("({})", tests.collect::<Vec<_>>().join(" OR "))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Operator {
    #[default]
    All,
    Any,
}

impl Operator {
    fn is_all(&self) -> bool {
        *self == Self::All
    }
}

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq, Serialize, JsonSchema)]
pub struct Filters {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<Term>,
    #[serde(skip_serializing_if = "Operator::is_all")]
    pub operator: Operator,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<Term>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year_from: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year_to: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_order: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Request {
    pub key: SearchKey,
    pub filters: Filters,
    pub include_total: bool,
}

#[derive(Default)]
pub(super) struct Bindings(pub Vec<Value>);

impl Bindings {
    pub fn bind(&mut self, value: impl Into<Value>) -> String {
        self.0.push(value.into());
        format!("?{}", self.0.len())
    }
}

const BM25: &str = "bm25(article_fts, 6.0, 1.0, 4.0)";

pub(super) struct Query {
    range: String,
    args: Bindings,
    order: String,
    pub display_fts: Option<String>,
    pub short_terms: Vec<Term>,
}

impl Query {
    pub fn new(key: &SearchKey, filters: &Filters) -> Self {
        let mut args = Bindings::default();
        let legacy = (!key.criteria.query().is_empty()).then(|| Term {
            text: key.criteria.query().to_owned(),
            field: None,
        });
        let positive = legacy.iter().chain(&filters.terms);
        let display_fts = join_fts(positive.clone(), " OR ");
        let short_terms = positive.filter(|term| !term.uses_fts()).cloned().collect();

        let mut conditions = Vec::new();
        let mut title_tests = Vec::new();
        let mut scores = Vec::new();
        let mut required_fts = Vec::new();
        let mut source = "FROM article a".to_owned();
        let (long, short): (Vec<_>, Vec<_>) = filters.terms.iter().partition(|t| t.uses_fts());
        if let Some(term) = &legacy {
            if term.uses_fts() {
                required_fts.push(term.fts());
            } else {
                conditions.push(term.substring(&mut args, &mut title_tests));
            }
        }
        let short_tests = short
            .iter()
            .map(|term| term.substring(&mut args, &mut title_tests));
        if filters.operator == Operator::All {
            required_fts.extend(long.iter().map(|term| term.fts()));
            conditions.extend(short_tests);
        } else if short.is_empty() {
            if let Some(group) = join_fts(long.iter().copied(), " OR ") {
                required_fts.push(group);
            }
        } else {
            let mut tests: Vec<_> = short_tests.collect();
            if let Some(group) = join_fts(long.iter().copied(), " OR ") {
                // One row per FTS hit preserves union semantics without duplicating articles.
                let arg = args.bind(group);
                tests.push("optional_hits.rid IS NOT NULL".into());
                scores.push("coalesce(optional_hits.score, 0)");
                write!(source, " LEFT JOIN (SELECT rowid rid, {BM25} score FROM article_fts WHERE article_fts MATCH {arg} LIMIT -1) optional_hits ON optional_hits.rid = a.rowid").unwrap();
            }
            conditions.push(format!("({})", tests.join(" OR ")));
        }
        if !required_fts.is_empty() {
            let arg = args.bind(required_fts.join(" AND "));
            source = source.replacen(
                "FROM article a",
                "FROM article_fts JOIN article a ON a.rowid = article_fts.rowid",
                1,
            );
            conditions.push(format!("article_fts MATCH {arg}"));
            scores.push(BM25);
        }

        if let Some(expr) = join_fts(filters.exclude.iter(), " OR ") {
            let arg = args.bind(expr);
            conditions.push(format!(
                "a.rowid NOT IN (SELECT rowid FROM article_fts WHERE article_fts MATCH {arg})"
            ));
        }
        for term in filters.exclude.iter().filter(|term| !term.uses_fts()) {
            conditions.push(format!(
                "NOT {}",
                term.substring(&mut args, &mut Vec::new())
            ));
        }

        let (start, end) = key.criteria.dates();
        let year = |date: &str| date[..4].parse::<u16>().unwrap();
        let lower = start
            .map(year)
            .unwrap_or(filters.year_from.unwrap_or(1958))
            .max(filters.year_from.unwrap_or(0));
        let upper = end
            .map(year)
            .unwrap_or(filters.year_to.unwrap_or(1976))
            .min(filters.year_to.unwrap_or(u16::MAX));
        let lower = args.bind(i64::from(lower));
        let upper = args.bind(i64::from(upper));
        conditions.push(format!("a.year BETWEEN {lower} AND {upper}"));
        if let Some(order) = filters.issue_order {
            let arg = args.bind(i64::from(order));
            conditions.push(format!("a.issue_order = {arg}"));
        }
        if let Some(number) = filters.issue_number {
            let arg = args.bind(i64::from(number));
            // The common regular issue case also works for numerically stored labels.
            conditions.push(format!("a.issue_order <= {arg} AND (a.issue_order = {arg} OR issue_has_number(a.issue, {arg}))"));
        }
        for (column, value) in [
            ("issue", &filters.issue_label),
            ("resource_id", &filters.resource_id),
        ] {
            if let Some(value) = value {
                let arg = args.bind(value.clone());
                conditions.push(format!("a.{column} = {arg}"));
            }
        }

        let order = match key.criteria.sort() {
            Sort::TimeDesc => "a.year DESC, a.issue_order DESC".into(),
            Sort::TimeAsc => "a.year, a.issue_order".into(),
            Sort::Match if !scores.is_empty() => {
                format!("{}, a.year, a.issue_order", scores.join(" + "))
            }
            Sort::Match if !title_tests.is_empty() => {
                format!("NOT ({}), a.year, a.issue_order", title_tests.join(" OR "))
            }
            Sort::Match => "a.year, a.issue_order".into(),
        };
        Self {
            range: format!("{source} WHERE {}", conditions.join(" AND ")),
            args,
            order,
            display_fts,
            short_terms,
        }
    }

    pub fn count(&self, db: &Connection) -> rusqlite::Result<u64> {
        db.query_row(
            &format!("SELECT count(*) {}", self.range),
            params_from_iter(&self.args.0),
            |row| row.get(0),
        )
    }

    pub fn page_ids(&self, db: &Connection, page: u32, limit: u32) -> rusqlite::Result<Vec<i64>> {
        let offset = (page - 1) * PAGE_SIZE;
        let mut stmt = db.prepare(&format!(
            "SELECT a.rowid {} ORDER BY {}, a.pdf_page, a.id LIMIT {limit} OFFSET {offset}",
            self.range, self.order,
        ))?;
        stmt.query_map(params_from_iter(&self.args.0), |row| row.get(0))?
            .collect()
    }
}

fn join_fts<'a>(terms: impl Iterator<Item = &'a Term>, separator: &str) -> Option<String> {
    let parts: Vec<_> = terms
        .filter(|term| term.uses_fts())
        .map(Term::fts)
        .collect();
    (!parts.is_empty()).then(|| format!("({})", parts.join(separator)))
}

pub(super) fn issue_has_number(label: &str, number: u32) -> bool {
    if label.contains("增刊") {
        return false;
    }
    const DIGITS: &str = "〇一二三四五六七八九";
    let digits = |value: &str| {
        value.chars().try_fold(0u32, |number, ch| {
            let digit = match ch {
                '零' | '○' => 0,
                _ => ch.to_digit(10).or_else(|| {
                    DIGITS
                        .chars()
                        .position(|digit| digit == ch)
                        .map(|n| n as u32)
                })?,
            };
            number.checked_mul(10)?.checked_add(digit)
        })
    };
    let mut first = None;
    for part in label.split(|ch: char| {
        !ch.is_ascii_digit() && !DIGITS.contains(ch) && !matches!(ch, '十' | '零' | '○')
    }) {
        if part.is_empty() {
            continue;
        }
        let parsed = match part.split_once('十') {
            Some((tens, ones)) => {
                let tens = if tens.is_empty() {
                    Some(1)
                } else {
                    digits(tens)
                };
                tens.and_then(|tens| tens.checked_mul(10)?.checked_add(digits(ones)?))
            }
            None => digits(part),
        };
        if let Some(parsed) = parsed {
            let first = *first.get_or_insert(parsed);
            // 第二十一、二十二期 uses full numbers, 第十五、六期 omits the second decade.
            let member = if parsed < 10 && parsed < first && first >= 10 {
                first / 10 * 10 + parsed
            } else {
                parsed
            };
            if member == number {
                return true;
            }
        }
    }
    false
}
