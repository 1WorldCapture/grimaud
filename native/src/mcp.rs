//! In-process MCP server and client for the built-in home view.

use anyhow::{Context as _, Result, ensure};
use rmcp::{
    ErrorData, RoleClient, RoleServer, ServerHandler, ServiceExt,
    model::*,
    object,
    service::{RequestContext, RunningService},
};
use tokio::sync::oneshot;

const URI: &str = "ui://grimaud/dashboard.html";
const MIME: &str = "text/html;profile=mcp-app";

pub enum Action {
    List,
    Open(String),
}

pub struct Request {
    pub action: Action,
    pub reply: oneshot::Sender<CallToolResult>,
}

struct Home {
    requests: async_channel::Sender<Request>,
    html: &'static str,
}

fn action(params: CallToolRequestParams) -> Result<Action, ErrorData> {
    let args = params.arguments.unwrap_or_default();
    match params.name.as_ref() {
        "list_apps" if args.is_empty() => Ok(Action::List),
        "open_app"
            if args.len() == 1
                && let Some(id) = args.get("id").and_then(|id| id.as_str())
                && !id.is_empty() =>
        {
            Ok(Action::Open(id.to_owned()))
        }
        _ => Err(ErrorData::invalid_params("不支持的首页工具或参数", None)),
    }
}

impl ServerHandler for Home {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_resources().build())
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let list = Tool::new(
            "list_apps",
            "列出已添加到 Grimaud 的应用",
            object!({
                "type": "object", "properties": {}, "additionalProperties": false
            }),
        )
        .with_meta(object!({"ui": {"resourceUri": URI}}).into());
        let open = Tool::new(
            "open_app",
            "切换到指定的应用",
            object!({
                "type": "object", "properties": {"id": {"type": "string", "minLength": 1}},
                "required": ["id"], "additionalProperties": false
            }),
        )
        .with_meta(object!({"ui": {"visibility": ["app"]}}).into());
        Ok(ListToolsResult::with_all_items(vec![list, open]))
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(vec![Resource::new(URI, "Dashboard").with_mime_type(MIME)]))
    }

    async fn read_resource(
        &self,
        params: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if params.uri != URI {
            return Err(ErrorData::resource_not_found("没有这个首页资源", None));
        }
        let content = ResourceContents::text(self.html, URI).with_mime_type(MIME);
        Ok(ReadResourceResult::new(vec![content]).into())
    }

    async fn call_tool(&self, params: CallToolRequestParams, _: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let (reply, rx) = oneshot::channel();
        let request = Request { action: action(params)?, reply };
        let closed = || ErrorData::internal_error("工作台已关闭", None);
        self.requests.send(request).await.map_err(|_| closed())?;
        Ok(rx.await.map_err(|_| closed())?.into())
    }
}

pub struct Session {
    _server: RunningService<RoleServer, Home>,
    client: RunningService<RoleClient, ClientConfig>,
    pub html: String,
    pub tool: Tool,
}

impl Session {
    pub async fn connect(requests: async_channel::Sender<Request>, html: &'static str) -> Result<Self> {
        let mut config = ClientConfig::default();
        config.capabilities.extensions = Some([("io.modelcontextprotocol/ui".into(), object!({"mimeTypes": [MIME]}))].into());
        let (a, b) = tokio::io::duplex(65536);
        let (server, client) = tokio::join!(Home { requests, html }.serve(a), config.serve(b));
        let (_server, client) = (server?, client?);
        let tools = client.list_all_tools().await?;
        let tool = tools.into_iter().find(|tool| tool.name == "list_apps").context("缺少首页工具")?;
        let uri = tool.meta.as_ref().and_then(|meta| meta.get("ui")).and_then(|ui| ui["resourceUri"].as_str()).context("缺少界面地址")?;
        ensure!(uri == URI, "未获准加载该界面");
        let resource = client.read_resource(ReadResourceRequestParams::new(uri)).await?;
        let [ResourceContents::TextResourceContents { uri, mime_type, text, .. }] = resource.contents.as_slice() else {
            anyhow::bail!("首页资源格式错误");
        };
        ensure!(uri == URI && mime_type.as_deref() == Some(MIME), "首页资源与声明不符");
        Ok(Self { _server, client, html: text.clone(), tool })
    }

    pub async fn call(&self, params: serde_json::Value) -> Result<CallToolResult> {
        let request: CallToolRequestParams = serde_json::from_value(params)?;
        ensure!(matches!(request.name.as_ref(), "list_apps" | "open_app"), "无权调用该工具");
        Ok(self.client.call_tool(request).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn discover_read_and_call() {
        let (tx, rx) = async_channel::bounded(1);
        let session = Session::connect(tx, "<main>首页</main>").await.unwrap();
        assert_eq!(session.html, "<main>首页</main>");
        assert_eq!(session.client.list_resources(None).await.unwrap().resources[0].uri, URI);
        assert!(session.client.read_resource(ReadResourceRequestParams::new("file:///etc/hosts")).await.is_err());
        for params in [
            json!({"name":"add_web_app"}),
            json!({"name":"open_app","arguments":{"url":"x"}}),
            json!({"name":"list_apps","arguments":{"path":"x"}}),
        ] {
            assert!(session.call(params).await.is_err());
        }
        assert!(rx.is_empty());
        let (result, ()) = tokio::join!(session.call(json!({"name":"list_apps"})), async {
            let request = rx.recv().await.unwrap();
            assert!(matches!(request.action, Action::List));
            request.reply.send(CallToolResult::structured(json!({"apps":[]}))).unwrap();
        });
        assert_eq!(result.unwrap().structured_content, Some(json!({"apps":[]})));
    }
}
