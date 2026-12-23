/**
 * Tauri v2 Compatibility Bridge
 *
 * When running inside Tauri v2 (`window.__TAURI__`), exposes the exact same
 * `window.electronAPI` contract expected by `index.html`, plus `window.compositorRust`
 * for invoking Rayon-accelerated native Rust filters, Camera Raw, curves, warp,
 * layer effects, and blending directly with binary IPC responses.
 *
 * No-op when running under Electron (where preload.js already sets `window.electronAPI`)
 * or inside headless Node.js unit tests.
 */
(function (root) {
    if (!root || root.electronAPI || !root.__TAURI__) return;

    const invoke = root.__TAURI__.core.invoke;
    const listen = root.__TAURI__.event.listen;

    function uint8ToBase64(bytes) {
        const view = bytes instanceof Uint8Array
            ? bytes
            : new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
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

    root.electronAPI = {
        minimizeWindow: () => invoke('window_minimize'),
        maximizeWindow: () => invoke('window_maximize'),
        closeWindow: () => invoke('window_close'),

        openFileDialog: (options) => invoke('dialog_open_file', { options: options || null }),
        saveFileDialog: (options) => invoke('dialog_save_file', { options: options || null }),

        readFile: (filePath) => invoke('fs_read_file', { filePath }),
        writeFile: (filePath, data) => invoke('fs_write_file', { filePath, data }),

        decodeImage: async (filePath) => {
            const res = await invoke('image_decode', { filePath });
            if (res && res.success && typeof res.data === 'string') {
                res.data = base64ToUint8(res.data);
            }
            return res;
        },

        exportTIFF: (options) => {
            const bytes = options.rgba instanceof Uint8Array
                ? options.rgba
                : new Uint8Array(options.rgba);
            return invoke('image_export_tiff', {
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

    // Direct access to native Rust engine commands (binary ArrayBuffer responses)
    root.compositorRust = {
        inspectComp: (filePath) => invoke('comp_inspect', { filePath }),
        loadComp: (filePath) => invoke('comp_load', { filePath }),
        saveComp: (filePath, manifest, assets) => invoke('comp_save', { filePath, manifest, assets }),

        applyGaussianBlur: async (rgba, width, height, radius, preserveTransparency = true) => {
            const buf = await invoke('rust_apply_gaussian_blur', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                radius,
                preserveTransparency
            });
            return new Uint8ClampedArray(buf);
        },

        applyCurves: async (rgba, settings) => {
            const buf = await invoke('rust_apply_curves', {
                rgbaBase64: uint8ToBase64(rgba),
                settings: { channels: settings.channels }
            });
            return new Uint8ClampedArray(buf);
        },

        applyLevels: async (rgba, blackPoint, gamma, whitePoint, outBlack, outWhite) => {
            const buf = await invoke('rust_apply_levels', {
                rgbaBase64: uint8ToBase64(rgba),
                blackPoint,
                gamma,
                whitePoint,
                outBlack,
                outWhite
            });
            return new Uint8ClampedArray(buf);
        },

        applyHueSaturation: async (rgba, hueShift, satShift, lightShift) => {
            const buf = await invoke('rust_apply_hue_saturation', {
                rgbaBase64: uint8ToBase64(rgba),
                hueShift,
                satShift,
                lightShift
            });
            return new Uint8ClampedArray(buf);
        },

        applyInvert: async (rgba) => {
            const buf = await invoke('rust_apply_invert', {
                rgbaBase64: uint8ToBase64(rgba)
            });
            return new Uint8ClampedArray(buf);
        },

        applyCameraRaw: async (rgba, settings) => {
            const buf = await invoke('rust_apply_camera_raw', {
                rgbaBase64: uint8ToBase64(rgba),
                settings: settings || {}
            });
            return new Uint8ClampedArray(buf);
        },

        applyMotionBlur: async (rgba, width, height, angle, distance) => {
            const buf = await invoke('rust_apply_motion_blur', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                angle,
                distance
            });
            return new Uint8ClampedArray(buf);
        },

        applyAddNoise: async (rgba, amount, seed = null) => {
            const buf = await invoke('rust_apply_add_noise', {
                rgbaBase64: uint8ToBase64(rgba),
                amount,
                seed
            });
            return new Uint8ClampedArray(buf);
        },

        applyFilmGrain: async (rgba, width, height, amount, size, roughness) => {
            const buf = await invoke('rust_apply_film_grain', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                amount,
                size,
                roughness
            });
            return new Uint8ClampedArray(buf);
        },

        applyExposure: async (rgba, exposure, offset, gamma) => {
            const buf = await invoke('rust_apply_exposure', {
                rgbaBase64: uint8ToBase64(rgba),
                exposure,
                offset,
                gamma
            });
            return new Uint8ClampedArray(buf);
        },

        applyGradientMap: async (rgba, gradientTable) => {
            const gradientLut = gradientTable.map(c => [c.r | 0, c.g | 0, c.b | 0]);
            const buf = await invoke('rust_apply_gradient_map', {
                rgbaBase64: uint8ToBase64(rgba),
                gradientLut
            });
            return new Uint8ClampedArray(buf);
        },

        applyDither: async (rgba, width, height, method = 'bayer4', palette = 'mono', spread = 64, chunky = 1) => {
            const buf = await invoke('rust_apply_dither', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                method,
                palette,
                spread,
                chunky
            });
            return new Uint8ClampedArray(buf);
        },

        applySharpen: async (rgba, width, height, amount) => {
            const buf = await invoke('rust_apply_sharpen', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                amount
            });
            return new Uint8ClampedArray(buf);
        },

        applyVignette: async (rgba, width, height, amount, radius, roundness) => {
            const buf = await invoke('rust_apply_vignette', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                amount,
                radius,
                roundness
            });
            return new Uint8ClampedArray(buf);
        },

        applyBloomGlow: async (rgba, threshold, intensity) => {
            const buf = await invoke('rust_apply_bloom_glow', {
                rgbaBase64: uint8ToBase64(rgba),
                threshold,
                intensity
            });
            return new Uint8ClampedArray(buf);
        },

        applyScanlines: async (rgba, width, height, spacing, lineWidth, intensity, horizontal, glow, blackLevel) => {
            const buf = await invoke('rust_apply_scanlines', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                spacing,
                lineWidth,
                intensity,
                horizontal,
                glow,
                blackLevel
            });
            return new Uint8ClampedArray(buf);
        },

        applyColorOverlay: async (rgba, effect) => {
            const buf = await invoke('rust_apply_color_overlay', {
                rgbaBase64: uint8ToBase64(rgba),
                effect
            });
            return new Uint8ClampedArray(buf);
        },

        applyOuterGlow: async (rgba, width, height, effect) => {
            const buf = await invoke('rust_apply_outer_glow', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                effect
            });
            return new Uint8ClampedArray(buf);
        },

        applyInnerGlow: async (rgba, width, height, effect) => {
            const buf = await invoke('rust_apply_inner_glow', {
                rgbaBase64: uint8ToBase64(rgba),
                width,
                height,
                effect
            });
            return new Uint8ClampedArray(buf);
        },

        warpPerspective: async (rgba, srcWidth, srcHeight, corners, outWidth, outHeight) => {
            const buf = await invoke('rust_warp_perspective', {
                rgbaBase64: uint8ToBase64(rgba),
                srcWidth,
                srcHeight,
                corners,
                outWidth,
                outHeight
            });
            return new Uint8ClampedArray(buf);
        },

        blendPixels: async (dest, src, opacity, mode = 'Normal') => {
            const buf = await invoke('rust_blend_pixels', {
                destBase64: uint8ToBase64(dest),
                srcBase64: uint8ToBase64(src),
                opacity,
                mode
            });
            return new Uint8ClampedArray(buf);
        }
    };
})(typeof window !== 'undefined' ? window : null);
