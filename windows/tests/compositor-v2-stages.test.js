const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const JSZip = require('jszip');
const CompositorEngine = require('../src/engine.js');
const ProjectStore = require('../src/project-store.js');

if (typeof global.Image === 'undefined') {
    global.Image = class MockImage {
        set src(val) {
            this._src = val;
            this.width = 16;
            this.height = 16;
            setImmediate(() => { if (this.onload) this.onload(); });
        }
    };
}

describe('Compositor 2.x Stage 2 & Stage 3 Pipeline', () => {
    it('Lens Effects and Volumetric Light execute cleanly on active layer', () => {
        const eng = CompositorEngine.createHeadless(32, 32);
        const layer = eng.getActiveLayer();
        const img = layer.ctx.getImageData(0, 0, 32, 32);
        for (let y = 0; y < 32; y++) {
            for (let x = 0; x < 32; x++) {
                const i = (y * 32 + x) * 4;
                const bright = x >= 14 && x <= 17 && y >= 14 && y <= 17;
                img.data[i] = bright ? 250 : 30;
                img.data[i + 1] = bright ? 250 : 30;
                img.data[i + 2] = bright ? 250 : 30;
                img.data[i + 3] = 255;
            }
        }
        layer.ctx.putImageData(img, 0, 0);

        assert.equal(eng.applyLensEffects({ mist: 0.6, anamorphicFlare: 0.8, starburst: 0.5, threshold: 0.7 }), true);
        assert.equal(eng.applyVolumetricLight({ lightX: 0.5, lightY: 0.5, exposure: 0.8, samples: 12 }), true);
        const out = layer.ctx.getImageData(0, 0, 32, 32).data;
        assert.ok(out[(20 * 32 + 20) * 4] > 30, 'Volumetric light should brighten rays away from highlight');
    });

    it('Pen, Pencil, and Smudge tools work end-to-end via pointerDown/Move/Up', () => {
        const eng = CompositorEngine.createHeadless(32, 32);
        eng.foregroundColor = '#ff0000';
        const layer = eng.getActiveLayer();

        // Pen stroke
        eng.currentTool = 'pen';
        eng.pointerDown(4, 8);
        eng.pointerMove(16, 8);
        eng.pointerMove(28, 8);
        eng.pointerUp();

        // Pencil stroke
        eng.currentTool = 'pencil';
        eng.foregroundColor = '#00ff00';
        eng.pointerDown(4, 16);
        eng.pointerMove(24, 16);
        eng.pointerUp();

        // Smudge stroke carrying painted red pixels across boundary
        const img = layer.ctx.getImageData(0, 0, 32, 32);
        for (let y = 20; y < 32; y++) {
            for (let x = 0; x < 16; x++) {
                const i = (y * 32 + x) * 4;
                img.data[i] = 255; img.data[i + 1] = 0; img.data[i + 2] = 0; img.data[i + 3] = 255;
            }
        }
        layer.ctx.putImageData(img, 0, 0);

        eng.currentTool = 'smudge';
        eng.toolSettings.smudge = { size: 8, strength: 85 };
        eng.pointerDown(12, 26);
        eng.pointerMove(18, 26);
        eng.pointerMove(22, 26);
        eng.pointerUp();

        const after = layer.ctx.getImageData(0, 0, 32, 32).data;
        assert.ok(after[(26 * 32 + 17) * 4] > 10, 'Smudge should carry red pigment into adjacent area');
    });

    it('Liquify and Mesh Warp deform active layer pixels', () => {
        const eng = CompositorEngine.createHeadless(24, 24);
        const layer = eng.getActiveLayer();
        const img = layer.ctx.getImageData(0, 0, 24, 24);
        for (let y = 0; y < 24; y++) {
            for (let x = 0; x < 12; x++) {
                const i = (y * 24 + x) * 4;
                img.data[i] = 255; img.data[i + 1] = 255; img.data[i + 2] = 255; img.data[i + 3] = 255;
            }
        }
        layer.ctx.putImageData(img, 0, 0);

        assert.equal(eng.applyLiquifyDab(12, 12, 5, 0, { radius: 8, strength: 0.9, mode: 'push' }), true);
        assert.ok(layer.ctx.getImageData(0, 0, 24, 24).data[(12 * 24 + 13) * 4] > 0);

        const pts = [];
        for (let r = 0; r < 3; r++) {
            for (let c = 0; c < 3; c++) pts.push([c / 2, r / 2]);
        }
        pts[4] = [0.7, 0.5]; // Shift center pin right
        assert.equal(eng.applyMeshWarp({ cols: 3, rows: 3, points: pts, tension: 0.5 }), true);
    });

    it('Animated GIF layer manages frames, delays, reordering, and serializes in .comp', async () => {
        const eng = CompositorEngine.createHeadless(16, 16);
        const layer = eng.getActiveLayer();
        eng.initGifLayer(layer);
        assert.equal(layer.gif.frames.length, 1);

        eng.duplicateGifFrame(layer, 0);
        assert.equal(layer.gif.frames.length, 2);
        eng.setGifFrameDelay(layer, 0, 80);
        eng.setGifFrameDelay(layer, 1, 240);
        eng.reorderGifFrame(layer, 1, 0);
        assert.equal(layer.gif.frames[0].delayMs, 240);
        assert.equal(layer.gif.frames[1].delayMs, 80);

        const zipB64 = await ProjectStore.serializeProject({
            width: eng.width, height: eng.height, layers: eng.layers, activeLayerId: eng.activeLayerId
        }, JSZip);
        const restored = await ProjectStore.deserializeProject(zipB64, JSZip);
        assert.deepEqual(restored.layers[0].gif.delaysMs, [240, 80]);

        assert.equal(eng.deleteGifFrame(layer, 0), true);
        assert.equal(layer.gif.frames.length, 1);
        assert.equal(eng.deleteGifFrame(layer, 0), false); // Cannot delete last remaining frame
    });

    it('Movie layer (.comp v23) preserves and updates metadata across Resize, Crop, Trim, and .comp roundtrip', async () => {
        const eng = CompositorEngine.createHeadless(100, 100);
        const layer = eng.addMovieLayer({
            sourcePath: '/videos/demo.mp4',
            width: 200,
            height: 200,
            durationSec: 10.0,
            fps: 24,
            muted: false,
            looped: true
        });
        assert.ok(layer.movie);
        assert.equal(layer.movie.sourcePath, '/videos/demo.mp4');

        // Resize 100x100 -> 50x50
        eng.resizeImage(50, 50);
        assert.equal(layer.movie.targetWidth, 50);
        assert.equal(layer.movie.targetHeight, 50);

        // Crop (10, 10, 25, 25) -> source cropRect maps to (40, 40, 100, 100)
        eng.crop(10, 10, 25, 25);
        assert.deepEqual(layer.movie.cropRect, { x: 40, y: 40, width: 100, height: 100 });
        assert.equal(layer.movie.targetWidth, 25);
        assert.equal(layer.movie.targetHeight, 25);

        // Trim range & scrubbing
        eng.setMovieTrimRange(2.0, 6.0);
        assert.equal(eng.setMovieTrimRange(layer, 2.0, 6.0), true);
        await eng.scrubMovieLayer(layer, 9.0); // Clamped to trimEndSec=6.0
        assert.equal(layer.movie.currentTimeSec, 6.0);

        // .comp roundtrip preserves movie link & crop/resize/trim metadata
        const zipB64 = await ProjectStore.serializeProject({
            width: eng.width, height: eng.height, layers: eng.layers, activeLayerId: eng.activeLayerId
        }, JSZip);
        const restored = await ProjectStore.deserializeProject(zipB64, JSZip);
        const restoredMovie = restored.layers.find(l => l.movie);
        assert.ok(restoredMovie);
        assert.equal(restoredMovie.movie.sourcePath, '/videos/demo.mp4');
        assert.deepEqual(restoredMovie.movie.cropRect, { x: 40, y: 40, width: 100, height: 100 });
        assert.equal(restoredMovie.movie.trimStartSec, 2.0);
        assert.equal(restoredMovie.movie.trimEndSec, 6.0);
    });

    it('Non-destructive Filter Layers apply over composite without mutating base layer and survive .comp roundtrip', async () => {
        const eng = CompositorEngine.createHeadless(16, 16);
        const base = eng.getActiveLayer();
        // Checkerboard 200 / 100 on base layer
        const img = base.ctx.getImageData(0, 0, 16, 16);
        for (let y = 0; y < 16; y++) {
            for (let x = 0; x < 16; x++) {
                const i = (y * 16 + x) * 4;
                const v = (x + y) % 2 === 0 ? 200 : 100;
                img.data[i] = v; img.data[i + 1] = v; img.data[i + 2] = v; img.data[i + 3] = 255;
            }
        }
        base.ctx.putImageData(img, 0, 0);
        eng.render();
        assert.equal(eng.ctx.getImageData(0, 0, 16, 16).data[0], 200);

        // Add non-destructive Pixelate Filter Layer (cellSize 4 averages 200/100 -> 150)
        const fx = eng.addFilterLayer('pixelate', { cellSize: 4 });
        assert.equal(fx.isFilterLayer, true);
        // Base pixel layer MUST remain untouched
        assert.equal(base.ctx.getImageData(0, 0, 16, 16).data[0], 200);
        // Composite reflects filtered value
        assert.equal(eng.ctx.getImageData(0, 0, 16, 16).data[0], 150);

        // Hiding filter layer restores original composite immediately
        fx.visible = false;
        eng.render();
        assert.equal(eng.ctx.getImageData(0, 0, 16, 16).data[0], 200);
        fx.visible = true;
        eng.updateFilterLayer(fx.id, { cellSize: 8 });
        assert.equal(fx.filterLayerSettings.params.cellSize, 8);

        // .comp roundtrip preserves filterLayerSettings
        const zipB64 = await ProjectStore.serializeProject({
            width: eng.width, height: eng.height, layers: eng.layers, activeLayerId: eng.activeLayerId
        }, JSZip);
        const restored = await ProjectStore.deserializeProject(zipB64, JSZip);
        const restoredFx = restored.layers.find(l => l.isFilterLayer);
        assert.ok(restoredFx);
        assert.equal(restoredFx.filterLayerSettings.kind, 'pixelate');
        assert.equal(restoredFx.filterLayerSettings.params.cellSize, 8);
    });

    it('Interactive main-canvas sessions (Volumetric Light, Liquify, Mesh Warp) preview, cancel cleanly, and commit', () => {
        const eng = CompositorEngine.createHeadless(24, 24);
        const layer = eng.getActiveLayer();
        const img = layer.ctx.getImageData(0, 0, 24, 24);
        for (let y = 0; y < 24; y++) {
            for (let x = 0; x < 24; x++) {
                const i = (y * 24 + x) * 4;
                const bright = x >= 10 && x <= 13 && y >= 10 && y <= 13;
                const v = bright ? 255 : 20;
                img.data[i] = v; img.data[i + 1] = v; img.data[i + 2] = v; img.data[i + 3] = 255;
            }
        }
        layer.ctx.putImageData(img, 0, 0);
        const origPixel = layer.ctx.getImageData(0, 0, 24, 24).data[(18 * 24 + 18) * 4];
        assert.equal(origPixel, 20);

        // 1. Volumetric Light: drag light on canvas -> live preview changes pixel -> cancel restores exact backup
        assert.equal(eng.startInteractiveSession('volumetric-light', { exposure: 1.0 }), true);
        eng.pointerDown(12, 12);
        eng.pointerMove(10, 10);
        eng.pointerUp();
        assert.ok(layer.ctx.getImageData(0, 0, 24, 24).data[(18 * 24 + 18) * 4] > 20);
        assert.equal(eng.cancelInteractiveSession(), true);
        assert.equal(eng.interactiveSession, null);
        assert.equal(layer.ctx.getImageData(0, 0, 24, 24).data[(18 * 24 + 18) * 4], 20);

        // 2. Mesh Warp: drag center pin on main canvas -> commit saves to history
        assert.equal(eng.startInteractiveSession('mesh-warp', { gridSize: 3 }), true);
        eng.pointerDown(12, 12); // grab center pin (0.5, 0.5)
        eng.pointerMove(18, 12); // drag right
        eng.pointerUp();
        assert.equal(eng.commitInteractiveSession(), true);
        assert.equal(eng.interactiveSession, null);

        // 3. Liquify: drag directly on main canvas -> commit
        assert.equal(eng.startInteractiveSession('liquify', { mode: 'bloat', radius: 8, strength: 0.7 }), true);
        eng.pointerDown(12, 12);
        eng.pointerMove(14, 12);
        eng.pointerUp();
        assert.equal(eng.commitInteractiveSession(), true);

        // 4. duplicateLayer preserves movie, gif, and filterLayerSettings
        const mv = eng.addMovieLayer({ sourcePath: '/clips/a.mp4', width: 24, height: 24, durationSec: 5, fps: 30 });
        const mvCopy = eng.duplicateLayer(mv.id);
        assert.equal(mvCopy.movie.sourcePath, '/clips/a.mp4');
        mvCopy.movie.muted = true;
        assert.equal(mv.movie.muted, false);

        const fx = eng.addFilterLayer('pixelate', { cellSize: 6 });
        const fxCopy = eng.duplicateLayer(fx.id);
        assert.equal(fxCopy.isFilterLayer, true);
        assert.equal(fxCopy.filterLayerSettings.params.cellSize, 6);
    });
});


it('preserves imported frame zero and media through undo', () => {
    const e = CompositorEngine.createHeadless(1,1);
    const l = e.getActiveLayer();
    e.initGifLayer(l,[{delayMs:100,rgba:Uint8ClampedArray.of(9,8,7,255)}]);
    l.movie = {filePath:'a.mp4'};
    e.recordHistory('Import');
    e.addLayer();
    e.undo();
    assert.equal(e.getActiveLayer().movie.filePath,'a.mp4');
    assert.equal(e.getActiveLayer().gif.frames[0].rgba[0],9);
});
it('serializes native operations against the same layer', async () => {
    const e = CompositorEngine.createHeadless(1,1);
    const l = e.getActiveLayer();
    e._rustBackend = () => ({});
    for (let i=0;i<2;i++) e._applyRustPixelOp(l,'increment',async (_,px) => {
        px[0]++; px[3]=255; return px;
    });
    await e._filterQueues.get(l);
    assert.equal(l.ctx.getImageData(0,0,1,1).data[0],2);
});
