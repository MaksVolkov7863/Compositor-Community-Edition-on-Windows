const { describe, it } = require('node:test');
const assert = require('assert');
const CompositorEngine = require('../src/engine');

describe('Block 2.1: Split Channels & Auto Levels / Auto Contrast', () => {
    it('splitChannels creates 4 grayscale layers (Red, Green, Blue, Alpha) in one undo step', () => {
        const eng = CompositorEngine.createHeadless(8, 8);
        const layer = eng.getActiveLayer();
        const img = layer.ctx.createImageData(8, 8);
        for (let i = 0; i < img.data.length; i += 4) {
            img.data[i] = 200;
            img.data[i + 1] = 120;
            img.data[i + 2] = 40;
            img.data[i + 3] = 180;
        }
        layer.ctx.putImageData(img, 0, 0);
        const beforeCount = eng.layers.length;
        const created = eng.splitChannels();
        assert.strictEqual(created.length, 4);
        assert.strictEqual(eng.layers.length, beforeCount + 4);
        assert.ok(created[0].name.includes('(Red)'));
        assert.ok(created[1].name.includes('(Green)'));
        assert.ok(created[2].name.includes('(Blue)'));
        assert.ok(created[3].name.includes('(Alpha)'));

        const rPx = created[0].ctx.getImageData(0, 0, 1, 1).data;
        const gPx = created[1].ctx.getImageData(0, 0, 1, 1).data;
        const bPx = created[2].ctx.getImageData(0, 0, 1, 1).data;
        const aPx = created[3].ctx.getImageData(0, 0, 1, 1).data;
        assert.deepStrictEqual([rPx[0], rPx[1], rPx[2], rPx[3]], [200, 200, 200, 255]);
        assert.deepStrictEqual([gPx[0], gPx[1], gPx[2], gPx[3]], [120, 120, 120, 255]);
        assert.deepStrictEqual([bPx[0], bPx[1], bPx[2], bPx[3]], [40, 40, 40, 255]);
        assert.deepStrictEqual([aPx[0], aPx[1], aPx[2], aPx[3]], [180, 180, 180, 255]);

        eng.undo();
        assert.strictEqual(eng.layers.length, beforeCount);
    });

    it('applyAutoLevels and applyAutoContrast stretch compressed tonal range cleanly', () => {
        const eng = CompositorEngine.createHeadless(4, 1);
        const layer = eng.getActiveLayer();
        const img = layer.ctx.createImageData(4, 1);
        img.data.set([
            60, 80, 100, 255,
            120, 140, 160, 255,
            180, 200, 220, 255,
            0, 0, 0, 0
        ]);
        layer.ctx.putImageData(img, 0, 0);

        const bounds = eng.applyAutoLevels(0);
        assert.strictEqual(bounds.rBlack, 60);
        assert.strictEqual(bounds.rWhite, 180);
        const after = layer.ctx.getImageData(0, 0, 4, 1).data;
        assert.strictEqual(after[0], 0);
        assert.strictEqual(after[8], 255);
        assert.strictEqual(after[15], 0);

        // Undo restores original pixels, then test Auto Contrast
        eng.undo();
        eng.applyAutoContrast(0);
        const afterC = layer.ctx.getImageData(0, 0, 4, 1).data;
        assert.ok(afterC[0] === 0 && afterC[1] < 20);
        assert.ok(afterC[8] > 215 && afterC[9] === 255);
    });
});
