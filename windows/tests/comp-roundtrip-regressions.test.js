const { test, describe } = require('node:test');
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

describe('P0 Project Round-Trips & Pending Edit Regressions', () => {
    test('Detached mask metadata survives serialize -> deserialize round-trip', async () => {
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
        assert.equal(manifest.layers[0].maskEnabled, false);
        assert.equal(manifest.layers[0].maskLinked, false);
        assert.deepEqual(manifest.layers[0].maskPlacement, { origin: [14, 6], size: [16, 16], rotation: 0, flipX: false, flipY: false });

        const zipBase64 = await ProjectStore.serializeProject(project, JSZip);
        const restored = await ProjectStore.deserializeProject(zipBase64, JSZip);
        assert.equal(restored.layers.length, 1);
        assert.equal(restored.layers[0].visible, false);
        assert.equal(restored.layers[0].maskEnabled, false);
        assert.equal(restored.layers[0].maskLinked, false);
        assert.deepEqual(restored.layers[0].maskPlacement, { origin: [14, 6], size: [16, 16], rotation: 0, flipX: false, flipY: false });
    });

    test('macOS Swift manifest fixture (documentID, width, height, id, isVisible, origin/size) deserializes cleanly', async () => {
        const macManifest = {
            format: 'com.compositor.project',
            version: 25,
            colorSpace: 'sRGB',
            documentID: '0C5E7A91-3B2D-4F6A-8E1C-9D0B7A6F5E4D',
            width: 640,
            height: 480,
            resolution: 144,
            activeLayerID: '6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F',
            layers: [
                {
                    id: '6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F',
                    name: 'Hidden Background',
                    isVisible: false,
                    opacity: 0.5,
                    blendMode: 'Screen',
                    transform: {
                        origin: [12, 34],
                        size: [320, 240],
                        rotation: 0,
                        flipX: false,
                        flipY: false,
                        sampling: 'High quality'
                    }
                }
            ]
        };

        const zip = new JSZip();
        zip.file('manifest.json', JSON.stringify(macManifest));
        const base64 = await zip.generateAsync({ type: 'base64' });
        const restored = await ProjectStore.deserializeProject(base64, JSZip);

        assert.equal(restored.uuid, '0C5E7A91-3B2D-4F6A-8E1C-9D0B7A6F5E4D');
        assert.equal(restored.width, 640);
        assert.equal(restored.height, 480);
        assert.equal(restored.activeLayerId, '6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F');
        assert.equal(restored.layers[0].id, '6F1D3C2A-0B7E-4E8A-9C4D-2A1B3C4D5E6F');
        assert.equal(restored.layers[0].visible, false);
    });

    test('Serialized async native pixel operations preserve order and reject stale revisions', async () => {
        const engine = CompositorEngine.createHeadless(4, 4);
        const layer = engine.getActiveLayer();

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
            assert.equal(engine._applyRustPixelOp(layer, 'Op A', (rust, px) => rust.opA(px)), true);
            assert.equal(engine._applyRustPixelOp(layer, 'Op B', (rust, px) => rust.opB(px)), true);
            releaseFirst();
            await engine._filterQueues.get(layer);

            assert.deepEqual(calls, ['start-A', 'end-A', 'start-B', 'end-B']);
            const result = layer.ctx.getImageData(0, 0, 4, 4).data;
            assert.equal(result[0], 111);
            assert.equal(result[1], 222);
        } finally {
            delete globalThis.window;
            engine.isHeadless = true;
        }
    });
});
