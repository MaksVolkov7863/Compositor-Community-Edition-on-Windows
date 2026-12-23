//! Multi-page PDF rasterization powered by `hayro` (100% pure Rust, MIT/Apache-2.0).
//! Matches upstream `PDFImportTests.swift`:
//!  - Renders every PDF page as an independent RGBA8 layer with transparent background.
//!  - Defaults to 300 DPI (`pt * 300 / 72`, rounded) and respects `/Rotate` (`90/180/270`).
//!  - Supports aspect-preserving fitting into an existing canvas (`fit_canvas`).
//!  - Rejects damaged or non-PDF inputs cleanly without panicking.

use crate::comp::FormatError;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::TRANSPARENT;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use std::sync::Arc;

pub const DEFAULT_PDF_IMPORT_DPI: f32 = 300.0;
const MAX_PDF_DIM: u32 = 16_384;

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedPdfPage {
    pub page_number: usize,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedPdfDocument {
    pub dpi: f32,
    pub pages: Vec<DecodedPdfPage>,
}

fn unpremultiply_rgba(premul: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; premul.len()];
    for (src, dst) in premul
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src[3];
        if a == 0 {
            *dst = [0, 0, 0, 0];
        } else if a == 255 {
            *dst = *src;
        } else {
            let af = a as u32;
            dst[0] = ((src[0] as u32 * 255 + af / 2) / af).min(255) as u8;
            dst[1] = ((src[1] as u32 * 255 + af / 2) / af).min(255) as u8;
            dst[2] = ((src[2] as u32 * 255 + af / 2) / af).min(255) as u8;
            dst[3] = a;
        }
    }
    out
}

/// Decodes and rasterizes every page of a PDF into straight RGBA8 buffers.
///
/// - When `fit_canvas` is `None`, each page is rasterized at `dpi` (default 300 DPI).
/// - When `fit_canvas` is `Some((cw, ch))`, each page is scaled proportionally to fit within `cw × ch`.
pub fn decode_pdf_pages(
    bytes: &[u8],
    dpi: f32,
    fit_canvas: Option<(u32, u32)>,
) -> Result<DecodedPdfDocument, FormatError> {
    if bytes.is_empty() {
        return Err(FormatError::InvalidFormat("Empty PDF input".into()));
    }
    let eff_dpi = if dpi.is_finite() && dpi > 0.0 {
        dpi.clamp(1.0, 2400.0)
    } else {
        DEFAULT_PDF_IMPORT_DPI
    };

    let pdf = Pdf::new(Arc::new(bytes.to_vec()))
        .map_err(|e| FormatError::InvalidFormat(format!("Invalid or damaged PDF: {e:?}")))?;
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err(FormatError::InvalidFormat(
            "PDF contains no renderable pages".into(),
        ));
    }

    let cache = RenderCache::new();
    let interp = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    let mut decoded_pages = Vec::with_capacity(pages.len());

    for (idx, page) in pages.iter().enumerate() {
        let (pt_w, pt_h) = page.render_dimensions();
        if !pt_w.is_finite() || !pt_h.is_finite() || pt_w <= 0.0 || pt_h <= 0.0 {
            return Err(FormatError::InvalidFormat(format!(
                "PDF page {} has invalid dimensions ({pt_w}x{pt_h})",
                idx + 1
            )));
        }

        let (target_w, target_h) = if let Some((cw, ch)) = fit_canvas {
            if cw == 0 || ch == 0 {
                return Err(FormatError::Validation(
                    "Target canvas dimensions must be non-zero".into(),
                ));
            }
            let scale = (cw as f32 / pt_w).min(ch as f32 / pt_h);
            (
                (pt_w * scale).round().clamp(1.0, MAX_PDF_DIM as f32) as u32,
                (pt_h * scale).round().clamp(1.0, MAX_PDF_DIM as f32) as u32,
            )
        } else {
            let scale = eff_dpi / 72.0;
            (
                (pt_w * scale).round().clamp(1.0, MAX_PDF_DIM as f32) as u32,
                (pt_h * scale).round().clamp(1.0, MAX_PDF_DIM as f32) as u32,
            )
        };

        // Add tiny epsilon so `hayro::render`'s truncating cast `(pt * scale) as u16` hits
        // the exact rounded target dimensions (`200pt @ 300 DPI -> 833`, `100pt -> 417`).
        let pixmap_settings = PixmapSettings {
            x_scale: (target_w as f32 + 0.01) / pt_w,
            y_scale: (target_h as f32 + 0.01) / pt_h,
            bg_color: TRANSPARENT,
        };
        let pixmap = hayro::render(page, &cache, &interp, &render_settings, &pixmap_settings);
        let pw = pixmap.width() as u32;
        let ph = pixmap.height() as u32;
        let rgba = unpremultiply_rgba(pixmap.data_as_u8_slice());

        decoded_pages.push(DecodedPdfPage {
            page_number: idx + 1,
            width: pw,
            height: ph,
            rgba,
        });
    }

    Ok(DecodedPdfDocument {
        dpi: eff_dpi,
        pages: decoded_pages,
    })
}
