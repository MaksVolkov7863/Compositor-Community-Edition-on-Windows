const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const CompositorEngine = require('../src/engine.js');
const ProjectStore = require('../src/project-store.js');
const LayerSource = require('../src/engine/layer-source.js');
const TransformInspector = require('../src/ui/transform-inspector.js');
const CloseGuard = require('../src/ui/close-guard.js');

const FIXTURE = path.join(__dirname, '../../crates/compositor-format/tests/fixtures/windows-manifest.json');

// An image whose pixels are all different, so any resampling shows
function photo(size) {
    const canvas = CompositorEngine.createMockCanvas(size, size);
    const ctx = canvas.getContext('2d');
    const image = ctx.getImageData(0, 0, size, size);
    for (let i = 0; i < size * size; i++) image.data.set([i & 255, (i >> 8) & 255, (i * 7) & 255, 255], i * 4);
    ctx.putImageData(image, 0, 0);
    return canvas;
}
const pixels = (canvas) => Array.from(canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data);

describe('Saving: the manifest the page sends is the one the native reader accepts', () => {
    // The Rust test `test_reads_manifest_written_by_the_page` parses the same file.
    it('buildCompPayload matches the shared fixture', () => {
        const canvas = photo(4);
        const mask = photo(4);
        const { manifest } = ProjectStore.buildCompPayload({
            uuid: '11111111-2222-4333-8444-555555555555',
            width: 32, height: 24, resolution: 72, activeLayerId: 'layer_a',
            guides: [{ id: '99999999-2222-4333-8444-555555555555', axis: 'horizontal', position: 5 }],
            layers: [
                { id: 'group', name: 'Group', isGroup: true, visible: true, width: 32, height: 24 },
                {
                    id: 'layer_a', name: 'Photo', visible: false, opacity: 0.5, x: 1, y: 2, width: 4, height: 4,
                    parentId: 'group', maskSourceId: 'group', canvas, hasMask: true, maskCanvas: mask, maskLinked: false,
                    liveText: { content: 'Hi' }, effects: { outerGlow: { size: 3 } }
                }
            ]
        });
        const actual = JSON.parse(JSON.stringify(manifest));
        if (process.env.UPDATE_FIXTURES) fs.writeFileSync(FIXTURE, JSON.stringify(actual, null, 2) + '\n');
        assert.deepEqual(actual, JSON.parse(fs.readFileSync(FIXTURE, 'utf8')));
    });
});

describe('Layers keep their original pixels when scaled', () => {
    it('shrinking and growing back is lossless, for pixels and mask', () => {
        const engine = CompositorEngine.createHeadless(64, 64);
        const layer = engine.addLayer('Photo', 64, 64);
        layer.ctx.drawImage(photo(64), 0, 0);
        engine.addLayerMask(layer.id);
        layer.maskCtx.drawImage(photo(64), 0, 0);
        const original = pixels(layer.canvas), mask = pixels(layer.maskCanvas);

        TransformInspector.applyTransformEdit(engine, { width: 16 });
        assert.equal(layer.canvas.width, 16);
        assert.equal(layer.maskCanvas.width, 16);
        assert.notDeepEqual(pixels(layer.canvas), original.slice(0, 16 * 16 * 4));
        TransformInspector.applyTransformEdit(engine, { width: 64 });
        assert.deepEqual(pixels(layer.canvas), original);
        assert.deepEqual(pixels(layer.maskCanvas), mask);
        assert.equal(layer.pixelSource, null, 'nothing extra to keep at the original size');
    });

    it('Image Size, undo and duplicate keep the originals too', () => {
        const engine = CompositorEngine.createHeadless(64, 64);
        engine.getActiveLayer().ctx.drawImage(photo(64), 0, 0);
        engine.recordHistory('Photo');
        engine.resizeImage(16, 16);
        engine.recordHistory('Another step');
        engine.undo();
        const copy = engine.duplicateLayer();
        for (const layer of engine.layers) {
            assert.equal(LayerSource.valid(layer.canvas, layer.pixelSource).width, 64);
        }
        assert.ok(copy.pixelSource);
    });

    it('saving writes the original file until the pixels are edited', () => {
        const engine = CompositorEngine.createHeadless(64, 64);
        const layer = engine.getActiveLayer();
        const canvas = CompositorEngine.createMockCanvas(16, 16);
        const { ctx, source } = LayerSource.place(canvas, photo(64), 'ORIGINAL-FILE');
        Object.assign(layer, { canvas, ctx, width: 16, height: 16, pixelSource: source });
        const save = () => ProjectStore.buildCompPayload({ width: 64, height: 64, layers: [layer] }).assets[`${layer.id}.png`];

        assert.equal(save(), 'ORIGINAL-FILE');
        ctx.fillStyle = 'red';
        ctx.fillRect(3, 3, 1, 1);
        assert.equal(save(), 'mock', 'an edited layer must save the edit');
    });

    it('a mask keeps its own file even at the same size', () => {
        const layer = { width: 8, height: 8 };
        ProjectStore.placeMask(layer, photo(8), 'GRAY-MASK');
        assert.equal(LayerSource.png(layer.maskCanvas, layer.maskPixelSource), 'GRAY-MASK');
    });
});

describe('Undo', () => {
    it('restores every layer property and does not share them with history', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.getActiveLayer();
        const pixels16 = new Uint16Array(8 * 8 * 4);
        Object.assign(layer, {
            fillOpacity: 0.4, sampling: 'Nearest', _extra: { macTag: { a: 1 } }, vectorMask: { paths: [1] },
            fillLayer: { kind: 'solid' }, bitDepth: 16, pixels16
        });
        engine.recordHistory('Set');
        engine.recordHistory('Next');
        engine.undo();
        const back = engine.getActiveLayer();
        assert.equal(back.fillOpacity, 0.4);
        assert.equal(back.sampling, 'Nearest');
        assert.deepEqual(back._extra, { macTag: { a: 1 } });
        assert.deepEqual(back.vectorMask, { paths: [1] });
        assert.deepEqual(back.fillLayer, { kind: 'solid' });
        assert.equal(back.bitDepth, 16);
        assert.equal(back.pixels16, pixels16);
        back._extra.macTag.a = 2;
        engine.redo(); engine.undo();
        assert.equal(engine.getActiveLayer()._extra.macTag.a, 1);
    });

    function blurStroke(engine) {
        engine.currentTool = 'blur';
        engine.pointerDown(28, 32);
        engine.pointerMove(32, 32);
        engine.pointerMove(36, 32);
        engine.pointerUp();
    }
    function edge() {
        const engine = CompositorEngine.createHeadless(64, 64);
        const { ctx } = engine.getActiveLayer();
        ctx.fillStyle = '#ffffff'; ctx.fillRect(0, 0, 64, 64);
        ctx.fillStyle = '#000000'; ctx.fillRect(0, 0, 32, 64);
        engine.recordHistory('Edge');
        return engine;
    }

    it('a blur stroke is one step that undo removes', () => {
        const engine = edge();
        const was = pixels(engine.getActiveLayer().canvas), steps = engine.history.length;
        blurStroke(engine);
        assert.equal(engine.history.length, steps + 1);
        assert.notDeepEqual(pixels(engine.getActiveLayer().canvas), was);
        engine.undo();
        assert.deepEqual(pixels(engine.getActiveLayer().canvas), was);
    });

    it('with the native brush, dabs run in order and still make one step', async () => {
        const engine = edge();
        const was = pixels(engine.getActiveLayer().canvas), steps = engine.history.length;
        let running = 0, dabs = 0;
        engine.isHeadless = false;
        globalThis.window = {
            compositorRust: {
                applyBlurBrush: async (px, w, h) => {
                    assert.equal(++running, 1, 'dabs must not overlap');
                    assert.equal(px.length, w * h * 4);
                    await new Promise(r => setTimeout(r, 2));
                    running--; dabs++;
                    return new Uint8ClampedArray(px).map(v => v >> 1);
                }
            }
        };
        try {
            blurStroke(engine);
            await engine.flushPendingOperations();
        } finally {
            delete globalThis.window;
            engine.isHeadless = true;
        }
        assert.equal(dabs, 3);
        assert.equal(engine.history.length, steps + 1);
        engine.undo();
        assert.deepEqual(pixels(engine.getActiveLayer().canvas), was);
    });
});

describe('Closing the window', () => {
    const tabs = (...titles) => {
        const selected = [];
        return { selected, select: id => selected.push(id), dirtyTabs: () => titles.map(t => ({ id: t, title: t })) };
    };

    it('closes at once when nothing is unsaved', async () => {
        assert.equal(await CloseGuard.mayClose({ tabs: tabs(), askUser: () => assert.fail('must not ask') }), true);
    });

    it('asks about each document and shows the one it asks about', async () => {
        const t = tabs('a', 'b');
        const answers = { a: 'discard', b: 'save' };
        let saves = 0;
        const ok = await CloseGuard.mayClose({ tabs: t, askUser: async x => answers[x], save: async () => { saves++; return true; } });
        assert.equal(ok, true);
        assert.equal(saves, 1);
        assert.deepEqual(t.selected, ['a', 'b']);
    });

    it('stays open on Cancel and when saving fails', async () => {
        assert.equal(await CloseGuard.mayClose({ tabs: tabs('a'), askUser: async () => 'cancel' }), false);
        assert.equal(await CloseGuard.mayClose({ tabs: tabs('a'), askUser: async () => 'save', save: async () => false }), false);
    });
});
