pub fn ignore_gpu_preference() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::debug!(
            "skipping runtime win32u.dll GPU preference patching for W^X and thread safety"
        );
    });
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::E_ACCESSDENIED;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1};
    use windows::core::Interface;

    #[test]
    fn ignore_gpu_preference_is_safe_noop() {
        super::ignore_gpu_preference();
        super::ignore_gpu_preference();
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
