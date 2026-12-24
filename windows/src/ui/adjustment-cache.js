/**
 * AdjustmentCache — Downscaled layer proxy cache with revision cancellation so rapid
 * slider drags in Camera Raw / Levels / Hue-Sat never queue stale preview renders
 * (matching upstream `AdjustmentCacheTests.swift`).
 */
(function (root) {
    function createCache({ maxDim = 960 } = {}) {
        let cachedKey = null;
        let cachedProxy = null;
        let revision = 0;

        function computeProxySize(width, height) {
            const w = Math.max(1, Math.round(width || 1));
            const h = Math.max(1, Math.round(height || 1));
            const longest = Math.max(w, h);
            if (longest <= maxDim) return { width: w, height: h, scale: 1 };
            const scale = maxDim / longest;
            return {
                width: Math.max(1, Math.round(w * scale)),
                height: Math.max(1, Math.round(h * scale)),
                scale
            };
        }

        function getOrBuildProxy(layer, layerRevision = 0) {
            if (!layer) return null;
            const w = layer.width || (layer.canvas ? layer.canvas.width : 0);
            const h = layer.height || (layer.canvas ? layer.canvas.height : 0);
            if (w <= 0 || h <= 0) return null;

            const key = `${layer.id || 'layer'}:${w}x${h}:${layerRevision}`;
            if (cachedKey === key && cachedProxy) {
                return { ...cachedProxy, hit: true };
            }

            const { width: pw, height: ph, scale } = computeProxySize(w, h);
            let rgba = null;
            if (layer.ctx && typeof layer.ctx.getImageData === 'function') {
                if (pw === w && ph === h) {
                    rgba = new Uint8ClampedArray(layer.ctx.getImageData(0, 0, w, h).data);
                } else if (typeof document !== 'undefined' && layer.canvas) {
                    const tmp = document.createElement('canvas');
                    tmp.width = pw;
                    tmp.height = ph;
                    const tctx = tmp.getContext('2d');
                    tctx.imageSmoothingEnabled = true;
                    tctx.drawImage(layer.canvas, 0, 0, pw, ph);
                    rgba = new Uint8ClampedArray(tctx.getImageData(0, 0, pw, ph).data);
                } else {
                    // Nearest-neighbor headless downscale fallback
                    const full = layer.ctx.getImageData(0, 0, w, h).data;
                    rgba = new Uint8ClampedArray(pw * ph * 4);
                    for (let y = 0; y < ph; y++) {
                        const sy = Math.min(h - 1, Math.floor((y + 0.5) * h / ph));
                        for (let x = 0; x < pw; x++) {
                            const sx = Math.min(w - 1, Math.floor((x + 0.5) * w / pw));
                            const sOff = (sy * w + sx) * 4;
                            const dOff = (y * pw + x) * 4;
                            rgba[dOff] = full[sOff];
                            rgba[dOff + 1] = full[sOff + 1];
                            rgba[dOff + 2] = full[sOff + 2];
                            rgba[dOff + 3] = full[sOff + 3];
                        }
                    }
                }
            }

            cachedKey = key;
            cachedProxy = { key, width: pw, height: ph, scale, rgba };
            return { ...cachedProxy, hit: false };
        }

        function beginRequest() {
            revision += 1;
            return revision;
        }

        function isCurrent(token) {
            return token === revision;
        }

        function invalidate() {
            cachedKey = null;
            cachedProxy = null;
            revision += 1;
        }

        return {
            computeProxySize,
            getOrBuildProxy,
            beginRequest,
            isCurrent,
            invalidate
        };
    }

    const AdjustmentCache = { createCache };
    root.AdjustmentCache = AdjustmentCache;
    if (typeof module !== 'undefined') module.exports = AdjustmentCache;
})(globalThis);
