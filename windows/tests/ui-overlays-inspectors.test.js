const { describe, it } = require('node:test');
const assert = require('assert');
const LayerDistances = require('../src/ui/layer-distances');
const SampleRingOverlay = require('../src/ui/sample-ring-overlay');
const NumericScrub = require('../src/ui/numeric-scrub');
const TransformInspector = require('../src/ui/transform-inspector');
const PSDConversionSheet = require('../src/ui/psd-conversion-sheet');

describe('Block 1.3: LayerDistances, SampleRingOverlay, NumericScrub, TransformInspector, PSDConversionSheet', () => {
    it('LayerDistances measures inset distances to canvas edges and gap distances between sibling layers', () => {
        const src = { x: 100, y: 50, width: 200, height: 100 };
        const toCanvas = LayerDistances.computeDistances(src, null, { width: 800, height: 600 });
        const map = Object.fromEntries(toCanvas.segments.map(s => [s.kind, s.distance]));
        assert.strictEqual(map['inset-left'], 100);
        assert.strictEqual(map['inset-right'], 500);
        assert.strictEqual(map['inset-top'], 50);
        assert.strictEqual(map['inset-bottom'], 450);

        const target = { x: 360, y: 200, width: 100, height: 80 };
        const between = LayerDistances.computeDistances(src, target, { width: 800, height: 600 });
        const bmap = Object.fromEntries(between.segments.map(s => [s.kind, s.distance]));
        assert.strictEqual(bmap['gap-h'], 60);
        assert.strictEqual(bmap['gap-v'], 50);

        const layers = [
            { id: 'a', x: 100, y: 50, width: 200, height: 100, visible: true },
            { id: 'b', x: 360, y: 200, width: 100, height: 80, visible: true }
        ];
        const hit = LayerDistances.hitTestHoverLayer(layers, 'a', 400, 220);
        assert.strictEqual(hit.id, 'b');
    });

    it('SampleRingOverlay captures pixel neighborhood and computes exact HEX', () => {
        const w = 10, h = 10;
        const buf = new Uint8ClampedArray(w * h * 4);
        const setPx = (x, y, r, g, b, a = 255) => {
            const o = (y * w + x) * 4;
            buf[o] = r; buf[o + 1] = g; buf[o + 2] = b; buf[o + 3] = a;
        };
        setPx(4, 5, 0x12, 0xAB, 0xCD, 255);
        const fakeCtx = {
            getImageData: (rx, ry, rw, rh) => {
                const out = new Uint8ClampedArray(rw * rh * 4);
                for (let y = 0; y < rh; y++) {
                    for (let x = 0; x < rw; x++) {
                        const s = ((ry + y) * w + (rx + x)) * 4;
                        const d = (y * rw + x) * 4;
                        out.set(buf.subarray(s, s + 4), d);
                    }
                }
                return { data: out };
            }
        };
        const sample = SampleRingOverlay.sampleGridFromContext(fakeCtx, w, h, 4, 5, 2);
        assert.strictEqual(sample.size, 5);
        assert.strictEqual(sample.centerColor.hex, '#12ABCD');
    });

    it('NumericScrub scales step with Shift (10x) and Alt (0.1x) and clamps bounds', () => {
        assert.strictEqual(NumericScrub.computeScrubValue({ startValue: 10, deltaX: 20, step: 1, pixelsPerStep: 2 }), 20);
        assert.strictEqual(NumericScrub.computeScrubValue({ startValue: 10, deltaX: 20, step: 1, shiftKey: true, pixelsPerStep: 2 }), 110);
        assert.strictEqual(NumericScrub.computeScrubValue({ startValue: 10, deltaX: 20, step: 1, altKey: true, pixelsPerStep: 2 }), 11);
        assert.strictEqual(NumericScrub.computeScrubValue({ startValue: 95, deltaX: 50, step: 1, max: 100, pixelsPerStep: 2 }), 100);
    });

    it('TransformInspector reads and applies aspect-locked edits to active layer', () => {
        let historyLabel = null;
        const layer = { id: 'l1', x: 10, y: 20, width: 200, height: 100, rotation: 0, flipX: false, flipY: false };
        const fakeEngine = {
            getActiveLayer: () => layer,
            recordHistory: (l) => { historyLabel = l; },
            render: () => {},
            renderOverlay: () => {},
            notifyUI: () => {}
        };
        const before = TransformInspector.readLayerTransform(layer);
        assert.strictEqual(before.x, 10);
        assert.strictEqual(before.width, 200);

        TransformInspector.applyTransformEdit(fakeEngine, { x: 40, width: 400, rotation: 45, flipX: true }, { lockAspect: true });
        assert.strictEqual(layer.x, 40);
        assert.strictEqual(layer.width, 400);
        assert.strictEqual(layer.height, 200);
        assert.strictEqual(layer.flipX, true);
        assert.ok(Math.abs(layer.rotation - Math.PI / 4) < 1e-6);
        assert.strictEqual(historyLabel, 'Transform Layer');
    });

    it('PSDConversionSheet builds structured notes and detects actionable warnings', () => {
        const report = PSDConversionSheet.buildReport({
            width: 1920,
            height: 1080,
            colorMode: 4,
            cmykProfileName: 'Coated FOGRA39',
            conversionNotes: ['Pattern Fill layer rasterized'],
            layers: [{ name: 'Hero', isGroup: false, conversionNotes: ['Bevel & Emboss skipped'] }]
        }, { fileName: 'Ad.psd', artboardCount: 2 });
        assert.strictEqual(report.colorMode, 'CMYK');
        assert.strictEqual(report.layerCount, 1);
        assert.strictEqual(PSDConversionSheet.hasActionableWarnings(report), true);
        assert.strictEqual(report.notes.length, 4);
    });
});
