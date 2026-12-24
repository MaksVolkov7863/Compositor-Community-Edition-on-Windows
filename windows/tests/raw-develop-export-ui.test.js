const { describe, it } = require('node:test');
const assert = require('assert');
const RawDevelopModal = require('../src/ui/raw-develop-modal');
const ExportAsModal = require('../src/ui/export-as-modal');

describe('Block 1.1: RawDevelopModal & ExportAsModal', () => {
    it('RawDevelopModal creates session from probe, clamps settings, and resets As Shot / All', () => {
        const session = RawDevelopModal.createSession({
            filePath: 'C:\\Photos\\IMG_0001.CR3',
            probe: {
                cameraModel: 'Canon EOS R5',
                width: 8192,
                height: 5464,
                canPrepare: true,
                defaultSettings: {
                    exposure: 0,
                    temperature: 5600,
                    tint: 8,
                    highlights: 0,
                    shadows: 0,
                    boost: 1,
                    asShotTemperature: 5600,
                    asShotTint: 8
                }
            }
        });
        assert.strictEqual(session.cameraModel, 'Canon EOS R5');
        assert.strictEqual(session.settings.temperature, 5600);

        RawDevelopModal.updateSetting(session, 'exposure', 12);
        assert.strictEqual(session.settings.exposure, 5);
        RawDevelopModal.updateSetting(session, 'temperature', 3200);
        RawDevelopModal.updateSetting(session, 'tint', -40);
        assert.strictEqual(session.settings.temperature, 3200);

        RawDevelopModal.resetToAsShot(session);
        assert.strictEqual(session.settings.temperature, 5600);
        assert.strictEqual(session.settings.tint, 8);
        assert.strictEqual(session.settings.exposure, 5);

        RawDevelopModal.resetAll(session);
        assert.strictEqual(session.settings.exposure, 0);
        assert.strictEqual(session.settings.temperature, 5600);
    });

    it('RawDevelopModal renders preview with previewLimit and cancels cleanly via releaseFn', async () => {
        const session = RawDevelopModal.createSession({ filePath: 'D:\\test.dng' });
        let lastOpts = null;
        const fakeDevelop = async (_path, _settings, opts) => {
            lastOpts = opts;
            return { success: true, width: 4, height: 2, rgba8: new Uint8Array(4 * 2 * 4).fill(200) };
        };
        const statusEl = { textContent: '' };
        const preview = await RawDevelopModal.renderPreview(session, fakeDevelop, null, statusEl);
        assert.strictEqual(preview.width, 4);
        assert.strictEqual(lastOpts.previewLimit, RawDevelopModal.PREVIEW_LIMIT);
        assert.strictEqual(lastOpts.includeDeep16, false);

        let released = null;
        await RawDevelopModal.cancelSession(session, async (p) => { released = p; });
        assert.strictEqual(released, 'D:\\test.dng');
        assert.strictEqual(session.closed, true);
    });

    it('ExportAsModal enforces CMYK rules, aspect-locked scaling, filename suffix, and size estimates', () => {
        const st = ExportAsModal.createState({
            baseName: 'Poster.comp',
            width: 2000,
            height: 1000,
            format: 'png',
            profiles: [
                { id: 'builtin:generic-cmyk', name: 'Generic CMYK Profile', builtin: true },
                { id: 'fogra39', name: 'Coated FOGRA39', builtin: false }
            ]
        });
        assert.strictEqual(st.baseName, 'Poster');
        assert.strictEqual(ExportAsModal.defaultFileName(st), 'Poster.png');

        ExportAsModal.setColorSpace(st, 'cmyk');
        assert.strictEqual(st.colorSpace, 'rgb'); // PNG does not support CMYK

        ExportAsModal.setFormat(st, 'tiff');
        ExportAsModal.setColorSpace(st, 'cmyk');
        assert.strictEqual(st.colorSpace, 'cmyk');
        assert.strictEqual(ExportAsModal.defaultFileName(st), 'Poster_CMYK.tif');

        ExportAsModal.setFormat(st, 'pdf');
        assert.strictEqual(st.colorSpace, 'cmyk');
        assert.strictEqual(ExportAsModal.defaultFileName(st), 'Poster_CMYK.pdf');

        ExportAsModal.setScale(st, 0.5);
        assert.strictEqual(st.width, 1000);
        assert.strictEqual(st.height, 500);

        ExportAsModal.setDimensions(st, { width: 500 });
        assert.strictEqual(st.height, 250);

        const bytes = ExportAsModal.estimateFileSizeBytes(st, 3);
        assert.ok(bytes > 10000);
        assert.ok(ExportAsModal.formatBytes(bytes).endsWith('KB') || ExportAsModal.formatBytes(bytes).endsWith('MB'));
    });
});
