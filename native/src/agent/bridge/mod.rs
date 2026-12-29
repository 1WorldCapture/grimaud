//! One authenticated loopback endpoint, with credentials and images scoped to a single turn.
mod request;
mod stream;

use super::models::{Api, Ready};
use anyhow::{Context, Result, ensure};
use http_body_util::{BodyExt, Limited, StreamBody};
use hyper::{
    Method, Request, Response,
    body::{Bytes, Frame, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::{
    net::TcpListener,
    sync::mpsc,
    task::{JoinHandle, JoinSet},
};
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

type Body = StreamBody<ReceiverStream<Result<Frame<Bytes>, Infallible>>>;
type Sender = mpsc::Sender<Result<Frame<Bytes>, Infallible>>;
type Signatures = Arc<Mutex<HashMap<String, Value>>>;

type Routes = Arc<Mutex<HashMap<String, Arc<Upstream>>>>;

pub(super) struct Bridge {
    pub url: String,
    pub token: String,
    routes: Routes,
    task: JoinHandle<()>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct Turn {
    routes: Routes,
    thread: String,
    up: Arc<Upstream>,
    pub orders: mpsc::UnboundedReceiver<(String, String)>,
}

impl Turn {
    pub fn bind(&self, id: &str) {
        self.up.turn.send_replace(Some(id.to_owned()));
    }

    pub fn image(&self, url: String) -> String {
        let marker = format!("[本轮截图 {}]", Uuid::new_v4().simple());
        self.up.images.lock().unwrap().insert(marker.clone(), url);
        marker
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.routes.lock().unwrap().remove(&self.thread);
        self.up.cancel.cancel();
        self.up.images.lock().unwrap().clear();
    }
}

impl Bridge {
    pub fn register(&self, thread: &str, ready: &Ready, tools: Vec<&'static str>) -> Result<Turn> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(300))
            .build()?;
        let (order, orders) = mpsc::unbounded_channel();
        let up = Arc::new(Upstream {
            ready: ready.clone(),
            client,
            tools,
            order,
            turn: tokio::sync::watch::channel(None).0,
            cancel: Default::default(),
            images: Default::default(),
            signatures: Default::default(),
        });
        let mut routes = self.routes.lock().unwrap();
        ensure!(!routes.contains_key(thread), "模型请求尚未结束");
        routes.insert(thread.to_owned(), up.clone());
        Ok(Turn { routes: self.routes.clone(), thread: thread.to_owned(), up, orders })
    }

    pub async fn start() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let token = Uuid::new_v4().simple().to_string();
        let url = format!("http://{}/v1", listener.local_addr()?);
        let routes = Routes::default();
        let state = Arc::new(Router { auth: format!("Bearer {token}"), routes: routes.clone() });
        let task = tokio::spawn(async move {
            let mut jobs = JoinSet::new();
            loop {
                tokio::select! {
                    _=jobs.join_next(),if !jobs.is_empty()=>{},
                    Ok((socket,_))=listener.accept(),if jobs.len()<12=>{
                        let state=state.clone();
                        jobs.spawn(async move {
                            let service=service_fn(move|req|serve(req,state.clone()));
                            let conn=http1::Builder::new().keep_alive(false).serve_connection(TokioIo::new(socket),service);
                            let _=tokio::time::timeout(Duration::from_secs(360),conn).await;
                        });
                    }
                }
            }
        });
        Ok(Self { url, token, routes, task })
    }
}

struct Router {
    auth: String,
    routes: Routes,
}

struct Upstream {
    ready: Ready,
    client: reqwest::Client,
    tools: Vec<&'static str>,
    order: mpsc::UnboundedSender<(String, String)>,
    turn: tokio::sync::watch::Sender<Option<String>>,
    cancel: tokio_util::sync::CancellationToken,
    images: Mutex<HashMap<String, String>>,
    signatures: Signatures,
}

fn failure(status: u16, message: &str) -> Response<Body> {
    let (tx, rx) = mpsc::channel(1);
    let _ = tx.try_send(Ok(Frame::data(Bytes::from(json!({"error":{"message":message}}).to_string()))));
    Response::builder().status(status).header("Content-Type", "application/json").body(StreamBody::new(ReceiverStream::new(rx))).unwrap()
}

async fn serve(req: Request<Incoming>, router: Arc<Router>) -> Result<Response<Body>, Infallible> {
    if req.method() != Method::POST
        || req.uri().path() != "/v1/responses"
        || req.headers().get("authorization").and_then(|h| h.to_str().ok()) != Some(router.auth.as_str())
    {
        return Ok(failure(403, "请求未授权"));
    }
    let Some(thread) = req.headers().get("thread-id").and_then(|s| s.to_str().ok()) else { return Ok(failure(403, "缺少会话")) };
    let Some(up) = router.routes.lock().unwrap().get(thread).cloned() else { return Ok(failure(403, "未知会话")) };
    let meta =
        req.headers().get("x-codex-turn-metadata").and_then(|s| serde_json::from_slice::<Value>(s.as_bytes()).ok()).unwrap_or_default();
    let mut turn = up.turn.subscribe();
    let expected = tokio::select! {
        _=up.cancel.cancelled()=>return Ok(failure(403,"任务已停止")),
        id=turn.wait_for(Option::is_some)=>id.ok().and_then(|s|s.clone()),
    };
    if expected.is_none() || meta["turn_id"].as_str() != expected.as_deref() {
        return Ok(failure(403, "轮次不符"));
    }
    let Ok(body) = Limited::new(req.into_body(), 64 * 1024 * 1024).collect().await else { return Ok(failure(413, "对话内容过长")) };
    let Ok(mut input) = serde_json::from_slice::<Value>(&body.to_bytes()) else { return Ok(failure(400, "请求格式错误")) };
    if let Some(tools) = input["tools"].as_array_mut() {
        tools.retain(|t| t["name"].as_str().is_some_and(|name| up.tools.contains(&name)));
    }
    // Only expand opaque references in tool results, after Codex has persisted its own history.
    for item in input["input"].as_array_mut().into_iter().flatten() {
        if item["type"] != "function_call_output" {
            continue;
        }
        let images = up.images.lock().unwrap();
        if let Some(url) = item["output"].as_str().and_then(|s| images.get(s)) {
            item["output"] = json!([{"type":"input_image","image_url":url}]);
        }
        for part in item["output"].as_array_mut().into_iter().flatten() {
            if let Some(url) = part["text"].as_str().and_then(|s| images.get(s)) {
                *part = json!({"type":"input_image","image_url":url});
            }
        }
    }
    let ready = &up.ready;
    let Ok((url, payload)) = request::convert(ready, input, &up.signatures) else {
        return Ok(failure(400, "无法转换工具参数或模型名称"));
    };
    let result = tokio::select! {
        _=up.cancel.cancelled()=>return Ok(failure(410,"任务已停止")),
        result=ready.api.auth(up.client.post(url), &ready.key).json(&payload).send()=>result,
    };
    let mut response = match result {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => return Ok(failure(r.status().as_u16(), &format!("模型服务返回 {}，请检查密钥、模型和协议", r.status()))),
        Err(_) => return Ok(failure(502, "无法连接模型服务")),
    };
    let (tx, rx) = mpsc::channel(12);
    let api = ready.api;
    let signatures = up.signatures.clone();
    tokio::spawn(async move {
        tokio::select! {
            _=tx.closed()=>{},
            _=up.cancel.cancelled()=>{},
            result=stream::forward(api,&mut response,&tx,signatures,&up.order)=>{
                if result.is_err(){
                    let _=send(&tx,json!({"type":"response.failed","response":{"status":"failed","error":{"code":"server_error","message":"模型回复中断或格式不兼容"}}})).await;
                }
            }
        }
    });
    Ok(Response::builder().header("Content-Type", "text/event-stream").body(StreamBody::new(ReceiverStream::new(rx))).unwrap())
}

async fn send(tx: &Sender, event: Value) -> Result<()> {
    let kind = event["type"].as_str().context("missing type")?;
    tx.send(Ok(Frame::data(Bytes::from(format!("event: {kind}\ndata: {event}\n\n"))))).await?;
    Ok(())
}
