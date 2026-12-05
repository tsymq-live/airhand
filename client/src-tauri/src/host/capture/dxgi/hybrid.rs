use anyhow::{Context, Result, bail};
use tracing::{info, warn};

const UNSPECIFIED: i32 = 3;

const STATUS_SUCCESS: i32 = 0;
const STATUS_INVALID_PARAMETER: i32 = 0xC000_000D_u32 as i32;

unsafe extern "system" fn no_preference(state: *mut i32) -> i32 {
    if state.is_null() {
        return STATUS_INVALID_PARAMETER;
    }
    unsafe { state.write(UNSPECIFIED) };
    STATUS_SUCCESS
}

pub fn ignore_gpu_preference() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| match install() {
        Ok(()) => info!("DXGI ignores the GPU preference of this process"),
        Err(e) => warn!(
            "can't make DXGI ignore the GPU preference, desktop duplication may fail on hybrid GPUs: {e:#}"
        ),
    });
}

#[cfg(target_arch = "x86_64")]
fn install() -> Result<()> {
    use windows::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Memory::{
        PAGE_EXECUTE_READWRITE, PAGE_PROTECTION_FLAGS, VirtualProtect,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::core::{s, w};

    unsafe {
        let module = LoadLibraryW(w!("win32u.dll")).context("LoadLibrary(win32u.dll)")?;
        let Some(original) = GetProcAddress(module, s!("NtGdiDdDDIGetCachedHybridQueryValue"))
        else {
            bail!("NtGdiDdDDIGetCachedHybridQueryValue doesn't exist");
        };
        let target = original as usize as *mut u8;
        let head = std::slice::from_raw_parts(target, 4);
        if head != [0x4C, 0x8B, 0xD1, 0xB8] {
            bail!("NtGdiDdDDIGetCachedHybridQueryValue starts with {head:02X?}, not a system call");
        }
        let hook: unsafe extern "system" fn(*mut i32) -> i32 = no_preference;
        let mut patch = [0u8; 12];
        patch[..2].copy_from_slice(&[0x48, 0xB8]);
        patch[2..10].copy_from_slice(&(hook as usize as u64).to_le_bytes());
        patch[10..].copy_from_slice(&[0xFF, 0xE0]);

        let mut old = PAGE_PROTECTION_FLAGS::default();
        VirtualProtect(target.cast(), patch.len(), PAGE_EXECUTE_READWRITE, &mut old)
            .context("VirtualProtect")?;
        std::ptr::copy_nonoverlapping(patch.as_ptr(), target, patch.len());
        let mut unused = PAGE_PROTECTION_FLAGS::default();
        let _ = VirtualProtect(target.cast(), patch.len(), old, &mut unused);
        let _ = FlushInstructionCache(GetCurrentProcess(), Some(target.cast()), patch.len());
        Ok(())
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn install() -> Result<()> {
    bail!("only x64 is supported")
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::E_ACCESSDENIED;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{Interface, s, w};

    #[test]
    fn answers_unspecified() {
        super::ignore_gpu_preference();
        type QueryFn = unsafe extern "system" fn(*mut i32) -> i32;
        unsafe {
            let win32u = LoadLibraryW(w!("win32u.dll")).unwrap();
            let Some(f) = GetProcAddress(win32u, s!("NtGdiDdDDIGetCachedHybridQueryValue")) else {
                println!("no NtGdiDdDDIGetCachedHybridQueryValue on this system");
                return;
            };
            let f: QueryFn = std::mem::transmute(f);
            let mut state = 0;
            assert_eq!(f(&mut state), super::STATUS_SUCCESS);
            assert_eq!(state, super::UNSPECIFIED);
            assert_eq!(f(std::ptr::null_mut()), super::STATUS_INVALID_PARAMETER);

            let gdi32 = LoadLibraryW(w!("gdi32.dll")).unwrap();
            if let Some(f) = GetProcAddress(gdi32, s!("D3DKMTGetCachedHybridQueryValue")) {
                let f: QueryFn = std::mem::transmute(f);
                let mut state = 0;
                assert_eq!(f(&mut state), super::STATUS_SUCCESS);
                assert_eq!(state, super::UNSPECIFIED);
            }
        }
    }

    #[test]
    #[ignore]
    fn duplicates_every_output() {
        if std::env::var_os("AIRHAND_KEEP_GPU_PREFERENCE").is_none() {
            super::ignore_gpu_preference();
        }
        let name = |chars: &[u16]| {
            String::from_utf16_lossy(chars)
                .trim_end_matches('\0')
                .to_string()
        };
        let mut failed = Vec::new();
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
            let mut ai = 0;
            while let Ok(adapter) = factory.EnumAdapters1(ai) {
                ai += 1;
                let desc = adapter.GetDesc1().unwrap();
                println!("adapter {}: {}", ai - 1, name(&desc.Description));
                let mut oi = 0;
                while let Ok(output) = adapter.EnumOutputs(oi) {
                    oi += 1;
                    let d = output.GetDesc().unwrap();
                    let display = name(&d.DeviceName);
                    if !d.AttachedToDesktop.as_bool() {
                        continue;
                    }
                    let (device, ..) = super::super::create_device(&adapter).unwrap();
                    match output
                        .cast::<IDXGIOutput1>()
                        .unwrap()
                        .DuplicateOutput(&device)
                    {
                        Ok(_) => println!("  {display}: ok"),
                        Err(e) if e.code() == E_ACCESSDENIED => {
                            println!("  {display}: access denied")
                        }
                        Err(e) => {
                            println!("  {display}: {}", e.code());
                            failed.push(display);
                        }
                    }
                }
            }
        }
        assert!(failed.is_empty(), "can't duplicate {failed:?}");
    }
}
