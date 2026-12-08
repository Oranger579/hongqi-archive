"""Build the SQLite corpus and manage local scans from the public archives2 ZIPs."""

import argparse
from collections import Counter, defaultdict
from contextlib import closing
from hashlib import file_digest
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import sqlite3
import tempfile
from unicodedata import category
from urllib.parse import urlsplit
from uuid import UUID
from zipfile import ZipFile


ISSUE = re.compile(r"^[红紅]旗\s*([一二三四五六七八九〇零○0-9]{4})\s*年\s*(.+)$")
YEAR_DIGITS = str.maketrans("〇零○一二三四五六七八九", "000123456789")
ARTICLE_ID = re.compile(r"[0-9a-f]{10}")
VERIFIED_PRINTED_PAGE = {("73e7ae16-b042-4e70-9b6c-c55e77df7bd3", 3): 1}
ISSUE_CORRECTIONS = {"7d4bfdaf-f672-473f-af41-da3b2e942f15": (1968, "第二期", 2)}
SCAN_LAYOUT = "issue-filenames-v1"
ISSUE_DIGIT = r"[0-9〇零○一二三四五六七八九十]+"
REGULAR_ISSUE = re.compile(rf"第({ISSUE_DIGIT})(?:\s*[、-]\s*({ISSUE_DIGIT}))?期")
SUPPLEMENT = re.compile(rf"增刊第({ISSUE_DIGIT})号")
SCHEMA = """
CREATE TABLE issue (
    id TEXT PRIMARY KEY, year INTEGER NOT NULL, label TEXT NOT NULL,
    issue_order INTEGER NOT NULL, scan_source TEXT, scan_filename TEXT
);
CREATE TABLE article (
    id TEXT NOT NULL UNIQUE, article_id TEXT NOT NULL, resource_id TEXT NOT NULL REFERENCES issue(id),
    title TEXT NOT NULL, body TEXT NOT NULL, year INTEGER NOT NULL, issue TEXT NOT NULL,
    issue_order INTEGER NOT NULL, authors TEXT NOT NULL, pdf_page INTEGER, pdf_end_page INTEGER,
    printed_page INTEGER, scan_url TEXT
);
CREATE INDEX article_issue_order ON article(year, issue_order, pdf_page);
CREATE VIRTUAL TABLE article_fts USING fts5(title, body, authors, content='article', tokenize='trigram');
CREATE TABLE corpus (key TEXT PRIMARY KEY, value TEXT NOT NULL);
"""


def issue_number(digits):
    if "十" in digits:
        tens, ones = digits.split("十")
        return 10 * int(tens.translate(YEAR_DIGITS) or "1") + int(ones.translate(YEAR_DIGITS) or "0")
    return int(digits.translate(YEAR_DIGITS))


def issue_details(resource, year, label):
    correction = ISSUE_CORRECTIONS.get(resource)
    if correction:
        expected_year, label, expected_order = correction
        if year != expected_year:
            raise ValueError(f"卷期纠偏年份不符：{resource} {year}")
    if supplement := SUPPLEMENT.fullmatch(label):
        number = issue_number(supplement[1])
        last = number
        order, stem = 100 + number, f"{year}年增刊第{number:02d}号"
    elif regular := REGULAR_ISSUE.fullmatch(label):
        number = issue_number(regular[1])
        last = issue_number(regular[2]) if regular[2] is not None else number
        # 第十五、六期 abbreviates the decade of the second number.
        if regular[2] is not None and last < 10 and last < number:
            last += number // 10 * 10
        suffix = f"-{last:02d}" if regular[2] is not None else ""
        order, stem = number, f"{year}年第{number:02d}{suffix}期"
    else:
        raise ValueError(f"无法解析卷期：{resource} {year} {label}")
    if not 1 <= number <= last <= 99 or (correction and order != expected_order):
        raise ValueError(f"卷期数字不符：{resource} {year} {label}")
    return label, order, stem


def safe_scan_filename(name):
    return (name.endswith(".pdf") and ".." not in name
            and not any(ch in '/\\:<>|"?*' or category(ch) == "Cc" for ch in name))


def validate_names(names):
    names = list(names)
    if any(not safe_scan_filename(name) for name in names) or len({name.casefold() for name in names}) != len(names):
        raise ValueError("本地扫描文件名不安全或发生冲突")


def named_issues(db):
    stems = Counter()
    rows = []
    for resource, year, label, old_order in db.execute("SELECT id, year, label, issue_order FROM issue ORDER BY id"):
        if str(UUID(resource)) != resource:
            raise ValueError(f"资源 UUID 格式不符：{resource}")
        corrected, order, stem = issue_details(resource, year, label)
        if resource not in ISSUE_CORRECTIONS and order != old_order:
            raise ValueError(f"卷期顺序不符：{resource} {label}")
        stems[stem] += 1
        suffix = f"_{stems[stem]}" if stems[stem] > 1 else ""
        rows.append((resource, corrected, order, f"{stem}{suffix}.pdf"))
    validate_names(row[3] for row in rows)
    return rows


def has_scan_filename(db):
    return any(column[1] == "scan_filename" for column in db.execute("PRAGMA table_info(issue)"))


def pdf_source(record):
    for url in record.get("files", []):
        link = urlsplit(url)
        if link.scheme == "https" and link.hostname in {"raw.githubusercontent.com", "huggingface.co"} and link.path.endswith(".pdf"):
            return url
    return None


def body_text(article):
    paragraphs = [part["text"].strip() for part in article["parts"] if part.get("type") != "image" and part.get("text", "").strip()]
    comments = [comment.strip() for comment in article.get("comments", []) if isinstance(comment, str) and comment.strip()]
    if comments:
        paragraphs.append("注释\n" + "\n".join(f"[{index}] {comment}" for index, comment in enumerate(comments, 1)))
    return "\n\n".join(paragraphs)


def build(parsed, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as directory:
        database = Path(directory) / destination.name
        issues, articles = import_articles(parsed, database)
        database.replace(destination)
    print(json.dumps({"issues_by_year": dict(sorted(issues.items())), "articles_by_year": dict(sorted(articles.items())), "issues": sum(issues.values()), "articles": sum(articles.values()), "database_bytes": destination.stat().st_size}, ensure_ascii=False))


def import_articles(parsed, database):
    issues, articles = Counter(), Counter()
    with ZipFile(parsed) as source, closing(sqlite3.connect(database)) as db:
        db.executescript(SCHEMA)
        members = defaultdict(list)
        for entry in source.namelist():
            path = PurePosixPath(entry)
            if path.suffix == ".json" and ARTICLE_ID.fullmatch(path.stem):
                members[path.parent.parent].append(path)
        for entry in source.namelist():
            path = PurePosixPath(entry)
            if path.suffix != ".metadata":
                continue
            record = json.loads(source.read(entry))
            issue = ISSUE.fullmatch(record["name"])
            if not issue:
                continue
            year = int(issue[1].translate(YEAR_DIGITS))
            if not 1958 <= year <= 1976:
                continue
            resource = str(UUID(record["id"]))
            label, order, _ = issue_details(resource, year, issue[2])
            scan = pdf_source(record)
            db.execute("INSERT INTO issue (id, year, label, issue_order, scan_source) VALUES (?, ?, ?, ?, ?)",
                       (resource, year, label, order, scan))
            issues[year] += 1
            for article_path in members[path.parent]:
                article = json.loads(source.read(str(article_path)))
                body = body_text(article)
                start = article.get("page_start") or None
                end = article.get("page_end") or None
                printed_page = VERIFIED_PRINTED_PAGE.get((resource, start))
                scan_url = f"{scan}#page={start}" if scan and start else scan
                db.execute("INSERT INTO article VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", (
                    f"hq:{resource}:{article_path.stem}", article_path.stem, resource, article["title"], body,
                    year, label, order, "、".join(article.get("authors") or []), start, end, printed_page, scan_url,
                ))
                articles[year] += 1
        if set(articles) != set(range(1958, 1977)) or sum(articles.values()) < 2000:
            raise ValueError(f"正文覆盖不符合预期：{dict(articles)}")
        db.executemany("UPDATE issue SET scan_filename = ? WHERE id = ?",
                       ((filename, resource) for resource, _, _, filename in named_issues(db)))
        db.execute("INSERT INTO article_fts(article_fts) VALUES ('rebuild')")
        db.execute("INSERT INTO article_fts(article_fts, rank) VALUES ('integrity-check', 1)")
        db.executemany("INSERT INTO corpus VALUES (?, ?)", [
            ("source", "https://github.com/banned-historical-archives/banned-historical-archives2/tree/parsed"),
            ("revision", source.comment.decode("ascii", errors="replace")),
            ("scan_layout_version", SCAN_LAYOUT),
            ("printed_page_reference", "《1958–1978年红旗杂志索引》，北京大学图书馆编，第132页"),
        ])
        db.commit()
        if db.execute("PRAGMA integrity_check").fetchone()[0] != "ok":
            raise ValueError("SQLite 完整性检查失败")
    return issues, articles


def unpack_scans(raw, database, destination):
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db, ZipFile(raw) as archive:
        filename_column = "scan_filename" if has_scan_filename(db) else "NULL"
        required = {}
        for resource, filename in db.execute(f"SELECT id, {filename_column} FROM issue WHERE scan_source IS NOT NULL"):
            source = f"{UUID(resource)}.pdf"
            required[source] = filename or source
        validate_names(required.values())
        entries = {PurePosixPath(info.filename).name: info for info in archive.infolist() if not info.is_dir()}
        destination.mkdir(parents=True, exist_ok=True)
        invalid = []
        for filename in sorted(required.keys() & entries.keys()):
            out = destination / required[filename]
            temporary = out.with_suffix(".pdf.part")
            with archive.open(entries[filename]) as inbound:
                signature = inbound.read(5)
                if signature != b"%PDF-":
                    invalid.append(filename)
                    continue
                with temporary.open("wb") as file:
                    file.write(signature)
                    shutil.copyfileobj(inbound, file)
            temporary.replace(out)
        missing = sorted(required.keys() - entries.keys() | set(invalid))
        print(json.dumps({"scans": len(required) - len(missing), "missing": missing, "bytes": sum(f.stat().st_size for f in destination.glob("*.pdf"))}))


def pdf_files(directory):
    return {path.name for path in directory.iterdir() if path.suffix.lower() == ".pdf"}


def pdf_hash(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"扫描件不是普通文件：{path}")
    with path.open("rb") as file:
        if file.read(5) != b"%PDF-":
            raise ValueError(f"扫描件缺少 PDF 文件头：{path}")
        file.seek(0)
        return file_digest(file, "sha256").hexdigest()


def plan_scans(db, directory):
    if has_scan_filename(db):
        raise ValueError("issue 已有 scan_filename，当前命令要求待迁移的旧库")
    rows = named_issues(db)
    sources = {f"{resource}.pdf" for resource, _, _, _ in rows}
    present = pdf_files(directory)
    if present != sources:
        raise ValueError(f"扫描目录与卷期不符：缺 {sorted(sources - present)}，多 {sorted(present - sources)}")
    for _, _, _, filename in rows:
        target = directory / filename
        if target.exists() or target.is_symlink():
            raise FileExistsError(target)
    return [
        {"resource_id": resource, "label": label, "issue_order": order, "filename": filename,
         "sha256": pdf_hash(directory / f"{resource}.pdf")}
        for resource, label, order, filename in rows
    ]


def check_integrity(db):
    if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
        raise ValueError("SQLite 完整性检查失败")
    if db.execute("PRAGMA foreign_key_check").fetchone() is not None:
        raise ValueError("SQLite 外键检查失败")
    db.execute("INSERT INTO article_fts(article_fts, rank) VALUES ('integrity-check', 1)")


def protected_references(db):
    return (
        db.execute("SELECT id, scan_source FROM issue ORDER BY id").fetchall(),
        db.execute("SELECT id, article_id, resource_id, scan_url FROM article ORDER BY id").fetchall(),
        db.execute("SELECT value FROM corpus WHERE key = 'revision'").fetchone(),
    )


def migrate_scans(database, directory, manifest):
    expected = json.loads(manifest.read_text(encoding="utf-8"))
    with closing(sqlite3.connect(database.as_uri() + "?mode=rw", uri=True, timeout=15)) as db:
        if db.execute("PRAGMA journal_mode").fetchone()[0].lower() != "delete":
            raise ValueError("扫描迁移需要 DELETE 日志模式")
        db.execute("BEGIN IMMEDIATE")
        renamed = []
        committed = False
        try:
            if plan_scans(db, directory) != expected:
                raise ValueError("当前卷期、扫描件或 SHA-256 与预演清单不符")
            references = protected_references(db)
            db.execute("ALTER TABLE issue ADD COLUMN scan_filename TEXT")
            corrections = {}
            for row in expected:
                resource, label, order, filename = (row[key] for key in ("resource_id", "label", "issue_order", "filename"))
                db.execute("UPDATE issue SET label = ?, issue_order = ?, scan_filename = ? WHERE id = ?",
                           (label, order, filename, resource))
                if resource in ISSUE_CORRECTIONS:
                    cursor = db.execute("UPDATE article SET issue = ?, issue_order = ? WHERE resource_id = ?",
                                        (label, order, resource))
                    corrections[resource] = cursor.rowcount
            db.execute("INSERT OR REPLACE INTO corpus VALUES ('scan_layout_version', ?)", (SCAN_LAYOUT,))
            if references != protected_references(db):
                raise ValueError("资源 ID、文章 ID、上游扫描链接或语料修订号发生变化")
            check_integrity(db)

            for row in expected:
                source = directory / f"{row['resource_id']}.pdf"
                target = directory / row["filename"]
                if target.exists() or target.is_symlink():
                    raise FileExistsError(target)
                renamed.append((source, target))
                source.rename(target)
            if pdf_files(directory) != {row["filename"] for row in expected}:
                raise ValueError("迁移后的 PDF 文件名集合不符")
            for row in expected:
                if pdf_hash(directory / row["filename"]) != row["sha256"]:
                    raise ValueError(f"迁移后的扫描件 SHA-256 不符：{row['filename']}")
            db.commit()
            committed = True
        except BaseException as error:
            if not committed:
                for source, target in reversed(renamed):
                    try:
                        if target.exists() and not source.exists():
                            target.rename(source)
                    except OSError as restore_error:
                        error.add_note(f"恢复扫描件失败：{target} → {source}（{restore_error}）")
            raise
        finally:
            if db.in_transaction:
                db.rollback()
    print(json.dumps({"issues": len(expected), "sha256_verified": len(expected),
                      "article_corrections": corrections, "integrity": "ok",
                      "foreign_keys": "ok", "fts_external_content": "ok"}, ensure_ascii=False))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--parsed", type=Path)
    source.add_argument("--raw-scans", type=Path)
    source.add_argument("--plan-scans", type=Path, metavar="MANIFEST")
    source.add_argument("--migrate-scans", type=Path, metavar="MANIFEST")
    parser.add_argument("--scans-directory", type=Path)
    args = parser.parse_args()
    database = args.database.resolve()
    destination = (args.scans_directory or database.parent / "scans").resolve()
    if args.parsed:
        build(args.parsed, database)
    elif args.raw_scans:
        unpack_scans(args.raw_scans, database, destination)
    elif args.plan_scans:
        with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
            plan = plan_scans(db, destination)
        with args.plan_scans.open("x", encoding="utf-8", newline="\n") as file:
            json.dump(plan, file, ensure_ascii=False, indent=2)
            file.write("\n")
        print(json.dumps({"issues": len(plan), "sha256_verified": len(plan)}, ensure_ascii=False))
    else:
        migrate_scans(database, destination, args.migrate_scans)


if __name__ == "__main__":
    main()
