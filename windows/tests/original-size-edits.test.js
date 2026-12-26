const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const CompositorEngine = require('../src/engine.js');
const ProjectStore = require('../src/project-store.js');
const LayerSource = require('../src/engine/layer-source.js');
const Autosave = require('../src/ui/autosave.js');

const data = (canvas) => canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
const sourceData = (layer) => data(LayerSource.imageOf(LayerSource.valid(layer.canvas, layer.pixelSource)));
const fill = (ctx, size, at) => {
    const image = ctx.createImageData(size, size);
    for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) image.data.set(at(x, y), (y * size + x) * 4);
    ctx.putImageData(image, 0, 0);
};
const checker = (x, y) => (x + y) % 2 ? [200, 200, 200, 255] : [40, 40, 40, 255];

// A 64px picture shown at 16px, with a stand-in for the native filters
function shrunken(rust = null) {
    const engine = CompositorEngine.createHeadless(64, 64);
    fill(engine.getActiveLayer().ctx, 64, checker);
    engine.recordHistory('Photo');
    engine.resampleLayer(engine.getActiveLayer(), 16, 16);
    engine.recordHistory('Shrink');
    if (rust) engine._rustBackend = () => rust;
    return { engine, layer: engine.getActiveLayer() };
}

describe('Edits on a shrunken layer keep the original size', () => {
    it('a filter runs on the original, with its lengths scaled', async () => {
        const calls = [];
        const { engine, layer } = shrunken({
            applyInvert: async px => px.map((v, i) => i % 4 === 3 ? v : 255 - v),
            applyGaussianBlur: async (px, w, h, radius) => { calls.push([w, h, radius]); return px; }
        });
        engine.applyInvert();
        engine.applyGaussianBlur(3);
        await engine.flushPendingOperations();
        assert.deepEqual(calls, [[64, 64, 12]]);
        assert.deepEqual([...sourceData(layer).slice(0, 8)], [215, 215, 215, 255, 55, 55, 55, 255]);
        assert.equal(layer.canvas.width, 16);

        engine.undo();
        engine.undo();
        assert.deepEqual([...sourceData(engine.getActiveLayer()).slice(0, 4)], [40, 40, 40, 255]);
    });

    it('a brush stroke is painted into the original, sending only its surroundings', async () => {
        let sent;
        const { engine, layer } = shrunken({
            paintBrush: async (px, w, h, spec, mask) => {
                sent = { w, h, spec, mask };
                const out = px.slice();
                for (let i = 0; i < out.length; i += 4) out.set([255, 0, 0, 255], i);
                return out;
            }
        });
        engine.selectAll?.();
        engine.toolSettings.brush.size = 2;
        engine._commitNativeBrushStroke({
            layer, isEraser: false, targetMask: false, color: [255, 0, 0], radius: 1, hardness: 1, opacity: 1, points: [[4, 4], [5, 4]]
        });
        await engine.flushPendingOperations();
        assert.equal(sent.spec.radius, 4);
        assert.ok(sent.w < 64 && sent.h < 64);
        if (sent.mask) assert.equal(sent.mask.length, sent.w * sent.h);
        const px = sourceData(layer);
        assert.deepEqual([...px.slice((16 * 64 + 18) * 4, (16 * 64 + 18) * 4 + 4)], [255, 0, 0, 255]);
        const far = (50 * 64 + 50) * 4;
        assert.deepEqual([...px.slice(far, far + 4)], checker(50, 50), 'detail elsewhere is untouched');
    });

    it('a large radius stays within the tool\'s range and is scaled with the picture', async () => {
        const calls = [];
        const { engine } = shrunken({
            applyTonalContrast: async (px, w, h, amount, radius) => { calls.push([w, radius]); return px; },
            applyRimLight: async (px, w, h, angle, width, intensity, rgb, mask, scale) => { calls.push([w, width, scale]); return px; }
        });
        engine.applyTonalContrast({ radius: 30 });
        engine.applyTonalContrast({ radius: 500 });
        engine.applyRimLight({ width: 20 });
        await engine.flushPendingOperations();
        assert.deepEqual(calls, [[64, 120], [64, 256], [64, 80, 4]]);
    });

    it('an unevenly stretched layer is evened out, losing no detail', async () => {
        const sizes = [];
        const { engine, layer } = shrunken({
            applyTonalContrast: async (px, w, h, amount, radius) => { sizes.push([w, h, radius]); const o = px.slice(); o.set([9, 9, 9, 255]); return o; },
            applyInvert: async (px) => { sizes.push(px.length); return px; }
        });
        engine.resampleLayer(layer, 16, 32);
        engine.recordHistory('Stretch');
        engine.applyInvert();
        engine.applyTonalContrast({ radius: 2 });
        await engine.flushPendingOperations();
        assert.deepEqual(sizes, [64 * 64 * 4, [64, 128, 8]]);
        const source = LayerSource.valid(layer.canvas, layer.pixelSource);
        assert.deepEqual([source.width, source.height], [64, 128]);
        assert.deepEqual([...sourceData(layer).slice(0, 4)], [9, 9, 9, 255]);
        // Wider than its picture, but shorter: still has detail to keep
        engine.resampleLayer(layer, 100, 16);
        engine.recordHistory('Flat');
        engine.applyTonalContrast({ radius: 2 });
        await engine.flushPendingOperations();
        assert.deepEqual(sizes[2], [800, 128, 16]);
    });

    it('all frames of an animation keep one size', async () => {
        const { engine, layer } = shrunken({ applyTonalContrast: async px => px });
        layer.gif = { activeFrame: 0, frames: [] };
        engine.resampleLayer(layer, 16, 32);
        layer.gif.frames = [{ delayMs: 50 }];
        LayerSource.keepFrame(layer);
        engine.recordHistory('Stretch');
        engine.applyTonalContrast({ radius: 2 });
        await engine.flushPendingOperations();
        const source = LayerSource.valid(layer.canvas, layer.pixelSource);
        assert.deepEqual([source.width, source.height], [64, 64]);
    });

    it('Clone Stamp copies original pixels from a fixed offset, in one step', () => {
        const { engine, layer } = shrunken();
        const at = (x, y) => [...sourceData(layer).slice((y * 64 + x) * 4, (y * 64 + x) * 4 + 4)];
        const mark = LayerSource.edited(LayerSource.valid(layer.canvas, layer.pixelSource), (() => {
            const d = sourceData(layer).slice();
            for (let y = 0; y < 64; y++) for (let x = 0; x < 32; x++) d.set([x * 4, y * 3, 7, 255], (y * 64 + x) * 4);
            return d;
        })(), (w, h) => engine.createCanvas(w, h));
        layer.pixelSource = LayerSource.show(layer.canvas, mark);
        engine.recordHistory('Marked');
        engine.toolSettings.cloneStamp.size = 2;
        engine.currentTool = 'clone';
        const steps = engine.history.length;
        engine.pointerDown(3, 4, 0, false, true);
        engine.pointerUp();
        assert.equal(engine.history.length, steps, 'choosing the source changes nothing');
        engine.pointerDown(11, 4);
        engine.pointerMove(11, 8);
        engine.pointerUp();
        assert.equal(engine.history.length, steps + 1);
        // 8 displayed pixels are 32 of the original
        for (const y of [16, 24, 32]) assert.deepEqual(at(44, y), [48, y * 3, 7, 255]);
        assert.deepEqual(at(60, 20), checker(60, 20), 'the rest is untouched');
        engine.undo();
        const back = engine.getActiveLayer();
        assert.deepEqual([...sourceData(back).slice((20 * 64 + 44) * 4, (20 * 64 + 44) * 4 + 4)], checker(44, 20));
    });

    it('Blur and Liquify send a patch of the original per dab and make one step', async () => {
        const calls = [];
        const half = async (px, w, h, ...rest) => { calls.push([w, h, ...rest]); return px.map(v => v >> 1); };
        const { engine, layer } = shrunken({ applyBlurBrush: half, applyLiquifyDab: half });
        const steps = engine.history.length;
        engine.toolSettings.brush.size = 4;
        engine.currentTool = 'blur';
        engine.pointerDown(8, 8);
        engine.pointerMove(9, 8);
        engine.pointerUp();
        await engine.flushPendingOperations();
        // Radius 2 of 16 is 8 of 64, softening 6 to each side
        assert.deepEqual(calls[0], [28, 28, 14, 14, 8, 0.8, 6]);
        assert.equal(engine.history.length, steps + 1);
        assert.equal(sourceData(layer).length, 64 * 64 * 4);
        assert.deepEqual([...sourceData(layer).slice(0, 4)], checker(0, 0));

        calls.length = 0;
        engine.startInteractiveSession('liquify', { radius: 2 });
        const was = [...sourceData(layer)];
        engine.pointerDown(8, 8);
        engine.pointerMove(9, 8);
        engine.pointerMove(10, 8);
        engine.pointerUp();
        await engine.flushPendingOperations();
        assert.equal(engine.history.length, steps + 1, 'not before it is applied');
        assert.deepEqual(calls[0].slice(4, 7), [4, 0, 8]);
        engine.resetInteractiveSession();
        await engine.flushPendingOperations();
        assert.deepEqual([...sourceData(layer)], was);
        engine.pointerDown(8, 8);
        engine.pointerMove(9, 8);
        engine.pointerUp();
        engine.commitInteractiveSession();
        await engine.flushPendingOperations();
        assert.equal(engine.history.length, steps + 2);
        assert.notDeepEqual([...sourceData(layer)], was);
        engine.undo();
        assert.deepEqual([...sourceData(engine.getActiveLayer())], was);
    });

    it('shapes, fills and clearing are drawn at the original size', () => {
        const { engine, layer } = shrunken();
        const at = (x, y) => [...sourceData(layer).slice((y * 64 + x) * 4, (y * 64 + x) * 4 + 4)];
        engine.foregroundColor = '#ff0000';
        Object.assign(engine.toolSettings.shape, { type: 'rectangle', fill: true, stroke: false });
        engine.drawShape(1.25, 1.25, 5, 5);
        assert.deepEqual(at(5, 5), [255, 0, 0, 255]);
        assert.deepEqual(at(4, 5), checker(4, 5), 'the edge falls between displayed pixels');
        assert.deepEqual(at(20, 19), checker(20, 19));

        const mask = new Uint8Array(engine.width * engine.height);
        for (let y = 8; y < 12; y++) mask.fill(255, y * engine.width + 8, y * engine.width + 12);
        engine.setMaskSelection(mask, 'rect');
        engine.fillActiveLayer('#00ff00');
        assert.deepEqual(at(40, 40), [0, 255, 0, 255]);
        assert.deepEqual(at(60, 40), checker(60, 40));
        engine.deleteSelectionOrLayer();
        assert.equal(at(40, 40)[3], 0);
        assert.deepEqual(at(60, 40), checker(60, 40));
    });

    it('drawing on the canvas is carried into the original, erasing too', () => {
        const { engine, layer } = shrunken();
        layer.ctx.fillStyle = '#ff0000';
        layer.ctx.fillRect(0, 0, 4, 4);
        layer.ctx.clearRect(12, 12, 4, 4);
        engine.recordHistory('Edit');
        const px = sourceData(layer), at = (x, y) => [...px.slice((y * 64 + x) * 4, (y * 64 + x) * 4 + 4)];
        assert.deepEqual(at(5, 5), [255, 0, 0, 255]);
        assert.equal(at(60, 60)[3], 0);
        assert.deepEqual(at(30, 31), checker(30, 31));

        const untouched = layer.pixelSource.tiles;
        engine.recordHistory('Nothing changed');
        assert.equal(layer.pixelSource.tiles, untouched);
        engine.undo();
        engine.undo();
        assert.deepEqual([...sourceData(engine.getActiveLayer()).slice(0, 4)], checker(0, 0));
    });

    it('undo steps share the parts of a large original that did not change', async () => {
        const engine = CompositorEngine.createHeadless(600, 600);
        engine.resampleLayer(engine.getActiveLayer(), 300, 300);
        engine.recordHistory('Shrink');
        const layer = engine.getActiveLayer();
        for (const color of ['#ff0000', '#00ff00']) {
            layer.ctx.fillStyle = color;
            layer.ctx.fillRect(2, 2, 5, 5);
            engine.recordHistory(color);
        }
        const [a, b] = engine.history.slice(-2).map(s => s.layers.find(l => l.id === layer.id).pixelSource.tiles);
        assert.equal(a.filter((tile, i) => tile !== b[i]).length, 1);
    });

    it('auto levels corrects the original', () => {
        const { engine, layer } = shrunken();
        engine.applyAutoLevels(0);
        assert.deepEqual([...sourceData(layer).slice(0, 8)], [0, 0, 0, 255, 255, 255, 255, 255]);
    });

    it('rotating the canvas rotates the original', () => {
        const { engine, layer } = shrunken();
        layer.ctx.fillStyle = '#ff0000';
        layer.ctx.fillRect(0, 0, 4, 4);
        engine.recordHistory('Corner');
        engine.rotateCanvas90(true);
        const px = sourceData(engine.getActiveLayer());
        assert.deepEqual([...px.slice((3 * 64 + 60) * 4, (3 * 64 + 60) * 4 + 4)], [255, 0, 0, 255]);
    });
});

describe('Animated GIF layers', () => {
    const flat = (size, v) => { const a = new Uint8ClampedArray(size * size * 4); for (let i = 0; i < size * size; i++) a.set([v, (i * 37) & 255, 0, 255], i * 4); return a; };

    it('scale without losing frames or quality, and undo exactly', () => {
        const engine = CompositorEngine.createHeadless(32, 32);
        const layer = engine.getActiveLayer();
        engine.initGifLayer(layer, [{ delayMs: 50, rgba: flat(32, 10) }, { delayMs: 60, rgba: flat(32, 20) }], 0);
        engine.recordHistory('GIF');
        engine.resampleLayer(layer, 8, 8);
        engine.recordHistory('Shrink');
        assert.ok(layer.gif.frames.every(f => f.rgba.length === 8 * 8 * 4));
        engine.selectGifFrame(layer, 1);
        assert.equal(data(layer.canvas)[0], 20);
        engine.resampleLayer(layer, 32, 32);
        assert.deepEqual([...data(layer.canvas)], [...flat(32, 20)]);
        engine.selectGifFrame(layer, 0);
        assert.deepEqual([...data(layer.canvas)], [...flat(32, 10)]);

        engine.undo();
        const back = engine.getActiveLayer();
        assert.equal(back.width, 32);
        assert.deepEqual([...back.gif.frames[1].rgba], [...flat(32, 20)]);
    });

    it('a scaled one can be saved, all frames in the original size', () => {
        const engine = CompositorEngine.createHeadless(32, 32);
        const layer = engine.getActiveLayer();
        engine.initGifLayer(layer, [{ rgba: flat(32, 10) }, { rgba: flat(32, 20) }], 0);
        engine.recordHistory('GIF');
        engine.resampleLayer(layer, 8, 8);
        engine.recordHistory('Shrink');
        const sizes = [];
        const encode = LayerSource.imageOf;
        const { assets } = ProjectStore.buildCompPayload(ProjectStore.projectOf(engine));
        for (const frame of layer.gif.frames) sizes.push(encode(frame.source).width);
        assert.deepEqual(sizes, [32, 32]);
        assert.equal(Buffer.from(assets[`${layer.id}.0.rgba`], 'base64').length, 8 * 8 * 4);
    });

    it('the shown frame survives undo of a later edit', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.getActiveLayer();
        engine.nativeRaster = { commit() {}, evict() {} };
        engine.initGifLayer(layer, [{ rgba: flat(8, 10) }, { rgba: flat(8, 20) }], 0);
        engine.recordHistory('GIF');
        engine.selectGifFrame(layer, 1);
        layer.ctx.fillRect(0, 0, 8, 8);
        engine.recordHistory('Paint');
        engine.undo();
        const back = engine.getActiveLayer();
        assert.equal(back.gif.activeFrame, 1);
        assert.equal(data(back.canvas)[0], 20);
        assert.equal(back.gif.frames[0].rgba[0], 10);
    });
});

describe('Masks from the Mac', () => {
    const picture = (at) => { const c = CompositorEngine.createMockCanvas(4, 4); fill(c.getContext('2d'), 4, at); return c; };
    const alphas = (canvas) => [...data(canvas)].filter((_, i) => i % 4 === 3);

    it('gray becomes coverage: black hides, white shows', () => {
        const layer = { width: 4, height: 4 };
        ProjectStore.placeMask(layer, picture(x => x < 2 ? [0, 0, 0, 255] : [255, 255, 255, 255]), 'FILE');
        assert.deepEqual(alphas(layer.maskCanvas).slice(0, 4), [0, 0, 255, 255]);
        assert.equal(LayerSource.png(layer.maskCanvas, layer.maskPixelSource, true, CompositorEngine.createMockCanvas), 'FILE');
    });

    it('masks saved by earlier Windows versions keep their meaning', () => {
        const layer = { width: 4, height: 4 };
        ProjectStore.placeMask(layer, picture(x => [x * 60, x * 60, x * 60, x * 60]), 'FILE');
        assert.deepEqual(alphas(layer.maskCanvas).slice(0, 4), [0, 60, 120, 180]);
    });

    it('an edited mask is written as opaque gray', () => {
        const canvas = picture(x => [255, 255, 255, x * 50]);
        const out = LayerSource.toEncode(canvas, null, true, CompositorEngine.createMockCanvas);
        assert.deepEqual([...data(out).slice(4, 8)], [50, 50, 50, 255]);
    });
});

describe('Crop', () => {
    it('cuts the canvas, moves guides, drops the selection and can be undone', () => {
        const engine = CompositorEngine.createHeadless(40, 30);
        engine.guides = { vertical: [2, 15], horizontal: [12] };
        engine.recordHistory('Guides');
        assert.equal(engine.crop(0, 0, 40, 30), false, 'nothing to cut');
        const steps = engine.history.length;
        engine.setMaskSelection(new Uint8Array(40 * 30).fill(255), 'rect');
        assert.equal(engine.crop(10, 5, 20, 10), true);
        assert.deepEqual([engine.width, engine.height, engine.getActiveLayer().x], [20, 10, -10]);
        assert.deepEqual(engine.guides, { vertical: [5], horizontal: [7] });
        assert.equal(engine.selection, null);
        assert.equal(engine.history.length, steps + 1);
        engine.undo();
        assert.deepEqual([engine.width, engine.height], [40, 30]);
    });
});

describe('Autosave', () => {
    function setup() {
        const engine = CompositorEngine.createHeadless(8, 8);
        engine.recordHistory('Start');
        const files = new Map();
        const encodes = [];
        let dirty = true, clock = 0, pause = Infinity;
        const revision = () => ({ step: engine.history[engine.historyIndex], panel: '' });
        const opened = [];
        const tabs = {
            unsaved: () => dirty ? [{ id: 7, title: 'Poster', state: engine, revision: revision() }] : [],
            holds: tab => dirty && tab.revision.step === revision().step,
            openRecovered: (title, project, file, writtenHere) => opened.push([title, project.layers.length, file, writtenHere])
        };
        const backend = {
            save: async (id, title, manifest, assets) => { files.set(id, { title, manifest, assets }); return { success: true }; },
            discard: async (session, id) => { files.delete(session ? `${session}/${id}` : id); },
            list: async () => [...files].filter(([k]) => k.includes('/')).map(([k, f]) => ({ session: k.split('/')[0], id: k.split('/')[1], title: f.title, savedAt: 1 })),
            load: async (session, id) => ({ success: true, ...files.get(`${session}/${id}`) })
        };
        const autosave = Autosave.create({
            tabs, store: ProjectStore, backend, now: () => clock, idle: () => pause,
            encode: async (canvas) => { encodes.push(canvas); return 'PNG'; }
        });
        return {
            engine, files, encodes, opened, autosave, backend,
            set dirty(v) { dirty = v; }, set clock(v) { clock = v; }, set pause(v) { pause = v; }
        };
    }

    it('writes changed documents only, reusing pictures of untouched layers', async () => {
        const t = setup();
        assert.equal(await t.autosave.tick(), true);
        const first = t.files.get('tab-7');
        assert.equal(first.title, 'Poster');
        assert.ok(Object.values(first.assets).includes('PNG'));
        await t.autosave.tick();
        assert.equal(t.files.get('tab-7'), first, 'no change, no new copy');

        const count = t.encodes.length;
        const added = t.engine.addLayer('New');
        t.engine.recordHistory('Add');
        await t.autosave.tick();
        assert.deepEqual(t.encodes.slice(count), [added.canvas]);
    });

    it('waits for a pause in the work, but not forever', async () => {
        const t = setup();
        t.pause = 100;
        assert.equal(await t.autosave.tick(), 'busy');
        t.clock = 4 * 60 * 1000;
        t.pause = 0;
        assert.equal(await t.autosave.tick(), 'busy', 'never in the middle of a stroke');
        t.pause = 100;
        assert.equal(await t.autosave.tick(), true);
    });

    it('removes the copy once the document is saved or closed', async () => {
        const t = setup();
        await t.autosave.tick();
        t.dirty = false;
        await t.autosave.sweep();
        assert.equal(t.files.size, 0);
    });

    it('restores what a crash left and removes the old copy only after writing a new one', async () => {
        const t = setup();
        const { manifest } = ProjectStore.buildCompPayload(ProjectStore.projectOf(t.engine));
        t.files.set('old/tab-1', { title: 'Lost', manifest: { ...manifest, layers: [] }, assets: {} });
        assert.equal(await t.autosave.offer(async () => 'later'), 0);
        assert.ok(t.files.has('old/tab-1'));

        t.backend.save = async () => ({ success: false, error: 'disk full' });
        assert.equal(await t.autosave.offer(async () => 'restore'), 1);
        assert.deepEqual(t.opened, [['Lost (recovered)', 0, null, false]]);
        assert.ok(t.files.has('old/tab-1'), 'kept while there is no other copy');

        await t.autosave.offer(async () => 'discard');
        assert.ok(!t.files.has('old/tab-1'));
    });

    it('a restored document keeps its file; of two copies the newest gets it', async () => {
        const t = setup();
        const { manifest } = ProjectStore.buildCompPayload(ProjectStore.projectOf(t.engine));
        const file = 'C:\\Art\\Poster.comp';
        t.backend.list = async () => ['a', 'b'].map((id, i) => (
            { session: 'old', id, title: 'Poster.comp', savedAt: 9 - i, filePath: file, writtenHere: true }));
        t.backend.load = async () => ({ success: true, manifest: { ...manifest, layers: [] }, assets: {} });
        assert.equal(await t.autosave.offer(async () => 'restore'), 2);
        assert.deepEqual(t.opened, [['Poster.comp', 0, file, true], ['Poster.comp (recovered)', 0, null, false]]);
    });
});

describe('Effects in project files are the Mac\'s', () => {
    it('sizes are counted in the picture\'s pixels and the shadow has its name', async () => {
        const { engine, layer } = shrunken();
        layer.effects = {
            dropShadow: { angle: 0, distance: 5, blur: 2, red: 1, green: 0, blue: 0, opacity: 0.5, enabled: true },
            stroke: { size: 3, red: 0, green: 0, blue: 0, opacity: 1, inside: true }
        };
        layer.fillOpacity = 0.25;
        const { manifest } = ProjectStore.buildCompPayload(ProjectStore.projectOf(engine));
        const record = manifest.layers.find(l => l.id === layer.id);
        // 64 pixels shown as 16
        assert.deepEqual(record.effects, {
            shadow: { angle: 0, distance: 20, blur: 8, red: 1, green: 0, blue: 0, opacity: 0.5, enabled: true },
            stroke: { size: 12, red: 0, green: 0, blue: 0, opacity: 1, inside: true },
            fill: { enabled: true, opacity: 0.25 }
        });
        const opened = { width: 16, height: 16, ...ProjectStore.effectsFrom(record.effects) };
        ProjectStore.placeImage(opened, engine.createCanvas(64, 64), 'PNG');
        assert.deepEqual(opened.effects, { dropShadow: layer.effects.dropShadow, stroke: layer.effects.stroke });
        assert.equal(opened.fillOpacity, 0.25);
        // Files from before have a picture of the displayed size and the old name
        const old = { width: 16, height: 16, ...ProjectStore.effectsFrom({ dropShadow: { distance: 5 } }) };
        ProjectStore.placeImage(old, engine.createCanvas(16, 16), 'PNG');
        assert.deepEqual(old.effects, { dropShadow: { distance: 5 } });
    });
});
