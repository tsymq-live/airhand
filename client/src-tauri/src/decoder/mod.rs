#[cfg(windows)]
mod d3d11va;

use std::sync::OnceLock;

use airhand_link::console::NativeVideoDecoder;
use airhand_proto::session::Codec;
use anyhow::{Result, bail};

pub fn available_native_decoders() -> Vec<Codec> {
    static AVAILABLE: OnceLock<Vec<Codec>> = OnceLock::new();
    AVAILABLE
        .get_or_init(|| {
            #[cfg(windows)]
            {
                match d3d11va::probe_hevc_support() {
                    Ok(()) => {
                        tracing::info!("D3D11VA native H.265 decoder available");
                        vec![Codec::H265]
                    }
                    Err(e) => {
                        tracing::debug!("D3D11VA H.265 decoder unavailable: {e:#}");
                        Vec::new()
                    }
                }
            }
            #[cfg(not(windows))]
            {
                Vec::new()
            }
        })
        .clone()
}

pub fn create_decoder(codec: Codec) -> Result<Box<dyn NativeVideoDecoder>> {
    match codec {
        Codec::H265 => {
            #[cfg(windows)]
            {
                Ok(Box::new(d3d11va::D3d11vaHevcDecoder::new()?))
            }
            #[cfg(not(windows))]
            {
                bail!("native H.265 decoder is only supported on Windows")
            }
        }
        other => bail!("no native decoder for {other:?}"),
    }
}
