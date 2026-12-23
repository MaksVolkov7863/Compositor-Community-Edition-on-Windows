const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const CompositorEngine = require('../src/engine.js');

describe('P2 Complete 27 FilterKind Coverage & Last Filter', () => {
    test('All 27 upstream FilterKind entries and Last Filter are exposed in HTML Filter menu and native Tauri menu', () => {
        const html = fs.readFileSync(path.resolve(__dirname, '../src/index.html'), 'utf8');
        const rust = fs.readFileSync(path.resolve(__dirname, '../../src-tauri/src/lib.rs'), 'utf8');

        const requiredActions = [
            'filter-last',
            'filter-camera-raw',
            'filter-gaussian-blur',
            'filter-motion-blur',
            'filter-progressive-blur',
            'filter-sharpen',
            'filter-tonal-contrast',
            'filter-reduce-noise',
            'filter-add-noise',
            'filter-film-grain',
            'filter-exposure',
            'filter-black-white',
            'filter-color-balance',
            'filter-gradient-map',
            'filter-vignette',
            'filter-bloom-glow',
            'filter-rim-light',
            'filter-lens-correction',
            'filter-lens-effects',
            'filter-volumetric-light',
            'filter-pixelate',
            'filter-rgb-split',
            'filter-dither',
            'filter-scanlines',
            'filter-retro-print',
            'remove-background',
            'content-aware-fill',
            'filter-curves'
        ];

        for (const action of requiredActions) {
            assert.ok(html.includes(`case '${action}':`), `Missing triggerAction case for ${action} in index.html`);
            assert.ok(html.includes(`triggerAction('${action}')`), `Missing menu item for ${action} in index.html`);
            assert.ok(rust.includes(`"${action}"`), `Missing native Tauri menu item for ${action} in src-tauri/src/lib.rs`);
        }
    });

    test('Rim Light, Lens Correction, Black & White, and Color Balance modify pixels, respect selection mask, and record 1 undo step', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.getActiveLayer();
        layer.ctx.fillStyle = '#ff2200';
        layer.ctx.fillRect(0, 0, 8, 8);

        // Select right half (x=4..7)
        engine.setRectSelection(4, 0, 4, 8, false);
        const beforeHistory = engine.history.length;
        assert.equal(engine.applyBlackAndWhite({ reds: 100, blues: 0 }), true);
        assert.equal(engine.history.length, beforeHistory + 1);
        const d = layer.ctx.getImageData(0, 0, 8, 8).data;
        // Left half untouched (stays red), right half converted to grayscale (R == G == B)
        assert.equal(d[0], 255);
        assert.equal(d[1], 34);
        const right = 4 * 4;
        assert.equal(d[right], d[right + 1]);
        assert.equal(d[right + 1], d[right + 2]);

        // Color Balance shifts gray warmer
        engine.deselect();
        layer.ctx.fillStyle = '#808080';
        layer.ctx.fillRect(0, 0, 8, 8);
        assert.equal(engine.applyColorBalance({ midtones: [80, 0, -40], preserveLuminosity: true }), true);
        const cb = layer.ctx.getImageData(4, 4, 1, 1).data;
        assert.ok(cb[0] > cb[2], 'Color Balance warms midtones');

        // Lens Correction executes cleanly
        assert.equal(engine.applyLensCorrection({ distortion: 20, chromatic: 10, vignette: -15 }), true);

        // Rim Light brightens alpha edge
        layer.ctx.clearRect(0, 0, 8, 8);
        layer.ctx.fillStyle = '#282828';
        layer.ctx.fillRect(2, 2, 4, 4);
        assert.equal(engine.applyRimLight({ angle: 0, width: 3, intensity: 100, color: '#ffffff' }), true);
        const rimPx = layer.ctx.getImageData(5, 4, 1, 1).data;
        assert.ok(rimPx[0] > 80, 'Rim light illuminates silhouette edge');
    });

    test('repeatLastFilter re-runs the most recently executed filter with identical parameters', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.getActiveLayer();
        layer.ctx.fillStyle = '#808080';
        layer.ctx.fillRect(0, 0, 8, 8);

        assert.equal(engine.repeatLastFilter(), false);
        assert.equal(engine.applyColorBalance({ midtones: [60, 0, -40] }), true);
        const afterFirst = layer.ctx.getImageData(4, 4, 1, 1).data[0];
        const historyMid = engine.history.length;

        assert.equal(engine.repeatLastFilter(), true);
        assert.equal(engine.history.length, historyMid + 1);
        const afterSecond = layer.ctx.getImageData(4, 4, 1, 1).data[0];
        assert.ok(afterSecond > afterFirst, 'Repeating Last Filter applies Color Balance a second time');
    });
});
