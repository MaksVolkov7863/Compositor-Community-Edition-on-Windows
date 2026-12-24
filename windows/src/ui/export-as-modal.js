/**
 * ExportAsModal — Unified Export As sheet (PNG, PNG 16-bit, JPEG, WebP, TIFF, TIFF 16-bit,
 * PDF, PSD) with RGB/CMYK color space switch, ICC profile picker, quality, scale & size estimate
 * (matching upstream `ExportAsSheet.swift`).
 */
(function (root) {
    const FORMATS = [
        { id: 'png', label: 'PNG (8-bit)', ext: 'png', supportsQuality: false, supportsCmyk: false, supportsScale: true, bitDepth: 8 },
        { id: 'png16', label: 'PNG (16-bit)', ext: 'png', supportsQuality: false, supportsCmyk: false, supportsScale: true, bitDepth: 16 },
        { id: 'jpeg', label: 'JPEG', ext: 'jpg', supportsQuality: true, supportsCmyk: true, supportsScale: true, bitDepth: 8 },
        { id: 'webp', label: 'WebP (Lossless)', ext: 'webp', supportsQuality: false, supportsCmyk: false, supportsScale: true, bitDepth: 8 },
        { id: 'tiff', label: 'TIFF (8-bit)', ext: 'tif', supportsQuality: false, supportsCmyk: true, supportsScale: true, bitDepth: 8 },
        { id: 'tiff16', label: 'TIFF (16-bit)', ext: 'tif', supportsQuality: false, supportsCmyk: false, supportsScale: true, bitDepth: 16 },
        { id: 'pdf', label: 'PDF (Print / CMYK)', ext: 'pdf', supportsQuality: false, supportsCmyk: true, requiresCmyk: true, supportsScale: true, bitDepth: 8 },
        { id: 'psd', label: 'PSD (Multi-Layer)', ext: 'psd', supportsQuality: false, supportsCmyk: false, supportsScale: false, bitDepth: 8 }
    ];

    function getFormatSpec(formatId) {
        return FORMATS.find(f => f.id === formatId) || FORMATS[0];
    }

    function createState({
        baseName = 'Compositor_Export',
        width = 800,
        height = 600,
        dpi = 72,
        format = 'png',
        colorSpace = 'rgb',
        profileId = 'builtin:generic-cmyk',
        profiles = null,
        quality = 92
    } = {}) {
        const spec = getFormatSpec(format);
        const effColorSpace = spec.requiresCmyk
            ? 'cmyk'
            : (spec.supportsCmyk && colorSpace === 'cmyk' ? 'cmyk' : 'rgb');
        const safeW = Math.max(1, Math.round(width || 800));
        const safeH = Math.max(1, Math.round(height || 600));
        return {
            baseName: String(baseName || 'Compositor_Export').replace(/\.[^.]+$/, ''),
            sourceWidth: safeW,
            sourceHeight: safeH,
            width: safeW,
            height: safeH,
            scale: 1,
            lockAspect: true,
            dpi: Math.max(1, Math.round(dpi || 72)),
            format: spec.id,
            colorSpace: effColorSpace,
            quality: Math.max(1, Math.min(100, Math.round(quality || 92))),
            profileId: profileId || 'builtin:generic-cmyk',
            profiles: Array.isArray(profiles) && profiles.length > 0
                ? profiles.slice()
                : [{ id: 'builtin:generic-cmyk', name: 'Generic CMYK Profile', builtin: true }]
        };
    }

    function setFormat(state, formatId) {
        const spec = getFormatSpec(formatId);
        state.format = spec.id;
        if (spec.requiresCmyk) {
            state.colorSpace = 'cmyk';
        } else if (!spec.supportsCmyk) {
            state.colorSpace = 'rgb';
        }
        if (!spec.supportsScale) {
            state.scale = 1;
            state.width = state.sourceWidth;
            state.height = state.sourceHeight;
        }
        return state;
    }

    function setColorSpace(state, colorSpace) {
        const spec = getFormatSpec(state.format);
        if (spec.requiresCmyk) {
            state.colorSpace = 'cmyk';
        } else if (spec.supportsCmyk && colorSpace === 'cmyk') {
            state.colorSpace = 'cmyk';
        } else {
            state.colorSpace = 'rgb';
        }
        return state;
    }

    function setScale(state, scale) {
        const spec = getFormatSpec(state.format);
        if (!spec.supportsScale) return state;
        const s = Math.max(0.05, Math.min(8, Number(scale) || 1));
        state.scale = s;
        state.width = Math.max(1, Math.round(state.sourceWidth * s));
        state.height = Math.max(1, Math.round(state.sourceHeight * s));
        return state;
    }

    function setDimensions(state, { width, height }) {
        const spec = getFormatSpec(state.format);
        if (!spec.supportsScale) return state;
        const aspect = state.sourceWidth / Math.max(1, state.sourceHeight);
        if (width !== undefined && width !== null) {
            const w = Math.max(1, Math.min(32768, Math.round(Number(width) || state.width)));
            state.width = w;
            if (state.lockAspect) {
                state.height = Math.max(1, Math.round(w / aspect));
            }
        } else if (height !== undefined && height !== null) {
            const h = Math.max(1, Math.min(32768, Math.round(Number(height) || state.height)));
            state.height = h;
            if (state.lockAspect) {
                state.width = Math.max(1, Math.round(h * aspect));
            }
        }
        state.scale = state.width / Math.max(1, state.sourceWidth);
        return state;
    }

    function defaultFileName(state) {
        const spec = getFormatSpec(state.format);
        const suffix = state.colorSpace === 'cmyk' ? '_CMYK' : (spec.bitDepth === 16 ? '_16bit' : '');
        return `${state.baseName}${suffix}.${spec.ext}`;
    }

    function estimateFileSizeBytes(state, layerCount = 1) {
        const px = Math.max(1, state.width * state.height);
        switch (state.format) {
            case 'jpeg': {
                const q = Math.max(1, Math.min(100, state.quality)) / 100;
                const bpp = (0.18 + 1.65 * q * q) * (state.colorSpace === 'cmyk' ? 1.25 : 1.0);
                return Math.round(px * bpp + (state.colorSpace === 'cmyk' ? 65536 : 4096));
            }
            case 'png':
                return Math.round(px * 1.45 + 2048);
            case 'png16':
                return Math.round(px * 3.8 + 4096);
            case 'webp':
                return Math.round(px * 1.05 + 1024);
            case 'tiff':
                return Math.round(px * 4 + (state.colorSpace === 'cmyk' ? 65536 : 8192));
            case 'tiff16':
                return Math.round(px * 8 + 8192);
            case 'pdf':
                return Math.round(px * 2.1 + 70000);
            case 'psd':
                return Math.round(px * 4 * (Math.max(1, layerCount) * 0.65 + 1) + 16384);
            default:
                return Math.round(px * 2);
        }
    }

    function formatBytes(bytes) {
        if (!Number.isFinite(bytes) || bytes < 1024) return `${Math.max(0, Math.round(bytes || 0))} B`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
        return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
    }

    function resampleCanvasRgba(sourceCanvas, targetW, targetH) {
        const w = Math.max(1, Math.round(targetW));
        const h = Math.max(1, Math.round(targetH));
        if (sourceCanvas.width === w && sourceCanvas.height === h) {
            const ctx = sourceCanvas.getContext('2d');
            return ctx.getImageData(0, 0, w, h).data;
        }
        const tmp = document.createElement('canvas');
        tmp.width = w;
        tmp.height = h;
        const ctx = tmp.getContext('2d');
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(sourceCanvas, 0, 0, w, h);
        return ctx.getImageData(0, 0, w, h).data;
    }

    const ExportAsModal = {
        FORMATS,
        getFormatSpec,
        createState,
        setFormat,
        setColorSpace,
        setScale,
        setDimensions,
        defaultFileName,
        estimateFileSizeBytes,
        formatBytes,
        resampleCanvasRgba
    };

    root.ExportAsModal = ExportAsModal;
    if (typeof module !== 'undefined') module.exports = ExportAsModal;
})(globalThis);
