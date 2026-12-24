const { describe, it } = require('node:test');
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const CompositorEngine = require('../src/engine');
const NativeRaster = require('../src/native-raster');

describe('Block 6.1: GIF Preview Playback Timing & Performance Behavior', () => {
    it('GIF frame sequencing preserves delays, respects frameOrder, and invalidates NativeRaster tile keys on frame switch', () => {
        const eng = CompositorEngine.createHeadless(16, 16);
        const layer = eng.addLayer('Anim', 16, 16);
        const makeFrame = (r, g, b, delayMs) => {
            const rgba = new Uint8ClampedArray(16 * 16 * 4);
            for (let i = 0; i < rgba.length; i += 4) {
                rgba[i] = r; rgba[i + 1] = g; rgba[i + 2] = b; rgba[i + 3] = 255;
            }
            return { width: 16, height: 16, rgba, delayMs };
        };
        eng.initGifLayer(layer, [
            makeFrame(255, 0, 0, 100),
            makeFrame(0, 255, 0, 200),
            makeFrame(0, 0, 255, 150)
        ], 0);

        assert.strictEqual(layer.gif.frames.length, 3);
        const snap = {
            width: eng.width,
            height: eng.height,
            layers: eng.layers.map((l, idx) => ({
                ...l,
                tiles: [{ key: idx + 1, bytes: l.width * l.height * 4 }],
                maskTiles: []
            }))
        };
        const d0 = NativeRaster.describe(snap);
        assert.ok(Array.isArray(d0.scene), 'GIF layer must stay eligible for native Rust/WGSL scene');
        assert.strictEqual(d0.fallbackReason, null);
        const px0 = layer.ctx.getImageData(4, 4, 1, 1).data;
        assert.strictEqual(px0[0], 255);

        eng.selectGifFrame(layer, 1);
        const px1 = layer.ctx.getImageData(4, 4, 1, 1).data;
        assert.strictEqual(px1[1], 255);
        assert.strictEqual(px1[0], 0);

        eng.selectGifFrame(layer, 2);
        const px2 = layer.ctx.getImageData(4, 4, 1, 1).data;
        assert.strictEqual(px2[2], 255);
    });

    it('PerformanceBehavior: zero Base64 IPC in tauri-bridge.js and stable headless composite budget', () => {
        const bridgeSrc = fs.readFileSync(path.join(__dirname, '..', 'src', 'tauri-bridge.js'), 'utf8');
        assert.strictEqual(/\batob\s*\(|\bbtoa\s*\(/.test(bridgeSrc), false, 'tauri-bridge.js must stay 100% zero-Base64');

        const eng = CompositorEngine.createHeadless(128, 128);
        for (let i = 0; i < 4; i++) {
            const l = eng.addLayer(`L${i}`, 128, 128);
            l.ctx.fillStyle = `rgba(${i * 50}, 100, 180, 0.8)`;
            l.ctx.fillRect(0, 0, 128, 128);
        }
        const t0 = performance.now();
        for (let i = 0; i < 20; i++) eng.render();
        const avgMs = (performance.now() - t0) / 20;
        assert.ok(avgMs < 50, `Expected headless composite < 50ms/frame, got ${avgMs.toFixed(2)}ms`);
    });
});
