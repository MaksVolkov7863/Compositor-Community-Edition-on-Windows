const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const JSZip = require('jszip');
const CompositorEngine = require('../src/engine.js');
const ProjectStore = require('../src/project-store.js');
const DocumentOperationQueue = require('../src/engine/operation-queue.js');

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

describe('P0 Project Round-Trips & Pending Edit Regressions', () => {
    test('buildCompPayload writes canonical macOS Swift keys alongside Windows aliases', async () => {
        const layerCanvas = CompositorEngine.createMockCanvas(16, 16);
        const maskCanvas = CompositorEngine.createMockCanvas(16, 16);
        const project = {
            uuid: '11111111-2222-4333-8444-555555555555',
            width: 32,
            height: 32,
            resolution: 72,
            activeLayerId: 'AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE',
            guides: { horizontal: [10], vertical: [20] },
            layers: [
                {
                    id: 'AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE',
                    name: 'Masked Subject',
                    visible: false,
                    opacity: 0.75,
                    blendMode: 'Multiply',
                    x: 4,
                    y: 6,
                    width: 16,
                    height: 16,
                    rotation: 0,
                    flipX: false,
                    flipY: false,
                    canvas: layerCanvas,
                    ctx: layerCanvas.getContext('2d'),
                    hasMask: true,
                    maskCanvas,
                    maskCtx: maskCanvas.getContext('2d'),
                    maskEnabled: false,
                    maskLinked: false,
                    maskPlacement: { origin: [14, 6], size: [16, 16], rotation: 0, flipX: false, flipY: false }
                }
            ]
        };

        const { manifest } = ProjectStore.buildCompPayload(project);
        // Canonical macOS Swift keys
        assert.equal(manifest.documentID, '11111111-2222-4333-8444-555555555555');
        assert.equal(manifest.width, 32);
        assert.equal(manifest.height, 32);
        assert.equal(manifest.activeLayerID, 'AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE');
        assert.equal(manifest.layers[0].id, 'AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE');
        assert.equal(manifest.layers[0].isVisible, false);
        assert.deepEqual(manifest.layers[0].transform.origin, [4, 6]);
        assert.deepEqual(manifest.layers[0].transform.size, [16, 16]);
        assert.equal(manifest.layers[0].transform.sampling, 'High quality');
        // Detached mask properties
        assert.equal(manifest.layers[0].maskEnabled, false);
        assert.equal(manifest.layers[0].maskLinked, false);
        assert.deepEqual(manifest.layers[0].maskPlacement, { origin: [14, 6], size: [16, 16], rotation: 0, flipX: false, flipY: false });

        const zipBase64 = await ProjectStore.serializeProject(project, JSZip);
        const restored = await ProjectStore.deserializeProject(zipBase64, JSZip);
        assert.equal(restored.uuid, '11111111-2222-4333-8444-555555555555');
        assert.equal(restored.layers.length, 1);
        assert.equal(restored.layers[0].visible, false);
        assert.equal(restored.layers[0].x, 4);
        assert.equal(restored.layers[0].y, 6);
        assert.equal(restored.layers[0].width, 16);
        assert.equal(restored.layers[0].height, 16);
        assert.equal(restored.layers[0].maskEnabled, false);
        assert.equal(restored.layers[0].maskLinked, false);
        assert.deepEqual(restored.layers[0].maskPlacement, { origin: [14, 6], size: [16, 16], rotation: 0, flipX: false, flipY: false });
    });

    test('Accepts v27 macOS GIF builds, preserves unknown metadata, and rejects v26', async () => {
        const macManifest = {
            format: 'com.compositor.project',
            version: 27,
            colorSpace: 'sRGB',
            documentID: '0C5E7A91-3B2D-4F6A-8E1C-9D0B7A6F5E4D',
            width: 640,
            height: 480,
            resolution: 144,
            activeLayerID: '6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F',
            macExtendedWorkspace: { inspectorWidth: 280 },
            layers: [
                {
                    id: '6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F',
                    name: 'Hidden Background',
                    isVisible: false,
                    opacity: 0.5,
                    blendMode: 'Screen',
                    macCustomTag: 'preserved',
                    transform: {
                        origin: [12, 34],
                        size: [320, 240],
                        rotation: 0,
                        flipX: false,
                        flipY: false,
                        sampling: 'Nearest'
                    }
                }
            ]
        };

        const zip = new JSZip();
        zip.file('manifest.json', JSON.stringify(macManifest));
        const base64 = await zip.generateAsync({ type: 'base64' });
        const restored = await ProjectStore.deserializeProject(base64, JSZip);

        assert.equal(restored.version, 27);
        assert.equal(restored.uuid, '0C5E7A91-3B2D-4F6A-8E1C-9D0B7A6F5E4D');
        assert.equal(restored.layers[0].x, 12);
        assert.equal(restored.layers[0].y, 34);
        assert.equal(restored.layers[0].width, 320);
        assert.equal(restored.layers[0].height, 240);
        assert.equal(restored.layers[0].sampling, 'Nearest');
        assert.equal(ProjectStore.hasUnsupportedMetadata(restored), true);

        // Re-serializing preserves unknown keys and source version
        const { manifest: resaved } = ProjectStore.buildCompPayload({ ...restored, sourceVersion: restored.version });
        assert.equal(resaved.version, 27);
        assert.deepEqual(resaved.macExtendedWorkspace, { inspectorWidth: 280 });
        assert.equal(resaved.layers[0].macCustomTag, 'preserved');

        // v26 must still be rejected
        const badZip = new JSZip();
        badZip.file('manifest.json', JSON.stringify({ ...macManifest, version: 26 }));
        const badBase64 = await badZip.generateAsync({ type: 'base64' });
        await assert.rejects(() => ProjectStore.deserializeProject(badBase64, JSZip), /Unsupported project format version/);
    });

    test('GIF layer serializes canonical macOS fields (sourceFile, selectedFrameIndex, frameOrder, timing, framePixels) and round-trips', async () => {
        const layerCanvas = CompositorEngine.createMockCanvas(4, 4);
        const f0 = new Uint8ClampedArray(4 * 4 * 4).fill(10);
        const f1 = new Uint8ClampedArray(4 * 4 * 4).fill(90);
        const f2 = new Uint8ClampedArray(4 * 4 * 4).fill(200);
        const project = {
            uuid: '22222222-2222-4222-8222-222222222222',
            width: 4,
            height: 4,
            resolution: 72,
            activeLayerId: 'GIF-LAYER-1',
            layers: [
                {
                    id: 'GIF-LAYER-1',
                    name: 'Animated Banner',
                    visible: true,
                    opacity: 1,
                    blendMode: 'Normal',
                    x: 0,
                    y: 0,
                    width: 4,
                    height: 4,
                    canvas: layerCanvas,
                    ctx: layerCanvas.getContext('2d'),
                    gif: {
                        activeFrame: 1,
                        loopCount: 0,
                        frames: [
                            { rgba: f0, delayMs: 40 },
                            { rgba: f1, delayMs: 120 },
                            { rgba: f2, delayMs: 250 }
                        ],
                        frameOrder: [
                            { index: 0, sourceIndex: 2 },
                            { index: 1, sourceIndex: 0 },
                            { index: 2, sourceIndex: 1 }
                        ]
                    }
                }
            ]
        };

        const { manifest, assets } = ProjectStore.buildCompPayload(project);
        const gifRec = manifest.layers[0].gif;
        assert.equal(gifRec.sourceFile, 'GIF-LAYER-1.gif');
        assert.equal(gifRec.selectedFrameIndex, 1);
        assert.equal(gifRec.framePixels.length, 3);
        assert.equal(gifRec.frameOrder.length, 3);
        assert.equal(gifRec.timing.mode, 'Frame delay');
        assert.equal(gifRec.timing.frameDelays[2].duration, 0.25);
        assert.ok(assets['GIF-LAYER-1.frame-0.png']);

        // Also test loading a pure macOS GIF manifest without legacy frameFiles
        const macOnlyManifest = {
            format: 'com.compositor.project',
            version: 25,
            documentID: project.uuid,
            width: 4,
            height: 4,
            layers: [{
                id: 'GIF-LAYER-1',
                name: 'Mac GIF',
                isVisible: true,
                transform: { origin: [0, 0], size: [4, 4], rotation: 0, flipX: false, flipY: false },
                imageFile: 'GIF-LAYER-1.png',
                gif: {
                    sourceFile: 'GIF-LAYER-1.gif',
                    selectedFrameIndex: 2,
                    framePixels: gifRec.framePixels,
                    frameOrder: gifRec.frameOrder,
                    timing: gifRec.timing
                }
            }]
        };
        const restored = await ProjectStore.reconstructFromManifest(macOnlyManifest, assets);
        assert.equal(restored.layers[0].gif.frames.length, 3);
        assert.equal(restored.layers[0].gif.activeFrame, 2);
        assert.equal(restored.layers[0].gif.frames[2].delayMs, 250);
    });

    test('Serialized async native pixel operations flush before Save and isolate tab switches', async () => {
        const engine = CompositorEngine.createHeadless(4, 4);
        const layerA = engine.getActiveLayer();

        let releaseFirst;
        const firstGate = new Promise(resolve => { releaseFirst = resolve; });
        const calls = [];
        engine.isHeadless = false;
        globalThis.window = {
            compositorRust: {
                opA: async (px) => {
                    calls.push('start-A');
                    await firstGate;
                    const out = new Uint8ClampedArray(px);
                    out[0] = 111;
                    calls.push('end-A');
                    return out;
                },
                opB: async (px) => {
                    calls.push('start-B');
                    const out = new Uint8ClampedArray(px);
                    assert.equal(out[0], 111, 'Second queued op must observe output of first op');
                    out[1] = 222;
                    calls.push('end-B');
                    return out;
                }
            }
        };

        try {
            assert.equal(engine._applyRustPixelOp(layerA, 'Op A', (rust, px) => rust.opA(px)), true);
            assert.equal(engine._applyRustPixelOp(layerA, 'Op B', (rust, px) => rust.opB(px)), true);
            releaseFirst();
            await engine.flushPendingOperations();

            assert.deepEqual(calls, ['start-A', 'end-A', 'start-B', 'end-B']);
            const result = layerA.ctx.getImageData(0, 0, 4, 4).data;
            assert.equal(result[0], 111);
            assert.equal(result[1], 222);

            // Simulate switching to another tab (new opQueue) while an operation is in flight
            let releaseStale;
            const staleGate = new Promise(resolve => { releaseStale = resolve; });
            const oldQueue = engine.opQueue;
            engine._applyRustPixelOp(layerA, 'Stale Op', async (rust, px) => {
                await staleGate;
                const out = new Uint8ClampedArray(px);
                out[2] = 77;
                return out;
            });
            // Tab switch swaps opQueue and layers
            engine.opQueue = new DocumentOperationQueue();
            releaseStale();
            await oldQueue.flush();
            // Stale completion must NOT mutate layerA or the new tab
            assert.equal(layerA.ctx.getImageData(0, 0, 4, 4).data[2], 0);
        } finally {
            delete globalThis.window;
            engine.isHeadless = true;
        }
    });
});
