#!/usr/bin/env node

/**
 * Compositor Honest Parity Audit Tool
 *
 * Compares Windows/Rust TauriG implementation against all 137 upstream macOS
 * Swift test suites (robbietilton/Compositor @ 56447ac) without inflating a
 * single headline percentage.
 *
 * Reports 4 separate, independently verifiable metrics:
 *   1. Upstream Swift suite mapping (rust+js / rust / js / partial / missing / macos-only / helper)
 *      with automatic on-disk existence verification for every referenced test file.
 *   2. Real Windows JS + Rust workspace test file inventory (never hardcoded counts).
 *   3. Cross-language & golden pixel parity checks (tolerances & harnesses).
 *   4. Explicit hardware / OS verification gates pending outside Linux CI.
 *
 * Usage:
 *   node scripts/parity-audit.js [--ci] [--json] [--threshold <percentage>]
 */

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const ROOT_DIR = path.resolve(__dirname, '..');
const SWIFT_TESTS_DIR = path.join(ROOT_DIR, 'CompositorTests');
const WIN_TESTS_DIR = path.join(ROOT_DIR, 'windows', 'tests');

// Explicit classification of all 137 upstream Swift test suites at 56447ac.
// Categories:
//   'rust+js'    - Covered by both Rust crate tests and Windows JS tests
//   'js'         - Covered by Windows JS tests
//   'rust'       - Covered by Rust workspace tests
//   'partial'    - Partial behavioral coverage; specific edge cases or GPU/OS checks remain
//   'missing'    - Not yet implemented on Windows
//   'macos-only' - macOS AppKit / SwiftUI / XCUITest specific
//   'helper'     - Test fixture / helper (not an executable test suite)
const SUITE_MAPPINGS = {
    'AdjustmentCacheTests': { status: 'js', js: 'windows/tests/adjustment-cache.test.js', desc: 'Downscaled adjustment preview proxy cache & stale-revision cancellation' },
    'AdjustmentLayerTests': { status: 'js', js: 'windows/tests/adjustments-filters.test.js', desc: 'Adjustment layers (Levels, Curves, Hue/Sat, Invert)' },
    'AdjustmentPerformanceTests': { status: 'rust', rust: 'crates/compositor-render/tests/gpu_filters.rs', desc: '4K adjustment throughput verified on RX 9060 XT WGSL + CPU Rayon' },
    'BlendShortcutTests': { status: 'js', js: 'windows/tests/blend-modes.test.js', desc: 'Blend mode cycle shortcuts and math' },
    'BlurBrushTests': { status: 'rust+js', js: 'windows/tests/p1-gradients-selections-retouch.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Dedicated Blur Brush tool and soft falloff' },
    'BlurLayerEdgeTests': { status: 'rust+js', js: 'windows/tests/adjustments-filters.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Gaussian blur edge alpha handling' },
    'BrushIntersectionTests': { status: 'rust+js', js: 'windows/tests/native-paint-brush.test.js', rust: 'crates/compositor-render/src/paint.rs', desc: 'Brush stroke bounds and layer/mask clipping' },
    'BrushKindTests': { status: 'rust+js', js: 'windows/tests/tools-brush.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Brush, Eraser, Pen, Pencil, Smudge tools' },
    'BrushPerformanceTests': { status: 'rust+js', js: 'windows/tests/large-canvas-brush.test.js', rust: 'crates/compositor-render/tests/gpu_filters.rs', desc: 'Brush rasterization & 4K GPU BigBrush coverage verified on RX 9060 XT' },
    'BrushRecoveryTests': { status: 'js', js: 'windows/tests/native-paint-brush.test.js', desc: 'Stroke recovery/cancel on blur and pointercancel' },
    'BrushTests': { status: 'rust+js', js: 'windows/tests/native-paint-brush.test.js', rust: 'crates/compositor-render/src/paint.rs', desc: 'Native Rust brush spacing, hardness, flow, selection clipping' },
    'CMYKTests': { status: 'rust+js', js: 'windows/tests/cmyk-proof-export.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'ICC CMYK soft proofing, gamut warning LUT, CMYK PSD import, and CMYK TIFF/JPEG/PDF export' },
    'CameraRawApplyTests': { status: 'rust+js', js: 'windows/tests/camera-raw.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Camera Raw filter commit & undo' },
    'CameraRawGPUPerformanceTests': { status: 'rust', rust: 'crates/compositor-render/tests/gpu_filters.rs', desc: '4K Camera Raw 33^3 3D LUT WGSL compute shader benchmarked on RX 9060 XT' },
    'CameraRawGPUTests': { status: 'rust', rust: 'crates/compositor-render/tests/gpu_filters.rs', desc: 'Camera Raw WGSL 3D LUT compute shader <= 1 LSB parity vs CPU verified on RX 9060 XT' },
    'CameraRawResetTests': { status: 'js', js: 'windows/tests/camera-raw.test.js', desc: 'Camera Raw parameter reset behavior' },
    'CameraRawScopePerformanceTests': { status: 'js', js: 'windows/tests/adjustment-cache.test.js', desc: 'Live RGB histogram & luma waveform scope throughput during Camera Raw edits' },
    'CameraRawSliderTests': { status: 'js', js: 'windows/tests/camera-raw.test.js', desc: 'Camera Raw slider clamping and zero-snapping' },
    'CameraRawTests': { status: 'rust+js', js: 'windows/tests/camera-raw.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Camera Raw temperature, tint, exposure, highlights, shadows' },
    'CanvasEntryTests': { status: 'js', js: 'windows/tests/canvas-size-anchors.test.js', desc: 'New canvas initialization and dimensions' },
    'CanvasFirstFrameTests': { status: 'js', js: 'windows/tests/p4-native-pipeline.test.js', desc: 'Initial native frame presentation without redundant double render' },
    'CanvasRotationTests': { status: 'js', js: 'windows/tests/p1-layers-groups-rotate.test.js', desc: 'Canvas 90° CW/CCW rotation and viewport rotation' },
    'CanvasSizeTests': { status: 'js', js: 'windows/tests/canvas-size-anchors.test.js', desc: 'Canvas resize with 9-point anchor positioning' },
    'CanvasThumbnailTests': { status: 'js', js: 'windows/tests/canvas-size-anchors.test.js', desc: 'Canvas thumbnail generation' },
    'ChannelPackTests': { status: 'rust', rust: 'crates/compositor-core/tests/core_tests.rs', desc: 'RGBA8 / RGBA16 channel packing and conversion' },
    'CloneStampTests': { status: 'rust+js', js: 'windows/tests/p1-gradients-selections-retouch.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Dedicated Clone Stamp tool (S) source sampling and alignment' },
    'ColorOverlayTests': { status: 'rust+js', js: 'windows/tests/color-overlay-effects.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Color Overlay layer effect (CPU + WGSL native pipeline)' },
    'ColorPickerTests': { status: 'js', js: 'windows/tests/tools-brush.test.js', desc: 'Eyedropper sampling and color conversions' },
    'CommandPaletteTests': { status: 'js', js: 'windows/tests/command-palette.test.js', desc: 'Fuzzy command palette (Ctrl+K / Ctrl+F) and triggers' },
    'CompositorTests': { status: 'rust+js', js: 'windows/tests/layers.test.js', rust: 'crates/compositor-core/tests/core_tests.rs', desc: 'Document model and active layer state' },
    'CropTests': { status: 'js', js: 'windows/tests/image-trim.test.js', desc: 'Interactive crop and transparent bounds trimming' },
    'CropToCanvasImportTests': { status: 'js', js: 'windows/tests/crop-import.test.js', desc: 'Clamping oversized imports to canvas' },
    'CursorTests': { status: 'js', js: 'windows/tests/cursor.test.js', desc: 'Tool cursor shapes and brush ring outlines' },
    'DeepLayerTests': { status: 'rust+js', js: 'windows/tests/p2-psd-export-16bit.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: '16-bit RGBA16 layer depth, PNG16/TIFF16, Bayer dithering' },
    'DistortTests': { status: 'rust+js', js: 'windows/tests/distort.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Free transform, perspective quad warp' },
    'DownsampleTests': { status: 'js', js: 'windows/tests/downsample.test.js', desc: 'Power-of-two downsampling' },
    'EditorAutomationTests': { status: 'macos-only', desc: 'macOS XCUITest UI automation harness' },
    'ExportTests': { status: 'rust+js', js: 'windows/tests/export-formats.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'PNG, JPEG, WebP, TIFF, PSD export pipelines' },
    'ExternalChangeTests': { status: 'js', js: 'windows/tests/external-change.test.js', desc: 'External project file watcher and reload' },
    'FillEffectTests': { status: 'rust+js', js: 'windows/tests/color-overlay-effects.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Fill Opacity preserving layer effects' },
    'FilterLayerTests': { status: 'js', js: 'windows/tests/p2-psd-export-16bit.test.js', desc: 'Non-destructive Filter Layers (.comp v16–v25)' },
    'FilterMenuTests': { status: 'js', js: 'windows/tests/p2-all-27-filters.test.js', desc: 'All 27 upstream FilterKind entries + Last Filter in menus' },
    'FilterPanelUndoTests': { status: 'js', js: 'windows/tests/p2-all-27-filters.test.js', desc: 'Single undo step and selection clipping for filters' },
    'FilterTests': { status: 'rust+js', js: 'windows/tests/adjustments-filters.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Gaussian Blur, Motion Blur, Film Grain, Add/Reduce Noise' },
    'FinishingFilterTests': { status: 'rust+js', js: 'windows/tests/finishing-filters.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Vignette, Sharpen, Bloom / Glow' },
    'FloatingPanelTests': { status: 'js', js: 'windows/tests/floating-panel.test.js', desc: 'Floating panels and viewport clamping' },
    'FontMenuFacesTests': { status: 'rust+js', js: 'windows/tests/font-menu-faces.test.js', rust: 'src-tauri/src/fonts.rs', desc: 'System font face enumeration per family & multi-word search' },
    'GIFLayerTests': { status: 'rust+js', js: 'windows/tests/comp-roundtrip-regressions.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Animated GIF layers (.comp v17/v25) encode/decode/schema' },
    'GIFPreviewPlaybackTests': { status: 'rust+js', js: 'windows/tests/gif-movie-playback.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'GIF frame timing, order, and NativeRaster tile invalidation on frame switch' },
    'GPUCanvasTests': { status: 'rust+js', js: 'windows/tests/p4-native-pipeline.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Rust CPU + band-sliced wgpu compositor (DX12/Vulkan hardware check on Windows)' },
    'GradientTests': { status: 'rust+js', js: 'windows/tests/p1-gradients-selections-retouch.test.js', rust: 'crates/compositor-render/src/paint.rs', desc: 'Native Rust linear & radial gradients with selection clipping' },
    'GroupTests': { status: 'js', js: 'windows/tests/p1-layers-groups-rotate.test.js', desc: 'Layer group hierarchy, ungroup, extract, opacity cascading' },
    'GroupingSelectionTests': { status: 'js', js: 'windows/tests/p1-layers-groups-rotate.test.js', desc: 'Multi-layer selection grouping (Ctrl+G) and ungrouping (Ctrl+Shift+G)' },
    'GuideTests': { status: 'js', js: 'windows/tests/guides-snapping.test.js', desc: 'Horizontal/vertical guides and smart snapping' },
    'HistoryTests': { status: 'rust+js', js: 'windows/tests/history.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Undo/redo stack, COW tile revisions, LRU memory budget' },
    'HueSaturationTests': { status: 'rust+js', js: 'windows/tests/adjustments-filters.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Hue, Saturation, Lightness shifts' },
    'ImageAdjustmentTests': { status: 'rust+js', js: 'windows/tests/p2-all-27-filters.test.js', rust: 'crates/compositor-render/src/filters_v2.rs', desc: 'Exposure, Invert, Black & White, Color Balance' },
    'ImageImportTests': { status: 'rust+js', js: 'windows/tests/image-import.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'PNG, JPEG, WebP, TIFF, HEIC, PSD/PSB import' },
    'ImageSizeTests': { status: 'rust+js', js: 'windows/tests/canvas-size-anchors.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Bilinear and nearest-neighbor resampling' },
    'ImageSourceTests': { status: 'rust', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Image byte decoding and format sniffing' },
    'ImageTrimTests': { status: 'rust+js', js: 'windows/tests/image-trim.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Transparent pixel bounding box trim' },
    'InnerGlowTests': { status: 'rust+js', js: 'windows/tests/inner-glow-effects.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Inner Glow layer effect' },
    'JPEGExportTests': { status: 'rust+js', js: 'windows/tests/export-formats.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'JPEG quality export' },
    'KeyboardShortcutTests': { status: 'js', js: 'windows/tests/p3-command-registry-shortcuts.test.js', desc: 'Layout-independent shortcuts (RU/EN), typing guard, dedup, profiles' },
    'LargeCanvasBrushTests': { status: 'js', js: 'windows/tests/large-canvas-brush.test.js', desc: 'Large canvas brush painting' },
    'LargeHistoryTests': { status: 'rust+js', js: 'windows/tests/native-raster.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Spilled tile history & LRU budget eviction' },
    'LayerAlignTests': { status: 'js', js: 'windows/tests/p1-layers-groups-rotate.test.js', desc: 'Align left/center/right/top/middle/bottom and distribute H/V' },
    'LayerAppearanceTests': { status: 'js', js: 'windows/tests/inner-glow-effects.test.js', desc: 'Layer FX styling pipeline' },
    'LayerDistancesTests': { status: 'js', js: 'windows/tests/ui-overlays-inspectors.test.js', desc: 'Alt-hover distance measurement overlay between active layer, hovered layer, and canvas bounds' },
    'LayerEffectsSurviveTests': { status: 'js', js: 'windows/tests/layer-effects-survive.test.js', desc: 'Layer FX persistence across duplication and masks' },
    'LayerExportTests': { status: 'rust+js', js: 'windows/tests/export-formats.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Layer and composite export pipelines' },
    'LayerMaskTests': { status: 'rust+js', js: 'windows/tests/masks-clipping.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Raster masks, linked/detached placement, enable toggle' },
    'LayerRowDragTests': { status: 'js', js: 'windows/tests/p1-layers-groups-rotate.test.js', desc: 'Layer reorder steps (Ctrl+[ / Ctrl+]) and group hierarchy' },
    'LayersFooterTests': { status: 'js', js: 'windows/tests/renderer-scripts.test.js', desc: 'Layers panel action buttons and handlers' },
    'LayerTests': { status: 'js', js: 'windows/tests/p1-layers-groups-rotate.test.js', desc: 'Layer CRUD, Ctrl+J Layer via Copy, context Delete, clipping-safe merge' },
    'LensEffectsTests': { status: 'rust', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Lens Effects (Flare, Starburst, Mist, Prism, Bokeh) & Lens Correction' },
    'LevelsTests': { status: 'rust+js', js: 'windows/tests/levels.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Levels histogram, black/white/gamma' },
    'LiveMaskTests': { status: 'rust+js', js: 'windows/tests/masks-clipping.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Clipping masks (base alpha clipping in CPU + WGSL)' },
    'MCPConnectTests': { status: 'rust', rust: 'crates/compositor-mcp/src/lib.rs', desc: 'MCP server JSON-RPC tools & stdio transport' },
    'MagicWandTests': { status: 'rust+js', js: 'windows/tests/p1-gradients-selections-retouch.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Native Rust Magic Wand flood fill & Color Range' },
    'MaskAloneTests': { status: 'js', js: 'windows/tests/mask-alone.test.js', desc: 'Isolated mask inspection mode' },
    'MaskTransformTests': { status: 'rust+js', js: 'windows/tests/p4-native-pipeline.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Detached mask origin/size/rotation/flip in native pipeline' },
    'MetalWarpTests': { status: 'rust+js', js: 'windows/tests/metal-warp.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Mesh warp & quad distortion (Rust CPU Rayon)' },
    'MiddleButtonTests': { status: 'js', js: 'windows/tests/middle-button.test.js', desc: 'Middle mouse pan/zoom navigation' },
    'MovieFrameTests': { status: 'rust', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Movie layer metadata, crop/resize/trim ffmpeg args' },
    'MoviePlaybackTests': { status: 'rust', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Live Windows ffmpeg/ffprobe movie probe, frame extraction, and trimmed/cropped export verified' },
    'NativeResolutionPaintTests': { status: 'js', js: 'windows/tests/native-resolution-paint.test.js', desc: 'Sub-pixel brush interpolation and high-zoom grid' },
    'NavigatorTests': { status: 'js', js: 'windows/tests/navigator.test.js', desc: 'Minimap navigator panel' },
    'NewCanvasUnitTests': { status: 'rust+js', js: 'windows/tests/new-canvas.test.js', rust: 'crates/compositor-core/tests/core_tests.rs', desc: 'Physical units (px, in, mm, cm) and DPI' },
    'OuterGlowTests': { status: 'rust+js', js: 'windows/tests/outer-glow-effects.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Outer Glow layer effect' },
    'PDFImportTests': { status: 'rust+js', js: 'windows/tests/pdf-import.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Pure-Rust 300 DPI multi-page PDF rasterization import with rotation & fit-to-canvas' },
    'PSBImportTests': { status: 'rust+js', js: 'windows/tests/psb-import.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'PSB Large Document parsing' },
    'PSDAdjustmentTests': { status: 'js', js: 'windows/tests/psd-adjustment.test.js', desc: 'PSD adjustment layer records' },
    'PSDArtboardTests': { status: 'rust+js', js: 'windows/tests/psd-artboards.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'PSD artb/lsct artboard parsing and multi-tab artboard import' },
    'PSDEffectsTests': { status: 'rust+js', js: 'windows/tests/psd-deep-import.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Full PSD lfx2/lmfx effects, iOpa fill opacity, TySh text, and vmsk/SoCo/GdFl vector import' },
    'PSDExportTests': { status: 'rust+js', js: 'windows/tests/p2-psd-export-16bit.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Multi-layer Adobe PSD v1 (8BPS) export with RLE, masks, Unicode names' },
    'PSDFixture': { status: 'helper', desc: 'PSD test fixture helper' },
    'PSDRoundTripTests': { status: 'rust+js', js: 'windows/tests/psd-roundtrip.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'PSD encode -> decode per-layer round-trip' },
    'PSDVectorFixtures': { status: 'helper', desc: 'PSD vector test fixture helper' },
    'PenPressureTests': { status: 'partial', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Pen stroke tapering implemented; physical Windows stylus/WinTab testing pending' },
    'PencilTests': { status: 'rust', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Paper-textured Pencil brush stroke' },
    'PerformanceAuditTests': { status: 'rust', rust: 'crates/compositor-render/tests/raster.rs', desc: '4K/8K banded compositing & GPU filter timing benchmarked on RX 9060 XT' },
    'PerformanceBehaviorTests': { status: 'js', js: 'windows/tests/gif-movie-playback.test.js', desc: 'Zero-double-render, zero-Base64 IPC, and frame composite budget verified' },
    'PerspectiveCropTests': { status: 'rust+js', js: 'windows/tests/perspective-crop.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Interactive 4-corner Perspective Crop tool + projective homography rectification' },
    'PixelateTests': { status: 'rust+js', js: 'windows/tests/p2-all-27-filters.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Pixelate mosaic filter' },
    'ProgressiveBlurTests': { status: 'rust+js', js: 'windows/tests/p2-all-27-filters.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Progressive gradient blur filter' },
    'ProjectTabLayoutTests': { status: 'js', js: 'windows/tests/project-tab-layout.test.js', desc: 'Multi-document tab layout & opQueue isolation' },
    'ProjectTests': { status: 'rust+js', js: 'windows/tests/comp-roundtrip-regressions.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: '.comp v1–v25 & v27 canonical macOS schema, atomic save, unknown metadata guard' },
    'ProjectWorkspaceTests': { status: 'js', js: 'windows/tests/project-format.test.js', desc: 'Workspace state save/restore on reopen' },
    'RasterSnapshotTests': { status: 'rust+js', js: 'windows/tests/visual-regression.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Deterministic pixel buffer snapshot comparison' },
    'RawDitherTests': { status: 'rust+js', js: 'windows/tests/raw-dither.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Bayer, Floyd-Steinberg, Atkinson dithering' },
    'RawImportTests': { status: 'rust+js', js: 'windows/tests/raw-import.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: '16-bit Camera RAW decoder (DNG/CR2/CR3/NEF/ARW/RAF/ORF/RW2) via rawler with memory guard & develop queue' },
    'ReduceNoiseTests': { status: 'rust+js', js: 'windows/tests/p2-all-27-filters.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Edge-preserving Reduce Noise filter' },
    'ResizeSnapTests': { status: 'rust+js', js: 'windows/tests/resize-snap.test.js', rust: 'crates/compositor-core/tests/core_tests.rs', desc: 'Transform handle edge snapping & aspect lock' },
    'RimLightTests': { status: 'rust+js', js: 'windows/tests/p2-all-27-filters.test.js', rust: 'crates/compositor-render/src/filters_v2.rs', desc: 'Rim Light directional silhouette glow filter' },
    'SavePromptNameTests': { status: 'js', js: 'windows/tests/comp-roundtrip-regressions.test.js', desc: 'Overwrite protection and save prompt behavior' },
    'ScanlinesTests': { status: 'rust+js', js: 'windows/tests/scanlines.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'CRT Scanlines filter' },
    'ScrollZoomTests': { status: 'js', js: 'windows/tests/middle-button.test.js', desc: 'Scroll wheel and trackpad zoom behavior' },
    'SelectionClipboardTests': { status: 'js', js: 'windows/tests/selection-clipboard-feather.test.js', desc: 'Cut/copy/paste bounded by active selection' },
    'SelectionEditTests': { status: 'rust+js', js: 'windows/tests/p1-gradients-selections-retouch.test.js', rust: 'crates/compositor-render/src/selection.rs', desc: 'Invert, grow, contract, Color Range, Layer Pixels, Mask Black Areas' },
    'SelectionFeatherTests': { status: 'rust+js', js: 'windows/tests/selection-clipboard-feather.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Selection Gaussian feathering' },
    'SelectionTests': { status: 'js', js: 'windows/tests/selection.test.js', desc: 'Rectangular, elliptical, lasso, and mask selections' },
    'ShapeToolTests': { status: 'js', js: 'windows/tests/vector-shapes.test.js', desc: 'Vector shape primitives' },
    'SliderSnapTests': { status: 'js', js: 'windows/tests/camera-raw.test.js', desc: 'Adjustment slider zero-snapping' },
    'SmartEditTests': { status: 'rust+js', js: 'windows/tests/smart-edit.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Content-Aware Fill inpainting' },
    'SpotHealingTests': { status: 'rust+js', js: 'windows/tests/p1-gradients-selections-retouch.test.js', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Dedicated Spot Healing Brush (J) without sample point' },
    'StrokeEffectTests': { status: 'rust', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Stroke layer effect (inside/center/outside)' },
    'TabletEventPressureTests': { status: 'partial', desc: 'PointerEvent.pressure read in WebView2; real Windows stylus hardware test pending' },
    'TiledLayerTests': { status: 'rust+js', js: 'windows/tests/tiled-layer.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: '256x256 COW tiled layers & dirty-tile mutation' },
    'TitleBarDragTests': { status: 'macos-only', desc: 'Custom titlebar window drag regions (Windows checked separately)' },
    'ToolRailTests': { status: 'js', js: 'windows/tests/p1-gradients-selections-retouch.test.js', desc: 'Tool rail buttons including separated Clone, Heal, Blur tools' },
    'TransformPressTests': { status: 'js', js: 'windows/tests/transform-canvas.test.js', desc: 'Interactive transform handle dragging' },
    'TransformTests': { status: 'rust+js', js: 'windows/tests/p4-native-pipeline.test.js', rust: 'crates/compositor-render/tests/raster.rs', desc: 'Affine rotate/flip/fractional offset in native CPU+WGSL pipeline' },
    'TypeToolTests': { status: 'js', js: 'windows/tests/type-tool.test.js', desc: 'Text layers, font size, alignment, color/font runs' },
    'UpdateCheckTests': { status: 'macos-only', desc: 'macOS Sparkle auto-updater check' },
    'VolumetricLightTests': { status: 'rust', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Volumetric Light shafts + interactive canvas preview' },
    'WarpMeshTests': { status: 'rust', rust: 'crates/compositor-render/tests/render_tests.rs', desc: 'Bezier Mesh Warp grid deformation' },
    'WebPExportTests': { status: 'rust+js', js: 'windows/tests/export-formats.test.js', rust: 'crates/compositor-format/tests/format_tests.rs', desc: 'Lossless WebP export via compositor-format' }
};

function discoverUpstreamSwiftSuites() {
    const suites = new Set(Object.keys(SUITE_MAPPINGS));
    if (fs.existsSync(SWIFT_TESTS_DIR)) {
        for (const f of fs.readdirSync(SWIFT_TESTS_DIR)) {
            if (f.endsWith('.swift')) suites.add(f.replace(/\.swift$/, ''));
        }
    }
    try {
        const out = execFileSync('git', ['ls-tree', '-r', '--name-only', 'upstream/main', 'CompositorTests'], {
            cwd: ROOT_DIR,
            encoding: 'utf8',
            stdio: ['ignore', 'pipe', 'ignore']
        });
        for (const line of out.split(/\r?\n/)) {
            if (line.endsWith('.swift')) suites.add(path.basename(line, '.swift'));
        }
    } catch (_) {
        // Shallow CI without upstream remote still evaluates all 137 embedded 56447ac suites.
    }
    return [...suites].sort();
}

function discoverRustTestFiles() {
    const cratesDir = path.join(ROOT_DIR, 'crates');
    const found = [];
    if (fs.existsSync(cratesDir)) {
        for (const crate of fs.readdirSync(cratesDir)) {
            const testsDir = path.join(cratesDir, crate, 'tests');
            if (fs.existsSync(testsDir)) {
                for (const f of fs.readdirSync(testsDir)) {
                    if (f.endsWith('.rs')) found.push(`crates/${crate}/tests/${f}`);
                }
            }
        }
    }
    if (fs.existsSync(path.join(ROOT_DIR, 'src-tauri/src/lib.rs'))) {
        found.push('src-tauri/src/lib.rs (unit tests)');
    }
    return found.sort();
}

function main() {
    const args = process.argv.slice(2);
    const isCI = args.includes('--ci');
    const isJSON = args.includes('--json');
    const thresholdIdx = args.indexOf('--threshold');
    const threshold = thresholdIdx !== -1 ? parseFloat(args[thresholdIdx + 1]) : null;

    const swiftSuites = discoverUpstreamSwiftSuites();
    const jsFiles = fs.existsSync(WIN_TESTS_DIR)
        ? fs.readdirSync(WIN_TESTS_DIR).filter(f => f.endsWith('.test.js')).sort()
        : [];
    const rustTestFiles = discoverRustTestFiles();

    const counts = {
        'rust+js': 0,
        rust: 0,
        js: 0,
        partial: 0,
        missing: 0,
        'macos-only': 0,
        helper: 0
    };
    const brokenRefs = [];
    const report = [];

    for (const suite of swiftSuites) {
        const entry = SUITE_MAPPINGS[suite] || {
            status: 'missing',
            desc: 'Unmapped upstream Swift test suite'
        };
        let status = entry.status;
        // Verify referenced test files actually exist on disk (no ghost mappings!)
        if (entry.js && !fs.existsSync(path.join(ROOT_DIR, entry.js))) {
            brokenRefs.push(`${suite} -> missing JS file ${entry.js}`);
            status = 'missing';
        }
        if (entry.rust && !fs.existsSync(path.join(ROOT_DIR, entry.rust))) {
            brokenRefs.push(`${suite} -> missing Rust file ${entry.rust}`);
            status = 'missing';
        }
        counts[status] = (counts[status] || 0) + 1;
        report.push({
            swift: suite,
            status,
            js: entry.js || '—',
            rust: entry.rust || '—',
            desc: entry.desc
        });
    }

    const actionable = swiftSuites.length - counts.helper - counts['macos-only'];
    const coveredFull = counts['rust+js'] + counts.rust + counts.js;
    const strictCoveragePercent = actionable > 0 ? Math.round((coveredFull / actionable) * 100) : 0;
    const weightedCoveragePercent = actionable > 0
        ? Math.round(((coveredFull + counts.partial * 0.5) / actionable) * 100)
        : 0;

    const goldenPixelCheck = {
        visualRegressionSuitePresent: fs.existsSync(path.join(WIN_TESTS_DIR, 'visual-regression.test.js')),
        crossLanguageParityProbePresent: fs.existsSync(path.join(ROOT_DIR, 'scripts', 'rust-parity-check.js')),
        tolerances: {
            cpuVsWgslComposite: '<= 1 LSB per RGBA8 channel',
            jsVsRustFilters: '<= 1-2 LSB documented in scripts/rust-parity-check.js'
        }
    };

    const pendingHardwareAndOsGates = [
        'Windows DirectML ONNX runtime live inference with official Microsoft onnxruntime.dll & DirectML.dll (build + CPU fallback verified; fetch script ready)',
        'Real macOS 56447ac <-> Windows .comp v9/v11/v25/v27 two-way project exchange (5-file pack generated in dist/exchange-test-pack)',
        'Real Photoshop / Affinity multi-layer exported .psd open check (05_multilayer_export.psd in dist/exchange-test-pack)',
        'Physical Windows stylus pressure hardware test (WinTab / Windows Ink)'
    ];

    const payload = {
        upstreamCommit: '56447ac',
        totalUpstreamSwiftSuites: swiftSuites.length,
        actionableSuites: actionable,
        counts,
        strictCoveragePercent,
        weightedCoveragePercent,
        brokenRefs,
        localTestInventory: {
            jsTestFiles: jsFiles.length,
            rustTestTargets: rustTestFiles.length
        },
        goldenPixelCheck,
        pendingHardwareAndOsGates,
        report
    };

    if (isJSON) {
        console.log(JSON.stringify(payload, null, 2));
        if (brokenRefs.length > 0) process.exit(1);
        return;
    }

    if (isCI) {
        const summary = [
            `## Honest Compositor Parity & Architecture Audit (upstream \`56447ac\`)`,
            ``,
            `> This audit separates test-suite mapping, local test inventory, pixel parity tolerances, and unverified Windows/macOS hardware gates. It does not conflate static mapping with full OS/GPU parity.`,
            ``,
            `| Metric | Value | Notes |`,
            `| --- | --- | --- |`,
            `| **1. Upstream Swift Suite Mapping (Strict)** | **${strictCoveragePercent}%** (${coveredFull}/${actionable}) | \`rust+js\`: ${counts['rust+js']}, \`js\`: ${counts.js}, \`rust\`: ${counts.rust} |`,
            `| **1b. Partial / Missing / Platform** | Partial: ${counts.partial} · Missing: ${counts.missing} | macOS-only: ${counts['macos-only']}, Helpers: ${counts.helper} (total ${swiftSuites.length} suites) |`,
            `| **2. Local Test Inventory** | ${jsFiles.length} JS suites · ${rustTestFiles.length} Rust targets | Verified on disk; broken refs: ${brokenRefs.length} |`,
            `| **3. Pixel Parity Harnesses** | Visual: ${goldenPixelCheck.visualRegressionSuitePresent ? 'present' : 'missing'} · Rust/JS: ${goldenPixelCheck.crossLanguageParityProbePresent ? 'present' : 'missing'} | CPU↔WGSL ≤ 1 LSB; JS↔Rust ≤ 1–2 LSB |`,
            `| **4. Pending Hardware / OS Gates** | ${pendingHardwareAndOsGates.length} external gates | Windows DX12/DirectML + real macOS \`.comp\` exchange |`,
            ``,
            `### Missing Upstream Capabilities (Honest Gap List)`,
            ...report.filter(r => r.status === 'missing').map(r => `- \`${r.swift}\`: ${r.desc}`),
            ``,
            `### Pending External Verification (Cannot Run in Linux CI)`,
            ...pendingHardwareAndOsGates.map(g => `- [ ] ${g}`),
            ``
        ].join('\n');

        const stepSummaryFile = process.env.GITHUB_STEP_SUMMARY;
        if (stepSummaryFile) {
            fs.appendFileSync(stepSummaryFile, summary + '\n');
        }
        console.log(summary);
    } else {
        console.log('\n==============================================================');
        console.log('   COMPOSITOR HONEST PARITY AUDIT (UPSTREAM 56447ac)          ');
        console.log('==============================================================\n');
        console.log(`1. Upstream Swift Suites: ${swiftSuites.length} total (${actionable} actionable, ${counts['macos-only']} macOS-only, ${counts.helper} helpers)`);
        console.log(`   - Covered (rust+js / js / rust): ${coveredFull}/${actionable} (${strictCoveragePercent}% strict; ${weightedCoveragePercent}% weighted)`);
        console.log(`   - Breakdown: rust+js=${counts['rust+js']}, js=${counts.js}, rust=${counts.rust}, partial=${counts.partial}, missing=${counts.missing}`);
        console.log(`2. Local Test Inventory:  ${jsFiles.length} Windows JS test files, ${rustTestFiles.length} Rust test targets`);
        console.log(`3. Pixel Parity Harness:  visual-regression=${goldenPixelCheck.visualRegressionSuitePresent}, rust-parity-check=${goldenPixelCheck.crossLanguageParityProbePresent}`);
        console.log(`4. Broken File Refs:      ${brokenRefs.length}`);
        if (brokenRefs.length > 0) {
            for (const b of brokenRefs) console.error(`   [ERROR] ${b}`);
        }
        console.log('\nMissing Upstream Capabilities:');
        for (const r of report.filter(x => x.status === 'missing')) {
            console.log(`   [ ] ${r.swift.padEnd(28)} ${r.desc}`);
        }
        console.log('\nPending External Verification (Windows Hardware / macOS):');
        for (const g of pendingHardwareAndOsGates) {
            console.log(`   [ ] ${g}`);
        }
        console.log('');
    }

    if (brokenRefs.length > 0) {
        console.error(`Audit failed: ${brokenRefs.length} broken test references found.`);
        process.exit(1);
    }
    if (threshold !== null && strictCoveragePercent < threshold) {
        console.error(`Audit failed: strict coverage ${strictCoveragePercent}% < threshold ${threshold}%`);
        process.exit(1);
    }
}

main();
