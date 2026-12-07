use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::NonNull;

use airhand_proto::session::MicState;
use anyhow::{Result, anyhow, bail};

use super::{AHEAD_MS, Format, Output, Sample, Status};

unsafe extern "C" {
    #[cfg(target_os = "macos")]
    fn ah_mic_cleanup(
        uid: *const c_char,
        tap: *const c_char,
        error: *mut c_char,
        len: usize,
    ) -> c_int;
    #[cfg(target_os = "linux")]
    fn ah_mic_probe(error: *mut c_char, len: usize) -> c_int;
    fn ah_mic_open(
        uid: *const c_char,
        tap: *const c_char,
        name: *const c_char,
        error: *mut c_char,
        len: usize,
    ) -> *mut c_void;
    fn ah_mic_queued(handle: *mut c_void, error: *mut c_char, len: usize) -> c_int;
    fn ah_mic_write(handle: *mut c_void, bytes: *const u8, frames: u32);
    fn ah_mic_close(handle: *mut c_void, error: *mut c_char, len: usize) -> c_int;
}

pub(super) fn supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2::available!(macos = 14.2)
    }
    #[cfg(target_os = "linux")]
    true
}

pub(super) fn probe() -> Status {
    if !supported() {
        return (MicState::Unsupported, None);
    }
    #[cfg(target_os = "linux")]
    {
        let mut error = [0; 256];
        if unsafe { ah_mic_probe(error.as_mut_ptr(), error.len()) } < 0 {
            return (MicState::Failed, Some(message(&error)));
        }
    }
    (MicState::Ready, None)
}

pub(super) fn identifiers() -> (CString, CString) {
    let user = unsafe { libc::getuid() };
    #[cfg(test)]
    let scope = std::env::var("AIRHAND_TEST_MIC_GROUP")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or_else(std::process::id);
    #[cfg(not(test))]
    let scope = 0u32;
    let domain = if cfg!(test) {
        format!("app.airhandplus.test.{scope}")
    } else {
        "app.airhandplus.client".to_owned()
    };
    (
        CString::new(format!("{domain}.microphone.{user}")).unwrap(),
        CString::new(format!(
            "{:08X}-E1B2-43A0-BBC8-0000{user:08X}",
            0x1cee_d0b4 ^ scope
        ))
        .unwrap(),
    )
}

fn message(buf: &[c_char]) -> String {
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len()) };
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..len]).into_owned()
}

#[cfg(target_os = "macos")]
pub(crate) fn cleanup() -> Result<()> {
    if !supported() {
        return Ok(());
    }
    let (uid, tap) = identifiers();
    let mut error = [0; 256];
    if unsafe { ah_mic_cleanup(uid.as_ptr(), tap.as_ptr(), error.as_mut_ptr(), error.len()) } < 0 {
        bail!("{}", message(&error));
    }
    Ok(())
}

struct Device {
    handle: NonNull<c_void>,
    scratch: Vec<u8>,
}

pub(super) fn open() -> Result<Box<dyn Output>> {
    let (uid, tap) = identifiers();
    let mut error = [0; 256];
    let name = if cfg!(test) {
        c"Airhand Plus Test Microphone"
    } else {
        c"Airhand Plus Microphone"
    };
    let ptr = unsafe {
        ah_mic_open(
            uid.as_ptr(),
            tap.as_ptr(),
            name.as_ptr(),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    let handle = NonNull::new(ptr).ok_or_else(|| anyhow!(message(&error)))?;
    Ok(Box::new(Device {
        handle,
        scratch: Vec::new(),
    }))
}

impl Output for Device {
    fn format(&self) -> Format {
        Format {
            sample: Sample::F32,
            channels: 1,
            rate: 48_000,
            block_align: 4,
        }
    }

    fn buffered(&mut self) -> Result<(usize, usize)> {
        let mut error = [0; 256];
        let queued =
            unsafe { ah_mic_queued(self.handle.as_ptr(), error.as_mut_ptr(), error.len()) };
        if queued < 0 {
            bail!("{}", message(&error));
        }
        Ok((
            queued as usize,
            self.format().rate as usize * AHEAD_MS / 1000,
        ))
    }

    fn write(&mut self, frames: usize, fill: &mut dyn FnMut(&mut [u8])) -> Result<()> {
        let count = u32::try_from(frames).map_err(|_| anyhow!("frame count overflow: {frames}"))?;
        let bytes = frames
            .checked_mul(self.format().block_align)
            .ok_or_else(|| anyhow!("buffer size overflow"))?;
        self.scratch.resize(bytes, 0);
        fill(&mut self.scratch);
        unsafe { ah_mic_write(self.handle.as_ptr(), self.scratch.as_ptr(), count) };
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let mut error = [0; 256];
        if unsafe { ah_mic_close(self.handle.as_ptr(), error.as_mut_ptr(), error.len()) } < 0 {
            tracing::warn!("closing the virtual microphone: {}", message(&error));
        }
    }
}
