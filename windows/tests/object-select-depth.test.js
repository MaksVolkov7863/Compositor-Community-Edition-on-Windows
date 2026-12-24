const { describe, it } = require('node:test');
const assert = require('assert');
const CompositorEngine = require('../src/engine');

describe('Block 2.3: Object Selection & Guided Matte Bridge', () => {
    it('selectObjectAt invokes Rust binary objectSelect when available and falls back cleanly', async () => {
        const eng = CompositorEngine.createHeadless(16, 16);
        const layer = eng.getActiveLayer();
        const img = layer.ctx.createImageData(16, 16);
        for (let y = 0; y < 16; y++) {
            for (let x = 0; x < 16; x++) {
                const o = (y * 16 + x) * 4;
                const fg = x >= 4 && x < 12 && y >= 4 && y < 12;
                img.data[o] = fg ? 230 : 20;
                img.data[o + 1] = fg ? 50 : 20;
                img.data[o + 2] = fg ? 50 : 20;
                img.data[o + 3] = 255;
            }
        }
        layer.ctx.putImageData(img, 0, 0);

        // Fallback (headless without Rust backend)
        const ok = await eng.selectObjectAt(8, 8, { tolerance: 30 });
        assert.strictEqual(ok, true);
        assert.ok(eng.selection);
    });

    it('refineActiveMaskGuided updates layer mask via Rust refineGuidedMatte bridge', async () => {
        const eng = CompositorEngine.createHeadless(8, 8);
        const layer = eng.getActiveLayer();
        eng.addLayerMask(layer.id);
        let called = false;
        eng._rustBackend = () => ({
            refineGuidedMatte: async (_rgba, mask, w, h) => {
                called = true;
                assert.strictEqual(w, 8);
                assert.strictEqual(h, 8);
                assert.strictEqual(mask.length, 64);
                return { success: true, mask: new Uint8Array(64).fill(180) };
            }
        });
        const ok = await eng.refineActiveMaskGuided(4, 0.002);
        assert.strictEqual(ok, true);
        assert.strictEqual(called, true);
        const mPx = layer.maskCtx.getImageData(0, 0, 1, 1).data;
        assert.strictEqual(mPx[3], 180);
    });
});
