const test = require('node:test');
const assert = require('node:assert/strict');
const CMYKProofing = require('../src/ui/cmyk-proofing.js');

test('CMYKProofing initializes with built-in Generic CMYK Profile and selects installed profiles', () => {
    const state = CMYKProofing.createState();
    assert.equal(state.proofColors, false);
    assert.equal(state.gamutWarning, false);
    assert.equal(state.profileName, 'Generic CMYK Profile');

    CMYKProofing.setProfiles(state, [
        { id: 'builtin:generic-cmyk', name: 'Generic CMYK Profile', path: null, builtin: true },
        { id: 'C:\\Windows\\System32\\spool\\drivers\\color\\CoatedFOGRA39.icc', name: 'Coated FOGRA39', path: 'C:\\Windows\\System32\\spool\\drivers\\color\\CoatedFOGRA39.icc', builtin: false }
    ]);
    assert.equal(state.profiles.length, 2);

    assert.equal(CMYKProofing.selectProfile(state, 'Coated FOGRA39'), true);
    assert.equal(state.profileName, 'Coated FOGRA39');
    assert.ok(state.profileId.endsWith('CoatedFOGRA39.icc'));
});

test('opening a CMYK PSD adopts its embedded ICC profile for proofing and export', () => {
    const state = CMYKProofing.createState();
    assert.equal(CMYKProofing.adoptFromOpenedPsd(state, { colorMode: 3, cmykProfileName: null }), false);
    assert.equal(state.profileName, 'Generic CMYK Profile');

    assert.equal(CMYKProofing.adoptFromOpenedPsd(state, { colorMode: 4, cmykProfileName: 'US Web Coated (SWOP) v2' }), true);
    assert.equal(state.profileName, 'US Web Coated (SWOP) v2');
});

test('CMYK export options validate supported formats (tiff, jpeg, pdf) and clamp parameters', () => {
    const rgba = new Uint8Array(4 * 4 * 4);
    const tiffOpts = CMYKProofing.buildExportOptions('tiff', { rgba, width: 4, height: 4, dpi: 300 });
    assert.equal(tiffOpts.format, 'tiff');
    assert.equal(tiffOpts.dpi, 300);

    const jpgOpts = CMYKProofing.buildExportOptions('JPEG', { rgba, width: 4, height: 4, quality: 150 });
    assert.equal(jpgOpts.format, 'jpeg');
    assert.equal(jpgOpts.quality, 100);

    const pdfOpts = CMYKProofing.buildExportOptions('pdf', { rgba, width: 4, height: 4, profileId: 'custom' });
    assert.equal(pdfOpts.format, 'pdf');
    assert.equal(pdfOpts.profileId, 'custom');

    assert.throws(() => CMYKProofing.buildExportOptions('gif', { rgba, width: 4, height: 4 }));
});
