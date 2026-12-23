const test = require('node:test');
const assert = require('node:assert/strict');
const FontMenuFaces = require('../src/ui/font-menu-faces.js');

const SAMPLE_FAMILY_MAP = FontMenuFaces.buildFamilyMap([
    { postscriptName: 'Helvetica', family: 'Helvetica', style: 'Regular', weight: 400, italic: false },
    { postscriptName: 'Helvetica-Bold', family: 'Helvetica', style: 'Bold', weight: 700, italic: false },
    { postscriptName: 'Helvetica-Oblique', family: 'Helvetica', style: 'Oblique', weight: 400, italic: true },
    { postscriptName: 'Helvetica-BoldOblique', family: 'Helvetica', style: 'Bold Oblique', weight: 700, italic: true },
    { postscriptName: 'Rockwell-Regular', family: 'Rockwell', style: 'Regular', weight: 400, italic: false },
    { postscriptName: 'Rockwell-Bold', family: 'Rockwell', style: 'Bold', weight: 700, italic: false },
    { postscriptName: 'Rockwell-Italic', family: 'Rockwell', style: 'Italic', weight: 400, italic: true },
    { postscriptName: 'Rockwell-BoldItalic', family: 'Rockwell', style: 'Bold Italic', weight: 700, italic: true },
    { postscriptName: 'TimesNewRomanPSMT', family: 'Times New Roman', style: 'Regular', weight: 400, italic: false },
    { postscriptName: 'TimesNewRomanPS-BoldMT', family: 'Times New Roman', style: 'Bold', weight: 700, italic: false },
    { postscriptName: 'SegoeUI', family: 'Segoe UI', style: 'Regular', weight: 400, italic: false },
    { postscriptName: 'SegoeUI-Bold', family: 'Segoe UI', style: 'Bold', weight: 700, italic: false }
]);

// Case 1 (upstream FontMenuFacesTests.listsTheReportedFacesSortedWithTheOneInUse)
test('lists reported faces sorted with in-use uninstalled font preserved and empty ignored', () => {
    const names = FontMenuFaces.names({
        available: ['Courier', 'Avenir-Book'],
        inUse: ['', '   ', 'NotInstalled-Regular'],
        familyMap: SAMPLE_FAMILY_MAP
    });
    assert.deepEqual(names, ['Avenir-Book', 'Courier', 'NotInstalled-Regular']);
});

// Case 2 (upstream FontMenuFacesTests.aFaceInUseBringsItsFamily)
test('a face in use brings all sibling faces of its family sorted', () => {
    const names = FontMenuFaces.names({
        available: [],
        inUse: ['Helvetica-Bold'],
        familyMap: SAMPLE_FAMILY_MAP
    });
    assert.ok(names.includes('Helvetica'));
    assert.ok(names.includes('Helvetica-Oblique'));
    assert.ok(names.includes('Helvetica-Bold'));
    assert.deepEqual(names, [...names].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)));
});

// Case 3 (upstream FontMenuFacesTests.searchMatchesEveryWordInAnyCase)
test('search matches every whitespace-separated word in any case', () => {
    assert.equal(FontMenuFaces.matches('Rockwell-Bold', 'rock bold'), true);
    assert.equal(FontMenuFaces.matches('Rockwell-Bold', 'BOLD'), true);
    assert.equal(FontMenuFaces.matches('Rockwell-Bold', 'bold rock'), true);
    assert.equal(FontMenuFaces.matches('Rockwell-Regular', 'rock bold'), false);
    assert.equal(FontMenuFaces.matches('Anything', '  '), true);
    assert.equal(FontMenuFaces.matches('Anything', ''), true);
});

// Case 4 (upstream FontMenuFacesTests.searchFindsAFamilyByItsTypedName)
test('search finds a family by its typed name even with trailing style words', () => {
    assert.ok(FontMenuFaces.family(SAMPLE_FAMILY_MAP, 'helvetica').includes('Helvetica-Bold'));
    assert.ok(FontMenuFaces.family(SAMPLE_FAMILY_MAP, 'helvetica bold').includes('Helvetica-Bold'));
    assert.ok(FontMenuFaces.family(SAMPLE_FAMILY_MAP, 'times new roman bold').includes('TimesNewRomanPS-BoldMT'));
    assert.deepEqual(FontMenuFaces.family(SAMPLE_FAMILY_MAP, 'no such family zz'), []);
    assert.deepEqual(FontMenuFaces.family(SAMPLE_FAMILY_MAP, ''), []);
});

// Case 5 (upstream FontMenuFacesTests.aFamilyMacOSDoesNotListStillOffersItsFaces)
test('a family omitted from available list still offers all its faces when one face is in use', () => {
    const availableWithoutRockwell = ['Arial', 'Courier', 'SegoeUI'];
    const names = FontMenuFaces.names({
        available: availableWithoutRockwell,
        inUse: ['Rockwell-Regular'],
        familyMap: SAMPLE_FAMILY_MAP
    });
    assert.ok(names.includes('Rockwell-Bold'));
    assert.ok(names.includes('Rockwell-Italic'));
    assert.ok(names.includes('Rockwell-BoldItalic'));
});

test('search merges family hits and narrows by all query words', () => {
    const hits = FontMenuFaces.search({
        available: ['Arial', 'SegoeUI'],
        inUse: [],
        familyMap: SAMPLE_FAMILY_MAP,
        query: 'helvetica bold'
    });
    assert.ok(hits.includes('Helvetica-Bold'));
    assert.ok(hits.includes('Helvetica-BoldOblique'));
    assert.ok(!hits.includes('Helvetica'));
});

test('collectInUse extracts fonts from toolSettings and liveText layers/runs', () => {
    const used = FontMenuFaces.collectInUse({
        toolSettings: { type: { font: 'SegoeUI-Bold' } },
        layers: [
            { liveText: { font: 'Avenir-Book', runs: [{ font: 'NotInstalled-Italic' }] } }
        ]
    });
    assert.deepEqual(used, ['SegoeUI-Bold', 'Avenir-Book', 'NotInstalled-Italic']);
});
