//! 自动测试用的控制口：只听本机，要用 --control 端口 才会打开。
//! 一行一条命令，回一行 JSON。这样测试不用动用户的鼠标键盘。

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

pub type Request = (String, async_channel::Sender<serde_json::Value>);

pub fn listen(port: u16) -> std::io::Result<async_channel::Receiver<Request>> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let Ok(mut writer) = stream.try_clone() else { continue };
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let (reply, answer) = async_channel::bounded(1);
                if tx.send_blocking((line, reply)).is_err() {
                    return;
                }
                let value = answer.recv_blocking().unwrap_or_else(|_| serde_json::json!({ "error": "没有回应" }));
                if writeln!(writer, "{value}").is_err() {
                    break;
                }
            }
        }
    });
    Ok(rx)
}
