use std::ffi::c_void;
use std::mem::size_of;
use std::time::{Duration, Instant};

use airhand_link::console::{DecodedFrame, NativeVideoDecoder};
use airhand_link::hevc::dpb::MAX_DPB_SURFACES;
use airhand_link::hevc::dxva::DxvaSliceHevcShort;
use airhand_link::hevc::{FrameGeometry, HevcDxvaParser, PrepareOutcome};
use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_DECODER, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEX2D_VDOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VDOV_DIMENSION_TEXTURE2D,
    D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, D3D11_VIDEO_DECODER_BUFFER_DESC,
    D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
    D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL,
    D3D11_VIDEO_DECODER_BUFFER_TYPE, D3D11_VIDEO_DECODER_CONFIG, D3D11_VIDEO_DECODER_DESC,
    D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC, D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    ID3D11VideoContext, ID3D11VideoDecoder, ID3D11VideoDecoderOutputView, ID3D11VideoDevice,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;
use windows::core::{HRESULT, Interface};

const E_PENDING: HRESULT = HRESULT(0x8000_000A_u32 as i32);

fn create_video_device() -> Result<(ID3D11Device, ID3D11DeviceContext, ID3D11VideoDevice, ID3D11VideoContext)> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut dev = None;
    let mut ctx = None;
    let mut fl = D3D_FEATURE_LEVEL::default();
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut dev),
            Some(&mut fl),
            Some(&mut ctx),
        )
        .context("D3D11CreateDevice(VIDEO_SUPPORT)")?;
    }
    let dev = dev.ok_or_else(|| anyhow!("D3D11 device is null"))?;
    let ctx = ctx.ok_or_else(|| anyhow!("D3D11 context is null"))?;
    unsafe {
        if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
    }
    let video_dev: ID3D11VideoDevice = dev.cast().context("ID3D11VideoDevice")?;
    let video_ctx: ID3D11VideoContext = ctx.cast().context("ID3D11VideoContext")?;
    Ok((dev, ctx, video_dev, video_ctx))
}

fn select_hevc_config(
    video_dev: &ID3D11VideoDevice,
    w: u32,
    h: u32,
) -> Result<D3D11_VIDEO_DECODER_CONFIG> {
    let profile_count = unsafe { video_dev.GetVideoDecoderProfileCount() };
    let mut found_profile = false;
    for i in 0..profile_count {
        if let Ok(g) = unsafe { video_dev.GetVideoDecoderProfile(i) }
            && g == D3D11_DECODER_PROFILE_HEVC_VLD_MAIN
        {
            found_profile = true;
            break;
        }
    }
    if !found_profile {
        bail!("GPU does not advertise D3D11_DECODER_PROFILE_HEVC_VLD_MAIN");
    }

    let fmt_ok = unsafe {
        video_dev
            .CheckVideoDecoderFormat(&D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, DXGI_FORMAT_NV12)
            .context("CheckVideoDecoderFormat(NV12)")?
    };
    if !fmt_ok.as_bool() {
        bail!("D3D11VA HEVC_VLD_MAIN does not support DXGI_FORMAT_NV12 output");
    }

    let desc = D3D11_VIDEO_DECODER_DESC {
        Guid: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
        SampleWidth: w,
        SampleHeight: h,
        OutputFormat: DXGI_FORMAT_NV12,
    };
    let count = unsafe { video_dev.GetVideoDecoderConfigCount(&desc) }
        .context("GetVideoDecoderConfigCount")?;
    if count == 0 {
        bail!("no D3D11VA HEVC decoder configs for {w}x{h}");
    }

    let mut best_cfg: Option<D3D11_VIDEO_DECODER_CONFIG> = None;
    let mut best_score = 0u32;
    for i in 0..count {
        let mut cfg = D3D11_VIDEO_DECODER_CONFIG::default();
        if unsafe { video_dev.GetVideoDecoderConfig(&desc, i, &mut cfg) }.is_ok() {
            let score = match cfg.ConfigBitstreamRaw {
                2 => 3,
                1 => 2,
                0 => 0,
                _ => 1,
            };
            if score > best_score {
                best_score = score;
                best_cfg = Some(cfg);
            }
        }
    }
    best_cfg.ok_or_else(|| anyhow!("no short-form bitstream D3D11VA HEVC config found"))
}

pub fn probe_hevc_support() -> Result<()> {
    let (_dev, _ctx, video_dev, _video_ctx) = create_video_device()?;
    let _cfg = select_hevc_config(&video_dev, 1920, 1080)?;
    Ok(())
}

struct ActiveResources {
    decoder: ID3D11VideoDecoder,
    dpb_tex: ID3D11Texture2D,
    views: Vec<ID3D11VideoDecoderOutputView>,
    staging: ID3D11Texture2D,
    geometry: FrameGeometry,
}

impl ActiveResources {
    fn new(
        dev: &ID3D11Device,
        video_dev: &ID3D11VideoDevice,
        geo: FrameGeometry,
    ) -> Result<Self> {
        let w = geo.coded_width;
        let h = geo.coded_height;
        let cfg = select_hevc_config(video_dev, w, h)?;
        let dec_desc = D3D11_VIDEO_DECODER_DESC {
            Guid: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
            SampleWidth: w,
            SampleHeight: h,
            OutputFormat: DXGI_FORMAT_NV12,
        };
        let decoder = unsafe { video_dev.CreateVideoDecoder(&dec_desc, &cfg) }
            .context("CreateVideoDecoder(HEVC)")?;

        let dpb_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: MAX_DPB_SURFACES as u32,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_DECODER.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut dpb_tex = None;
        unsafe { dev.CreateTexture2D(&dpb_desc, None, Some(&mut dpb_tex)) }
            .context("CreateTexture2D(DPB array)")?;
        let dpb_tex = dpb_tex.ok_or_else(|| anyhow!("DPB Texture2D is null"))?;

        let mut views = Vec::with_capacity(MAX_DPB_SURFACES);
        for slice_idx in 0..MAX_DPB_SURFACES as u32 {
            let view_desc = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC {
                DecodeProfile: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
                ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VDOV {
                        ArraySlice: slice_idx,
                    },
                },
            };
            let mut view = None;
            unsafe {
                video_dev
                    .CreateVideoDecoderOutputView(&dpb_tex, &view_desc, Some(&mut view))
                    .context("CreateVideoDecoderOutputView")?;
            }
            views.push(view.ok_or_else(|| anyhow!("decoder output view is null"))?);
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
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe { dev.CreateTexture2D(&staging_desc, None, Some(&mut staging)) }
            .context("CreateTexture2D(staging NV12)")?;
        let staging = staging.ok_or_else(|| anyhow!("staging Texture2D is null"))?;

        Ok(Self {
            decoder,
            dpb_tex,
            views,
            staging,
            geometry: geo,
        })
    }

    fn read_surface_nv12(&self, ctx: &ID3D11DeviceContext, surface_idx: u8) -> Result<DecodedFrame> {
        let w = self.geometry.coded_width;
        let h = self.geometry.coded_height;
        unsafe {
            ctx.CopySubresourceRegion(
                &self.staging,
                0,
                0,
                0,
                0,
                &self.dpb_tex,
                u32::from(surface_idx),
                None,
            );
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .context("Map(staging NV12)")?;

            let pitch = mapped.RowPitch as usize;
            let w_usize = w as usize;
            let h_usize = h as usize;
            let result = if mapped.pData.is_null() || pitch < w_usize {
                Err(anyhow!("invalid mapped NV12 staging readback pitch {pitch}"))
            } else {
                let mut nv12 = Vec::with_capacity(w_usize * h_usize * 3 / 2);
                let src_base = mapped.pData as *const u8;
                for y in 0..h_usize {
                    let row = std::slice::from_raw_parts(src_base.add(y * pitch), w_usize);
                    nv12.extend_from_slice(row);
                }
                let uv_base = src_base.add(h_usize * pitch);
                for y in 0..(h_usize / 2) {
                    let row = std::slice::from_raw_parts(uv_base.add(y * pitch), w_usize);
                    nv12.extend_from_slice(row);
                }
                Ok(DecodedFrame {
                    coded_width: w,
                    coded_height: h,
                    display_width: self.geometry.display_width,
                    display_height: self.geometry.display_height,
                    nv12,
                })
            };
            ctx.Unmap(&self.staging, 0);
            result
        }
    }
}

pub struct D3d11vaHevcDecoder {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    video_dev: ID3D11VideoDevice,
    video_ctx: ID3D11VideoContext,
    parser: HevcDxvaParser,
    res: Option<ActiveResources>,
}

unsafe impl Send for D3d11vaHevcDecoder {}

impl D3d11vaHevcDecoder {
    pub fn new() -> Result<Self> {
        let (dev, ctx, video_dev, video_ctx) = create_video_device()?;
        // Verify driver exposes HEVC_VLD_MAIN + NV12 before claiming support.
        let _ = select_hevc_config(&video_dev, 1920, 1080)?;
        Ok(Self {
            dev,
            ctx,
            video_dev,
            video_ctx,
            parser: HevcDxvaParser::new(),
            res: None,
        })
    }

    fn begin_frame_retry(
        &self,
        decoder: &ID3D11VideoDecoder,
        view: &ID3D11VideoDecoderOutputView,
    ) -> Result<()> {
        let deadline = Instant::now() + Duration::from_millis(100);
        loop {
            match unsafe { self.video_ctx.DecoderBeginFrame(decoder, view, 0, None) } {
                Ok(()) => return Ok(()),
                Err(e)
                    if e.code() == DXGI_ERROR_WAS_STILL_DRAWING || e.code() == E_PENDING =>
                {
                    if Instant::now() > deadline {
                        return Err(anyhow!(e)).context("DecoderBeginFrame timed out");
                    }
                    std::thread::sleep(Duration::from_micros(250));
                }
                Err(e) => return Err(anyhow!(e)).context("DecoderBeginFrame"),
            }
        }
    }

    fn copy_buffer<T: Copy>(
        &self,
        decoder: &ID3D11VideoDecoder,
        buf_type: D3D11_VIDEO_DECODER_BUFFER_TYPE,
        data: &[T],
    ) -> Result<D3D11_VIDEO_DECODER_BUFFER_DESC> {
        let needed = std::mem::size_of_val(data);
        let mut size = 0u32;
        let mut ptr: *mut c_void = std::ptr::null_mut();
        unsafe {
            self.video_ctx
                .GetDecoderBuffer(decoder, buf_type, &mut size, &mut ptr)
                .context("GetDecoderBuffer")?;
        }
        let copy_res = (|| {
            if ptr.is_null() || (size as usize) < needed {
                bail!(
                    "D3D11VA buffer {buf_type:?} too small ({size} < {needed})"
                );
            }
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data.as_ptr() as *const u8,
                    ptr as *mut u8,
                    needed,
                );
            }
            Ok(())
        })();
        unsafe {
            let rel = self.video_ctx.ReleaseDecoderBuffer(decoder, buf_type);
            copy_res?;
            rel.context("ReleaseDecoderBuffer")?;
        }
        Ok(D3D11_VIDEO_DECODER_BUFFER_DESC {
            BufferType: buf_type,
            DataSize: needed as u32,
            ..Default::default()
        })
    }
}

impl NativeVideoDecoder for D3d11vaHevcDecoder {
    fn reset(&mut self) {
        self.parser.reset();
    }

    fn decode(&mut self, data: &[u8], _keyframe: bool) -> Result<Vec<DecodedFrame>> {
        let mut out_frames = Vec::new();
        let pic = match self.parser.prepare_access_unit(data)? {
            PrepareOutcome::Picture(p) => p,
            PrepareOutcome::NeedKeyFrame | PrepareOutcome::NoVclSlices => return Ok(out_frames),
        };

        if let Some(active) = &self.res {
            for &idx in &pic.flush_before {
                out_frames.push(active.read_surface_nv12(&self.ctx, idx)?);
            }
        }

        if pic.reconfig_needed || self.res.is_none() {
            self.res = Some(ActiveResources::new(
                &self.dev,
                &self.video_dev,
                pic.geometry.clone(),
            )?);
        } else if let Some(active) = &mut self.res {
            active.geometry = pic.geometry.clone();
        }

        let active = self.res.as_ref().expect("ActiveResources initialized");
        let view = active
            .views
            .get(usize::from(pic.curr_surface_idx))
            .ok_or_else(|| anyhow!("DPB surface index {} out of range", pic.curr_surface_idx))?;

        self.begin_frame_retry(&active.decoder, view)?;

        let submit_result: Result<()> = (|| {
            let mut descs = Vec::with_capacity(4);
            descs.push(self.copy_buffer(
                &active.decoder,
                D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS,
                std::slice::from_ref(&pic.pic_params),
            )?);

            if let Some(ref qm) = pic.qmatrix {
                descs.push(self.copy_buffer(
                    &active.decoder,
                    D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
                    std::slice::from_ref(qm),
                )?);
            }

            let mut bs_size = 0u32;
            let mut bs_ptr: *mut c_void = std::ptr::null_mut();
            unsafe {
                self.video_ctx
                    .GetDecoderBuffer(
                        &active.decoder,
                        D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
                        &mut bs_size,
                        &mut bs_ptr,
                    )
                    .context("GetDecoderBuffer(BITSTREAM)")?;
            }
            let bs_needed = pic.aligned_bitstream_len();
            let bs_write_res = (|| -> Result<(usize, Vec<DxvaSliceHevcShort>)> {
                if bs_ptr.is_null() || (bs_size as usize) < bs_needed {
                    bail!("D3D11VA bitstream buffer too small ({bs_size} < {bs_needed})");
                }
                let dst = unsafe {
                    std::slice::from_raw_parts_mut(bs_ptr as *mut u8, bs_size as usize)
                };
                Ok(pic.write_dxva_bitstream(dst)?)
            })();
            unsafe {
                let rel = self
                    .video_ctx
                    .ReleaseDecoderBuffer(&active.decoder, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM);
                rel.context("ReleaseDecoderBuffer(BITSTREAM)")?;
            }
            let (written_bytes, slices) = bs_write_res?;
            descs.push(D3D11_VIDEO_DECODER_BUFFER_DESC {
                BufferType: D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
                DataSize: written_bytes as u32,
                ..Default::default()
            });

            let slice_bytes = slices.len() * size_of::<DxvaSliceHevcShort>();
            let mut sc_desc = self.copy_buffer(
                &active.decoder,
                D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL,
                &slices,
            )?;
            sc_desc.DataSize = slice_bytes as u32;
            sc_desc.NumMBsInBuffer = 0;
            descs.push(sc_desc);

            unsafe {
                self.video_ctx
                    .SubmitDecoderBuffers(&active.decoder, &descs)
                    .context("SubmitDecoderBuffers")?;
            }
            Ok(())
        })();

        let end_res = unsafe { self.video_ctx.DecoderEndFrame(&active.decoder) };
        submit_result?;
        end_res.context("DecoderEndFrame")?;

        let ready = self.parser.commit_picture(&pic);
        for idx in ready {
            out_frames.push(active.read_surface_nv12(&self.ctx, idx)?);
        }
        Ok(out_frames)
    }
}
