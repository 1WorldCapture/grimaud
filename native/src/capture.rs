//! 桌面窗口的实时画面。用系统的 ScreenCaptureKit，窗口被挡住也有画面；画面一直留在显存里，不经过我们的内存。

use gpui_kit::{Bounds, Pixels, Size, Window};

pub enum Update {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Frame(Frame),
    /// 画面断了，括号里是给用户看的原因
    Stopped(String),
}

pub use platform::{Capture, Frame};

/// 按比例缩放到区域里，居中
pub fn fit(area: Bounds<Pixels>, size: Size<Pixels>) -> Bounds<Pixels> {
    let scale = (area.size.width / size.width).min(area.size.height / size.height);
    let shown = gpui_kit::size(size.width * scale, size.height * scale);
    Bounds::centered_at(area.center(), shown)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::{Arc, Mutex};

    use async_channel::{Receiver, Sender};
    use block2::RcBlock;
    use core_foundation::base::TCFType as _;
    use core_video::pixel_buffer::{CVPixelBuffer, CVPixelBufferRef, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange};
    use dispatch2::{DispatchQueue, DispatchRetained};
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, DefinedClass as _, define_class, msg_send};
    use objc2_core_foundation::CFRetained;
    use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
    use objc2_foundation::NSError;
    use objc2_screen_capture_kit::{
        SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType,
    };

    use super::*;

    const FRAME_RATE: i32 = 30;

    pub struct Frame(CVPixelBuffer);

    // SAFETY: CVPixelBuffer 的引用计数是线程安全的，画面送出后没人再改它的内容。
    unsafe impl Send for Frame {}

    impl Frame {
        pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
            window.paint_surface(bounds, self.0.clone());
        }
    }

    struct Ivars {
        updates: Sender<Update>,
    }

    define_class!(
        // SAFETY: NSObject 对子类没有额外要求，Output 也没有实现 Drop
        #[unsafe(super(NSObject))]
        #[ivars = Ivars]
        struct Output;

        unsafe impl NSObjectProtocol for Output {}

        unsafe impl SCStreamOutput for Output {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn did_output(&self, _: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
                // 画面没变化时也会来一次，只是不带图
                if kind == SCStreamOutputType::Screen
                    && let Some(image) = unsafe { sample.image_buffer() }
                {
                    let image = CFRetained::as_ptr(&image).as_ptr() as CVPixelBufferRef;
                    // SAFETY: 两个库里都是同一个 CVImageBuffer；wrap_under_get_rule 会自己加一次引用
                    let frame = Frame(unsafe { CVPixelBuffer::wrap_under_get_rule(image) });
                    // 界面来不及画时只留最新的一张
                    self.ivars().updates.force_send(Update::Frame(frame)).ok();
                }
            }
        }

        unsafe impl SCStreamDelegate for Output {
            #[unsafe(method(stream:didStopWithError:))]
            fn did_stop(&self, _: &SCStream, _: &NSError) {
                self.ivars().updates.force_send(Update::Stopped("窗口关掉了，点“重新连接”再打开".into())).ok();
            }
        }
    );

    struct Running {
        stream: Retained<SCStream>,
        /// SCStream 不会替我们留着它们
        _output: Retained<Output>,
        _queue: DispatchRetained<DispatchQueue>,
    }

    // SAFETY: SCStream 可以在任何线程上启动和停止
    unsafe impl Send for Running {}

    impl Drop for Running {
        fn drop(&mut self) {
            // SAFETY: 不需要知道停止的结果
            unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
        }
    }

    enum Slot {
        Starting,
        /// 留着它，画面才不会停
        Running(#[expect(dead_code)] Running),
        /// 还没启动好就不要了
        Dropped,
    }

    /// 丢掉它就停止
    pub struct Capture(Arc<Mutex<Slot>>);

    impl Drop for Capture {
        fn drop(&mut self) {
            let old = std::mem::replace(&mut *self.0.lock().unwrap(), Slot::Dropped);
            drop(old);
        }
    }

    impl Capture {
        /// `pixels` 是窗口的大小，按屏幕像素算
        pub fn start(window: u64, pixels: (usize, usize)) -> (Self, Receiver<Update>) {
            let (updates, receiver) = async_channel::bounded(1);
            let slot = Arc::new(Mutex::new(Slot::Starting));
            let handler = RcBlock::new({
                let slot = slot.clone();
                move |content: *mut SCShareableContent, error: *mut NSError| {
                    // SAFETY: 系统给的指针在回调期间有效，两个里只有一个不为空
                    let result = match unsafe { (content.as_ref(), error.as_ref()) } {
                        (Some(content), _) => unsafe { open(content, window, pixels, &updates) },
                        (None, error) => Err(error.map(|error| error.localizedDescription().to_string()).unwrap_or_default()),
                    };
                    match result {
                        Ok(running) => {
                            let mut slot = slot.lock().unwrap();
                            if matches!(*slot, Slot::Starting) {
                                *slot = Slot::Running(running);
                            }
                        }
                        Err(reason) => {
                            updates.force_send(Update::Stopped(format!("拿不到窗口画面：{reason}"))).ok();
                        }
                    }
                }
            });
            // SAFETY: 回调最多执行一次，系统会留着这个 block
            unsafe {
                SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                    true, false, &handler,
                );
            }
            (Self(slot), receiver)
        }
    }

    /// SAFETY: 参数都是有效的 ScreenCaptureKit 对象
    unsafe fn open(
        content: &SCShareableContent,
        window: u64,
        (width, height): (usize, usize),
        updates: &Sender<Update>,
    ) -> Result<Running, String> {
        let windows = unsafe { content.windows() };
        let target = windows.iter().find(|item| u64::from(unsafe { item.windowID() }) == window).ok_or("窗口已经关掉了")?;
        let output: Retained<Output> = {
            let this = Output::alloc().set_ivars(Ivars { updates: updates.clone() });
            unsafe { msg_send![super(this), init] }
        };
        let queue = DispatchQueue::new("com.grimaud.capture", None);
        let failed = {
            let updates = updates.clone();
            RcBlock::new(move |error: *mut NSError| {
                if let Some(error) = unsafe { error.as_ref() } {
                    let reason = error.localizedDescription();
                    updates.force_send(Update::Stopped(format!("拿不到窗口画面：{reason}"))).ok();
                }
            })
        };
        let stream = unsafe {
            let filter = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &target);
            let config = SCStreamConfiguration::new();
            config.setWidth(width);
            config.setHeight(height);
            config.setScalesToFit(true);
            config.setShowsCursor(false);
            config.setIgnoreShadowsSingleWindow(true);
            config.setMinimumFrameInterval(CMTime { value: 1, timescale: FRAME_RATE, flags: CMTimeFlags::Valid, epoch: 0 });
            // GPUI 只认这种格式，并且按 BT.601 换算颜色
            config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
            config.setColorMatrix(objc2_core_video::kCVImageBufferYCbCrMatrix_ITU_R_601_4);
            let delegate = ProtocolObject::from_ref(&*output);
            let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, Some(delegate));
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|error| error.localizedDescription().to_string())?;
            stream.startCaptureWithCompletionHandler(Some(&failed));
            stream
        };
        Ok(Running { stream, _output: output, _queue: queue })
    }

}

#[cfg(not(target_os = "macos"))]
mod platform {
    use async_channel::Receiver;

    use super::*;

    pub struct Frame;

    impl Frame {
        pub fn paint(&self, _: Bounds<Pixels>, _: &mut Window) {}
    }

    pub struct Capture;

    impl Capture {
        pub fn start(_: u64, _: (usize, usize)) -> (Self, Receiver<Update>) {
            let (updates, receiver) = async_channel::bounded(1);
            updates.try_send(Update::Stopped("实时画面只在 Mac 上有".into())).ok();
            (Self, receiver)
        }
    }
}
