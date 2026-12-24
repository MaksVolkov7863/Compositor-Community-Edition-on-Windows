const { describe, it } = require('node:test');
const assert = require('assert');
const PerspectiveCropTool = require('../src/ui/perspective-crop-tool');
const CompositorEngine = require('../src/engine');

describe('Block 2.2: PerspectiveCropTool', () => {
    it('validates convex quads, detects concave/twisted quads, and computes output size', () => {
        const quad = PerspectiveCropTool.createQuad(400, 200, 0.1);
        assert.strictEqual(PerspectiveCropTool.isConvex(quad), true);
        const size = PerspectiveCropTool.estimateOutputSize(quad);
        assert.strictEqual(size.width, 320);
        assert.strictEqual(size.height, 160);

        // Twisted bowtie quad is non-convex
        const bowtie = [quad[0], quad[2], quad[1], quad[3]];
        assert.strictEqual(PerspectiveCropTool.isConvex(bowtie), false);

        assert.strictEqual(PerspectiveCropTool.hitTestCorner(quad, quad[1].x + 2, quad[1].y - 3, 12), 1);
        assert.strictEqual(PerspectiveCropTool.hitTestCorner(quad, 0, 0, 10), -1);
    });

    it('commitPerspectiveCrop rectifies a document quad and records history', async () => {
        const eng = CompositorEngine.createHeadless(32, 32);
        const layer = eng.getActiveLayer();
        const img = layer.ctx.createImageData(32, 32);
        for (let y = 0; y < 32; y++) {
            for (let x = 0; x < 32; x++) {
                const o = (y * 32 + x) * 4;
                const inside = x >= 8 && x < 24 && y >= 8 && y < 24;
                img.data[o] = inside ? 240 : 10;
                img.data[o + 1] = inside ? 90 : 10;
                img.data[o + 2] = inside ? 40 : 10;
                img.data[o + 3] = 255;
            }
        }
        layer.ctx.putImageData(img, 0, 0);

        globalThis.PerspectiveCropTool = PerspectiveCropTool;
        eng.perspectiveCropQuad = [
            { x: 8, y: 8 },
            { x: 24, y: 8 },
            { x: 24, y: 24 },
            { x: 8, y: 24 }
        ];
        const ok = await eng.commitPerspectiveCrop();
        assert.strictEqual(ok, true);
        assert.strictEqual(eng.width, 16);
        assert.strictEqual(eng.height, 16);
        const mid = eng.getActiveLayer().ctx.getImageData(8, 8, 1, 1).data;
        assert.strictEqual(mid[0], 240);
        assert.strictEqual(mid[1], 90);
    });
});
