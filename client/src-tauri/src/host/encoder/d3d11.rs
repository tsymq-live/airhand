use std::mem::ManuallyDrop;

use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VIDEO_ENCODER,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAP_WRITE, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CAPS, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_ROTATION_90, D3D11_VIDEO_PROCESSOR_ROTATION_180,
    D3D11_VIDEO_PROCESSOR_ROTATION_270, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_QUALITY, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIDevice, IDXGIFactory1,
};
use windows::core::Interface;
use yuvutils_rs::{YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix};

use crate::host::capture::{D3dSource, GpuFrame};
use crate::host::gpu::WindowsGpuTarget;

pub(crate) const GPU_TARGETS: usize = 3;

pub(crate) fn enable_multithread(device: &ID3D11Device) {
    unsafe {
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
    }
}

pub(crate) fn adapter_vendor_and_luid(device: &ID3D11Device) -> Option<(u32, u64)> {
    unsafe {
        let dxgi: IDXGIDevice = device.cast().ok()?;
        let adapter = dxgi.GetAdapter().ok()?;
        let desc = adapter.GetDesc().ok()?;
        let luid =
            ((desc.AdapterLuid.HighPart as u32 as u64) << 32) | desc.AdapterLuid.LowPart as u64;
        Some((desc.VendorId, luid))
    }
}

pub(crate) fn open_adapter_device(
    target: Option<&WindowsGpuTarget>,
    vendor_filter: Option<u32>,
) -> Result<(ID3D11Device, ID3D11DeviceContext, u32, u64, String)> {
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.context("CreateDXGIFactory1")?;
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut i = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (desc.VendorId == 0x1414 && desc.DeviceId == 0x008c)
        {
            continue;
        }
        let luid =
            ((desc.AdapterLuid.HighPart as u32 as u64) << 32) | desc.AdapterLuid.LowPart as u64;
        if let Some(t) = target
            && luid != t.luid
        {
            continue;
        }
        if let Some(vendor) = vendor_filter
            && desc.VendorId != vendor
        {
            continue;
        }
        let base_adapter: IDXGIAdapter = adapter.cast()?;
        let name = String::from_utf16_lossy(&desc.Description)
            .trim_end_matches('\0')
            .trim()
            .to_string();

        for flags in [
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        ] {
            let mut dev = None;
            let mut ctx = None;
            let mut fl = D3D_FEATURE_LEVEL::default();
            let hr = unsafe {
                D3D11CreateDevice(
                    &base_adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut dev),
                    Some(&mut fl),
                    Some(&mut ctx),
                )
            };
            if hr.is_ok()
                && let (Some(dev), Some(ctx)) = (dev, ctx)
            {
                enable_multithread(&dev);
                return Ok((dev, ctx, desc.VendorId, luid, name));
            }
        }
    }
    bail!("no matching D3D11 hardware adapter found")
}

/// Creates a GPU-default NV12 texture compatible with VideoProcessor, NVENC, and RDNA3/4 AMF.
pub(crate) fn nv12_texture(device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D> {
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: 0,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let bind_candidates = [
        (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_VIDEO_ENCODER).0
            as u32,
        (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        (D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER).0 as u32,
        D3D11_BIND_RENDER_TARGET.0 as u32,
        D3D11_BIND_SHADER_RESOURCE.0 as u32,
    ];
    let mut last_err = None;
    for bind in bind_candidates {
        desc.BindFlags = bind;
        let mut tex = None;
        match unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) } {
            Ok(()) => {
                if let Some(t) = tex {
                    return Ok(t);
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap().into())
}

pub(crate) struct D3d11Nv12Converter {
    source: u64,
    video_device: ID3D11VideoDevice,
    video_ctx: ID3D11VideoContext,
    proc_enum: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    targets: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

impl D3d11Nv12Converter {
    pub(crate) fn new(g: &GpuFrame, w: u32, h: u32, fps: u8) -> Result<Self> {
        let d3d: &D3dSource = g.d3d();
        let (in_w, in_h) = g.texture_size();
        let degrees = g.rotation_degrees();
        unsafe {
            let video_device: ID3D11VideoDevice = d3d.device().cast()?;
            let video_ctx: ID3D11VideoContext = d3d.context().cast()?;
            let rate = DXGI_RATIONAL {
                Numerator: fps.max(1) as u32,
                Denominator: 1,
            };
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: in_w,
                InputHeight: in_h,
                OutputFrameRate: rate,
                OutputWidth: w,
                OutputHeight: h,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
            };
            let proc_enum = video_device
                .CreateVideoProcessorEnumerator(&desc)
                .context("CreateVideoProcessorEnumerator")?;
            let input = proc_enum.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM)?;
            if input & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32 == 0 {
                bail!("the video processor can't read BGRA");
            }
            let output = proc_enum.CheckVideoProcessorFormat(DXGI_FORMAT_NV12)?;
            if output & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
                bail!("the video processor can't write NV12");
            }
            if degrees != 0 {
                let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
                proc_enum.GetVideoProcessorCaps(&mut caps)?;
                if caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32 == 0 {
                    bail!("the video processor can't rotate");
                }
            }
            let processor = video_device
                .CreateVideoProcessor(&proc_enum, 0)
                .context("CreateVideoProcessor")?;

            let vp = &processor;
            video_ctx.VideoProcessorSetStreamFrameFormat(
                vp,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_ctx.VideoProcessorSetStreamAutoProcessingMode(vp, 0, false);
            let (fw, fh) = if degrees % 180 == 90 {
                (in_h, in_w)
            } else {
                (in_w, in_h)
            };
            let (cw, ch) = if super::crop_only((fw, fh), (w, h)) {
                (w, h)
            } else {
                (fw, fh)
            };
            let (cw, ch) = if degrees % 180 == 90 {
                (ch, cw)
            } else {
                (cw, ch)
            };
            let src = RECT {
                left: 0,
                top: 0,
                right: cw as i32,
                bottom: ch as i32,
            };
            let dst = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            video_ctx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&src));
            video_ctx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dst));
            video_ctx.VideoProcessorSetOutputTargetRect(vp, true, Some(&dst));
            if degrees != 0 {
                let r = match degrees {
                    90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
                    180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
                    _ => D3D11_VIDEO_PROCESSOR_ROTATION_270,
                };
                video_ctx.VideoProcessorSetStreamRotation(vp, 0, true, r);
            }
            match video_ctx.cast::<ID3D11VideoContext1>() {
                Ok(c1) => {
                    c1.VideoProcessorSetStreamColorSpace1(
                        vp,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    );
                    c1.VideoProcessorSetOutputColorSpace1(
                        vp,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    );
                }
                Err(_) => {
                    let rgb_full = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
                    let bt709_limited = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                        _bitfield: (1 << 2) | (1 << 4),
                    };
                    video_ctx.VideoProcessorSetStreamColorSpace(vp, 0, &rgb_full);
                    video_ctx.VideoProcessorSetOutputColorSpace(vp, &bt709_limited);
                }
            }

            let mut targets = Vec::with_capacity(GPU_TARGETS);
            for _ in 0..GPU_TARGETS {
                let tex = nv12_texture(d3d.device(), w, h)?;
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                let mut view = None;
                video_device
                    .CreateVideoProcessorOutputView(&tex, &proc_enum, &desc, Some(&mut view))
                    .context("CreateVideoProcessorOutputView")?;
                let view = view.ok_or_else(|| anyhow!("the output view is null"))?;
                targets.push((tex, view));
            }

            Ok(Self {
                source: g.source(),
                video_device,
                video_ctx,
                proc_enum,
                processor,
                targets,
                next: 0,
            })
        }
    }

    pub(crate) fn targets(&self) -> impl Iterator<Item = &ID3D11Texture2D> {
        self.targets.iter().map(|(tex, _)| tex)
    }

    pub(crate) fn convert(&mut self, g: &GpuFrame) -> Result<(usize, ID3D11Texture2D)> {
        if g.source() != self.source {
            bail!("the frame comes from another capture device");
        }
        let slot = self.next;
        let (tex, out_view) = &self.targets[slot];
        self.next = (slot + 1) % self.targets.len();
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        unsafe {
            let mut in_view = None;
            self.video_device
                .CreateVideoProcessorInputView(
                    g.texture(),
                    &self.proc_enum,
                    &desc,
                    Some(&mut in_view),
                )
                .context("CreateVideoProcessorInputView")?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(in_view),
                ..Default::default()
            };
            let r = self.video_ctx.VideoProcessorBlt(
                &self.processor,
                out_view,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            r.context("VideoProcessorBlt")?;
        }
        Ok((slot, tex.clone()))
    }
}

pub(crate) struct CpuNv12Uploader {
    ctx: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    gpu: ID3D11Texture2D,
    w: u32,
    h: u32,
}

impl CpuNv12Uploader {
    pub(crate) fn new(
        device: &ID3D11Device,
        ctx: ID3D11DeviceContext,
        w: u32,
        h: u32,
    ) -> Result<Self> {
        if w == 0 || h == 0 || !w.is_multiple_of(2) || !h.is_multiple_of(2) {
            bail!("NV12 dimensions must be positive multiples of 2 ({w}x{h})");
        }
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe {
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .context("CreateTexture2D(NV12 staging)")?;
        }
        let staging = staging.ok_or_else(|| anyhow!("staging NV12 texture is null"))?;
        let gpu = nv12_texture(device, w, h)?;
        Ok(Self {
            ctx,
            staging,
            gpu,
            w,
            h,
        })
    }

    pub(crate) fn texture(&self) -> &ID3D11Texture2D {
        &self.gpu
    }

    pub(crate) fn upload(&self, bgra: &[u8]) -> Result<&ID3D11Texture2D> {
        let needed = (self.w as usize)
            .saturating_mul(self.h as usize)
            .saturating_mul(4);
        if bgra.len() < needed {
            bail!(
                "BGRA frame too small for {}x{}: {} < {needed}",
                self.w,
                self.h,
                bgra.len()
            );
        }
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx
                .Map(&self.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
                .context("Map(NV12 staging)")?;
            let pitch = mapped.RowPitch;
            let total_rows = self.h as usize + (self.h as usize / 2);
            let plane_bytes = (pitch as usize).saturating_mul(total_rows);
            let y_len = (pitch as usize).saturating_mul(self.h as usize);
            let conv = if pitch >= self.w && !mapped.pData.is_null() {
                let dst = std::slice::from_raw_parts_mut(mapped.pData as *mut u8, plane_bytes);
                let (y, uv) = dst.split_at_mut(y_len);
                let mut img = YuvBiPlanarImageMut {
                    y_plane: yuvutils_rs::BufferStoreMut::Borrowed(y),
                    y_stride: pitch,
                    uv_plane: yuvutils_rs::BufferStoreMut::Borrowed(uv),
                    uv_stride: pitch,
                    width: self.w,
                    height: self.h,
                };
                yuvutils_rs::bgra_to_yuv_nv12(
                    &mut img,
                    &bgra[..needed],
                    self.w * 4,
                    YuvRange::Limited,
                    YuvStandardMatrix::Bt709,
                    YuvConversionMode::Balanced,
                )
                .map_err(|e| anyhow!("NV12 conversion failed: {e:?}"))
            } else {
                Err(anyhow!("invalid NV12 staging map pitch {pitch} for width {}", self.w))
            };
            self.ctx.Unmap(&self.staging, 0);
            conv?;
            self.ctx.CopyResource(&self.gpu, &self.staging);
        }
        Ok(&self.gpu)
    }
}
