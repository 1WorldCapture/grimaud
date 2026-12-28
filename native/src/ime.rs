//! 自动测试用：像 macOS 输入法那样，直接调用窗口的文字输入接口（NSTextInputClient）。
//! 覆盖“输入法 → GPUI → Chromium”这一段；真正的候选窗口还要人来看。

use gpui_kit::Window;

pub enum Input {
    /// 正在拼的字，带下划线
    Mark(String),
    /// 选定上屏
    Commit(String),
}

/// 安排在主线程的下一轮执行：这时 GPUI 没有占着自己的状态，和真实输入一样。
#[cfg(target_os = "macos")]
pub fn send(window: &Window, input: Input) -> Result<(), String> {
    use objc2::{msg_send, runtime::AnyObject};
    use objc2_foundation::{NSNotFound, NSRange, NSString};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err("不是 AppKit 窗口".into());
    };
    let view = handle.ns_view.as_ptr() as usize;
    dispatch2::DispatchQueue::main().exec_async(move || {
        let view = view as *mut AnyObject;
        let nowhere = NSRange::new(NSNotFound as usize, 0);
        // SAFETY: 在主线程上，调用的是 GPUI 视图实现的 NSTextInputClient 方法；测试期间窗口一直开着。
        unsafe {
            match &input {
                Input::Mark(text) => {
                    let caret = NSRange::new(text.encode_utf16().count(), 0);
                    let text = NSString::from_str(text);
                    let _: () = msg_send![view, setMarkedText: &*text, selectedRange: caret, replacementRange: nowhere];
                }
                Input::Commit(text) => {
                    let text = NSString::from_str(text);
                    let _: () = msg_send![view, insertText: &*text, replacementRange: nowhere];
                }
            }
        }
    });
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn send(_: &Window, input: Input) -> Result<(), String> {
    let (Input::Mark(text) | Input::Commit(text)) = input;
    Err(format!("只在 Mac 上可用：{text}"))
}
