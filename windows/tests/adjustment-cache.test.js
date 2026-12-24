const { describe, it } = require('node:test');
const assert = require('assert');
const AdjustmentCache = require('../src/ui/adjustment-cache');
const CameraRawScopes = require('../src/ui/camera-raw-scopes');
const CompositorEngine = require('../src/engine');

describe('Block 3: AdjustmentCache & CameraRawScopes Performance', () => {
    it('AdjustmentCache builds downscaled proxy once, serves cache hits, and cancels stale revisions', () => {
        const eng = CompositorEngine.createHeadless(1600, 800);
        const layer = eng.getActiveLayer();
        const cache = AdjustmentCache.createCache({ maxDim: 400 });

        const p1 = cache.getOrBuildProxy(layer, 1);
        assert.strictEqual(p1.hit, false);
        assert.strictEqual(p1.width, 400);
        assert.strictEqual(p1.height, 200);
        assert.strictEqual(p1.rgba.length, 400 * 200 * 4);

        const p2 = cache.getOrBuildProxy(layer, 1);
        assert.strictEqual(p2.hit, true);

        const p3 = cache.getOrBuildProxy(layer, 2);
        assert.strictEqual(p3.hit, false);

        const t1 = cache.beginRequest();
        const t2 = cache.beginRequest();
        assert.strictEqual(cache.isCurrent(t1), false);
        assert.strictEqual(cache.isCurrent(t2), true);

        cache.invalidate();
        assert.strictEqual(cache.isCurrent(t2), false);
    });

    it('CameraRawScopes computes RGB histogram and Luma waveform quickly within live interactive budget', () => {
        const w = 640, h = 360;
        const rgba = new Uint8ClampedArray(w * h * 4);
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const o = (y * w + x) * 4;
                rgba[o] = (x * 255 / w) | 0;
                rgba[o + 1] = (y * 255 / h) | 0;
                rgba[o + 2] = 128;
                rgba[o + 3] = 255;
            }
        }

        const t0 = performance.now();
        let hist = null;
        let wf = null;
        for (let i = 0; i < 20; i++) {
            hist = CameraRawScopes.computeHistogram(rgba);
            wf = CameraRawScopes.computeWaveform(rgba, w, h);
        }
        const avgMs = (performance.now() - t0) / 20;

        assert.ok(hist.total > 0);
        assert.ok(hist.peak > 0);
        assert.strictEqual(wf.cols, 64);
        assert.strictEqual(wf.rows, 32);
        assert.ok(wf.peak > 0);
        assert.ok(avgMs < 50, `Expected scope update < 50ms, got ${avgMs.toFixed(2)}ms`);
    });
});
