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

    function packBinaryPacket(headerObj, ...chunks) {
        const header = new TextEncoder().encode(JSON.stringify(headerObj));
        const bodyLen = chunks.reduce((sum, c) => sum + (c ? c.length : 0), 0);
        const packet = new Uint8Array(4 + header.length + bodyLen);
        new DataView(packet.buffer).setUint32(0, header.length, true);
        packet.set(header, 4);
        let offset = 4 + header.length;
        for (const chunk of chunks) {
            if (!chunk || !chunk.length) continue;
            packet.set(chunk, offset);
            offset += chunk.length;
        }
        return packet;
    }

    function unpackBinaryPacket(buffer) {
        const raw = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
        if (raw.length < 4) throw new Error('Truncated binary IPC response');
        const headerLen = new DataView(raw.buffer, raw.byteOffset, raw.byteLength).getUint32(0, true);
        if (headerLen > raw.length - 4) throw new Error('Invalid binary IPC header length');
        const meta = JSON.parse(new TextDecoder().decode(raw.subarray(4, 4 + headerLen)));
        return { meta, bytes: raw.subarray(4 + headerLen) };
    }

    // Zero-base64 binary IPC: sends raw RGBA8 (+ optional trailing selection mask)
    // and receives raw RGBA8 ArrayBuffer back from `rust_apply_filter_raw`.
    async function invokeRawFilter(rgba, spec, selectionMask = null) {
        const px = toUint8(rgba);
        const mask = selectionMask?.length ? toUint8(selectionMask) : null;
        const packet = packBinaryPacket({ ...spec, maskLen: mask?.length || 0 }, px, mask);
        return new Uint8ClampedArray(await invoke('rust_apply_filter_raw', packet));
    }

    root.electronAPI = {
        minimizeWindow: () => invoke('window_minimize'),
        maximizeWindow: () => invoke('window_maximize'),
        closeWindow: () => invoke('window_close'),
        // The window stays open until `mayClose` resolves true
        guardClose: async (mayClose) => {
            await listen('close-requested', async () => {
                invoke('window_close_seen');
                if (await mayClose()) await invoke('window_close_confirmed');
            });
            await invoke('window_guard_close');
        },

        openFileDialog: (options) => invoke('dialog_open_file', { options: options || null }),
        saveFileDialog: (options) => invoke('dialog_save_file', { options: options || null }),

        readFile: (filePath) => invoke('fs_read_file', { filePath }),

        decodeImage: async (filePath) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('image_decode_raw', { filePath }));
            if (meta && meta.success) {
                meta.data = bytes;
            }
            return meta;
        },

        exportTIFF: (options) => {
            const bytes = toUint8(options.rgba);
            return invoke('image_export_raw', packBinaryPacket({
                format: 'tiff',
                width: options.width,
                height: options.height,
                defaultPath: options.defaultPath || null
            }, bytes));
        },

        exportWebP: (options) => {
            const bytes = toUint8(options.rgba);
            return invoke('image_export_raw', packBinaryPacket({
                format: 'webp',
                width: options.width,
                height: options.height,
                defaultPath: options.defaultPath || null
            }, bytes));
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
        },
        onFileDrop: (callbacks = {}) => {
            const unlisteners = [];
            const bind = (evtName, fn) => {
                if (typeof fn !== 'function') return;
                try {
                    const p = listen(evtName, (event) => fn(event.payload || {}));
                    unlisteners.push(p);
                } catch (_) {}
            };
            bind('tauri://drag-enter', callbacks.onEnter);
            bind('tauri://drag-over', callbacks.onOver);
            bind('tauri://drag-leave', callbacks.onLeave);
            bind('tauri://drag-drop', callbacks.onDrop);
            return () => unlisteners.forEach(p => Promise.resolve(p).then(u => typeof u === 'function' && u()).catch(() => {}));
        }
    };

    // Direct access to native Rust engine commands (100% zero-base64 raw binary IPC)
    root.compositorRust = {
        checkForUpdates: () => invoke('check_for_updates'),
        checkPathsExist: (paths) => invoke('check_paths_exist', { paths: Array.isArray(paths) ? paths : [] }),
        exportImage: (options) => {
            const bytes = toUint8(options.rgba);
            return invoke('image_export_raw', packBinaryPacket({
                format: options.format || 'png',
                width: options.width,
                height: options.height,
                quality: options.quality !== undefined ? options.quality : 92,
                bitDepth: options.bitDepth || 8,
                defaultPath: options.defaultPath || null
            }, bytes));
        },
        inspectComp: (filePath) => invoke('comp_inspect', { filePath }),
        listSystemFonts: () => invoke('list_system_fonts'),
        listCmykProfiles: () => invoke('cmyk_list_profiles'),
        applyCmykSoftProof: async (rgba, width, height, options = {}) => {
            const buf = await invoke('cmyk_soft_proof_raw', packBinaryPacket({
                width,
                height,
                profileId: options.profileId || null,
                proofColors: options.proofColors !== false,
                gamutWarning: Boolean(options.gamutWarning)
            }, toUint8(rgba)));
            return new Uint8ClampedArray(buf);
        },
        exportCmyk: (options) => {
            const bytes = toUint8(options.rgba);
            return invoke('cmyk_export_raw', packBinaryPacket({
                format: options.format || 'tiff',
                width: options.width,
                height: options.height,
                dpi: options.dpi || 300,
                quality: options.quality || 92,
                profileId: options.profileId || null,
                defaultPath: options.defaultPath || null
            }, bytes));
        },
        loadComp: (filePath) => invoke('comp_load', { filePath }),
        saveComp: (filePath, manifest, assets) => invoke('comp_save', { filePath, manifest, assets }),
        exportMacProject: (filePath, name, manifest, assets) => invoke('export_mac_project', { filePath, name, manifest, assets }),
        recovery: {
            save: (id, title, manifest, assets, { filePath = null, writtenHere = false } = {}) =>
                invoke('recovery_save', { id, title, manifest, assets, filePath, writtenHere }),
            list: () => invoke('recovery_list'),
            load: (session, id) => invoke('recovery_load', { session, id }),
            discard: (session, id) => invoke('recovery_discard', { session, id })
        },
        inspectPsd: (filePath) => invoke('psd_inspect', { filePath }),

        decodePsdLayers: async (filePath) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('psd_decode_layers_raw', { filePath }));
            if (meta && meta.success && Array.isArray(meta.layers)) {
                let offset = 0;
                for (const l of meta.layers) {
                    const len = l.byteLen || 0;
                    l.rgba = bytes.subarray(offset, offset + len);
                    offset += len;
                }
            }
            return meta;
        },

        decodePdfPages: async (filePath, options = {}) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('pdf_decode_pages_raw', {
                filePath,
                dpi: options.dpi || 300,
                fitWidth: options.fitWidth || null,
                fitHeight: options.fitHeight || null
            }));
            if (meta && meta.success && Array.isArray(meta.pages)) {
                let offset = 0;
                for (const p of meta.pages) {
                    const len = p.byteLen || 0;
                    p.rgba = bytes.subarray(offset, offset + len);
                    offset += len;
                }
            }
            return meta;
        },

        probeRaw: (filePath) => invoke('raw_probe', { filePath }),
        prepareRaw: (filePath, settings = null) => invoke('raw_prepare', { filePath, settings }),
        releaseRaw: (filePath) => invoke('raw_release', { filePath }),
        developRaw: async (filePath, settings = null, options = {}) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('raw_develop_raw', {
                filePath,
                settings: settings || null,
                previewLimit: options.previewLimit || null,
                includeDeep16: Boolean(options.includeDeep16)
            }));
            if (meta && meta.success) {
                const len8 = meta.rgba8Len || 0;
                meta.rgba8 = bytes.subarray(0, len8);
                if (meta.rgba16ByteLen > 0) {
                    const slice16 = bytes.slice(len8, len8 + meta.rgba16ByteLen);
                    meta.rgba16 = new Uint16Array(slice16.buffer, slice16.byteOffset, slice16.byteLength / 2);
                }
            }
            return meta;
        },

        exportPsd: (options) => {
            const comp = toUint8(options.compositeRgba);
            const chunks = [comp];
            const layers = (options.layers || []).map(l => {
                const rgba = toUint8(l.rgba);
                chunks.push(rgba);
                const mask = l.maskAlpha ? toUint8(l.maskAlpha) : null;
                if (mask && mask.length) chunks.push(mask);
                return {
                    name: l.name || 'Layer',
                    x: Math.round(l.x || 0),
                    y: Math.round(l.y || 0),
                    width: l.width,
                    height: l.height,
                    opacity: l.opacity !== undefined ? l.opacity : 1.0,
                    blendMode: l.blendMode || 'Normal',
                    visible: l.visible !== false,
                    clipping: Boolean(l.clipping),
                    byteLen: rgba.length,
                    maskByteLen: mask ? mask.length : 0
                };
            });
            return invoke('psd_export_raw', packBinaryPacket({
                width: options.width,
                height: options.height,
                resolution: options.resolution || 72,
                compositeByteLen: comp.length,
                layers,
                defaultPath: options.defaultPath || null
            }, ...chunks));
        },

        applyCloneStamp: (rgba, width, height, srcX, srcY, dstX, dstY, radius, hardness = 0.5, opacity = 1) =>
            invokeRawFilter(rgba, { op: 'clone_stamp', width, height, srcX, srcY, dstX, dstY, radius, hardness, opacity }),
        paintBrush: (rgba, width, height, brush, mask) =>
            invokeRawFilter(rgba, { op: 'brush', width, height, brush }, mask),
        paintGradient: (rgba, width, height, gradient, mask) =>
            invokeRawFilter(rgba, { op: 'gradient', width, height, gradient }, mask),
        selectionOp: async (bytes, width, height, op, radius) =>
            new Uint8Array((await invokeRawFilter(bytes, { op: 'selection_' + op, width, height, radius })).buffer),
        selectColorRange: async (rgba, width, height, target, fuzziness = 40) =>
            new Uint8Array((await invokeRawFilter(rgba, { op: 'color_range', width, height, target, fuzziness })).buffer),

        applyGaussianBlur: (rgba, width, height, radius, preserveTransparency = true, mask = null) =>
            invokeRawFilter(rgba, { op: 'gaussian_blur', width, height, radius, preserveTransparency }, mask),

        applyCurves: (rgba, settings, mask = null) =>
            invokeRawFilter(rgba, { op: 'curves', settings: { channels: settings.channels } }, mask),

        applyLevels: (rgba, blackPoint, gamma, whitePoint, outBlack, outWhite, mask = null) =>
            invokeRawFilter(rgba, { op: 'levels', blackPoint, gamma, whitePoint, outBlack, outWhite }, mask),

        applyAutoLevels: (rgba, clipPercent = 0.1, mask = null) =>
            invokeRawFilter(rgba, { op: 'auto_levels', clipPercent }, mask),

        applyAutoContrast: (rgba, clipPercent = 0.1, mask = null) =>
            invokeRawFilter(rgba, { op: 'auto_contrast', clipPercent }, mask),

        perspectiveCrop: async (rgba, width, height, corners, outWidth = null, outHeight = null) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('perspective_crop_raw', packBinaryPacket({
                width,
                height,
                corners,
                outWidth,
                outHeight
            }, toUint8(rgba))));
            if (meta && meta.success) meta.rgba = new Uint8ClampedArray(bytes);
            return meta;
        },

        objectSelect: async (rgba, width, height, seedX, seedY, options = {}) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('vision_object_select_raw', packBinaryPacket({
                width,
                height,
                seedX: Math.round(seedX),
                seedY: Math.round(seedY),
                options
            }, toUint8(rgba))));
            if (meta && meta.success) meta.mask = new Uint8Array(bytes);
            return meta;
        },

        refineGuidedMatte: async (rgba, mask, width, height, radius = 6, eps = 0.002) => {
            const m = toUint8(mask);
            const { meta, bytes } = unpackBinaryPacket(await invoke('vision_guided_matte_raw', packBinaryPacket({
                width,
                height,
                radius,
                eps,
                maskLen: m.length
            }, toUint8(rgba), m)));
            if (meta && meta.success) meta.mask = new Uint8Array(bytes);
            return meta;
        },

        estimateDepthMap: async (rgba, width, height) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('vision_estimate_depth_raw', packBinaryPacket({
                width,
                height
            }, toUint8(rgba))));
            if (meta && meta.success) meta.depth = new Uint8Array(bytes);
            return meta;
        },

        applyHueSaturation: (rgba, hueShift, satShift, lightShift, mask = null) =>
            invokeRawFilter(rgba, { op: 'hue_saturation', hueShift, satShift, lightShift }, mask),

        applyInvert: (rgba, mask = null) =>
            invokeRawFilter(rgba, { op: 'invert' }, mask),

        applyCameraRaw: (rgba, settings, mask = null, width = 0, height = 0) =>
            invokeRawFilter(rgba, { op: 'camera_raw', width, height, settings: settings || {} }, mask),

        applyMotionBlur: (rgba, width, height, angle, distance, mask = null) =>
            invokeRawFilter(rgba, { op: 'motion_blur', width, height, angle, distance }, mask),

        applyAddNoise: (rgba, amount, seed = null, mask = null) =>
            invokeRawFilter(rgba, { op: 'add_noise', amount, seed: seed || 0x12345678 }, mask),

        applyFilmGrain: (rgba, width, height, amount, size, roughness, mask = null) =>
            invokeRawFilter(rgba, { op: 'film_grain', width, height, amount, size, roughness }, mask),

        applyExposure: (rgba, exposure, offset, gamma, mask = null) =>
            invokeRawFilter(rgba, { op: 'exposure', exposure, offset, gamma }, mask),

        applyGradientMap: (rgba, gradientTable) =>
            invokeRawFilter(rgba, { op: 'gradient_map', lut: gradientTable.map(c => [c.r | 0, c.g | 0, c.b | 0]) }),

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

        applyRimLight: (rgba, width, height, angleDeg = 0, widthPx = 8, intensity = 65, color = [255, 240, 220], mask = null, scale = 1) =>
            invokeRawFilter(rgba, { op: 'rim_light', width, height, angleDeg, widthPx, intensity, color, scale }, mask),

        applyLensCorrection: (rgba, width, height, distortion = 0, chromatic = 0, vignette = 0, mask = null) =>
            invokeRawFilter(rgba, { op: 'lens_correction', width, height, distortion, chromatic, vignette }, mask),

        applyBlackAndWhite: (rgba, reds = 40, yellows = 60, greens = 40, cyans = 60, blues = 20, magentas = 80, mask = null) =>
            invokeRawFilter(rgba, { op: 'black_and_white', reds, yellows, greens, cyans, blues, magentas }, mask),

        applyColorBalance: (rgba, shadows = [0, 0, 0], midtones = [0, 0, 0], highlights = [0, 0, 0], preserveLuminosity = true, mask = null) =>
            invokeRawFilter(rgba, { op: 'color_balance', shadows, midtones, highlights, preserveLuminosity }, mask),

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
            const { meta, bytes } = unpackBinaryPacket(await invoke('gif_decode_frames_raw', { filePath }));
            if (meta && meta.success && Array.isArray(meta.frames)) {
                let offset = 0;
                for (const f of meta.frames) {
                    const len = f.byteLen || 0;
                    f.rgba = bytes.subarray(offset, offset + len);
                    offset += len;
                }
            }
            return meta;
        },

        exportGif: (options) => {
            const frames = options.frames || [];
            const delaysMs = frames.map(f => f.delayMs || 100);
            const chunks = frames.map(f => toUint8(f.rgba));
            return invoke('gif_export_raw', packBinaryPacket({
                width: options.width,
                height: options.height,
                loopCount: options.loopCount || 0,
                delaysMs,
                defaultPath: options.defaultPath || null
            }, ...chunks));
        },

        probeMovie: (filePath) => invoke('movie_probe', { filePath }),

        extractMovieFrame: async (filePath, timeSec = 0, targetWidth = null, targetHeight = null) => {
            const { meta, bytes } = unpackBinaryPacket(await invoke('movie_extract_frame_raw', {
                filePath, timeSec, targetWidth, targetHeight
            }));
            if (meta && meta.success) {
                meta.rgba = bytes;
            }
            return meta;
        },

        exportMovie: (options) => invoke('movie_export_processed', { options }),

        applyColorOverlay: (rgba, effect) =>
            invokeRawFilter(rgba, { op: 'color_overlay', effect }),
        applyOuterGlow: (rgba, width, height, effect) =>
            invokeRawFilter(rgba, { op: 'outer_glow', width, height, effect }),
        applyInnerGlow: (rgba, width, height, effect) =>
            invokeRawFilter(rgba, { op: 'inner_glow', width, height, effect }),
        applyStroke: (rgba, width, height, effect) =>
            invokeRawFilter(rgba, { op: 'stroke', width, height, effect }),
        applyDropShadow: (rgba, width, height, effect) =>
            invokeRawFilter(rgba, { op: 'drop_shadow', width, height, effect }),
        applyInnerShadow: (rgba, width, height, effect) =>
            invokeRawFilter(rgba, { op: 'inner_shadow', width, height, effect }),
        magicWand: async (rgba, width, height, startX, startY, tolerance = 32, contiguous = true) =>
            new Uint8Array((await invokeRawFilter(rgba, { op: 'wand', width, height, startX, startY, tolerance, contiguous })).buffer),
        applyBlurBrush: (rgba, width, height, cx, cy, radius = 20, strength = 0.8, reach = 1) =>
            invokeRawFilter(rgba, { op: 'blur_brush', width, height, cx, cy, radius, strength, reach }),
        applySpotHealing: (rgba, width, height, cx, cy, radius = 12) =>
            invokeRawFilter(rgba, { op: 'healing', width, height, cx, cy, radius }),
        applyContentAwareFill: (rgba, mask, width, height, iterations = 24) =>
            invokeRawFilter(rgba, { op: 'content_fill', width, height, iterations }, mask),

        calculateTrimRect: (rgba, width, height, tolerance = 0) =>
            invoke('rust_calculate_trim_rect_raw', packBinaryPacket({ width, height, tolerance }, toUint8(rgba))),

        resizeBilinear: (rgba, width, height, dstW, dstH) =>
            invokeRawFilter(rgba, { op: 'resize', width, height, dstW, dstH }),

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
            const buf = await invoke('rust_remove_background_raw', packBinaryPacket({
                width, height, settings
            }, toUint8(rgba)));
            return new Uint8ClampedArray(buf);
        },

        listVisionModels: () => invoke('vision_list_models'),
        downloadVisionModel: (modelId) => invoke('vision_download_model', { modelId }),
        deleteVisionModel: (modelId) => invoke('vision_delete_model', { modelId }),
        setActiveVisionModel: (modelId) => invoke('vision_set_active_model', { modelId: modelId || null }),

        warpPerspective: (rgba, width, height, corners, dstW, dstH) =>
            invokeRawFilter(rgba, { op: 'perspective', width, height, corners, dstW, dstH }),
        blendPixels: (dest, src, opacity, mode = 'Normal') => {
            if (dest.length !== src.length) throw new Error('Unequal blend inputs');
            return invokeRawFilter(dest, { op: 'blend', opacity, mode }, src);
        }
    };
})(typeof window !== 'undefined' ? window : null);
