//! Native HEIC/HEIF decoding via Windows Imaging Component (WIC) on Windows.
//! Zero C/C++ build dependencies; uses the OS HEIF Image Extensions codec when present.

use crate::comp::FormatError;
use crate::raster::DecodedImage;
use std::path::Path;

#[cfg(target_os = "windows")]
pub fn decode_heic_file(path: impl AsRef<Path>) -> Result<DecodedImage, FormatError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };

    let wide_path: Vec<u16> = path
        .as_ref()
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(
                |e| FormatError::InvalidFormat(format!("WIC factory initialization failed: {e}")),
            )?;

        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide_path.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|e| {
                FormatError::InvalidFormat(format!(
                    "Windows HEIC decode failed (install Microsoft HEIF Image Extensions): {e}"
                ))
            })?;

        let frame = decoder
            .GetFrame(0)
            .map_err(|e| FormatError::InvalidFormat(format!("WIC GetFrame failed: {e}")))?;

        let (mut width, mut height) = (0u32, 0u32);
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|e| FormatError::InvalidFormat(format!("WIC GetSize failed: {e}")))?;

        let converter = factory
            .CreateFormatConverter()
            .map_err(|e| FormatError::InvalidFormat(format!("WIC FormatConverter failed: {e}")))?;

        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| FormatError::InvalidFormat(format!("WIC RGBA conversion failed: {e}")))?;

        let stride = width
            .checked_mul(4)
            .ok_or_else(|| FormatError::Validation("HEIC stride overflow".into()))?;
        let buf_len = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| FormatError::Validation("HEIC buffer overflow".into()))?;
        let mut rgba = vec![0u8; buf_len];

        converter
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .map_err(|e| FormatError::InvalidFormat(format!("WIC CopyPixels failed: {e}")))?;

        Ok(DecodedImage {
            width,
            height,
            format: "heic".to_string(),
            rgba,
        })
    }
}

#[cfg(not(target_os = "windows"))]
pub fn decode_heic_file(_path: impl AsRef<Path>) -> Result<DecodedImage, FormatError> {
    Err(FormatError::InvalidFormat(
        "Native HEIC/HEIF decoding via WIC is supported on Windows builds".into(),
    ))
}
