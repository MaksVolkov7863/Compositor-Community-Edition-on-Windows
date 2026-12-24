const { describe, it } = require('node:test');
const assert = require('assert');
const PSDConversionSheet = require('../src/ui/psd-conversion-sheet');

describe('Block 4: Deep PSD Import (lfx2 Effects, TySh Text, vmsk/SoCo Vector)', () => {
    it('PSDConversionSheet preserves and surfaces layer-level lfx2/TySh/PtFl conversion notes', () => {
        const psd = {
            width: 1200,
            height: 800,
            colorMode: 3,
            layers: [
                {
                    name: 'Title',
                    isGroup: false,
                    fillOpacity: 0.85,
                    effects: {
                        dropShadow: { enabled: true, red: 0, green: 0, blue: 0, opacity: 0.75, angle: 120, distance: 8, blur: 12 },
                        outerGlow: { enabled: true, red: 1, green: 1, blue: 0.5, opacity: 0.6, size: 14 },
                        stroke: { enabled: true, red: 1, green: 0, blue: 0, opacity: 1, size: 3, position: 'outside' }
                    },
                    text: {
                        text: 'Привет Compositor',
                        fontName: 'SegoeUI-Bold',
                        fontSize: 48,
                        color: '#FFCC00',
                        alignment: 'center',
                        tracking: 20,
                        warped: false
                    },
                    conversionNotes: ["PSD layer effect 'Bevel & Emboss' is not natively supported"]
                },
                {
                    name: 'Shape Mask',
                    isGroup: false,
                    vectorMask: {
                        disabled: false,
                        inverted: false,
                        subpaths: [{ closed: true, knots: [{ anchorX: 100, anchorY: 100 }] }]
                    },
                    fillLayer: { type: 'solidColor', red: 0.2, green: 0.6, blue: 1.0, hex: '#3399FF' },
                    conversionNotes: []
                }
            ]
        };

        const report = PSDConversionSheet.buildReport(psd, { fileName: 'Hero.psd', artboardCount: 0 });
        assert.strictEqual(report.layerCount, 2);
        assert.strictEqual(PSDConversionSheet.hasActionableWarnings(report), true);
        assert.ok(report.notes.some(n => n.text.includes('Bevel & Emboss')));
    });
});
