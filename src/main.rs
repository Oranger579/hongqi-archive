mod citation;
mod local;
mod mcp;
mod search;
mod tui;

use clap::{Parser, Subcommand};
use search::{Criteria, SearchClient, SearchKey, Sort};
use serde::Serialize;
use std::{
    error::Error,
    io::{self, Write},
    process::ExitCode,
};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// 允许在链接或引用弹窗按 c 发送 OSC 52 剪贴板请求
    #[arg(long)]
    osc52: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 通过标准输入输出提供只读 MCP 工具
    Mcp,
    /// 检索一页《红旗》
    Search {
        query: String,
        #[arg(long, value_name = "YYYY-MM-DD")]
        start_date: Option<String>,
        #[arg(long, value_name = "YYYY-MM-DD")]
        end_date: Option<String>,
        #[arg(long, default_value = "match")]
        sort: Sort,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=i64::from(search::MAX_PAGE)))]
        page: u32,
        /// 以 JSON 输出条目及生成的链接和引用
        #[arg(long)]
        json: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchItem<'a> {
    #[serde(flatten)]
    article: &'a search::Article,
    original_url: Option<String>,
    pdf_url: Option<String>,
    citation: String,
}

fn run() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();
    let (query, start_date, end_date, sort, page, json) = match cli.command {
        Some(Command::Mcp) => return mcp::run(),
        Some(Command::Search {
            query,
            start_date,
            end_date,
            sort,
            page,
            json,
        }) => (query, start_date, end_date, sort, page, json),
        None => return tui::run(cli.osc52),
    };
    let criteria = Criteria::new(
        &query,
        start_date.as_deref().unwrap_or_default(),
        end_date.as_deref().unwrap_or_default(),
        sort,
    )?;
    let result = SearchClient::local().search(&SearchKey { criteria, page })?;
    let mut out = io::stdout().lock();
    if json {
        let results: Vec<_> = result
            .results
            .iter()
            .map(|article| SearchItem {
                article,
                original_url: citation::original_url(article),
                pdf_url: citation::pdf_url(article),
                citation: citation::markdown(article),
            })
            .collect();
        serde_json::to_writer_pretty(
            &mut out,
            &serde_json::json!({
                "total": result.total,
                "page": page,
                "size": search::PAGE_SIZE,
                "results": results,
            }),
        )?;
        writeln!(out)?;
    } else if result.results.is_empty() {
        writeln!(out, "本页没有结果")?;
    } else {
        for article in &result.results {
            writeln!(out, "{}", citation::markdown(article))?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("redflag：{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
