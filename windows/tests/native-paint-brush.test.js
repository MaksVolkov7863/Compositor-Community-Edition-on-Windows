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

describe('P1.1 Native Rust Brush & Eraser Vertical Slice', () => {
    test('Brush drag commits single Rust paintBrush call in layer-local coords, records 1 undo step, and survives save/reload', async () => {
        const engine = CompositorEngine.createHeadless(16, 16);
        const layer = engine.addLayer('Paint Layer', 8, 8);
        layer.x = 4;
        layer.y = 4;
        engine.currentTool = 'brush';
        engine.foregroundColor = '#ff3366';
        engine.toolSettings.brush = { size: 4, hardness: 100, opacity: 100, smoothing: 0 };

        const calls = [];
        engine.isHeadless = false;
        const prevRust = globalThis.window?.compositorRust;
        globalThis.window = globalThis.window || {};
        globalThis.window.compositorRust = {
            paintBrush: async (rgba, w, h, brush, mask) => {
                calls.push({ w, h, brush, mask });
                const out = new Uint8ClampedArray(rgba);
                // Simulate Rust painting the first point in layer-local coordinates
                const [lx, ly] = brush.points[0];
                const idx = (Math.floor(ly) * w + Math.floor(lx)) * 4;
                if (brush.erase) {
                    out[idx + 3] = 0;
                } else {
                    out[idx] = brush.color[0];
                    out[idx + 1] = brush.color[1];
                    out[idx + 2] = brush.color[2];
                    out[idx + 3] = 255;
                }
                return out;
            }
        };

        try {
            const historyBefore = engine.history.length;
            // Start drag at document (6, 7) -> layer-local (2, 3)
            engine.pointerDown(6, 7);
            // Layer must NOT have been mutated by JS before pointerUp
            assert.equal(layer.ctx.getImageData(0, 0, 8, 8).data[(3 * 8 + 2) * 4 + 3], 0);
            engine.pointerMove(9, 7);
            engine.pointerUp();
            await engine.flushPendingOperations();

            assert.equal(calls.length, 1);
            assert.equal(calls[0].w, 8);
            assert.equal(calls[0].h, 8);
            assert.equal(calls[0].brush.erase, false);
            assert.deepEqual(calls[0].brush.color, [255, 51, 102]);
            assert.deepEqual(calls[0].brush.points, [[2, 3], [5, 3]]);
            assert.equal(calls[0].brush.spacing, 0.2);

            // Exactly 1 history step recorded
            assert.equal(engine.history.length, historyBefore + 1);
            const px = layer.ctx.getImageData(0, 0, 8, 8).data;
            assert.equal(px[(3 * 8 + 2) * 4], 255);
            assert.equal(px[(3 * 8 + 2) * 4 + 3], 255);

            // Undo reverts stroke cleanly in 1 step
            engine.undo();
            const activeAfterUndo = engine.layers.find(l => l.id === layer.id);
            assert.equal(activeAfterUndo.ctx.getImageData(0, 0, 8, 8).data[(3 * 8 + 2) * 4 + 3], 0);

            // Redo restores stroke
            engine.redo();
            const activeAfterRedo = engine.layers.find(l => l.id === layer.id);
            assert.equal(activeAfterRedo.ctx.getImageData(0, 0, 8, 8).data[(3 * 8 + 2) * 4], 255);

            // Eraser stroke commits through Rust with erase=true
            engine.currentTool = 'eraser';
            engine.pointerDown(6, 7);
            engine.pointerUp();
            await engine.flushPendingOperations();
            assert.equal(calls.length, 2);
            assert.equal(calls[1].brush.erase, true);

            // Save project after flush succeeds cleanly
            const zipBase64 = await ProjectStore.serializeProject({
                uuid: '33333333-3333-4333-8333-333333333333',
                width: engine.width,
                height: engine.height,
                resolution: engine.resolution,
                activeLayerId: engine.activeLayerId,
                layers: engine.layers
            }, JSZip);
            const restored = await ProjectStore.deserializeProject(zipBase64, JSZip);
            assert.equal(restored.layers.length, engine.layers.length);
        } finally {
            globalThis.window.compositorRust = prevRust;
            engine.isHeadless = true;
        }
    });

    test('Active selection mask is projected into offset layer coordinates for native brush and filters', async () => {
        const engine = CompositorEngine.createHeadless(10, 10);
        const layer = engine.addLayer('Offset Layer', 4, 4);
        layer.x = 3;
        layer.y = 2;
        engine.setRectSelection(4, 3, 2, 2, false);

        const projected = engine._activeMaskForLayer(layer);
        assert.ok(projected instanceof Uint8Array);
        assert.equal(projected.length, 16);
        // Document (4,3) -> layer-local (1,1) should be selected (255); (0,0) -> doc (3,2) should be 0
        assert.equal(projected[0], 0);
        assert.equal(projected[1 * 4 + 1], 255);
        assert.equal(projected[2 * 4 + 2], 255);
        assert.equal(projected[3 * 4 + 3], 0);
    });

    test('pointerCancel clears pending native brush stroke without mutating pixels or history', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        engine.currentTool = 'brush';
        engine.isHeadless = false;
        const prevRust = globalThis.window?.compositorRust;
        globalThis.window = globalThis.window || {};
        globalThis.window.compositorRust = {
            paintBrush: async () => { throw new Error('must not be called after cancel'); }
        };
        try {
            const historyBefore = engine.history.length;
            engine.pointerDown(2, 2);
            engine.pointerMove(4, 4);
            engine.pointerCancel();
            assert.equal(engine._nativeBrushStroke, null);
            assert.equal(engine.isInteracting, false);
            assert.equal(engine.history.length, historyBefore);
        } finally {
            globalThis.window.compositorRust = prevRust;
            engine.isHeadless = true;
        }
    });

    test('pointerUp retains overlay preview stroke until async Rust paintBrush finishes (no flicker)', async () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        engine.currentTool = 'brush';
        engine.isHeadless = false;
        let resolveBrush = null;
        const prevRust = globalThis.window?.compositorRust;
        globalThis.window = globalThis.window || {};
        globalThis.window.compositorRust = {
            paintBrush: (px) => new Promise((resolve) => {
                resolveBrush = () => resolve(new Uint8ClampedArray(px));
            })
        };
        try {
            engine.pointerDown(1, 1);
            engine.pointerMove(5, 5);
            engine.pointerUp();
            // Stroke must stay in _pendingNativeBrushStrokes while Rust IPC is still in flight
            assert.equal(engine._nativeBrushStroke, null);
            assert.equal(engine._pendingNativeBrushStrokes.length, 1);

            // Let microtask queue reach paintBrush, then resolve it
            await new Promise(r => setTimeout(r, 10));
            assert.equal(typeof resolveBrush, 'function');
            resolveBrush();
            await new Promise(r => setTimeout(r, 20));
            assert.equal(engine._pendingNativeBrushStrokes.length, 0);
        } finally {
            globalThis.window.compositorRust = prevRust;
            engine.isHeadless = true;
        }
    });

    test('Pen, Pencil, Smudge, Shape, and Gradient render live overlay previews during pointerMove', () => {
        const engine = CompositorEngine.createHeadless(32, 32);
        let overlayCalls = 0;
        const origRenderOverlay = engine.renderOverlay.bind(engine);
        engine.renderOverlay = () => {
            overlayCalls += 1;
            origRenderOverlay();
        };

        for (const tool of ['pen', 'pencil', 'smudge', 'shape', 'gradient']) {
            overlayCalls = 0;
            engine.currentTool = tool;
            engine.pointerDown(4, 4);
            engine.pointerMove(16, 16);
            assert.ok(overlayCalls >= 1, `${tool} must trigger live overlay preview during pointerMove`);
            engine.pointerUp();
        }
    });

    test('Pen overlay preview applies start/end taper matching Rust apply_pen_stroke', () => {
        const engine = CompositorEngine.createHeadless(64, 64);
        const stampedRadii = [];
        const mockCtx = {
            save() {},
            restore() {},
            beginPath() {},
            moveTo() {},
            fill() {},
            arc(_x, _y, r) { stampedRadii.push(r); },
            createRadialGradient() { return { addColorStop() {} }; },
            set fillStyle(_v) {}
        };
        engine._drawOverlayStroke(mockCtx, {
            kind: 'pen',
            originX: 0,
            originY: 0,
            color: [0, 0, 0],
            radius: 10,
            hardness: 0.85,
            opacity: 1.0,
            taperStart: 0.25,
            taperEnd: 0.25,
            isEraser: false,
            points: [[0, 10, 1.0], [50, 10, 1.0], [100, 10, 1.0]]
        });
        assert.ok(stampedRadii.length >= 10, 'Pen stroke should stamp interpolated dabs');
        const firstR = stampedRadii[0];
        const midR = stampedRadii[Math.floor(stampedRadii.length / 2)];
        const lastR = stampedRadii[stampedRadii.length - 1];
        assert.ok(firstR < midR * 0.25, `Start must taper (got first=${firstR}, mid=${midR})`);
        assert.ok(lastR < midR * 0.25, `End must taper (got last=${lastR}, mid=${midR})`);
        assert.ok(Math.abs(midR - 10) < 0.01, `Middle must keep full radius 10 (got ${midR})`);
    });

    test('Soft Eraser preview uses radial gradient dabs matching Rust paint.rs', () => {
        const engine = CompositorEngine.createHeadless(32, 32);
        let gradCalls = 0;
        const mockCtx = {
            save() {},
            restore() {},
            beginPath() {},
            fill() {},
            arc() {},
            createRadialGradient() { gradCalls++; return { addColorStop() {} }; },
            set fillStyle(_v) {}
        };
        engine._drawOverlayStroke(mockCtx, {
            originX: 0,
            originY: 0,
            color: [255, 255, 255],
            radius: 12,
            hardness: 0.5,
            opacity: 1.0,
            isEraser: true,
            points: [[4, 4], [20, 4]]
        });
        assert.ok(gradCalls >= 2, 'Soft eraser preview must use radial gradient dabs');
    });

    test('Crop tool updates cropBox live during pointerMove and CursorManager pointer returns default', () => {
        const CursorManager = require('../src/cursor-manager.js');
        const cm = new CursorManager();
        cm.setTool('pointer');
        assert.equal(cm.currentCursor, 'default');

        const engine = CompositorEngine.createHeadless(100, 100);
        engine.currentTool = 'crop';
        engine.pointerDown(10, 20);
        engine.pointerMove(60, 70);
        assert.deepEqual(engine.cropBox, { x: 10, y: 20, width: 50, height: 50 });
        engine.pointerUp();
    });
});
