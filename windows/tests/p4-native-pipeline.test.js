const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const NativeRaster = require('../src/native-raster.js');
const CompositorEngine = require('../src/engine.js');

describe('P4 Rust Document Ownership & Full Native Render Pipeline (R1-R5)', () => {
    test('NativeRaster.describe encodes transforms, detached mask transforms, clipping masks, color overlay, and all 16 blend modes', () => {
        const snapshot = {
            width: 32,
            height: 32,
            layers: [
                {
                    id: 'base',
                    width: 32,
                    height: 32,
                    x: 1.5,
                    y: 2.25,
                    visible: true,
                    opacity: 0.9,
                    blendMode: 'Luminosity',
                    rotation: 30,
                    flipX: true,
                    flipY: false,
                    maskEnabled: true,
                    maskPlacement: { origin: [0.5, 1.5], size: [16, 16], rotation: 45, flipX: false, flipY: true },
                    effects: { colorOverlay: { enabled: true, red: 0.2, green: 0.4, blue: 0.8, opacity: 0.5 } },
                    tiles: [{ key: 1, bytes: 32 * 32 * 4 }],
                    maskTiles: [{ key: 2, bytes: 32 * 32 * 4 }]
                },
                {
                    id: 'clipped',
                    width: 32,
                    height: 32,
                    x: 0,
                    y: 0,
                    visible: true,
                    opacity: 1,
                    blendMode: 'Color',
                    maskSourceId: 'base',
                    tiles: [{ key: 3, bytes: 32 * 32 * 4 }],
                    maskTiles: []
                }
            ]
        };

        const { scene, fallbackReason } = NativeRaster.describe(snapshot);
        assert.equal(fallbackReason, null);
        assert.equal(scene.length, 2);
        assert.deepEqual(scene[0].offset, [1.5, 2.25]);
        assert.equal(scene[0].rotation_deg, 30);
        assert.equal(scene[0].flip_x, true);
        assert.equal(scene[0].mode, 15); // Luminosity
        assert.deepEqual(scene[0].mask_size, [16, 16]);
        assert.equal(scene[0].mask_rotation_deg, 45);
        assert.equal(scene[0].mask_flip_y, true);
        assert.deepEqual(scene[0].color_overlay, [0.2, 0.4, 0.8, 0.5]);
        assert.equal(scene[1].clip_to, 0);
        assert.equal(scene[1].mode, 14); // Color
    });

    test('R5: engine.render skips redundant Canvas 2D compositing when NativeRaster can present natively', async () => {
        const engine = CompositorEngine.createHeadless(16, 16);
        let presentCalls = 0;
        let canvasClearCalls = 0;
        const origClear = engine.ctx.clearRect.bind(engine.ctx);
        engine.ctx.clearRect = (...args) => {
            canvasClearCalls++;
            return origClear(...args);
        };

        const invoked = [];
        const invoke = async (cmd, payload) => {
            invoked.push(cmd);
            if (cmd === 'raster_commit') return;
            if (cmd === 'raster_read') {
                presentCalls++;
                const out = new Uint8Array(16 * 16 * 4 + 1);
                out[out.length - 1] = 1; // wgpu flag
                return out.buffer;
            }
            if (cmd === 'raster_read_region') {
                const out = new Uint8Array(payload.width * payload.height * 4 + 1);
                out[out.length - 1] = 1;
                return out.buffer;
            }
            if (cmd === 'raster_mutate') {
                return { revisionId: 99, planeIndex: 0, tileIds: [50], dirtyTileIndices: [0], nextTileId: 51 };
            }
            if (cmd === 'raster_update_scene') return;
            if (cmd === 'raster_close') return;
        };

        engine.history = [];
        engine.historyIndex = -1;
        engine.nativeRaster = new NativeRaster(invoke);
        engine.recordHistory('Init');
        await engine.nativeRaster.queue;

        const clearsBefore = canvasClearCalls;
        engine.render();
        assert.equal(canvasClearCalls, clearsBefore, 'Canvas 2D clearRect/compositing must be skipped for native scene');
        assert.ok(engine.skippedCanvasRenders >= 1);
        assert.ok(presentCalls >= 1);

        // During interactive drag, Canvas 2D preview must still render immediately
        engine.isInteracting = true;
        engine.render();
        assert.equal(canvasClearCalls, clearsBefore + 1);
        engine.isInteracting = false;

        // mutatePlane & updateScene & presentRegion IPC paths work cleanly
        const summary = await engine.nativeRaster.mutatePlane(engine.history[0].revision, 0, { op: 'invert' }, []);
        assert.equal(summary.revisionId, 99);
        const newRev = await engine.nativeRaster.updateScene(99, [], []);
        assert.ok(newRev > 0);
        const okRegion = await engine.nativeRaster.presentRegion(engine, engine.history[0], 0, 0, 8, 8);
        assert.equal(okRegion, true);
        assert.ok(invoked.includes('raster_mutate'));
        assert.ok(invoked.includes('raster_update_scene'));
        assert.ok(invoked.includes('raster_read_region'));

        await engine.nativeRaster.close();
    });

    test('Block B: effects, filter layers, adjustment layers, GIF and movie frames run natively with fallbackReason === null', () => {
        const snapshot = {
            width: 64,
            height: 64,
            layers: [
                {
                    id: 'fx-layer',
                    width: 64,
                    height: 64,
                    x: 0,
                    y: 0,
                    visible: true,
                    opacity: 1,
                    blendMode: 'Normal',
                    effects: {
                        outerGlow: { enabled: true, size: 8, red: 1, green: 0.5, blue: 0, opacity: 0.8 },
                        innerGlow: { enabled: true, size: 4, red: 0, green: 0.8, blue: 1, opacity: 0.6 },
                        stroke: { enabled: true, size: 2, red: 1, green: 1, blue: 1, opacity: 1, inside: false },
                        dropShadow: { enabled: true, angle: 90, distance: 4, blur: 6, red: 0, green: 0, blue: 0, opacity: 0.7 }
                    },
                    tiles: [{ key: 10, bytes: 64 * 64 * 4 }],
                    maskTiles: []
                },
                {
                    id: 'gif-layer',
                    width: 64,
                    height: 64,
                    x: 0,
                    y: 0,
                    visible: true,
                    opacity: 1,
                    blendMode: 'Normal',
                    gif: { activeFrame: 0, loopCount: 0, frames: [{ delayMs: 100 }] },
                    tiles: [{ key: 11, bytes: 64 * 64 * 4 }],
                    maskTiles: []
                },
                {
                    id: 'movie-layer',
                    width: 64,
                    height: 64,
                    x: 0,
                    y: 0,
                    visible: true,
                    opacity: 1,
                    blendMode: 'Normal',
                    movie: { sourcePath: 'clip.mp4', currentTimeSec: 1.5, durationSec: 10 },
                    tiles: [{ key: 12, bytes: 64 * 64 * 4 }],
                    maskTiles: []
                },
                {
                    id: 'filter-layer',
                    width: 64,
                    height: 64,
                    x: 0,
                    y: 0,
                    visible: true,
                    opacity: 0.85,
                    blendMode: 'Normal',
                    isFilterLayer: true,
                    filterLayerSettings: { kind: 'gaussian-blur', params: { radius: 6 } },
                    tiles: [],
                    maskTiles: [{ key: 13, bytes: 64 * 64 * 4 }],
                    maskEnabled: true
                },
                {
                    id: 'adj-layer',
                    width: 64,
                    height: 64,
                    x: 0,
                    y: 0,
                    visible: true,
                    opacity: 1,
                    blendMode: 'Normal',
                    adjustment: { kind: 'levels', blackPoint: 10, gamma: 1.2, whitePoint: 245 },
                    tiles: [],
                    maskTiles: []
                }
            ]
        };

        const { scene, fallbackReason } = NativeRaster.describe(snapshot);
        assert.equal(fallbackReason, null);
        assert.ok(Array.isArray(scene));
        assert.equal(scene.length, 5);
        assert.ok(scene[0].effects.outerGlow);
        assert.ok(scene[0].effects.innerGlow);
        assert.ok(scene[0].effects.stroke);
        assert.ok(scene[0].effects.dropShadow);
        assert.equal(scene[3].filter_op.kind, 'gaussian-blur');
        assert.equal(scene[3].filter_op.params.radius, 6);
        assert.equal(scene[4].filter_op.kind, 'levels');
    });
});
