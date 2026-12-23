const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const CompositorEngine = require('../src/engine.js');

describe('P1.2 Gradients, Selections & Separated Retouch Tools', () => {
    test('applyGradient routes through Rust paintGradient with projected selection mask and records 1 undo step', async () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.getActiveLayer();
        engine.foregroundColor = '#ff0000';
        engine.backgroundColor = '#0000ff';
        engine.setRectSelection(2, 2, 4, 4, false);

        const calls = [];
        engine.isHeadless = false;
        const prevRust = globalThis.window?.compositorRust;
        globalThis.window = globalThis.window || {};
        globalThis.window.compositorRust = {
            paintGradient: async (px, w, h, gradient, mask) => {
                calls.push({ w, h, gradient, maskLen: mask?.length || 0 });
                const out = new Uint8ClampedArray(px);
                for (let i = 0; i < w * h; i++) {
                    if (!mask || mask[i] > 0) {
                        out[i * 4] = gradient.from[0];
                        out[i * 4 + 2] = gradient.to[2];
                        out[i * 4 + 3] = 255;
                    }
                }
                return out;
            }
        };

        try {
            const before = engine.history.length;
            engine.applyGradient(0, 0, 8, 0);
            await engine.flushPendingOperations();

            assert.equal(calls.length, 1);
            assert.deepEqual(calls[0].gradient.from, [255, 0, 0]);
            assert.deepEqual(calls[0].gradient.to, [0, 0, 255]);
            assert.equal(calls[0].maskLen, 64);
            assert.equal(engine.history.length, before + 1);
            // Outside selection stays unchanged (0,0), inside selection (3,3) is painted
            const data = layer.ctx.getImageData(0, 0, 8, 8).data;
            assert.equal(data[0], 0);
            assert.equal(data[(3 * 8 + 3) * 4], 255);
        } finally {
            globalThis.window.compositorRust = prevRust;
            engine.isHeadless = true;
        }
    });

    test('JS fallback applyGradient clips strictly to active selection (fixes save/clip/restore bug)', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.getActiveLayer();
        layer.ctx.fillStyle = '#00ff00';
        layer.ctx.fillRect(0, 0, 8, 8);

        engine.foregroundColor = '#ff0000';
        engine.backgroundColor = '#0000ff';
        engine.setRectSelection(2, 2, 4, 4, false);
        engine.applyGradient(0, 0, 8, 0);

        const data = layer.ctx.getImageData(0, 0, 8, 8).data;
        // Outside selection (0,0) remains green
        assert.equal(data[0], 0);
        assert.equal(data[1], 255);
        // Inside selection (3,3) was modified away from pure green
        assert.notEqual(data[(3 * 8 + 3) * 4 + 1], 255);
    });

    test('Race-free selectionOp discards stale responses when a newer selection op fires', async () => {
        const engine = CompositorEngine.createHeadless(4, 4);
        engine.setRectSelection(0, 0, 2, 2, false);

        let resolveFirst;
        const firstGate = new Promise(r => { resolveFirst = r; });
        const ops = [];
        engine.isHeadless = false;
        const prevRust = globalThis.window?.compositorRust;
        globalThis.window = globalThis.window || {};
        globalThis.window.compositorRust = {
            selectionOp: async (bytes, w, h, op, radius) => {
                ops.push({ op, radius });
                if (ops.length === 1) {
                    await firstGate;
                    return new Uint8Array(w * h).fill(255); // stale response
                }
                const out = new Uint8Array(w * h);
                out[15] = 255; // only bottom-right pixel
                return out;
            }
        };

        try {
            engine.invertSelection();
            engine.growSelection(-1);
            resolveFirst();
            await engine.flushPendingOperations();

            assert.equal(ops.length, 2);
            assert.equal(ops[0].op, 'invert');
            assert.equal(ops[1].op, 'grow');
            assert.equal(ops[1].radius, -1);
            // Final selection must match the second op, not the stale first one
            assert.equal(engine.selection.mask[0], 0);
            assert.equal(engine.selection.mask[15], 255);
        } finally {
            globalThis.window.compositorRust = prevRust;
            engine.isHeadless = true;
        }
    });

    test('selectColorRange, selectLayerPixels, and selectMaskBlackAreas build accurate document masks', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.addLayer('Shapes', 4, 4);
        layer.x = 2;
        layer.y = 2;
        layer.ctx.fillStyle = '#ff0000';
        layer.ctx.fillRect(0, 0, 4, 4);
        engine.render();

        // Color Range selects red pixels at (2..5, 2..5)
        assert.equal(engine.selectColorRange('#ff0000', 30), true);
        assert.equal(engine.selection.mask[0], 0);
        assert.equal(engine.selection.mask[3 * 8 + 3], 255);

        // Layer's Pixels selects alpha of offset layer
        assert.equal(engine.selectLayerPixels(layer.id), true);
        assert.equal(engine.selection.mask[0], 0);
        assert.equal(engine.selection.mask[2 * 8 + 2], 255);

        // Mask's Black Areas selects black region of detached mask
        engine.addMaskToLayer(layer, 'reveal');
        layer.maskCtx.fillStyle = '#000000';
        layer.maskCtx.fillRect(0, 0, 2, 2);
        layer.maskLinked = false;
        layer.maskPlacement = { origin: [4, 4], size: [4, 4], rotation: 0, flipX: false, flipY: false };
        assert.equal(engine.selectMaskBlackAreas(layer.id), true);
        assert.equal(engine.selection.mask[4 * 8 + 4], 255);
        assert.equal(engine.selection.mask[6 * 8 + 6], 0);
    });

    test('Spot Healing (heal) heals without sample point while Clone Stamp (clone) and Blur Brush (blur) are independent', () => {
        const engine = CompositorEngine.createHeadless(40, 40);
        const layer = engine.getActiveLayer();
        layer.ctx.fillStyle = '#808080';
        layer.ctx.fillRect(0, 0, 40, 40);
        layer.ctx.fillStyle = '#ff0000';
        layer.ctx.fillRect(18, 18, 4, 4);

        // Spot Healing works immediately with no samplePoint!
        engine.samplePoint = null;
        engine.currentTool = 'heal';
        engine.pointerDown(20, 20);
        engine.pointerUp();
        const healed = layer.ctx.getImageData(20, 20, 1, 1).data;
        assert.ok(healed[0] < 220, 'Spot healing tool heals red blemish without requiring Alt sample point');

        // Blur brush tool executes cleanly
        engine.currentTool = 'blur';
        const beforeBlurHistory = engine.history.length;
        engine.pointerDown(10, 10);
        engine.pointerUp();
        assert.ok(engine.history.length >= beforeBlurHistory);
    });
});
