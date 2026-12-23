/**
 * Tauri v2 Compatibility Bridge
 *
 * When running inside Tauri v2 (`window.__TAURI__`), exposes the exact same
 * `window.electronAPI` contract expected by `index.html`, plus `window.compositorRust`
 * for invoking Rayon-accelerated native Rust filters/curves/blending directly.
 *
 * No-op when running under Electron (where preload.js already sets `window.electronAPI`)
 * or inside headless Node.js unit tests.
 */
(function (root) {
    if (!root || root.electronAPI || !root.__TAURI__) return;

    const invoke = root.__TAURI__.core.invoke;
    const listen = root.__TAURI__.event.listen;

    function uint8ToBase64(bytes) {
        let binary = '';
        const chunk = 0x8000;
        for (let i = 0; i < bytes.length; i += chunk) {
            binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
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
                settings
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
