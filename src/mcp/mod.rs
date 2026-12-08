mod backend;
mod model;

use backend::Backend;
use model::{ArticleInput, ArticleOutput, SearchInput, SearchOutput, ToolError};
use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    handler::server::common::schema_for_input,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
        Tool, ToolAnnotations,
    },
    schemars::JsonSchema,
    service::{QuitReason, RequestContext, RoleServer, ServerInitializeError},
    transport::stdio_pipes,
};
use serde::{Serialize, de::DeserializeOwned};
use std::error::Error;
use tokio::io::{AsyncRead, AsyncWrite};

const SEARCH: &str = "search_periodicals";
const ARTICLE: &str = "get_article";

struct Jojo {
    backend: Backend,
}

impl ServerHandler for Jojo {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "离线检索和谐历史档案馆已录入的《红旗》（1958–1976 年）。用 article_id 读取正文。",
            )
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(vec![
            read_only_tool::<SearchInput, SearchOutput>(
                SEARCH,
                "离线检索《红旗》的摘要、卷期和原刊出处。日期参数仅按年份筛选。支持 terms 多词检索，正文命中可用 read_offset 直达。",
            ),
            read_only_tool::<ArticleInput, ArticleOutput>(
                ARTICLE,
                "分段读取《红旗》正文和引用。同一份本地库的 article_id 可跨会话使用。可用 read_offset 直达命中或用 next_offset 续读。",
            ),
        ]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        let result = match request.name.as_ref() {
            SEARCH => {
                let result = match parse::<SearchInput>(arguments).and_then(SearchInput::key) {
                    Ok(key) => self.backend.search(key).await,
                    Err(error) => Err(error),
                };
                tool_result(result.as_deref().map_err(Clone::clone))?
            }
            ARTICLE => {
                let result = match parse::<ArticleInput>(arguments) {
                    Ok(input) => {
                        let backend = self.backend.clone();
                        tokio::task::spawn_blocking(move || backend.article(input))
                            .await
                            .unwrap_or_else(|_| {
                                Err(ToolError::new(
                                    "local_database_error",
                                    "文章读取线程异常退出",
                                ))
                            })
                    }
                    Err(error) => Err(error),
                };
                tool_result(result)?
            }
            name => return Err(ErrorData::invalid_params(format!("未知工具 {name}"), None)),
        };
        Ok(result.into())
    }
}

fn read_only_tool<I: JsonSchema + 'static, O: JsonSchema + 'static>(
    name: &'static str,
    description: &'static str,
) -> Tool {
    Tool::new(
        name,
        description,
        schema_for_input::<I>().expect("tool uses object parameters"),
    )
    .with_output_schema::<O>()
    .with_annotations(ToolAnnotations::default().read_only(true))
}

fn parse<T: DeserializeOwned>(arguments: JsonObject) -> Result<T, ToolError> {
    serde_json::from_value(serde_json::Value::Object(arguments))
        .map_err(|error| ToolError::invalid(format!("工具参数无效（{error}）")))
}

fn tool_result<T: Serialize>(result: Result<T, ToolError>) -> Result<CallToolResult, ErrorData> {
    let serialization_error =
        |error: serde_json::Error| ErrorData::internal_error(error.to_string(), None);
    match result {
        Ok(output) => Ok(CallToolResult::structured(
            serde_json::to_value(output).map_err(serialization_error)?,
        )),
        Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(
            serde_json::to_string(&error).map_err(serialization_error)?,
        )])),
    }
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (backend, worker) = Backend::start_local(crate::local::database_path())?;
    let result = runtime.block_on(async move { serve(backend, stdio_pipes()).await });
    drop(runtime);
    worker.join().map_err(|_| "MCP 搜索线程异常退出")?;
    result
}

async fn serve<R, W>(backend: Backend, transport: (R, W)) -> Result<(), Box<dyn Error>>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    match (Jojo { backend }).serve(transport).await {
        Ok(service) => match service.waiting().await? {
            QuitReason::JoinError(error) => Err(error.into()),
            _ => Ok(()),
        },
        Err(ServerInitializeError::ConnectionClosed(_)) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests;
