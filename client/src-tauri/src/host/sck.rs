use std::ptr::NonNull;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::{Result, anyhow};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{NSArray, NSError, NSNumber, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamOutput, SCStreamOutputType, SCWindow,
};

const TIMEOUT: Duration = Duration::from_secs(5);

/// 让系统登记屏幕录制请求。只查询可共享内容，不读取结果，也不启动采集流。
/// 无论是否授权都在主线程继续；系统没回应也不能一直挡着辅助功能提示或“打开设置”。
pub(super) fn request_access(next: impl FnOnce() + Send + 'static) {
    let next = Arc::new(Mutex::new(Some(next)));
    let finish = move || {
        if let Some(next) = next.lock().unwrap().take() {
            DispatchQueue::main().exec_async(next);
        }
    };
    let reply = finish.clone();
    let block = RcBlock::new(move |_: *mut SCShareableContent, error: *mut NSError| {
        if let Some(e) = unsafe { error.as_ref() } {
            tracing::debug!("requesting screen recording access: {}", error_code(e));
        }
        reply();
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &block,
        );
    }
    let _ = DispatchQueue::main().after(TIMEOUT.try_into().unwrap(), finish);
}

struct Handoff<T>(T);
unsafe impl<T> Send for Handoff<T> {}

pub struct Sample(pub CFRetained<CMSampleBuffer>);
unsafe impl Send for Sample {}

impl Sample {
    pub fn retain(sb: &CMSampleBuffer) -> Self {
        Self(unsafe { CFRetained::retain(NonNull::from(sb)) })
    }
}

pub fn error_code(e: &NSError) -> String {
    tracing::debug!("ScreenCaptureKit error: {}", e.localizedDescription());
    format!("{} {}", e.domain(), e.code())
}

type OnSample = Box<dyn Fn(&CMSampleBuffer, SCStreamOutputType) + Send + Sync>;
type OnStop = Box<dyn Fn(String) + Send + Sync>;

pub struct Handlers {
    on_sample: OnSample,
    on_stop: OnStop,
}

define_class!(
    // SAFETY: NSObject 没有特殊的子类化要求；本类没有实现 Drop（实例变量会被正常释放）
    #[unsafe(super(NSObject))]
    #[name = "AirhandStreamOutput"]
    #[ivars = Handlers]
    struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (self.ivars().on_sample)(sample, kind);
            }));
        }
    }

    unsafe impl SCStreamDelegate for StreamOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop(&self, _stream: &SCStream, error: &NSError) {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (self.ivars().on_stop)(error_code(error));
            }));
        }
    }
);

impl StreamOutput {
    fn new(handlers: Handlers) -> Retained<Self> {
        let this = Self::alloc().set_ivars(handlers);
        unsafe { msg_send![super(this), init] }
    }
}

pub struct Target {
    display: Retained<SCDisplay>,
    excluded: Retained<NSArray<SCWindow>>,
}

pub fn shareable_display(id: u32, exclude: &[u32]) -> Result<Target> {
    let (tx, rx) = mpsc::channel::<Result<Handoff<Retained<SCShareableContent>>, String>>();
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let r = match unsafe { Retained::retain(content) } {
                Some(c) => Ok(Handoff(c)),
                None => Err(unsafe { error.as_ref() }
                    .map(error_code)
                    .unwrap_or_else(|| "unknown error".into())),
            };
            let _ = tx.send(r);
        },
    );
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false,
            exclude.is_empty(),
            &block,
        );
    }
    let content = rx
        .recv_timeout(TIMEOUT)
        .map_err(|_| anyhow!("ScreenCaptureKit didn't respond in time"))?
        .map_err(|e| anyhow!("can't list the screens (SCShareableContent: {e})"))?
        .0;
    let displays = unsafe { content.displays() };
    let display = (0..displays.count())
        .map(|i| displays.objectAtIndex(i))
        .find(|d| unsafe { d.displayID() } == id)
        .ok_or_else(|| anyhow!("ScreenCaptureKit doesn't know display {id}"))?;
    let mut excluded = Vec::new();
    if !exclude.is_empty() {
        let windows = unsafe { content.windows() };
        excluded.extend(
            (0..windows.count())
                .map(|i| windows.objectAtIndex(i))
                .filter(|w| exclude.contains(&unsafe { w.windowID() })),
        );
        if excluded.len() < exclude.len() {
            return Err(anyhow!(
                "ScreenCaptureKit doesn't list the privacy mode's black windows yet"
            ));
        }
    }
    Ok(Target {
        display,
        excluded: NSArray::from_retained_slice(&excluded),
    })
}

pub struct Stream {
    stream: Retained<SCStream>,
    _output: Retained<StreamOutput>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Stream {
    pub fn start(
        target: &Target,
        config: &SCStreamConfiguration,
        kinds: &[SCStreamOutputType],
        label: &str,
        on_sample: impl Fn(&CMSampleBuffer, SCStreamOutputType) + Send + Sync + 'static,
        on_stop: impl Fn(String) + Send + Sync + 'static,
    ) -> Result<Self> {
        let output = StreamOutput::new(Handlers {
            on_sample: Box::new(on_sample),
            on_stop: Box::new(on_stop),
        });
        let queue = DispatchQueue::new(label, None);
        let stream = unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &target.display,
                &target.excluded,
            );
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                config,
                Some(ProtocolObject::from_ref(&*output)),
            )
        };
        for &kind in kinds {
            unsafe {
                stream.addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    kind,
                    Some(&queue),
                )
            }
            .map_err(|e| anyhow!("SCStream addStreamOutput failed: {}", error_code(&e)))?;
        }
        wait(|done| unsafe { stream.startCaptureWithCompletionHandler(Some(done)) })
            .map_err(|e| anyhow!("can't start ScreenCaptureKit capture ({e})"))?;
        Ok(Self {
            stream,
            _output: output,
            _queue: queue,
        })
    }

    pub fn update(&self, config: &SCStreamConfiguration) {
        unsafe {
            self.stream
                .updateConfiguration_completionHandler(config, None)
        };
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let stream = &self.stream;
        if let Err(e) = wait(|done| unsafe { stream.stopCaptureWithCompletionHandler(Some(done)) })
        {
            tracing::debug!("stopping ScreenCaptureKit capture: {e}");
        }
    }
}

fn wait(call: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<Option<String>>();
    let block = RcBlock::new(move |e: *mut NSError| {
        let _ = tx.send(unsafe { e.as_ref() }.map(error_code));
    });
    call(&block);
    match rx.recv_timeout(TIMEOUT) {
        Ok(None) => Ok(()),
        Ok(Some(e)) => Err(e),
        Err(_) => Err("timed out".into()),
    }
}

pub fn frame_status(sb: &CMSampleBuffer) -> Option<isize> {
    use objc2_foundation::NSDictionary;
    let array = unsafe { sb.sample_attachments_array(false) }?;
    let array: &NSArray<NSDictionary<NSString, NSNumber>> =
        unsafe { &*CFRetained::as_ptr(&array).as_ptr().cast() };
    if array.count() == 0 {
        return None;
    }
    let info = array.objectAtIndex(0);
    let key: &NSString = unsafe { objc2_screen_capture_kit::SCStreamFrameInfoStatus };
    info.objectForKey(key).map(|n| n.integerValue())
}

unsafe impl Send for Stream {}

#[cfg(test)]
pub(crate) fn require_permission() -> bool {
    let ok = crate::host::macos::screen_allowed();
    if !ok {
        println!("没有屏幕录制权限，跳过（系统设置 → 隐私与安全性 → 屏幕与系统录音）");
    }
    ok
}
