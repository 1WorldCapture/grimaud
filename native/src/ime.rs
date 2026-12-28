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

/// 别的软件眼里，现在选中的是什么：语音输入靠这个判断能不能放文字。
/// 第一次问只会让 GPUI 开始准备，要等下一帧再问一次。没选中输入框时返回 null
#[cfg(target_os = "macos")]
pub fn focused_field(window: &Window) -> Result<serde_json::Value, String> {
    use objc2::rc::Retained;
    use objc2::{msg_send, runtime::AnyObject, sel};
    use objc2_foundation::{NSRange, NSString};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err("不是 AppKit 窗口".into());
    };
    let view = handle.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: 在主线程上，视图还活着；调用的都是 NSAccessibility 的标准方法
    unsafe {
        let field: Option<Retained<AnyObject>> = msg_send![view, accessibilityFocusedUIElement];
        let Some(field) = field else { return Ok(serde_json::Value::Null) };
        let role: Option<Retained<NSString>> = msg_send![&*field, accessibilityRole];
        let value: Option<Retained<AnyObject>> = msg_send![&*field, accessibilityValue];
        let value = value.and_then(|value| value.downcast::<NSString>().ok());
        let selected: NSRange = msg_send![&*field, accessibilitySelectedTextRange];
        let writable: bool = msg_send![&*field, isAccessibilitySelectorAllowed: sel!(setAccessibilityValue:)];
        Ok(serde_json::json!({
            "role": role.map(|role| role.to_string()),
            "value": value.map(|value| value.to_string()),
            "selected": [selected.location, selected.length],
            "writable": writable,
        }))
    }
}

#[cfg(not(target_os = "macos"))]
pub fn focused_field(_: &Window) -> Result<serde_json::Value, String> {
    Err("只在 Mac 上可用".into())
}

#[cfg(not(target_os = "macos"))]
pub fn send(_: &Window, input: Input) -> Result<(), String> {
    let (Input::Mark(text) | Input::Commit(text)) = input;
    Err(format!("只在 Mac 上可用：{text}"))
}
