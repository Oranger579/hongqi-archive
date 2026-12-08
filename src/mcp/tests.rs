use super::*;
use crate::search::SearchClient;
use crate::tests::{Reply, Server};
use serde_json::{Value, json};
use std::{thread::JoinHandle, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf},
    task::JoinHandle as Task,
    time::timeout,
};

struct Session {
    read: BufReader<ReadHalf<DuplexStream>>,
    write: WriteHalf<DuplexStream>,
    task: Task<()>,
    worker: JoinHandle<()>,
    next_id: u32,
}

impl Session {
    async fn start(server: &Server, request_timeout: Duration) -> Self {
        let endpoint = server.endpoint();
        Self::start_with(move || SearchClient::new(&endpoint, request_timeout)).await
    }

    async fn start_with(
        create: impl FnOnce() -> Result<SearchClient, reqwest::Error> + Send + 'static,
    ) -> Self {
        let (backend, worker) = Backend::start(create).unwrap();
        Self::connect(backend, worker).await
    }

    async fn start_local(path: &std::path::Path) -> Self {
        let (backend, worker) = Backend::start_local(path.to_owned()).unwrap();
        Self::connect(backend, worker).await
    }

    async fn connect(backend: Backend, worker: JoinHandle<()>) -> Self {
        let (client, server) = tokio::io::duplex(16 * 1024);
        let (reader, writer) = tokio::io::split(server);
        let task = tokio::spawn(async move { serve(backend, (reader, writer)).await.unwrap() });
        let (reader, write) = tokio::io::split(client);
        let mut session = Self {
            read: BufReader::new(reader),
            write,
            task,
            worker,
            next_id: 1,
        };
        let opened = session
            .request(
                "initialize",
                json!({
                    "protocolVersion":"2025-11-25", "capabilities":{},
                    "clientInfo":{"name":"test-client","version":"1"}
                }),
            )
            .await;
        assert_eq!(opened["protocolVersion"], "2025-11-25");
        assert!(opened["capabilities"]["tools"].is_object());
        session
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        session
    }

    async fn send(&mut self, value: Value) {
        self.write
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn receive(&mut self) -> (u32, Value) {
        let mut line = String::new();
        let count = timeout(Duration::from_secs(4), self.read.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(count, 0);
        let envelope: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(envelope["jsonrpc"], "2.0");
        let result = envelope
            .get("result")
            .unwrap_or_else(|| panic!("{envelope}"));
        (envelope["id"].as_u64().unwrap() as u32, result.clone())
    }

    async fn dispatch(&mut self, method: &str, params: Value) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        id
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.dispatch(method, params).await;
        let (response_id, result) = self.receive().await;
        assert_eq!(response_id, id);
        result
    }

    async fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", call(name, arguments)).await
    }

    async fn close(mut self) {
        self.write.shutdown().await.unwrap();
        timeout(Duration::from_secs(4), self.task)
            .await
            .unwrap()
            .unwrap();
        let mut remaining = String::new();
        assert_eq!(self.read.read_line(&mut remaining).await.unwrap(), 0);
        self.worker.join().unwrap();
    }
}

#[tokio::test]
async fn searches_archive_and_reads_evidence_across_sessions() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("redflag.sqlite3");
    if !path.is_file() {
        eprintln!("实库未部署，跳过红旗语料验收");
        return;
    }
    let mut session = Session::start_local(&path).await;
    let page = output(session.tool(SEARCH, json!({"query":"全民国家"})).await);
    assert_eq!(page["total"], 44);
    assert_eq!(page["total_exact"], true);
    let first = &page["results"][0];
    assert!(
        first["title"]
            .as_str()
            .unwrap()
            .contains("九评苏共中央的公开信")
    );
    assert_eq!(first["journal"]["year"], 1964);
    assert_eq!(first["journal"]["issue"], "第十三期");
    assert_eq!(first["pdf_start_page"], 3);
    assert_eq!(first["journal"]["printed_page"], 1);
    assert!(first["pdf_end_page"].as_u64().unwrap() > 3);
    assert_eq!(first["matched_fields"], json!(["body"]));
    assert_eq!(first["snippet_source"], "body");
    assert!(!first["matches"].as_array().unwrap().is_empty());
    assert!(first.get("content").is_none());

    let and = output(
        session
            .tool(SEARCH, json!({"terms":["全民国家","赫鲁晓夫"]}))
            .await,
    );
    assert_eq!(and["total"], 37);
    let years = output(
        session
            .tool(
                SEARCH,
                json!({"query":"苏联", "year_from":1964,"year_to":1964}),
            )
            .await,
    );
    assert_eq!(years["total"], 32);
    let legacy_dates = output(
        session
            .tool(
                SEARCH,
                json!({"query":"苏联","start_date":"1964-07-14","end_date":"1964-07-14"}),
            )
            .await,
    );
    assert_eq!(years["results"], legacy_dates["results"]);

    let no_count = output(
        session
            .tool(SEARCH, json!({"query":"全民国家","include_total":false}))
            .await,
    );
    assert_eq!(no_count["total"], Value::Null);
    assert_eq!(no_count["total_exact"], false);
    assert_eq!(no_count["has_more"], true);
    assert_eq!(no_count["results"], page["results"]);
    assert_eq!(no_count["search_arguments"]["include_total"], false);
    let no_more = output(
        session
            .tool(
                SEARCH,
                json!({"query":"全民国家","include_total":false,"page":5}),
            )
            .await,
    );
    assert_eq!(no_more["has_more"], false);
    assert_eq!(no_more["results"].as_array().unwrap().len(), 4);
    let out = output(
        session
            .tool(SEARCH, json!({"query":"全民国家","page":7}))
            .await,
    );
    assert_eq!(out["status"], "page_out_of_range");
    assert_eq!(out["total"], 44);
    let empty = output(
        session
            .tool(SEARCH, json!({"query":"不可命中的测试短语☃"}))
            .await,
    );
    assert_eq!(empty["status"], "no_results");
    session.close().await;

    let mut session = Session::start_local(&path).await;
    let id = &first["article_id"];
    for evidence in first["matches"].as_array().unwrap() {
        let chunk = output(session.tool(ARTICLE, json!({
            "article_id":id,"offset":evidence["read_offset"],"max_chars":evidence["max_chars"]
        })).await);
        assert_eq!(chunk["range_start"], evidence["read_offset"]);
        assert_eq!(chunk["content"], evidence["text"]);
        assert!(chunk["content"].as_str().unwrap().contains("全民国家"));
    }
    let beyond = output(
        session
            .tool(ARTICLE, json!({"article_id":id,"offset":999999}))
            .await,
    );
    assert_eq!(beyond["status"], "offset_out_of_range");
    assert_eq!(beyond["range_start"], Value::Null);
    assert_eq!(beyond["content_available"], false);
    let eof = output(
        session
            .tool(
                ARTICLE,
                json!({"article_id":id,"offset":beyond["total_chars"]}),
            )
            .await,
    );
    assert_eq!(eof, beyond);
    assert_eq!(eof["range_end"], Value::Null);
    assert_eq!(eof["content"], "");
    assert_eq!(eof["has_more"], false);
    let missing = failure(
        session
            .tool(ARTICLE, json!({"article_id":"hq:absent"}))
            .await,
        "article_not_found",
    );
    assert!(missing["message"].as_str().unwrap().contains("跨会话"));
    session.close().await;
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"name":name,"arguments":arguments})
}

#[tokio::test]
async fn migrated_archive_resolves_chinese_scan_links_through_mcp() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("redflag.sqlite3");
    if !path.is_file() {
        eprintln!("实库未部署，跳过迁移验收");
        return;
    }
    let has_scan_filename = {
        let db = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('issue') WHERE name='scan_filename')",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };
    if !has_scan_filename {
        eprintln!("实库仍是 UUID 布局，跳过迁移验收");
        return;
    }
    let check_url = |result: &Value, filename: &str| {
        let url = reqwest::Url::parse(result["pdf_url"].as_str().unwrap()).unwrap();
        assert_eq!(result["journal"]["local_scan_url"], url.as_str());
        let page = format!("page={}", result["pdf_start_page"].as_u64().unwrap());
        assert_eq!(url.fragment(), Some(page.as_str()));
        let file = url.to_file_path().unwrap();
        assert_eq!(file, path.parent().unwrap().join("scans").join(filename));
        assert!(file.is_file());
    };
    let mut session = Session::start_local(&path).await;
    let main = output(session.tool(SEARCH, json!({"query":"全民国家"})).await);
    assert_eq!(main["total"], 44);
    let first = &main["results"][0];
    check_url(first, "1964年第13期.pdf");
    let issue = output(
        session
            .tool(
                SEARCH,
                json!({"year_from":1968,"year_to":1968,"issue_number":2}),
            )
            .await,
    );
    assert_eq!(issue["total"], 5);
    for item in issue["results"].as_array().unwrap() {
        assert_eq!(item["journal"]["issue"], "第二期");
        assert!(
            item["article_id"]
                .as_str()
                .unwrap()
                .starts_with("hq:7d4bfdaf-f672-473f-af41-da3b2e942f15:")
        );
        check_url(item, "1968年第02期.pdf");
    }
    let id = issue["results"][0]["article_id"].clone();
    session.close().await;

    let mut session = Session::start_local(&path).await;
    let article = output(
        session
            .tool(ARTICLE, json!({"article_id":id,"max_chars":32}))
            .await,
    );
    assert_eq!(article["article_id"], id);
    check_url(&article, "1968年第02期.pdf");
    session.close().await;
}

fn output(result: Value) -> Value {
    assert_eq!(result["isError"], false, "{result}");
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["structuredContent"], text);
    text
}

fn failure(result: Value, code: &str) -> Value {
    assert_eq!(result["isError"], true, "{result}");
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["code"], code);
    assert!(
        text["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
    text
}

#[tokio::test]
async fn discovers_typed_read_only_tools_and_exits_without_backend() {
    let mut session =
        Session::start_with(|| panic!("tool discovery must not initialize JOJO")).await;
    let list = session.request("tools/list", json!({})).await;
    let tools = list["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["outputSchema"]["type"], "object");
    }
    let search = &tools[0];
    assert_eq!(search["name"], SEARCH);
    assert_eq!(search["inputSchema"]["properties"]["page"]["maximum"], 1000);
    assert!(search["outputSchema"]["properties"]["results"].is_object());
    let article = &tools[1];
    assert_eq!(article["name"], ARTICLE);
    assert_eq!(
        article["inputSchema"]["properties"]["max_chars"]["default"],
        6000
    );
    assert!(article["outputSchema"]["properties"]["article_id"].is_object());
    failure(
        session.tool(SEARCH, json!({"query":"  "})).await,
        "invalid_query",
    );
    failure(
        session
            .tool(SEARCH, json!({"query":"苏联","start_date":"1955-08-01"}))
            .await,
        "invalid_query",
    );
    failure(
        session
            .tool(SEARCH, json!({"query":"苏联","page":1001}))
            .await,
        "invalid_query",
    );
    failure(
        session.tool(ARTICLE, json!({"article_id":"unknown"})).await,
        "article_not_found",
    );
    session.close().await;
}

#[tokio::test]
async fn reuses_article_ids_and_reads_unicode_chunks_without_http() {
    let long = format!("甲🦀\n{}", "中".repeat(12_100));
    let article = json!({
        "title":"赫鲁晓夫讲话","date":"19550824","source":"人民日报",
        "datasetId":"rmrb","documentId":"doc-1","itemId":"item-1",
        "content":long,"highlights":["<mark>甲</mark>🦀"],"metadata":{"page":"4"}
    });
    let server = Server::start(vec![
        Reply::ok(json!([article, {"title":"缺字段"}]), 11),
        Reply::ok(json!([article]), 11),
        Reply::ok(json!([]), 0),
    ]);
    let mut session = Session::start(&server, Duration::from_secs(2)).await;
    let query = json!({"query":"  \"赫鲁晓夫\" AND 苏联  ", "start_date":"1955-08-01", "end_date":"1955-08-31", "sort":"timeAsc"});
    let page = output(session.tool(SEARCH, query.clone()).await);
    assert_eq!(
        server.request(),
        json!({"query":"\"赫鲁晓夫\" AND 苏联","startDate":"1955-08-01","endDate":"1955-08-31","sort":"timeAsc","page":1,"size":10,"datasetIds":["rmrb"],"types":["newspaper"]})
    );
    assert_eq!(
        page["search_arguments"],
        json!({"query":"\"赫鲁晓夫\" AND 苏联","start_date":"1955-08-01","end_date":"1955-08-31","sort":"timeAsc","page":1})
    );
    assert_eq!(page["page_size"], 10);
    assert_eq!(page["backend"], "jojo");
    assert_eq!(page["has_more"], true);
    let first = &page["results"][0];
    let id = first["article_id"].as_str().unwrap();
    assert_eq!(first["date"], "1955-08-24");
    assert_eq!(first["edition"], 4);
    assert_eq!(first["snippet"], "甲🦀");
    assert_eq!(first["provenance"]["document_id"], "doc-1");
    assert_eq!(
        first["original_url"],
        "https://reader.jojokanbao.cn/archive/rmrb/19550824#page-4"
    );
    assert_eq!(
        first["citation_markdown"],
        "《赫鲁晓夫讲话》，《人民日报》，1955年8月24日，第4版。[原报](https://reader.jojokanbao.cn/archive/rmrb/19550824#page-4)"
    );
    assert!(first.get("content").is_none());

    assert_eq!(output(session.tool(SEARCH, query.clone()).await), page);
    let chunk = output(session.tool(ARTICLE, json!({"article_id":id})).await);
    assert_eq!(chunk["content"].as_str().unwrap().chars().count(), 6000);
    assert!(chunk["content"].as_str().unwrap().starts_with("甲🦀\n"));
    assert_eq!(chunk["next_offset"], 6000);
    let remainder = output(
        session
            .tool(
                ARTICLE,
                json!({"article_id":id,"offset":6000,"max_chars":12000}),
            )
            .await,
    );
    assert_eq!(
        format!(
            "{}{}",
            chunk["content"].as_str().unwrap(),
            remainder["content"].as_str().unwrap()
        ),
        long
    );
    assert_eq!(remainder["has_more"], false);
    assert_eq!(remainder["next_offset"], Value::Null);
    failure(
        session
            .tool(ARTICLE, json!({"article_id":id,"max_chars":12001}))
            .await,
        "invalid_query",
    );

    let missing = &page["results"][1];
    assert_eq!(missing["edition"], Value::Null);
    assert_eq!(missing["date"], Value::Null);
    assert_eq!(missing["original_url"], Value::Null);
    assert_eq!(missing["citation_markdown"], "《缺字段》，《人民日报》。");
    let empty = output(
        session
            .tool(ARTICLE, json!({"article_id":missing["article_id"]}))
            .await,
    );
    assert_eq!(empty["content_available"], false);
    assert_eq!(empty["status"], "missing_content");
    assert_eq!(empty["total_chars"], 0);
    assert_eq!(empty["content"], "");
    assert!(server.requests.try_recv().is_err());

    let mut next = query;
    next["page"] = json!(2);
    let next = output(session.tool(SEARCH, next).await);
    assert_eq!(server.request()["page"], 2);
    assert_eq!(next["has_more"], false);
    assert_eq!(next["results"][0]["article_id"], id);
    let zero = output(session.tool(SEARCH, json!({"query":"不存在"})).await);
    assert_eq!(zero["results"], json!([]));
    assert_eq!(zero["has_more"], false);
    assert_eq!(server.request()["sort"], "match");
    assert!(server.requests.try_recv().is_err());
    session.close().await;
}

#[tokio::test]
async fn coalesces_in_flight_failure_and_honors_both_rate_limit_forms() {
    for (headers, seconds) in [
        ("Retry-After: 12\r\n", 12),
        ("", 30),
        ("Retry-After: invalid\r\n", 30),
    ] {
        let server = Server::start(vec![Reply {
            headers,
            delay: Duration::from_millis(100),
            ..Reply::status(429)
        }]);
        let mut session = Session::start(&server, Duration::from_secs(2)).await;
        let arguments = call(SEARCH, json!({"query":"同一查询"}));
        let ids = [
            session.dispatch("tools/call", arguments.clone()).await,
            session.dispatch("tools/call", arguments).await,
            session
                .dispatch("tools/call", call(SEARCH, json!({"query":"排队查询"})))
                .await,
        ];
        let mut seen = Vec::new();
        for _ in ids {
            let (id, result) = session.receive().await;
            assert_eq!(
                failure(result, "rate_limited")["retry_after_seconds"],
                seconds
            );
            seen.push(id);
        }
        seen.sort_unstable();
        assert_eq!(seen, ids);
        assert_eq!(server.request()["query"], "同一查询");
        let blocked = failure(
            session.tool(SEARCH, json!({"query":"再次查询"})).await,
            "rate_limited",
        );
        assert!(blocked["retry_after_seconds"].as_u64().unwrap() > 0);
        assert!(server.requests.try_recv().is_err());
        session.close().await;
    }
}

#[tokio::test]
async fn maps_bad_gateway_invalid_response_and_timeout() {
    let server = Server::start(vec![
        Reply::status(503),
        Reply::status(200),
        Reply {
            delay: Duration::from_millis(450),
            ..Reply::status(200)
        },
    ]);
    let mut session = Session::start(&server, Duration::from_millis(200)).await;
    for code in [
        "upstream_unavailable",
        "upstream_invalid_response",
        "upstream_timeout",
    ] {
        failure(
            session.tool(SEARCH, json!({"query":"超时样例"})).await,
            code,
        );
        assert_eq!(server.request()["page"], 1);
    }
    assert!(server.requests.try_recv().is_err());
    session.close().await;
}
