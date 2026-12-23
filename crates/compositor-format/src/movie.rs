//! Movie Layer (.comp v23) metadata, probing, frame extraction, and Crop/Resize/Trim export.
//! Uses `ffprobe` / `ffmpeg` on Windows & Linux (configurable via `COMPOSITOR_FFMPEG_PATH` /
//! `COMPOSITOR_FFPROBE_PATH` or standard `PATH`), with pure-Rust metadata transformations for
//! preserving Movie layers across Crop, Resize, and Trim operations.

use crate::comp::FormatError;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieCropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Persistent `.comp` v23 `movie` metadata attached to a video layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieLayerMeta {
    pub source_path: String,
    pub width: u32,
    pub height: u32,
    pub duration_sec: f64,
    pub fps: f64,
    #[serde(default)]
    pub current_time_sec: f64,
    #[serde(default)]
    pub trim_start_sec: f64,
    #[serde(default)]
    pub trim_end_sec: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop_rect: Option<MovieCropRect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_height: Option<u32>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "default_true")]
    pub looped: bool,
}

fn default_true() -> bool {
    true
}

impl MovieLayerMeta {
    /// Updates `crop_rect` in source-video pixel space when the user crops or trims the canvas.
    pub fn apply_crop(&mut self, crop_x: u32, crop_y: u32, crop_w: u32, crop_h: u32) {
        let base = self.crop_rect.unwrap_or(MovieCropRect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        });
        let cur_w = self.target_width.unwrap_or(base.width).max(1) as f64;
        let cur_h = self.target_height.unwrap_or(base.height).max(1) as f64;
        let scale_x = base.width as f64 / cur_w;
        let scale_y = base.height as f64 / cur_h;

        let nx = base
            .x
            .saturating_add((crop_x as f64 * scale_x).round() as u32);
        let ny = base
            .y
            .saturating_add((crop_y as f64 * scale_y).round() as u32);
        let nw = ((crop_w as f64 * scale_x).round() as u32)
            .max(1)
            .min(self.width.saturating_sub(nx).max(1));
        let nh = ((crop_h as f64 * scale_y).round() as u32)
            .max(1)
            .min(self.height.saturating_sub(ny).max(1));

        self.crop_rect = Some(MovieCropRect {
            x: nx.min(self.width.saturating_sub(1)),
            y: ny.min(self.height.saturating_sub(1)),
            width: nw,
            height: nh,
        });
        if self.target_width.is_some() {
            self.target_width = Some(crop_w.max(1));
        }
        if self.target_height.is_some() {
            self.target_height = Some(crop_h.max(1));
        }
    }

    /// Updates target dimensions when the user runs Image Size / Resize.
    pub fn apply_resize(&mut self, new_width: u32, new_height: u32) {
        self.target_width = Some(new_width.max(1));
        self.target_height = Some(new_height.max(1));
    }

    /// Clamps and updates playback trim range `[start, end]`.
    pub fn set_trim_range(&mut self, start_sec: f64, end_sec: Option<f64>) {
        let dur = self.duration_sec.max(0.0);
        let s = start_sec.clamp(0.0, dur);
        let e = end_sec.map(|v| v.clamp(s, dur));
        self.trim_start_sec = s;
        self.trim_end_sec = e;
        if self.current_time_sec < s {
            self.current_time_sec = s;
        }
        if let Some(end) = e {
            if self.current_time_sec > end {
                self.current_time_sec = end;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieProbeInfo {
    pub width: u32,
    pub height: u32,
    pub duration_sec: f64,
    pub fps: f64,
    pub codec_name: String,
    pub has_audio: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieExportOptions {
    pub source_path: String,
    pub output_path: String,
    #[serde(default)]
    pub trim_start_sec: f64,
    #[serde(default)]
    pub trim_end_sec: Option<f64>,
    #[serde(default)]
    pub crop_rect: Option<MovieCropRect>,
    #[serde(default)]
    pub resize_width: Option<u32>,
    #[serde(default)]
    pub resize_height: Option<u32>,
    #[serde(default)]
    pub muted: bool,
}

fn ffmpeg_bin() -> String {
    std::env::var("COMPOSITOR_FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".to_string())
}

fn ffprobe_bin() -> String {
    std::env::var("COMPOSITOR_FFPROBE_PATH").unwrap_or_else(|_| "ffprobe".to_string())
}

fn parse_fps_fraction(s: &str) -> f64 {
    if let Some((num, den)) = s.split_once('/') {
        let n: f64 = num.trim().parse().unwrap_or(0.0);
        let d: f64 = den.trim().parse().unwrap_or(1.0);
        if d > 0.0 && n > 0.0 {
            return n / d;
        }
    }
    s.trim().parse::<f64>().unwrap_or(30.0).max(1.0)
}

/// Parses `ffprobe -print_format json -show_format -show_streams` stdout into `MovieProbeInfo`.
pub fn parse_ffprobe_json(json_str: &str) -> Result<MovieProbeInfo, FormatError> {
    let val: serde_json::Value = serde_json::from_str(json_str)?;
    let streams = val["streams"]
        .as_array()
        .ok_or_else(|| FormatError::InvalidFormat("ffprobe output missing streams".into()))?;

    let video = streams
        .iter()
        .find(|s| s["codec_type"].as_str() == Some("video"))
        .ok_or_else(|| FormatError::InvalidFormat("No video stream found".into()))?;

    let has_audio = streams
        .iter()
        .any(|s| s["codec_type"].as_str() == Some("audio"));

    let width = video["width"].as_u64().unwrap_or(0) as u32;
    let height = video["height"].as_u64().unwrap_or(0) as u32;
    if width == 0 || height == 0 {
        return Err(FormatError::InvalidFormat(
            "Invalid zero video dimensions".into(),
        ));
    }

    let duration_sec = video["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| {
            val["format"]["duration"]
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
        })
        .unwrap_or(0.0)
        .max(0.0);

    let fps_str = video["avg_frame_rate"]
        .as_str()
        .filter(|s| *s != "0/0")
        .or_else(|| video["r_frame_rate"].as_str())
        .unwrap_or("30/1");
    let fps = parse_fps_fraction(fps_str);
    let codec_name = video["codec_name"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();

    Ok(MovieProbeInfo {
        width,
        height,
        duration_sec,
        fps,
        codec_name,
        has_audio,
    })
}

/// Probes video stream metadata using `ffprobe`.
pub fn probe_movie<P: AsRef<Path>>(path: P) -> Result<MovieProbeInfo, FormatError> {
    let p = path.as_ref();
    let out = Command::new(ffprobe_bin())
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(p)
        .output()
        .map_err(|e| {
            FormatError::InvalidFormat(format!(
                "Failed to run ffprobe (install FFmpeg and ensure it is on PATH): {e}"
            ))
        })?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(FormatError::InvalidFormat(format!(
            "ffprobe failed: {}",
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_ffprobe_json(&stdout)
}

/// Extracts a single RGBA8 frame at `time_sec` from a video file using `ffmpeg`.
pub fn extract_movie_frame<P: AsRef<Path>>(
    path: P,
    time_sec: f64,
    target_width: Option<u32>,
    target_height: Option<u32>,
) -> Result<MovieFrame, FormatError> {
    let p = path.as_ref();
    let info = probe_movie(p)?;
    let out_w = target_width.unwrap_or(info.width).max(1);
    let out_h = target_height.unwrap_or(info.height).max(1);
    let clamped_t = time_sec.clamp(0.0, info.duration_sec.max(0.0));

    let mut cmd = Command::new(ffmpeg_bin());
    cmd.args(["-v", "error", "-ss", &format!("{clamped_t:.3}"), "-i"])
        .arg(p)
        .args(["-frames:v", "1"]);

    if out_w != info.width || out_h != info.height {
        cmd.args(["-vf", &format!("scale={out_w}:{out_h}")]);
    }

    cmd.args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);

    let out = cmd.output().map_err(|e| {
        FormatError::InvalidFormat(format!(
            "Failed to run ffmpeg (install FFmpeg and ensure it is on PATH): {e}"
        ))
    })?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(FormatError::InvalidFormat(format!(
            "ffmpeg frame extraction failed: {}",
            stderr.trim()
        )));
    }

    let expected = (out_w as usize) * (out_h as usize) * 4;
    if out.stdout.len() < expected {
        return Err(FormatError::InvalidFormat(format!(
            "ffmpeg returned truncated frame: expected {expected} bytes, got {}",
            out.stdout.len()
        )));
    }

    let mut rgba = out.stdout;
    rgba.truncate(expected);
    Ok(MovieFrame {
        width: out_w,
        height: out_h,
        rgba,
    })
}

/// Builds the exact `ffmpeg` CLI argument vector for exporting a video layer with Crop/Resize/Trim.
pub fn build_movie_export_args(opts: &MovieExportOptions) -> Vec<String> {
    let mut args = vec!["-y".to_string(), "-v".to_string(), "error".to_string()];

    if opts.trim_start_sec > 0.001 {
        args.push("-ss".to_string());
        args.push(format!("{:.3}", opts.trim_start_sec));
    }

    args.push("-i".to_string());
    args.push(opts.source_path.clone());

    if let Some(end) = opts.trim_end_sec {
        if end > opts.trim_start_sec {
            args.push("-t".to_string());
            args.push(format!("{:.3}", end - opts.trim_start_sec));
        }
    }

    let mut vf_parts = Vec::new();
    if let Some(crop) = opts.crop_rect {
        vf_parts.push(format!(
            "crop={}:{}:{}:{}",
            crop.width.max(1),
            crop.height.max(1),
            crop.x,
            crop.y
        ));
    }
    if let (Some(rw), Some(rh)) = (opts.resize_width, opts.resize_height) {
        // Ensure even dimensions for yuv420p compatibility when encoding MP4
        let ew = (rw.max(2) + 1) & !1;
        let eh = (rh.max(2) + 1) & !1;
        vf_parts.push(format!("scale={ew}:{eh}"));
    }
    if !vf_parts.is_empty() {
        args.push("-vf".to_string());
        args.push(vf_parts.join(","));
    }

    if opts.muted {
        args.push("-an".to_string());
    }

    let lower = opts.output_path.to_ascii_lowercase();
    if lower.ends_with(".webm") {
        args.extend([
            "-c:v".to_string(),
            "libvpx-vp9".to_string(),
            "-pix_fmt".to_string(),
            "yuva420p".to_string(),
        ]);
    } else {
        args.extend([
            "-c:v".to_string(),
            "libx264".to_string(),
            "-pix_fmt".to_string(),
            "yuv420p".to_string(),
            "-movflags".to_string(),
            "+faststart".to_string(),
        ]);
    }

    args.push(opts.output_path.clone());
    args
}

/// Exports a processed video layer (applying Trim, Crop, Resize, Mute) via `ffmpeg`.
pub fn export_movie_processed(opts: &MovieExportOptions) -> Result<(), FormatError> {
    let args = build_movie_export_args(opts);
    let out = Command::new(ffmpeg_bin())
        .args(&args)
        .output()
        .map_err(|e| {
            FormatError::InvalidFormat(format!(
                "Failed to run ffmpeg for movie export (install FFmpeg and add to PATH): {e}"
            ))
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(FormatError::InvalidFormat(format!(
            "ffmpeg export failed: {}",
            stderr.trim()
        )));
    }
    Ok(())
}
