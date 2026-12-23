const test = require('node:test');
const assert = require('node:assert/strict');
const { PSDReader, PSDFixture } = require('../src/psd-reader.js');

function buildArtboardBlock(left, top, right, bottom) {
    const parts = [];
    const u32 = (v) => { const b = Buffer.alloc(4); b.writeUInt32BE(v, 0); parts.push(b); };
    const key = (k) => { u32(k.length === 4 ? 0 : k.length); parts.push(Buffer.from(k, 'utf8')); };
    const f64 = (v) => { const b = Buffer.alloc(8); b.writeDoubleBE(v, 0); parts.push(b); };
    u32(16);
    u32(0); key('null'); u32(1);
    key('artboardRect'); parts.push(Buffer.from('Objc', 'utf8'));
    u32(0); key('classFloatRect'); u32(4);
    for (const [name, val] of [['Top ', top], ['Left', left], ['Btom', bottom], ['Rght', right]]) {
        key(name); parts.push(Buffer.from('doub', 'utf8')); f64(val);
    }
    return Buffer.concat(parts);
}

function buildArtboardPsdBuffer() {
    const specs = [
        { name: 'Loose', x: 0, y: 90, w: 10, h: 10 },
        { name: '</Layer group>', x: 0, y: 0, w: 0, h: 0, lsct: 3 },
        { name: 'Red', x: 10, y: 20, w: 30, h: 40 },
        { name: 'Phone', x: 0, y: 0, w: 0, h: 0, lsct: 1, artb: buildArtboardBlock(0, 0, 80, 60) },
        { name: '</Layer group>', x: 0, y: 0, w: 0, h: 0, lsct: 3 },
        { name: 'Blue', x: 130, y: 10, w: 20, h: 20 },
        { name: 'Tablet', x: 0, y: 0, w: 0, h: 0, lsct: 1, artb: buildArtboardBlock(120, 0, 180, 50) }
    ];

    const records = [];
    for (const s of specs) {
        const extraParts = [];
        extraParts.push(Buffer.alloc(4)); // mask len = 0
        extraParts.push(Buffer.alloc(4)); // blend ranges len = 0
        const nameBuf = Buffer.from(s.name, 'utf8');
        const pad4 = (4 - ((1 + nameBuf.length) % 4)) % 4;
        extraParts.push(Buffer.concat([Buffer.from([nameBuf.length]), nameBuf, Buffer.alloc(pad4)]));
        if (s.lsct !== undefined) {
            const lsctBuf = Buffer.alloc(16);
            lsctBuf.write('8BIMlsct', 0, 'utf8');
            lsctBuf.writeUInt32BE(4, 8);
            lsctBuf.writeUInt32BE(s.lsct, 12);
            extraParts.push(lsctBuf);
        }
        if (s.artb) {
            const hdr = Buffer.alloc(12);
            hdr.write('8BIMartb', 0, 'utf8');
            hdr.writeUInt32BE(s.artb.length, 8);
            extraParts.push(hdr, s.artb);
            if (s.artb.length % 2 !== 0) extraParts.push(Buffer.alloc(1));
        }
        const extra = Buffer.concat(extraParts);

        const rec = Buffer.alloc(18 + 3 * 6 + 12 + 4);
        let p = 0;
        rec.writeInt32BE(s.y, p); p += 4;
        rec.writeInt32BE(s.x, p); p += 4;
        rec.writeInt32BE(s.y + s.h, p); p += 4;
        rec.writeInt32BE(s.x + s.w, p); p += 4;
        rec.writeUInt16BE(3, p); p += 2;
        for (let c = 0; c < 3; c++) {
            rec.writeInt16BE(c, p); p += 2;
            rec.writeUInt32BE(2, p); p += 4;
        }
        rec.write('8BIMnorm', p, 'utf8'); p += 8;
        rec.writeUInt8(255, p++);
        rec.writeUInt8(0, p++);
        rec.writeUInt8(0, p++);
        rec.writeUInt8(0, p++);
        rec.writeUInt32BE(extra.length, p);
        records.push(rec, extra);
    }

    const recBuf = Buffer.concat(records);
    const chanData = Buffer.alloc(specs.length * 3 * 2);
    const layerInfoLen = 2 + recBuf.length + chanData.length;
    const layerInfoHdr = Buffer.alloc(6);
    layerInfoHdr.writeUInt32BE(layerInfoLen, 0);
    layerInfoHdr.writeInt16BE(specs.length, 4);
    const layerSectionBody = Buffer.concat([layerInfoHdr, recBuf, chanData]);
    const layerSectionLen = Buffer.alloc(4);
    layerSectionLen.writeUInt32BE(layerSectionBody.length, 0);

    const header = Buffer.alloc(26);
    header.write('8BPS', 0, 'utf8');
    header.writeUInt16BE(1, 4);
    header.writeUInt16BE(3, 12);
    header.writeUInt32BE(100, 14);
    header.writeUInt32BE(200, 18);
    header.writeUInt16BE(8, 22);
    header.writeUInt16BE(3, 24);

    return Buffer.concat([
        header,
        Buffer.alloc(4), // color mode
        Buffer.alloc(4), // image resources
        layerSectionLen,
        layerSectionBody,
        Buffer.alloc(2)  // composite raw header
    ]);
}

// Upstream PSDArtboardTests.eachArtboardOpensAsADocumentInATabOfItsOwn
test('each PSD artboard opens as its own document tab with shifted layer coordinates and no loose layers', () => {
    const parsed = PSDReader.read(buildArtboardPsdBuffer());
    const boards = PSDReader.artboards(parsed);
    assert.ok(boards);
    assert.deepEqual(boards.map(b => b.name), ['Phone', 'Tablet']);

    const tabs = PSDReader.splitArtboardDocuments(parsed);
    assert.equal(tabs.length, 2);

    const [phone, tablet] = tabs;
    assert.equal(phone.title, 'Phone');
    assert.equal(phone.width, 80);
    assert.equal(phone.height, 60);
    assert.deepEqual(phone.layers.map(l => l.name), ['Red']);
    assert.equal(phone.layers[0].x, 10);
    assert.equal(phone.layers[0].y, 20);

    assert.equal(tablet.title, 'Tablet');
    assert.equal(tablet.width, 60);
    assert.equal(tablet.height, 50);
    assert.deepEqual(tablet.layers.map(l => l.name), ['Blue']);
    assert.equal(tablet.layers[0].x, 10);
    assert.equal(tablet.layers[0].y, 10);
});

// Upstream PSDArtboardTests.aFileWithoutArtboardsStillOpensAsOneCanvas
test('a PSD without artboards returns null artboards and opens as a single canvas', () => {
    const buf = PSDFixture.data({
        width: 4,
        height: 4,
        resolution: 72,
        layers: [{ name: 'Only', bounds: { x: 0, y: 0, width: 4, height: 4 } }]
    });
    const parsed = PSDReader.read(buf);
    assert.equal(PSDReader.artboards(parsed), null);
    assert.equal(PSDReader.splitArtboardDocuments(parsed), null);
    assert.deepEqual(parsed.layers.map(l => l.name), ['Only']);
});
