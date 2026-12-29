//! Run one turn from a resolved bot context. UI bindings stay on the main thread.

use std::path::{Path, PathBuf};

use anyhow::Result;
use async_channel::Receiver;
use serde_json::Value;
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::codex;
use super::models::{RUNTIME, Ready};
use super::tools::{Call, ToolDef};

pub(super) struct Context {
    pub instructions: String,
    pub tools: Vec<ToolDef>,
    pub state: PathBuf,
}

pub(super) enum Update {
    Delta(String),
    Text(String),
    Start(String, &'static str, Value),
    Result(String, String),
}

pub(super) struct Turn {
    pub calls: Receiver<Call>,
    pub updates: UnboundedReceiver<Update>,
    pub worker: JoinHandle<Result<()>>,
}

pub(super) fn reset(state: &Path) -> Result<()> {
    codex::forget(state)?;
    let session = state.join("codex");
    if session.try_exists()? {
        std::fs::remove_dir_all(session)?;
    }
    Ok(())
}

pub(super) fn start(context: Context, ready: Ready, text: String, cancel: CancellationToken, shell: Option<Value>) -> Turn {
    let (calls, incoming) = async_channel::unbounded();
    let (events, updates) = mpsc::unbounded_channel();
    let request =
        codex::Request { ready, prompt: context.instructions, tools: context.tools, shell, text, calls, events, cancel };
    let worker = RUNTIME.spawn(async move { request.run(&context.state, false).await });
    Turn { calls: incoming, updates, worker }
}
