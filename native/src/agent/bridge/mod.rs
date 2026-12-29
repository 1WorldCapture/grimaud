//! A per-turn loopback translator for Codex. Neither the listener nor its
//! random bearer credential survives the turn. Only the selected upstream is reachable.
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

pub struct Bridge {
    pub local: Ready,
    task: JoinHandle<()>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Bridge {
    pub async fn start(ready: &Ready) -> Result<Option<Self>> {
        // Explicit effort is injected even for models missing in Codex's built-in catalog.
        if ready.api == Api::Responses && ready.effort.is_none() {
            return Ok(None);
        }
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let token = Uuid::new_v4().simple().to_string();
        let mut local = ready.clone();
        local.base_url = format!("http://{}/v1", listener.local_addr()?);
        local.key = token.clone();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(300))
            .build()?;
        let state = Arc::new(Upstream { ready: ready.clone(), client, auth: format!("Bearer {token}"), signatures: Default::default() });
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
        Ok(Some(Self { local, task }))
    }
}

struct Upstream {
    ready: Ready,
    client: reqwest::Client,
    auth: String,
    signatures: Signatures,
}

fn failure(status: u16, message: &str) -> Response<Body> {
    let (tx, rx) = mpsc::channel(1);
    let _ = tx.try_send(Ok(Frame::data(Bytes::from(json!({"error":{"message":message}}).to_string()))));
    Response::builder().status(status).header("Content-Type", "application/json").body(StreamBody::new(ReceiverStream::new(rx))).unwrap()
}

async fn serve(req: Request<Incoming>, up: Arc<Upstream>) -> Result<Response<Body>, Infallible> {
    if req.method() != Method::POST
        || req.uri().path() != "/v1/responses"
        || req.headers().get("authorization").and_then(|h| h.to_str().ok()) != Some(up.auth.as_str())
    {
        return Ok(failure(403, "请求未授权"));
    }
    let Ok(body) = Limited::new(req.into_body(), 64 * 1024 * 1024).collect().await else { return Ok(failure(413, "对话内容过长")) };
    let Ok(input) = serde_json::from_slice::<Value>(&body.to_bytes()) else { return Ok(failure(400, "请求格式错误")) };
    let ready = &up.ready;
    let Ok((url, payload)) = request::convert(ready, input, &up.signatures) else {
        return Ok(failure(400, "无法转换工具参数或模型名称"));
    };
    let result = ready.api.auth(up.client.post(url), &ready.key).json(&payload).send().await;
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
            result=stream::forward(api,&mut response,&tx,signatures)=>{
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
