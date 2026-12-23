/**
 * RawImporter — Camera RAW extensions, memory preparation guard, develop settings,
 * and 16-bit deep layer creation (matching upstream `RawImportTests.swift`).
 */
(function (root) {
    const RAW_EXTENSIONS = ['dng', 'cr2', 'cr3', 'nef', 'arw', 'raf', 'orf', 'rw2'];

    function isRawPath(filePath) {
        if (!filePath || typeof filePath !== 'string') return false;
        const dot = filePath.lastIndexOf('.');
        if (dot === -1) return false;
        return RAW_EXTENSIONS.includes(filePath.slice(dot + 1).toLowerCase());
    }

    /**
     * Matches upstream `RawImporter.canPrepare(pixels:memory:)`:
     * allows pre-preparation when `pixels <= (memory / 16) / 12`.
     */
    function canPrepare(pixels, memoryBytes) {
        if (!Number.isFinite(pixels) || pixels < 0 || !Number.isFinite(memoryBytes) || memoryBytes <= 0) {
            return false;
        }
        return pixels <= Math.floor(Math.floor(memoryBytes / 16) / 12);
    }

    function defaultSettings() {
        return {
            exposure: 0,
            temperature: 5000,
            tint: 0,
            highlights: 0,
            shadows: 0,
            boost: 1,
            asShotTemperature: 5000,
            asShotTint: 0
        };
    }

    /**
     * Applies a developed RAW image (8-bit dithered preview + optional 16-bit `rgba16`)
     * to `engine` as a 16-bit deep layer (or rejects cleanly on failure without mutating layers).
     */
    function applyDevelopedRawToEngine(engine, decoded, { name = 'RAW Image', intoExistingCanvas = false } = {}) {
        if (!decoded || !decoded.success || !decoded.rgba8 || !decoded.width || !decoded.height) {
            throw new Error(decoded?.error || 'Failed to decode Camera RAW image');
        }
        const w = Math.max(1, decoded.width);
        const h = Math.max(1, decoded.height);
        if (decoded.rgba8.length !== w * h * 4) {
            throw new Error('Developed RAW buffer size mismatch');
        }

        const layerName = String(name || 'RAW Image').replace(/\.[^.]+$/, '');
        if (!intoExistingCanvas) {
            engine.newCanvas(w, h, 'transparent');
            engine.layers = [];
        }

        const layer = typeof engine.createLayer === 'function'
            ? engine.createLayer(layerName, w, h)
            : engine.addLayer(layerName, w, h);

        if (layer.ctx) {
            const imgData = layer.ctx.createImageData(w, h);
            imgData.data.set(decoded.rgba8);
            layer.ctx.putImageData(imgData, 0, 0);
        }

        if (decoded.rgba16 && decoded.rgba16.length === w * h * 4) {
            layer.bitDepth = 16;
            layer.rgba16 = decoded.rgba16 instanceof Uint16Array
                ? new Uint16Array(decoded.rgba16)
                : new Uint16Array(decoded.rgba16.buffer, decoded.rgba16.byteOffset, decoded.rgba16.byteLength / 2);
        }

        if (typeof engine.createLayer === 'function') {
            engine.layers.push(layer);
        }
        engine.activeLayerId = layer.id;
        if (!intoExistingCanvas) {
            engine.history = [];
            engine.historyIndex = -1;
        }
        engine.recordHistory(intoExistingCanvas ? 'Import Camera RAW' : 'Open Camera RAW');
        if (!intoExistingCanvas && typeof engine.fitToScreen === 'function') engine.fitToScreen();
        if (typeof engine.render === 'function') engine.render();
        if (typeof engine.notifyUI === 'function') engine.notifyUI();
        return layer;
    }

    const RawImporter = {
        RAW_EXTENSIONS,
        isRawPath,
        canPrepare,
        defaultSettings,
        applyDevelopedRawToEngine
    };
    root.RawImporter = RawImporter;
    if (typeof module !== 'undefined') module.exports = RawImporter;
})(globalThis);
