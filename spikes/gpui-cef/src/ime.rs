//! 自动测试用：像 macOS 输入法那样，直接调用窗口的文字输入接口（NSTextInputClient）。
//! 覆盖“输入法 → GPUI → Chromium”这一段；真正的候选窗口还要人来看。

use gpui_kit::Window;

pub enum Input {
    /// 正在拼的字，带下划线
    Mark(String),
    /// 选定上屏
    Commit(String),
    /// 按下 Command 加一个字母，走系统分派快捷键的路
    Command(char, u16),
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
    // 输入法把字交给窗口里有键盘焦点的视图：平时是 GPUI 的，网页直接显示时可能是 Chromium 的
    let view = handle.ns_view.as_ptr() as *mut AnyObject;
    // SAFETY: 在主线程上，窗口还开着。
    let window: *mut AnyObject = unsafe { msg_send![view, window] };
    let view: *mut AnyObject = unsafe { msg_send![window, firstResponder] };
    let window = window as usize;
    let view = view as usize;
    dispatch2::DispatchQueue::main().exec_async(move || {
        let view = view as *mut AnyObject;
        let nowhere = NSRange::new(NSNotFound as usize, 0);
        // SAFETY: 在主线程上，调用的是键盘焦点所在视图实现的 NSTextInputClient 方法；测试期间窗口一直开着。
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
                Input::Command(letter, code) => {
                    const KEY_DOWN: usize = 10;
                    const COMMAND: usize = 1 << 20;
                    let window = window as *mut AnyObject;
                    let number: isize = msg_send![window, windowNumber];
                    let text = NSString::from_str(&letter.to_string());
                    let event: *mut AnyObject = msg_send![
                        objc2::class!(NSEvent),
                        keyEventWithType: KEY_DOWN,
                        location: objc2_foundation::NSPoint::new(0., 0.),
                        modifierFlags: COMMAND,
                        timestamp: 0f64,
                        windowNumber: number,
                        context: std::ptr::null_mut::<AnyObject>(),
                        characters: &*text,
                        charactersIgnoringModifiers: &*text,
                        isARepeat: false,
                        keyCode: *code
                    ];
                    let _: bool = msg_send![window, performKeyEquivalent: event];
                }
            }
        }
    });
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn send(_: &Window, input: Input) -> Result<(), String> {
    let text = match input {
        Input::Mark(text) | Input::Commit(text) => text,
        Input::Command(letter, code) => format!("{letter}（{code}）"),
    };
    Err(format!("只在 Mac 上可用：{text}"))
}
