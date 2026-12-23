//! Animated GIF frame-by-frame decoder and encoder for Compositor v17 GIF layers.
//! Handles frame disposal, canvas compositing, per-frame delays (ms), and loop counts.

use crate::comp::FormatError;
use serde::{Deserialize, Serialize};
use std::io::Cursor;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GifFrame {
    pub width: u32,
    pub height: u32,
    /// Frame delay in milliseconds (GIF stores 1/100s centiseconds, converted to ms).
    pub delay_ms: u32,
    /// Full-canvas composited RGBA8 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedGif {
    pub width: u32,
    pub height: u32,
    /// `0` = infinite loop, `n > 0` = repeat `n` times.
    pub loop_count: u16,
    pub frames: Vec<GifFrame>,
}

/// Decodes an animated GIF into full-canvas RGBA8 frames with per-frame delays.
pub fn decode_gif_frames(bytes: &[u8]) -> Result<DecodedGif, FormatError> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = opts
        .read_info(Cursor::new(bytes))
        .map_err(|e| FormatError::InvalidFormat(format!("GIF decode error: {e}")))?;

    let width = decoder.width() as u32;
    let height = decoder.height() as u32;
    if width == 0 || height == 0 {
        return Err(FormatError::InvalidFormat("GIF has zero dimensions".into()));
    }

    let canvas_len = (width as usize) * (height as usize) * 4;
    const BUDGET: usize = 512 * 1024 * 1024;
    if canvas_len > BUDGET / 3 {
        return Err(FormatError::Validation("GIF canvas too large".into()));
    }
    let mut canvas = vec![0u8; canvas_len];
    let mut prev_canvas = canvas.clone();
    let mut frames = Vec::new();

    while let Some(frame) = decoder
        .read_next_frame()
        .map_err(|e| FormatError::InvalidFormat(format!("GIF frame error: {e}")))?
    {
        let dispose = frame.dispose;
        if matches!(dispose, gif::DisposalMethod::Previous) {
            prev_canvas.copy_from_slice(&canvas);
        }

        let fx = frame.left as usize;
        let fy = frame.top as usize;
        let fw = frame.width as usize;
        let fh = frame.height as usize;

        for y in 0..fh {
            let cy = fy + y;
            if cy >= height as usize {
                continue;
            }
            for x in 0..fw {
                let cx = fx + x;
                if cx >= width as usize {
                    continue;
                }
                let si = (y * fw + x) * 4;
                if si + 3 >= frame.buffer.len() {
                    continue;
                }
                let sa = frame.buffer[si + 3];
                if sa > 0 {
                    let di = (cy * width as usize + cx) * 4;
                    canvas[di] = frame.buffer[si];
                    canvas[di + 1] = frame.buffer[si + 1];
                    canvas[di + 2] = frame.buffer[si + 2];
                    canvas[di + 3] = sa;
                }
            }
        }

        // GIF delay is in centiseconds (10ms units); default 100ms if 0
        let delay_ms = if frame.delay == 0 {
            100
        } else {
            (frame.delay as u32) * 10
        };

        if frames.len() + 3 > BUDGET / canvas_len {
            return Err(FormatError::Validation("GIF frame budget exceeded".into()));
        }
        frames.push(GifFrame {
            width,
            height,
            delay_ms,
            rgba: canvas.clone(),
        });

        match dispose {
            gif::DisposalMethod::Background => {
                for y in 0..fh {
                    let cy = fy + y;
                    if cy >= height as usize {
                        continue;
                    }
                    for x in 0..fw {
                        let cx = fx + x;
                        if cx >= width as usize {
                            continue;
                        }
                        let di = (cy * width as usize + cx) * 4;
                        canvas[di..di + 4].copy_from_slice(&[0, 0, 0, 0]);
                    }
                }
            }
            gif::DisposalMethod::Previous => {
                canvas.copy_from_slice(&prev_canvas);
            }
            _ => {}
        }
    }

    if frames.is_empty() {
        return Err(FormatError::InvalidFormat("GIF contains no frames".into()));
    }

    Ok(DecodedGif {
        width,
        height,
        loop_count: match decoder.repeat() {
            gif::Repeat::Finite(count) => count,
            gif::Repeat::Infinite => 0,
        },
        frames,
    })
}

/// Encodes a sequence of RGBA8 frames with per-frame delays into an animated GIF.
pub fn encode_gif_frames(
    width: u32,
    height: u32,
    frames: &[GifFrame],
    loop_count: u16,
) -> Result<Vec<u8>, FormatError> {
    if width == 0 || height == 0 || width > u16::MAX as u32 || height > u16::MAX as u32 {
        return Err(FormatError::Validation(format!(
            "Invalid GIF dimensions: {width}x{height}"
        )));
    }
    if frames.is_empty() {
        return Err(FormatError::Validation(
            "GIF must contain at least one frame".into(),
        ));
    }

    let expected_len = (width as usize) * (height as usize) * 4;
    let mut out = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut out, width as u16, height as u16, &[])
            .map_err(|e| FormatError::InvalidFormat(format!("GIF encoder init error: {e}")))?;

        let repeat = if loop_count == 0 {
            gif::Repeat::Infinite
        } else {
            gif::Repeat::Finite(loop_count)
        };
        encoder
            .set_repeat(repeat)
            .map_err(|e| FormatError::InvalidFormat(format!("GIF repeat error: {e}")))?;

        for f in frames {
            if f.rgba.len() != expected_len {
                return Err(FormatError::Validation(format!(
                    "GIF frame RGBA length mismatch: expected {expected_len}, got {}",
                    f.rgba.len()
                )));
            }
            let mut rgba_copy = f.rgba.clone();
            let mut gif_frame =
                gif::Frame::from_rgba_speed(width as u16, height as u16, &mut rgba_copy, 10);
            gif_frame.delay = ((f.delay_ms.max(10) + 5) / 10).min(u16::MAX as u32) as u16;
            gif_frame.dispose = gif::DisposalMethod::Background;
            encoder
                .write_frame(&gif_frame)
                .map_err(|e| FormatError::InvalidFormat(format!("GIF write frame error: {e}")))?;
        }
    }

    Ok(out)
}
