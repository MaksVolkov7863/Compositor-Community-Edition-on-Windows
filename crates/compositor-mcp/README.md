# Compositor MCP Server (`compositor-mcp`)

Native Rust **Model Context Protocol (MCP)** stdio server exposing Compositor's Rayon-accelerated image processing, `.comp` v1–v25 project I/O, PSD/PSB inspection, Vision background removal, Animated GIF encoding, and Movie probing/frame extraction to **Antigravity**, **Claude Desktop**, and **Codex**.

## Build

```bash
cargo build --release -p compositor-mcp
```

Binary output: `target/release/compositor-mcp.exe` (Windows) or `target/release/compositor-mcp` (Linux/macOS).

## Client Configuration (Claude Desktop / Codex / Antigravity)

```json
{
  "mcpServers": {
    "compositor": {
      "command": "C:\\path\\to\\compositor-mcp.exe",
      "args": []
    }
  }
}
```

## Available Tools
- `inspect_comp` — inspect `.comp` (v1–v25) manifests & layers
- `inspect_psd` — inspect PSD/PSB layer tree & metadata
- `create_comp` — create a new `.comp` v25 project file
- `apply_filter` — apply any Rayon-parallel filter (Gaussian Blur, Sharpen, Levels, Exposure, Pixelate, RGB Split, Progressive Blur, Tonal Contrast, Reduce Noise, Retro Print, Lens Effects, Volumetric Light, Vignette, Dither, Scanlines, Bloom/Glow, Invert)
- `remove_background` — run `compositor-vision` subject segmentation
- `export_gif` — encode multiple image frames into an Animated GIF
- `probe_movie` — probe MP4/MOV/WebM/MKV via `ffprobe`
- `extract_movie_frame` — extract a video frame at `timeSec` via `ffmpeg`
