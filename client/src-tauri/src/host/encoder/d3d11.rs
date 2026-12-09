use std::mem::ManuallyDrop;

use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
    ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VIDEO_ENCODER, D3D11_BUFFER_DESC,
    D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_FLOAT32_MAX,
    D3D11_MAP_WRITE, D3D11_MAPPED_SUBRESOURCE, D3D11_RENDER_TARGET_VIEW_DESC,
    D3D11_RENDER_TARGET_VIEW_DESC_0, D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_SAMPLER_DESC,
    D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEX2D_RTV, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CAPS, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_ROTATION_90, D3D11_VIDEO_PROCESSOR_ROTATION_180,
    D3D11_VIDEO_PROCESSOR_ROTATION_270, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_QUALITY, D3D11_VIEWPORT, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Buffer, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11Texture2D, ID3D11VertexShader, ID3D11VideoContext,
    ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_R8_UNORM,
    DXGI_FORMAT_R8G8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIDevice, IDXGIFactory1,
};
use windows::core::{Interface, PCSTR, s};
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

fn compile_nv12_shader(entry: PCSTR, profile: PCSTR) -> Result<Vec<u8>> {
    let source = include_bytes!("nv12.hlsl");
    let mut code: Option<ID3DBlob> = None;
    let mut err: Option<ID3DBlob> = None;
    unsafe {
        if let Err(e) = D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("nv12.hlsl"),
            None,
            None,
            entry,
            profile,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut err),
        ) {
            if let Some(blob) = err {
                let bytes = std::slice::from_raw_parts(
                    blob.GetBufferPointer().cast::<u8>(),
                    blob.GetBufferSize(),
                );
                let msg = String::from_utf8_lossy(bytes).trim_end_matches('\0').trim().to_string();
                return Err(e).context(format!("compile NV12 shader: {msg}"));
            }
            return Err(e).context("compile NV12 shader");
        }
        let code = code.context("empty NV12 shader bytecode")?;
        Ok(
            std::slice::from_raw_parts(code.GetBufferPointer().cast(), code.GetBufferSize())
                .to_vec(),
        )
    }
}

fn nv12_affine_params(in_w: u32, in_h: u32, degrees: u32, w: u32, h: u32) -> [f32; 8] {
    let (fw, fh) = if degrees % 180 == 90 {
        (in_h, in_w)
    } else {
        (in_w, in_h)
    };
    let (rw, rh) = if super::crop_only((fw, fh), (w, h)) {
        (w, h)
    } else {
        (fw, fh)
    };
    let sx_scale = rw as f32 / w as f32;
    let sy_scale = rh as f32 / h as f32;
    let inv_w = 1.0 / in_w as f32;
    let inv_h = 1.0 / in_h as f32;
    let (origin, step_x, step_y) = match degrees {
        90 => ([0.0, 1.0], [0.0, -sx_scale * inv_h], [sy_scale * inv_w, 0.0]),
        180 => ([1.0, 1.0], [-sx_scale * inv_w, 0.0], [0.0, -sy_scale * inv_h]),
        270 => ([1.0, 0.0], [0.0, sx_scale * inv_h], [-sy_scale * inv_w, 0.0]),
        _ => ([0.0, 0.0], [sx_scale * inv_w, 0.0], [0.0, sy_scale * inv_h]),
    };
    let y_sub = [
        if sx_scale >= 1.5 { 0.25 } else { 0.0 },
        if sy_scale >= 1.5 { 0.25 } else { 0.0 },
    ];
    [
        origin[0], origin[1], step_x[0], step_x[1], step_y[0], step_y[1], y_sub[0], y_sub[1],
    ]
}

fn scratch_srv_texture(
    slot: &mut Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    device: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
) -> Result<ID3D11Texture2D> {
    if let Some((sw, sh, sf, tex)) = slot
        && (*sw, *sh, *sf) == (w, h, format)
    {
        return Ok(tex.clone());
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let mut tex = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }
        .context("NV12 SRV scratch texture")?;
    let tex = tex.context("null NV12 SRV scratch texture")?;
    *slot = Some((w, h, format, tex.clone()));
    Ok(tex)
}

struct ShaderNv12Backend {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    commands: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps_y: ID3D11PixelShader,
    ps_uv: ID3D11PixelShader,
    params: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    views: Vec<(ID3D11RenderTargetView, ID3D11RenderTargetView)>,
    sampleable: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    w: u32,
    h: u32,
}

impl ShaderNv12Backend {
    fn new(
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        in_w: u32,
        in_h: u32,
        degrees: u32,
        w: u32,
        h: u32,
    ) -> Result<(Self, Vec<ID3D11Texture2D>)> {
        if in_w == 0 || in_h == 0 {
            bail!("NV12 shader input dimensions must be positive ({in_w}x{in_h})");
        }
        if w == 0 || h == 0 || !w.is_multiple_of(2) || !h.is_multiple_of(2) {
            bail!("NV12 dimensions must be positive multiples of 2 ({w}x{h})");
        }
        let (mut commands, mut vs, mut ps_y, mut ps_uv, mut params, mut sampler) =
            (None, None, None, None, None, None);
        let params_data = nv12_affine_params(in_w, in_h, degrees, w, h);
        let buf_desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of_val(&params_data) as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let sub_data = D3D11_SUBRESOURCE_DATA {
            pSysMem: params_data.as_ptr().cast(),
            ..Default::default()
        };
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: D3D11_FLOAT32_MAX,
        };
        unsafe {
            device
                .CreateDeferredContext(0, Some(&mut commands))
                .context("NV12 deferred context")?;
            device
                .CreateVertexShader(
                    &compile_nv12_shader(s!("vs_main"), s!("vs_4_0"))?,
                    None,
                    Some(&mut vs),
                )
                .context("NV12 vertex shader")?;
            device
                .CreatePixelShader(
                    &compile_nv12_shader(s!("ps_y"), s!("ps_4_0"))?,
                    None,
                    Some(&mut ps_y),
                )
                .context("NV12 Y pixel shader")?;
            device
                .CreatePixelShader(
                    &compile_nv12_shader(s!("ps_uv"), s!("ps_4_0"))?,
                    None,
                    Some(&mut ps_uv),
                )
                .context("NV12 UV pixel shader")?;
            device
                .CreateBuffer(&buf_desc, Some(&sub_data), Some(&mut params))
                .context("NV12 constant buffer")?;
            device
                .CreateSamplerState(&sampler_desc, Some(&mut sampler))
                .context("NV12 sampler state")?;
        }

        let mut targets = Vec::with_capacity(GPU_TARGETS);
        let mut views = Vec::with_capacity(GPU_TARGETS);
        for _ in 0..GPU_TARGETS {
            let tex = nv12_texture(device, w, h)?;
            let y_desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UNORM,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
                },
            };
            let uv_desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8_UNORM,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
                },
            };
            let (mut y_rtv, mut uv_rtv) = (None, None);
            unsafe {
                device
                    .CreateRenderTargetView(&tex, Some(&y_desc), Some(&mut y_rtv))
                    .context("CreateRenderTargetView(NV12 Y)")?;
                device
                    .CreateRenderTargetView(&tex, Some(&uv_desc), Some(&mut uv_rtv))
                    .context("CreateRenderTargetView(NV12 UV)")?;
            }
            targets.push(tex);
            views.push((
                y_rtv.ok_or_else(|| anyhow!("null NV12 Y RTV"))?,
                uv_rtv.ok_or_else(|| anyhow!("null NV12 UV RTV"))?,
            ));
        }

        Ok((
            Self {
                device: device.clone(),
                ctx: ctx.clone(),
                commands: commands.context("null NV12 deferred context")?,
                vs: vs.context("null NV12 vertex shader")?,
                ps_y: ps_y.context("null NV12 Y pixel shader")?,
                ps_uv: ps_uv.context("null NV12 UV pixel shader")?,
                params: params.context("null NV12 constant buffer")?,
                sampler: sampler.context("null NV12 sampler state")?,
                views,
                sampleable: None,
                w,
                h,
            },
            targets,
        ))
    }

    fn convert_texture(&mut self, slot: usize, src: &ID3D11Texture2D) -> Result<()> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { src.GetDesc(&mut src_desc) };
        let scratch = if src_desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 == 0 {
            Some(scratch_srv_texture(
                &mut self.sampleable,
                &self.device,
                src_desc.Width,
                src_desc.Height,
                src_desc.Format,
            )?)
        } else {
            None
        };
        let input_tex = scratch.as_ref().unwrap_or(src);
        let (y_rtv, uv_rtv) = &self.views[slot];
        unsafe {
            let mut srv = None;
            self.device
                .CreateShaderResourceView(input_tex, None, Some(&mut srv))
                .context("CreateShaderResourceView(NV12 input)")?;

            let cmd = &self.commands;
            if let Some(scratch) = &scratch {
                cmd.CopyResource(scratch, src);
            }
            cmd.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            cmd.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.w as f32,
                Height: self.h as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            cmd.VSSetShader(&self.vs, None);
            cmd.PSSetShader(&self.ps_y, None);
            cmd.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            cmd.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            cmd.PSSetShaderResources(0, Some(&[srv]));
            cmd.OMSetRenderTargets(Some(&[Some(y_rtv.clone())]), None);
            cmd.Draw(3, 0);

            cmd.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: (self.w / 2) as f32,
                Height: (self.h / 2) as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            cmd.PSSetShader(&self.ps_uv, None);
            cmd.OMSetRenderTargets(Some(&[Some(uv_rtv.clone())]), None);
            cmd.Draw(3, 0);

            // Unbind RTVs and SRVs so downstream HW encoders never hit bind hazards.
            cmd.OMSetRenderTargets(None, None);
            cmd.PSSetShaderResources(0, Some(&[None]));

            let mut list = None;
            cmd.FinishCommandList(false, Some(&mut list))
                .context("FinishCommandList(NV12)")?;
            let list = list.context("null NV12 command list")?;
            self.ctx.ExecuteCommandList(&list, true);
        }
        Ok(())
    }
}

struct VpNv12Backend {
    video_device: ID3D11VideoDevice,
    video_ctx: ID3D11VideoContext,
    proc_enum: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    views: Vec<ID3D11VideoProcessorOutputView>,
}

impl VpNv12Backend {
    fn new(
        d3d: &D3dSource,
        in_w: u32,
        in_h: u32,
        degrees: u32,
        w: u32,
        h: u32,
        fps: u8,
    ) -> Result<(Self, Vec<ID3D11Texture2D>)> {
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
            let mut views = Vec::with_capacity(GPU_TARGETS);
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
                targets.push(tex);
                views.push(view);
            }

            Ok((
                Self {
                    video_device,
                    video_ctx,
                    proc_enum,
                    processor,
                    views,
                },
                targets,
            ))
        }
    }

    fn convert_texture(&mut self, slot: usize, src: &ID3D11Texture2D) -> Result<()> {
        let out_view = &self.views[slot];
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
                .CreateVideoProcessorInputView(src, &self.proc_enum, &desc, Some(&mut in_view))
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
        Ok(())
    }
}

enum Nv12Backend {
    Shader(ShaderNv12Backend),
    VideoProcessor(VpNv12Backend),
}

pub(crate) struct D3d11Nv12Converter {
    source: u64,
    targets: Vec<ID3D11Texture2D>,
    backend: Nv12Backend,
    next: usize,
}

impl D3d11Nv12Converter {
    pub(crate) fn new(g: &GpuFrame, w: u32, h: u32, fps: u8) -> Result<Self> {
        let d3d: &D3dSource = g.d3d();
        let (in_w, in_h) = g.texture_size();
        let degrees = g.rotation_degrees();
        let (targets, backend) =
            match ShaderNv12Backend::new(d3d.device(), d3d.context(), in_w, in_h, degrees, w, h) {
                Ok((shader, targets)) => {
                    tracing::debug!(
                        in_w,
                        in_h,
                        w,
                        h,
                        degrees,
                        "using D3D11 HLSL anti-aliased BGRA->NV12 converter"
                    );
                    (targets, Nv12Backend::Shader(shader))
                }
                Err(err) => {
                    tracing::warn!(
                        %err,
                        "D3D11 HLSL NV12 converter unavailable, falling back to VideoProcessor"
                    );
                    let (vp, targets) = VpNv12Backend::new(d3d, in_w, in_h, degrees, w, h, fps)?;
                    (targets, Nv12Backend::VideoProcessor(vp))
                }
            };
        Ok(Self {
            source: g.source(),
            targets,
            backend,
            next: 0,
        })
    }

    pub(crate) fn targets(&self) -> impl Iterator<Item = &ID3D11Texture2D> {
        self.targets.iter()
    }

    pub(crate) fn convert(&mut self, g: &GpuFrame) -> Result<(usize, ID3D11Texture2D)> {
        if g.source() != self.source {
            bail!("the frame comes from another capture device");
        }
        let slot = self.next;
        match &mut self.backend {
            Nv12Backend::Shader(shader) => shader.convert_texture(slot, g.texture())?,
            Nv12Backend::VideoProcessor(vp) => vp.convert_texture(slot, g.texture())?,
        }
        self.next = (slot + 1) % self.targets.len();
        Ok((slot, self.targets[slot].clone()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{D3D11_CPU_ACCESS_READ, D3D11_MAP_READ};

    fn create_warp_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        let (mut device, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )?;
        }
        Ok((device.unwrap(), ctx.unwrap()))
    }

    fn read_nv12(
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        tex: &ID3D11Texture2D,
        w: u32,
        h: u32,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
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
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe { device.CreateTexture2D(&staging_desc, None, Some(&mut staging))? };
        let staging = staging.unwrap();
        let mut y_plane = vec![0u8; (w * h) as usize];
        let mut uv_plane = vec![0u8; (w * h / 2) as usize];
        unsafe {
            ctx.CopyResource(&staging, tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData as *const u8;
            assert!(!base.is_null() && pitch >= w as usize);
            for row in 0..h as usize {
                std::ptr::copy_nonoverlapping(
                    base.add(row * pitch),
                    y_plane.as_mut_ptr().add(row * w as usize),
                    w as usize,
                );
            }
            for row in 0..(h as usize / 2) {
                std::ptr::copy_nonoverlapping(
                    base.add((h as usize + row) * pitch),
                    uv_plane.as_mut_ptr().add(row * w as usize),
                    w as usize,
                );
            }
            ctx.Unmap(&staging, 0);
        }
        Ok((y_plane, uv_plane))
    }

    fn convert_bgra_with_shader(
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        in_w: u32,
        in_h: u32,
        degrees: u32,
        w: u32,
        h: u32,
        bind_srv: bool,
        bgra: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let src_desc = D3D11_TEXTURE2D_DESC {
            Width: in_w,
            Height: in_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: if bind_srv {
                D3D11_BIND_SHADER_RESOURCE.0 as u32
            } else {
                0
            },
            ..Default::default()
        };
        let sub = D3D11_SUBRESOURCE_DATA {
            pSysMem: bgra.as_ptr().cast(),
            SysMemPitch: in_w * 4,
            ..Default::default()
        };
        let mut src = None;
        unsafe { device.CreateTexture2D(&src_desc, Some(&sub), Some(&mut src))? };
        let src = src.unwrap();
        let (mut backend, targets) = ShaderNv12Backend::new(device, ctx, in_w, in_h, degrees, w, h)?;
        backend.convert_texture(0, &src)?;
        read_nv12(device, ctx, &targets[0], w, h)
    }

    #[test]
    fn nv12_affine_params_match_rotations() {
        let eval = |p: &[f32; 8], px: f32, py: f32| -> (f32, f32) {
            (
                p[0] + px * p[2] + py * p[4],
                p[1] + px * p[3] + py * p[5],
            )
        };
        let approx = |a: (f32, f32), b: (f32, f32)| {
            assert!((a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5, "{a:?} != {b:?}");
        };

        // 0 deg: (0.5, 0.5) -> top-left, (w-0.5, h-0.5) -> bottom-right
        let p0 = nv12_affine_params(4, 2, 0, 4, 2);
        approx(eval(&p0, 0.5, 0.5), (0.5 / 4.0, 0.5 / 2.0));
        approx(eval(&p0, 3.5, 1.5), (3.5 / 4.0, 1.5 / 2.0));
        assert_eq!(p0[6..8], [0.0, 0.0]);

        // 90 deg: (0.5, 0.5) -> (0, 1) source texel (sx=0, sy=in_h-1)
        let p90 = nv12_affine_params(4, 2, 90, 2, 4);
        approx(eval(&p90, 0.5, 0.5), (0.5 / 4.0, 1.5 / 2.0));
        approx(eval(&p90, 1.5, 3.5), (3.5 / 4.0, 0.5 / 2.0));

        // 180 deg: (0.5, 0.5) -> (3, 1) source texel
        let p180 = nv12_affine_params(4, 2, 180, 4, 2);
        approx(eval(&p180, 0.5, 0.5), (3.5 / 4.0, 1.5 / 2.0));
        approx(eval(&p180, 3.5, 1.5), (0.5 / 4.0, 0.5 / 2.0));

        // 270 deg: (0.5, 0.5) -> (3, 0) source texel
        let p270 = nv12_affine_params(4, 2, 270, 2, 4);
        approx(eval(&p270, 0.5, 0.5), (3.5 / 4.0, 0.5 / 2.0));
        approx(eval(&p270, 1.5, 3.5), (0.5 / 4.0, 1.5 / 2.0));

        // crop_only 1921x1081 -> 1920x1080 keeps 1:1 texel stepping
        let pcrop = nv12_affine_params(1921, 1081, 0, 1920, 1080);
        approx(eval(&pcrop, 0.5, 0.5), (0.5 / 1921.0, 0.5 / 1081.0));
        approx(eval(&pcrop, 1919.5, 1079.5), (1919.5 / 1921.0, 1079.5 / 1081.0));
        assert_eq!(pcrop[6..8], [0.0, 0.0]);

        // 2x downscale enables 4-tap luma prefilter
        let pdown = nv12_affine_params(3840, 2160, 0, 1920, 1080);
        assert_eq!(pdown[6..8], [0.25, 0.25]);
    }

    #[test]
    fn shader_nv12_bt709_cleartype_rotation_and_scale() -> Result<()> {
        let (device, ctx) = create_warp_device()?;

        // 1. BT.709 limited-range color accuracy
        for (name, bgra, [ey, ecb, ecr]) in [
            ("black", [0u8, 0, 0, 255], [16u8, 128, 128]),
            ("white", [255, 255, 255, 255], [235, 128, 128]),
            ("red", [0, 0, 255, 255], [63, 102, 240]),
            ("green", [0, 255, 0, 255], [173, 42, 26]),
            ("blue", [255, 0, 0, 255], [32, 240, 118]),
        ] {
            let buf: Vec<u8> = bgra.into_iter().cycle().take(4 * 2 * 4).collect();
            let (y, uv) = convert_bgra_with_shader(&device, &ctx, 4, 2, 0, 4, 2, true, &buf)?;
            for (i, &yv) in y.iter().enumerate() {
                assert!(yv.abs_diff(ey) <= 1, "{name} Y[{i}]={yv} != {ey}");
            }
            for (i, pair) in uv.chunks_exact(2).enumerate() {
                assert!(
                    pair[0].abs_diff(ecb) <= 1 && pair[1].abs_diff(ecr) <= 1,
                    "{name} UV[{i}]={pair:?} != [{ecb}, {ecr}]"
                );
            }
        }

        // 2. 2px-pitch ClearType orange/blue fringes cancel to neutral chroma in both 1px phases
        for (phase, bind_srv) in [(0usize, true), (1usize, false)] {
            let mut buf = Vec::with_capacity(16 * 4 * 4);
            for _y in 0..4 {
                for x in 0..16 {
                    let orange = (x + phase).is_multiple_of(2);
                    let px = if orange {
                        [80u8, 180, 255, 255]
                    } else {
                        [255u8, 180, 80, 255]
                    };
                    buf.extend_from_slice(&px);
                }
            }
            let (_y, uv) = convert_bgra_with_shader(&device, &ctx, 16, 4, 0, 16, 4, bind_srv, &buf)?;
            for cy in 0..2usize {
                for cx in 1..8usize {
                    let off = (cy * 8 + cx) * 2;
                    let (cb, cr) = (uv[off], uv[off + 1]);
                    assert!(
                        cb.abs_diff(128) <= 1 && cr.abs_diff(128) <= 1,
                        "ClearType phase={phase} bind_srv={bind_srv} at ({cx},{cy}): Cb={cb}, Cr={cr}"
                    );
                }
            }
        }

        // 3. Rotation 0 / 90 / 180 / 270 orientation check on asymmetric 4x2 quadrants
        let mut rot_src = Vec::with_capacity(4 * 2 * 4);
        for y in 0..2 {
            for x in 0..4 {
                let px = match (x < 2, y == 0) {
                    (true, true) => [0u8, 0, 255, 255],    // TL: red (Y=63)
                    (false, true) => [255, 255, 255, 255], // TR: white (Y=235)
                    (true, false) => [0, 255, 0, 255],     // BL: green (Y=173)
                    (false, false) => [255, 0, 0, 255],    // BR: blue (Y=32)
                };
                rot_src.extend_from_slice(&px);
            }
        }
        for (deg, out_w, out_h, [tl, tr, bl, br]) in [
            (0u32, 4u32, 2u32, [63u8, 235, 173, 32]),
            (90, 2, 4, [173, 63, 32, 235]),
            (180, 4, 2, [32, 173, 235, 63]),
            (270, 2, 4, [235, 32, 63, 173]),
        ] {
            let (y, _) = convert_bgra_with_shader(&device, &ctx, 4, 2, deg, out_w, out_h, true, &rot_src)?;
            let idx = |x: u32, py: u32| -> u8 { y[(py * out_w + x) as usize] };
            let got = [idx(0, 0), idx(out_w - 1, 0), idx(0, out_h - 1), idx(out_w - 1, out_h - 1)];
            assert!(
                got.iter().zip([tl, tr, bl, br]).all(|(a, b)| a.abs_diff(b) <= 1),
                "deg={deg}: got={got:?}, expected={:?}",
                [tl, tr, bl, br]
            );
        }

        // 4. crop_only (5x5 -> 4x4) and 2x downscale (16x4 -> 8x2)
        let mut crop_src = Vec::with_capacity(5 * 5 * 4);
        for y in 0..5 {
            for x in 0..5 {
                let px = if x < 4 && y < 4 {
                    [255u8, 255, 255, 255]
                } else {
                    [0u8, 0, 255, 255]
                };
                crop_src.extend_from_slice(&px);
            }
        }
        let (cy, _) = convert_bgra_with_shader(&device, &ctx, 5, 5, 0, 4, 4, true, &crop_src)?;
        assert!(cy.iter().all(|&v| v.abs_diff(235) <= 1), "crop_only Y={cy:?}");

        let mut scale_src = Vec::with_capacity(16 * 4 * 4);
        for _y in 0..4 {
            for x in 0..16 {
                let px = if x % 2 == 0 {
                    [80u8, 180, 255, 255]
                } else {
                    [255u8, 180, 80, 255]
                };
                scale_src.extend_from_slice(&px);
            }
        }
        let (_sy, suv) = convert_bgra_with_shader(&device, &ctx, 16, 4, 0, 8, 2, true, &scale_src)?;
        for cx in 1..4usize {
            let (cb, cr) = (suv[cx * 2], suv[cx * 2 + 1]);
            assert!(
                cb.abs_diff(128) <= 1 && cr.abs_diff(128) <= 1,
                "2x downscale UV[{cx}]=[{cb}, {cr}] not neutral"
            );
        }

        Ok(())
    }
}
