/**
 * Tauri v2 Compatibility Bridge
 *
 * When running inside Tauri v2 (`window.__TAURI__`), exposes the exact same
 * `window.electronAPI` contract expected by `index.html`, plus `window.compositorRust`
 * for invoking Rayon-accelerated native Rust filters, Camera Raw, curves, warp,
 * layer effects, Vision AI, and tools directly using zero-base64 raw binary IPC.
 *
 * No-op when running under Electron (where preload.js already sets `window.electronAPI`)
 * or inside headless Node.js unit tests.
 */
(function (root) {
    if (!root || root.electronAPI || !root.__TAURI__) return;

    const invoke = root.__TAURI__.core.invoke;
    const listen = root.__TAURI__.event.listen;

    function toUint8(bytes) {
        return bytes instanceof Uint8Array
            ? bytes
            : new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    }

    function uint8ToBase64(bytes) {
        const view = toUint8(bytes);
        let binary = '';
        const chunk = 0x8000;
        for (let i = 0; i < view.length; i += chunk) {
            binary += String.fromCharCode.apply(null, view.subarray(i, i + chunk));
        }
        return btoa(binary);
    }

    function base64ToUint8(b64) {
        const binary = atob(b64);
        const out = new Uint8Array(binary.length);
        for (let i = 0; i < binary.length; i++) {
            out[i] = binary.charCodeAt(i);
        }
        return out;
    }

    // Zero-base64 binary IPC: sends raw RGBA8 (+ optional trailing selection mask)
    // and receives raw RGBA8 ArrayBuffer back from `rust_apply_filter_raw`.
    async function invokeRawFilter(rgba, spec, selectionMask = null) {
        const px = toUint8(rgba);
        let body = px;
        let maskLen = 0;
        if (selectionMask && selectionMask.length > 0) {
            const maskView = toUint8(selectionMask);
            maskLen = maskView.length;
            body = new Uint8Array(px.length + maskLen);
            body.set(px, 0);
            body.set(maskView, px.length);
        }
        const headerSpec = Object.assign({}, spec, { maskLen });
        const buf = await invoke('rust_apply_filter_raw', body, {
            headers: { 'x-compositor-op': JSON.stringify(headerSpec) }
        });
        return new Uint8ClampedArray(buf);
    }

    root.electronAPI = {
        minimizeWindow: () => invoke('window_minimize'),
        maximizeWindow: () => invoke('window_maximize'),
        closeWindow: () => invoke('window_close'),

        openFileDialog: (options) => invoke('dialog_open_file', { options: options || null }),
        saveFileDialog: (options) => invoke('dialog_save_file', { options: options || null }),

        readFile: (filePath) => invoke('fs_read_file', { filePath }),

        decodeImage: async (filePath) => {
            const res = await invoke('image_decode', { filePath });
            if (res && res.success && typeof res.data === 'string') {
                res.data = base64ToUint8(res.data);
            }
            return res;
        },

        exportTIFF: (options) => {
            const bytes = toUint8(options.rgba);
            return invoke('image_export_tiff', {
                options: {
                    width: options.width,
                    height: options.height,
                    rgba_base64: uint8ToBase64(bytes),
                    defaultPath: options.defaultPath || null
                }
            });
        },

        exportWebP: (options) => {
            const bytes = toUint8(options.rgba);
            return invoke('image_export_webp', {
                options: {
                    width: options.width,
                    height: options.height,
                    rgba_base64: uint8ToBase64(bytes),
                    defaultPath: options.defaultPath || null
                }
            });
        },

        watchProject: (filePath) => invoke('project_watch', { filePath: filePath || null }),
        onProjectChanged: (callback) => {
            listen('project-changed', (event) => callback(event.payload));
        },

        setMenuState: (state) => invoke('set_menu_state', { state: state || {} }),
        onMenuAction: (callback) => {
            listen('menu-action', (event) => {
                const payload = event.payload || {};
                callback(payload.action, payload.data);
            });
        }
    };

    // Direct access to native Rust engine commands (zero-base64 raw binary IPC where supported)
    root.compositorRust = {
        inspectComp: (filePath) => invoke('comp_inspect', { filePath }),
        loadComp: (filePath) => invoke('comp_load', { filePath }),
        saveComp: (filePath, manifest, assets) => invoke('comp_save', { filePath, manifest, assets }),
        inspectPsd: (filePath) => invoke('psd_inspect', { filePath }),

        decodePsdLayers: async (filePath) => {
            const res = await invoke('psd_decode_layers', { filePath });
            if (res && res.success && Array.isArray(res.layers)) {
                for (const l of res.layers) {
                    if (typeof l.rgbaBase64 === 'string') {
                        l.rgba = base64ToUint8(l.rgbaBase64);
                    }
                }
            }
            return res;
        },

        applyCloneStamp: async (rgba, width, height, srcX, srcY, dstX, dstY, radius, hardness = 0.5, opacity = 1.0) => {
            const buf = await invoke('rust_apply_clone_stamp', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                srcX,
                srcY,
                dstX,
                dstY,
                radius,
                hardness,
                opacity
            });
            return new Uint8ClampedArray(buf);
        },

        applyGaussianBlur: (rgba, width, height, radius, preserveTransparency = true, mask = null) =>
            invokeRawFilter(rgba, { op: 'gaussian_blur', width, height, radius, preserveTransparency }, mask),

        applyCurves: (rgba, settings, mask = null) =>
            invokeRawFilter(rgba, { op: 'curves', settings: { channels: settings.channels } }, mask),

        applyLevels: (rgba, blackPoint, gamma, whitePoint, outBlack, outWhite, mask = null) =>
            invokeRawFilter(rgba, { op: 'levels', blackPoint, gamma, whitePoint, outBlack, outWhite }, mask),

        applyHueSaturation: (rgba, hueShift, satShift, lightShift, mask = null) =>
            invokeRawFilter(rgba, { op: 'hue_saturation', hueShift, satShift, lightShift }, mask),

        applyInvert: (rgba, mask = null) =>
            invokeRawFilter(rgba, { op: 'invert' }, mask),

        applyCameraRaw: (rgba, settings, mask = null) =>
            invokeRawFilter(rgba, { op: 'camera_raw', settings: settings || {} }, mask),

        applyMotionBlur: (rgba, width, height, angle, distance, mask = null) =>
            invokeRawFilter(rgba, { op: 'motion_blur', width, height, angle, distance }, mask),

        applyAddNoise: (rgba, amount, seed = null, mask = null) =>
            invokeRawFilter(rgba, { op: 'add_noise', amount, seed: seed || 0x12345678 }, mask),

        applyFilmGrain: (rgba, width, height, amount, size, roughness, mask = null) =>
            invokeRawFilter(rgba, { op: 'film_grain', width, height, amount, size, roughness }, mask),

        applyExposure: (rgba, exposure, offset, gamma, mask = null) =>
            invokeRawFilter(rgba, { op: 'exposure', exposure, offset, gamma }, mask),

        applyGradientMap: async (rgba, gradientTable) => {
            const gradientLut = gradientTable.map(c => [c.r | 0, c.g | 0, c.b | 0]);
            const buf = await invoke('rust_apply_gradient_map', {
                rgbaBase64: uint8ToBase64(rgba),
                gradientLut
            });
            return new Uint8ClampedArray(buf);
        },

        applyDither: (rgba, width, height, method = 'bayer4', palette = 'mono', spread = 64, chunky = 1, mask = null) =>
            invokeRawFilter(rgba, { op: 'dither', width, height, method, palette, spread, chunky }, mask),

        applySharpen: (rgba, width, height, amount, mask = null) =>
            invokeRawFilter(rgba, { op: 'sharpen', width, height, amount }, mask),

        applyVignette: (rgba, width, height, amount, radius, roundness, mask = null) =>
            invokeRawFilter(rgba, { op: 'vignette', width, height, amount, radius, roundness }, mask),

        applyBloomGlow: (rgba, threshold, intensity, mask = null) =>
            invokeRawFilter(rgba, { op: 'bloom_glow', threshold, intensity }, mask),

        applyScanlines: (rgba, width, height, spacing, lineWidth, intensity, horizontal, glow, blackLevel, mask = null) =>
            invokeRawFilter(rgba, {
                op: 'scanlines', width, height, spacing, lineWidth, intensity, horizontal, glow, blackLevel
            }, mask),

        applyPixelate: (rgba, width, height, cellSize = 8, mask = null) =>
            invokeRawFilter(rgba, { op: 'pixelate', width, height, cellSize }, mask),

        applyRgbSplit: (rgba, width, height, distance = 8, angle = 0, radial = false, cx = 0.5, cy = 0.5, reach = 1.0, mask = null) =>
            invokeRawFilter(rgba, { op: 'rgb_split', width, height, distance, angle, radial, cx, cy, reach }, mask),

        applyProgressiveBlur: (rgba, width, height, fromRadius = 0, toRadius = 16, startX = 0.5, startY = 0.0, endX = 0.5, endY = 1.0, radial = false, inverted = false, mask = null) =>
            invokeRawFilter(rgba, {
                op: 'progressive_blur', width, height, fromRadius, toRadius, startX, startY, endX, endY, radial, inverted
            }, mask),

        applyTonalContrast: (rgba, width, height, amount = 0.5, radius = 8, shadows = 1.0, midtones = 1.0, highlights = 1.0, mask = null) =>
            invokeRawFilter(rgba, {
                op: 'tonal_contrast', width, height, amount, radius, shadows, midtones, highlights
            }, mask),

        applyReduceNoise: (rgba, width, height, strength = 0.5, details = 0.3, color = 0.5, mask = null) =>
            invokeRawFilter(rgba, { op: 'reduce_noise', width, height, strength, details, color }, mask),

        applyRetroPrint: (rgba, width, height, dotSize = 6, inkWear = 0.2, grain = 0.15, glow = 0.1, mask = null) =>
            invokeRawFilter(rgba, { op: 'retro_print', width, height, dotSize, inkWear, grain, glow }, mask),

        applyFillOpacity: (rgba, opacity = 1.0, mask = null) =>
            invokeRawFilter(rgba, { op: 'fill_opacity', opacity }, mask),

        applyLensEffects: (rgba, width, height, settings, mask = null) =>
            invokeRawFilter(rgba, { op: 'lens_effects', width, height, settings: settings || {} }, mask),

        applyVolumetricLight: (rgba, width, height, settings, mask = null) =>
            invokeRawFilter(rgba, { op: 'volumetric_light', width, height, settings: settings || {} }, mask),

        applyPenStroke: (rgba, width, height, points, color, radius = 4, taperStart = 0.2, taperEnd = 0.2, hardness = 0.85, mask = null) =>
            invokeRawFilter(rgba, {
                op: 'pen_stroke', width, height, points, color, radius, taperStart, taperEnd, hardness
            }, mask),

        applyPencilStroke: (rgba, width, height, points, color, radius = 3, grain = 0.65, opacity = 0.85, mask = null) =>
            invokeRawFilter(rgba, {
                op: 'pencil_stroke', width, height, points, color, radius, grain, opacity
            }, mask),

        applySmudgeStroke: (rgba, width, height, points, radius = 14, strength = 0.6, mask = null) =>
            invokeRawFilter(rgba, { op: 'smudge_stroke', width, height, points, radius, strength }, mask),

        applyLiquifyDab: (rgba, width, height, cx, cy, dx, dy, radius = 40, strength = 0.5, mode = 'push', mask = null) =>
            invokeRawFilter(rgba, { op: 'liquify_dab', width, height, cx, cy, dx, dy, radius, strength, mode }, mask),

        applyMeshWarp: (rgba, width, height, grid, mask = null) =>
            invokeRawFilter(rgba, { op: 'mesh_warp', width, height, grid }, mask),

        decodeGifFrames: async (filePath) => {
            const res = await invoke('gif_decode_frames', { filePath });
            if (res && res.success && Array.isArray(res.frames)) {
                for (const f of res.frames) {
                    if (typeof f.rgbaBase64 === 'string') {
                        f.rgba = base64ToUint8(f.rgbaBase64);
                    }
                }
            }
            return res;
        },

        exportGif: (options) => {
            const frames = (options.frames || []).map(f => ({
                delayMs: f.delayMs || 100,
                rgbaBase64: uint8ToBase64(toUint8(f.rgba))
            }));
            return invoke('gif_export_frames', {
                options: {
                    width: options.width,
                    height: options.height,
                    loopCount: options.loopCount || 0,
                    frames,
                    defaultPath: options.defaultPath || null
                }
            });
        },

        probeMovie: (filePath) => invoke('movie_probe', { filePath }),

        extractMovieFrame: async (filePath, timeSec = 0, targetWidth = null, targetHeight = null) => {
            const res = await invoke('movie_extract_frame', { filePath, timeSec, targetWidth, targetHeight });
            if (res && res.success && typeof res.rgbaBase64 === 'string') {
                res.rgba = base64ToUint8(res.rgbaBase64);
            }
            return res;
        },

        exportMovie: (options) => invoke('movie_export_processed', { options }),

        applyColorOverlay: async (rgba, effect) => {
            const buf = await invoke('rust_apply_color_overlay', { rgbaBase64: uint8ToBase64(rgba), effect });
            return new Uint8ClampedArray(buf);
        },

        applyOuterGlow: async (rgba, width, height, effect) => {
            const buf = await invoke('rust_apply_outer_glow', { rgbaBase64: uint8ToBase64(rgba), width, height, effect });
            return new Uint8ClampedArray(buf);
        },

        applyInnerGlow: async (rgba, width, height, effect) => {
            const buf = await invoke('rust_apply_inner_glow', { rgbaBase64: uint8ToBase64(rgba), width, height, effect });
            return new Uint8ClampedArray(buf);
        },

        applyStroke: async (rgba, width, height, effect) => {
            const buf = await invoke('rust_apply_stroke', { rgbaBase64: uint8ToBase64(rgba), width, height, effect });
            return new Uint8ClampedArray(buf);
        },

        applyDropShadow: async (rgba, width, height, effect) => {
            const buf = await invoke('rust_apply_drop_shadow', { rgbaBase64: uint8ToBase64(rgba), width, height, effect });
            return new Uint8ClampedArray(buf);
        },

        applyInnerShadow: async (rgba, width, height, effect) => {
            const buf = await invoke('rust_apply_inner_shadow', { rgbaBase64: uint8ToBase64(rgba), width, height, effect });
            return new Uint8ClampedArray(buf);
        },

        magicWand: async (rgba, width, height, startX, startY, tolerance = 32, contiguous = true) => {
            const buf = await invoke('rust_magic_wand', {
                rgbaBase64: uint8ToBase64(rgba), width, height, startX, startY, tolerance, contiguous
            });
            return new Uint8Array(buf);
        },

        applyBlurBrush: async (rgba, width, height, cx, cy, radius = 20, strength = 0.8) => {
            const buf = await invoke('rust_apply_blur_brush', {
                rgbaBase64: uint8ToBase64(rgba), width, height, cx, cy, radius, strength
            });
            return new Uint8ClampedArray(buf);
        },

        applySpotHealing: async (rgba, width, height, cx, cy, radius = 12) => {
            const buf = await invoke('rust_apply_spot_healing', {
                rgbaBase64: uint8ToBase64(rgba), width, height, cx, cy, radius
            });
            return new Uint8ClampedArray(buf);
        },

        applyContentAwareFill: async (rgba, mask, width, height, iterations = 24) => {
            const buf = await invoke('rust_apply_content_aware_fill', {
                rgbaBase64: uint8ToBase64(rgba),
                maskBase64: uint8ToBase64(mask),
                width,
                height,
                iterations
            });
            return new Uint8ClampedArray(buf);
        },

        calculateTrimRect: (rgba, width, height, tolerance = 0) =>
            invoke('rust_calculate_trim_rect', { rgbaBase64: uint8ToBase64(rgba), width, height, tolerance }),

        resizeBilinear: async (rgba, srcW, srcH, dstW, dstH) => {
            const buf = await invoke('rust_resize_bilinear', {
                rgbaBase64: uint8ToBase64(rgba), srcW, srcH, dstW, dstH
            });
            return new Uint8ClampedArray(buf);
        },

        selectSubject: async (rgba, width, height, settings = null) => {
            const buf = await invoke('rust_subject_raw', toUint8(rgba), {
                headers: { 'x-compositor-op': JSON.stringify({ width, height, settings }) }
            });
            const bytes = new Uint8Array(buf);
            const providers = ['CPU saliency', 'ONNX', 'DirectML session', 'CPU saliency (neural fallback)'];
            if (bytes.length !== width * height + 1 || !providers[bytes[0]]) {
                throw new Error('Invalid native subject response');
            }
            const mask = bytes.subarray(1);
            mask.provider = providers[bytes[0]];
            return mask;
        },

        removeBackground: async (rgba, width, height, settings = null) => {
            const buf = await invoke('rust_remove_background', {
                rgbaBase64: uint8ToBase64(rgba), width, height, settings
            });
            return new Uint8ClampedArray(buf);
        },

        listVisionModels: () => invoke('vision_list_models'),
        downloadVisionModel: (modelId) => invoke('vision_download_model', { modelId }),
        deleteVisionModel: (modelId) => invoke('vision_delete_model', { modelId }),
        setActiveVisionModel: (modelId) => invoke('vision_set_active_model', { modelId: modelId || null }),

        warpPerspective: async (rgba, srcWidth, srcHeight, corners, outWidth, outHeight) => {
            const buf = await invoke('rust_warp_perspective', {
                rgbaBase64: uint8ToBase64(rgba), srcWidth, srcHeight, corners, outWidth, outHeight
            });
            return new Uint8ClampedArray(buf);
        },

        blendPixels: async (dest, src, opacity, mode = 'Normal') => {
            const buf = await invoke('rust_blend_pixels', {
                destBase64: uint8ToBase64(dest), srcBase64: uint8ToBase64(src), opacity, mode
            });
            return new Uint8ClampedArray(buf);
        }
    };
})(typeof window !== 'undefined' ? window : null);
