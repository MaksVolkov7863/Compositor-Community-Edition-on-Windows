const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const CompositorEngine = require('../src/engine.js');

describe('P2 Heavy Formats: Multi-Layer PSD Export & 16-bit RGBA16 Layer Pipeline', () => {
    test('export-psd and convert-layer-depth are wired in HTML menus, triggerAction, and native Tauri menus', () => {
        const html = fs.readFileSync(path.resolve(__dirname, '../src/index.html'), 'utf8');
        const rust = fs.readFileSync(path.resolve(__dirname, '../../src-tauri/src/lib.rs'), 'utf8');

        for (const action of ['export-psd', 'convert-layer-depth']) {
            assert.ok(html.includes(`triggerAction('${action}')`), `Missing HTML menu item ${action}`);
            assert.ok(html.includes(`case '${action}':`), `Missing triggerAction case ${action}`);
            assert.ok(rust.includes(`"${action}"`), `Missing native Tauri menu item ${action}`);
        }
    });

    test('convertLayerBitDepth converts 8 <-> 16 bit with exact 257x expansion, Bayer dithering, and 1 undo step', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.getActiveLayer();
        layer.ctx.fillStyle = '#4080c0';
        layer.ctx.fillRect(0, 0, 8, 8);

        const histBefore = engine.history.length;
        assert.equal(engine.convertLayerBitDepth(16), true);
        assert.equal(layer.bitDepth, 16);
        assert.ok(layer.pixels16 instanceof Uint16Array);
        assert.equal(layer.pixels16[0], 0x40 * 257);
        assert.equal(layer.pixels16[1], 0x80 * 257);
        assert.equal(layer.pixels16[2], 0xc0 * 257);
        assert.equal(layer.pixels16[3], 65535);
        assert.equal(engine.history.length, histBefore + 1);

        // Mutate sub-8-bit step in 16-bit space, convert back to 8-bit with Bayer dithering
        layer.pixels16[0] = 32896; // 128.5 in 8-bit
        assert.equal(engine.convertLayerBitDepth(8), true);
        assert.equal(layer.bitDepth, 8);
        assert.equal(layer.pixels16, null);
        const px = layer.ctx.getImageData(0, 0, 1, 1).data;
        assert.ok(px[0] >= 127 && px[0] <= 129);
    });

    test('buildPsdExportPayload packages all raster layers, masks, composite, and non-raster warnings', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const base = engine.getActiveLayer();
        base.name = 'Base';
        base.ctx.fillStyle = '#204060';
        base.ctx.fillRect(0, 0, 8, 8);

        const top = engine.addLayer('Top');
        top.ctx.fillStyle = '#ff6600';
        top.ctx.fillRect(2, 2, 4, 4);
        top.blendMode = 'Multiply';
        top.opacity = 0.75;
        engine.addMaskToLayer(top);

        // Add a non-destructive filter layer to verify warning reporting
        engine.addFilterLayer('gaussianBlur', { radius: 4 }, 'Blur FX');

        const payload = engine.buildPsdExportPayload();
        assert.equal(payload.width, 8);
        assert.equal(payload.height, 8);
        assert.equal(payload.compositeRgba.length, 8 * 8 * 4);
        assert.equal(payload.layers.length, 2);
        assert.equal(payload.layers[0].name, 'Base');
        assert.equal(payload.layers[1].name, 'Top');
        assert.equal(payload.layers[1].blendMode, 'Multiply');
        assert.ok(payload.layers[1].maskAlpha instanceof Uint8Array);
        assert.equal(payload.layers[1].maskAlpha.length, 64);
        assert.equal(payload.rasterizedWarnings.length, 1);
        assert.ok(payload.rasterizedWarnings[0].includes('Blur FX'));
    });
});
