use crate::{
    citation,
    search::{Criteria, SearchClient, SearchError, SearchKey, Sort},
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Reply {
    pub code: u16,
    pub headers: &'static str,
    pub body: Value,
    pub delay: Duration,
}

impl Reply {
    pub fn ok(results: Value, total: u32) -> Self {
        Self {
            body: json!({"data": {"total": total, "results": results}}),
            ..Self::status(200)
        }
    }

    pub fn status(code: u16) -> Self {
        Self {
            code,
            headers: "",
            body: json!({}),
            delay: Duration::ZERO,
        }
    }
}

pub struct Server {
    endpoint: String,
    pub requests: Receiver<Value>,
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/content/search", listener.local_addr().unwrap());
        let (record, requests) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let thread = thread::spawn(move || {
            let mut replies = replies.into_iter();
            while stopped.recv_timeout(Duration::from_millis(2)).is_err() {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let body = read_request(&mut stream);
                        record.send(body).unwrap();
                        let reply = replies.next().unwrap_or_else(|| Reply::status(500));
                        thread::sleep(reply.delay);
                        let body = reply.body.to_string();
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {} Mock\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n{}\r\n{}",
                            reply.code,
                            body.len(),
                            reply.headers,
                            body
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(error) => panic!("{error}"),
                }
            }
        });
        Self {
            endpoint,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    pub fn client(&self, timeout: Duration) -> SearchClient {
        SearchClient::new(&self.endpoint, timeout).unwrap()
    }

    pub fn endpoint(&self) -> String {
        self.endpoint.clone()
    }

    pub fn request(&self) -> Value {
        self.requests.recv_timeout(Duration::from_secs(2)).unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let finished = thread.join();
            if !std::thread::panicking() {
                finished.unwrap();
            }
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Value {
    // Winsock can inherit the nonblocking mode from the listening socket.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim_end(), "POST /content/search HTTP/1.1");
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.unwrap()];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

fn key(page: u32) -> SearchKey {
    SearchKey {
        criteria: Criteria::new(
            "  \"赫鲁晓夫\" AND 苏联  ",
            "1955-08-01",
            "1955-08-31",
            Sort::TimeAsc,
        )
        .unwrap(),
        page,
    }
}

#[test]
fn validates_date_pairs_calendar_and_sort() {
    for (query, start, end) in [
        ("  ", "", ""),
        ("苏联", "1955-08-01", ""),
        ("苏联", "1955-2-01", "1955-08-31"),
        ("苏联", "1955-02-29", "1955-08-31"),
        ("苏联", "1955-09-01", "1955-08-31"),
    ] {
        assert!(Criteria::new(query, start, end, Sort::Match).is_err());
    }
    assert!(Criteria::new("苏联", "1956-02-29", "1956-02-29", Sort::Match).is_ok());
}

#[test]
fn sends_contract_and_handles_missing_fields_and_links() {
    let server = Server::start(vec![Reply::ok(
        json!([
            {
                "title":"赫鲁晓夫讲话",
                "date":"1955-08-24",
                "source":"人民日报",
                "content":"第一段\n\n第二段",
                "metadata":{"page":"4","pdf":"https://example.org/19550824.pdf"}
            },
            {"title":null,"content":null,"date":"19550824","metadata":{"page":0,"pdf":"http://example.org/paper.pdf"}},
            {}
        ]),
        23,
    )]);
    let result = server
        .client(Duration::from_secs(2))
        .search(&key(2))
        .unwrap();
    assert_eq!(
        server.request(),
        json!({
            "query": "\"赫鲁晓夫\" AND 苏联",
            "datasetIds": ["rmrb"],
            "types": ["newspaper"],
            "startDate": "1955-08-01",
            "endDate": "1955-08-31",
            "sort": "timeAsc",
            "page": 2,
            "size": 10
        })
    );
    assert!(result.has_next(2));
    assert!(!result.has_next(3));
    assert_eq!(result.last_page(2), 3);
    let first = &result.results[0];
    assert_eq!(
        citation::markdown(first),
        "《赫鲁晓夫讲话》，《人民日报》，1955年8月24日，第4版。[原报](https://reader.jojokanbao.cn/archive/rmrb/19550824#page-4)"
    );
    assert_eq!(
        citation::pdf_url(first).as_deref(),
        Some("https://example.org/19550824.pdf")
    );
    let second = &result.results[1];
    assert_eq!(citation::edition_label(second), "版次未提供");
    assert_eq!(
        citation::original_url(second).as_deref(),
        Some("https://reader.jojokanbao.cn/archive/rmrb/19550824")
    );
    assert!(!citation::markdown(second).contains("版"));
    assert!(citation::pdf_url(second).is_none());
    assert!(citation::original_url(&result.results[2]).is_none());
}

#[test]
fn maps_empty_client_server_limit_and_timeout_responses() {
    let server = Server::start(vec![
        Reply::ok(json!([]), 0),
        Reply::status(400),
        Reply {
            headers: "Retry-After: 12\r\n",
            ..Reply::status(429)
        },
        Reply {
            headers: "Retry-After: Thu, 01 Jan 1970 00:00:00 GMT\r\n",
            ..Reply::status(429)
        },
        Reply::status(503),
        Reply {
            delay: Duration::from_millis(300),
            ..Reply::ok(json!([]), 0)
        },
    ]);
    let client = server.client(Duration::from_secs(2));
    let page = client.search(&key(1)).unwrap();
    assert!(!page.has_next(1));
    assert!(matches!(client.search(&key(1)), Err(SearchError::Http(code)) if code == 400));
    assert!(
        matches!(client.search(&key(1)), Err(SearchError::Limited(Some(wait))) if wait == Duration::from_secs(12))
    );
    assert!(
        matches!(client.search(&key(1)), Err(SearchError::Limited(Some(wait))) if wait.is_zero())
    );
    assert!(matches!(client.search(&key(1)), Err(SearchError::Http(code)) if code == 503));
    assert!(matches!(
        client.search(&key(1001)),
        Err(SearchError::InvalidPage)
    ));
    let impatient = server.client(Duration::from_millis(100));
    assert!(matches!(
        impatient.search(&key(1)),
        Err(SearchError::Timeout)
    ));
    for _ in 0..6 {
        server.request();
    }
    assert!(server.requests.try_recv().is_err());
}

#[test]
fn removes_terminal_sequences_preserving_text_structure() {
    assert_eq!(
        citation::plain_text(
            "甲\x1b[31m乙\x1b[0m\r\n\n\t\x1b]52;c;bad\x07丙\x1bPstuff\x1b\\丁\u{202e}\x00<i>戊</i>"
        ),
        "甲乙\n\n    丙丁<i>戊</i>"
    );
}

#[test]
fn keeps_valid_hits_when_upstream_optional_fields_have_wrong_types() {
    let server = Server::start(vec![
        Reply::ok(
            json!([
                null,
                {"title":"保留文章","date":"19550824","content":{"unexpected":true},
                 "titleHighlights":[null,"<mark>保留</mark>文章",42],
                 "highlights":false,"metadata":{"page":"4","pdf":[]}},
                {"title":42,"content":"保留正文","metadata":"unexpected"}
            ]),
            3,
        ),
        Reply::ok(json!([null, 17]), 2),
    ]);
    let client = server.client(Duration::from_secs(2));
    let page = client.search(&key(1)).unwrap();
    assert_eq!(page.results.len(), 2);
    let first = &page.results[0];
    assert_eq!(first.title.as_deref(), Some("保留文章"));
    assert_eq!(first.edition(), Some(4));
    assert_eq!(
        first.title_highlights.as_deref().unwrap(),
        ["<mark>保留</mark>文章"]
    );
    assert!(first.content.is_none() && first.highlights.is_none());
    assert!(citation::pdf_url(first).is_none());
    assert_eq!(page.results[1].content.as_deref(), Some("保留正文"));
    assert!(matches!(
        client.search(&key(2)),
        Err(SearchError::Response(_))
    ));
}
