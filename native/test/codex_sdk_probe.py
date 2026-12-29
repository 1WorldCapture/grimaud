# /// script
# requires-python = ">=3.10"
# dependencies = ["openai-codex==0.177.4"]
# ///
"""Exercise the SDK and its bundled App Server against a local Responses fixture."""

import json
import os
import signal
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch

from openai_codex.client import CodexClient, CodexConfig
from openai_codex.generated.v2_all import ThreadDeleteResponse

IMAGE = (
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC"
    "AAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
)
TOOL = {
    "type": "function",
    "name": "read_page",
    "description": "读取页面结构",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": False},
}
CONFIG = """
model_provider = "mock"
model = "gpt-5.4"
web_search = "disabled"
sandbox_mode = "read-only"
approval_policy = "never"

[model_providers.mock]
name = "mock"
base_url = "http://127.0.0.1:{port}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0

[features]
shell_tool = false
unified_exec = false
apps = false
plugins = false
goals = false
view_image = false
image_generation = false
multi_agent_v2 = false
# This pinned runtime still exposes V1 tools when only V2 is off.
multi_agent = false
memories = false
"""


class Responses(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        self.server.requests.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        n = len(self.server.requests)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def send(name, **fields):
            event = "response." + name
            body = json.dumps({"type": event, **fields})
            self.wfile.write(f"event: {event}\ndata: {body}\n\n".encode())

        response_id = f"resp_{n}"
        send("created", response={"id": response_id, "status": "in_progress"})
        if n == 4:
            self.server.waiting.set()
            self.server.release.wait(10)
            return
        if n == 1:
            item = dict(type="function_call", id="fc_1", call_id="call_1", name="read_page", arguments="{}")
            send("output_item.added", output_index=0, item=dict(item, arguments=""))
            send("function_call_arguments.delta", item_id=item["id"], output_index=0, delta="{}")
        else:
            text = "收到模拟页面"
            item = dict(type="message", id=f"msg_{n}", role="assistant", content=[dict(type="output_text", text=text)])
            send("output_item.added", output_index=0, item=dict(item, content=[]))
            send("output_text.delta", item_id=item["id"], output_index=0, content_index=0, delta=text)
        send("output_item.done", output_index=0, item=item)
        send("completed", response={"id": response_id, "status": "completed", "output": [item]})


def run_turn(client, thread_id, text, interrupt_when=None):
    turn_id = client.turn_start(thread_id, text).turn.id
    chunks = []
    try:
        while True:
            event = client.next_turn_notification(turn_id)
            if event.method == "turn/started" and interrupt_when is not None:
                if not interrupt_when.wait(5):
                    raise TimeoutError("模拟服务没有收到待中断的请求")
                client.turn_interrupt(thread_id, turn_id)
            if event.method == "item/agentMessage/delta":
                chunks.append(event.payload.delta)
            if event.method == "turn/completed":
                status = event.payload.turn.status.value
                assert status == ("interrupted" if interrupt_when else "completed"), status
                assert "".join(chunks) == ("" if interrupt_when else "收到模拟页面")
                return turn_id
    finally:
        client.unregister_turn_notifications(turn_id)


def probe(root, server):
    work = root / "work"
    work.mkdir()
    (root / "config.toml").write_text(CONFIG.format(port=server.server_port))
    config = CodexConfig(cwd=str(work), experimental_api=True)
    calls = []

    def handle(method, params):
        assert method == "item/tool/call" and params["tool"] == "read_page"
        calls.append((params["threadId"], params["turnId"], params["callId"]))
        return {
            "success": True,
            "contentItems": [
                {"type": "inputText", "text": "模拟页面标题"},
                {"type": "inputImage", "imageUrl": IMAGE},
            ],
        }

    with CodexClient(config, approval_handler=handle) as client:
        client.initialize()
        thread_id = client.thread_start({
            "cwd": str(work),
            "environments": [],
            "baseInstructions": "你是 Grimaud 应用助手。",
            "dynamicTools": [TOOL],
        }).thread.id
        turn_id = run_turn(client, thread_id, "读取模拟页面")
        assert calls == [(thread_id, turn_id, "call_1")]

    with CodexClient(config, approval_handler=handle) as client:
        client.initialize()
        resumed = client.thread_resume(thread_id)
        assert resumed.thread.id == thread_id
        run_turn(client, thread_id, "继续")
        assert len(server.requests) == 3
        for request in server.requests:
            tools = {tool.get("name", tool["type"]): tool for tool in request["tools"]}
            assert set(tools) == {"read_page", "message_user"}, set(tools)
            assert [t["name"] for t in tools["message_user"]["tools"]] == ["request_user_input"]
        for request in server.requests[1:]:
            result = next(i for i in request["input"] if i["type"] == "function_call_output")
            assert result["call_id"] == "call_1"
            assert result["output"][0]["text"] == "模拟页面标题"
            assert result["output"][1]["image_url"] == IMAGE
        run_turn(client, thread_id, "停止测试", server.waiting)
        files = list(root.rglob(f"*{thread_id}.jsonl"))
        assert files and IMAGE in files[0].read_text()
        client.request("thread/delete", {"threadId": thread_id}, response_model=ThreadDeleteResponse)
        assert not list(root.rglob(f"*{thread_id}.jsonl"))


def timeout(*_):
    raise TimeoutError("Codex SDK 验证超时")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("请启用 Python 断言")
    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(30)
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Responses) as server:
        server.requests = []
        server.waiting = threading.Event()
        server.release = threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            env = {"HOME": tmp, "CODEX_HOME": tmp, "PATH": os.defpath, "TMPDIR": tmp}
            with patch.dict(os.environ, env, clear=True):
                probe(Path(tmp), server)
        finally:
            server.release.set()
            server.shutdown()
            signal.alarm(0)
    print("通过了工具调用、图文回传、流式输出、重启恢复、中断和会话文件删除验证")
