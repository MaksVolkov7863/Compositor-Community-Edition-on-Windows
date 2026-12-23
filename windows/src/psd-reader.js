/**
 * PSDReader & PSDAdjustments - Photoshop PSD (8BPS) & PSB Large Document Binary Format Parser and Fixtures
 * 
 * Matches Swift PSDReader, PSDFixture & PSDAdjustments (Compositor/IO/PSD/*.swift)
 */

class PSDAdjustments {
    /**
     * Parses Levels adjustment payload ('levl')
     */
    static levels(buf) {
        if (!buf || buf.length < 20) return null;
        const buffer = Buffer.isBuffer(buf) ? buf : Buffer.from(buf);
        
        // 29 records of 5 16-bit integers: [inputBlack, inputWhite, outputBlack, outputWhite, gammaHundredths]
        const ranges = [];
        let offset = 0;
        for (let i = 0; i < 4; i++) {
            if (offset + 10 > buffer.length) break;
            const black = buffer.readUInt16BE(offset);
            const white = buffer.readUInt16BE(offset + 2);
            const outBlack = buffer.readUInt16BE(offset + 4);
            const outWhite = buffer.readUInt16BE(offset + 6);
            const gamma = buffer.readUInt16BE(offset + 8) / 100.0;
            offset += 10;
            ranges.push({
                black,
                white,
                outputBlack: outBlack,
                outputWhite: outWhite,
                gamma: gamma || 1.0
            });
        }

        return {
            type: 'levels',
            levels: {
                ranges
            }
        };
    }

    /**
     * Parses Hue/Saturation adjustment payload ('hue2' or 'hue ')
     */
    static hue(buf) {
        if (!buf || buf.length < 6) return null;
        const buffer = Buffer.isBuffer(buf) ? buf : Buffer.from(buf);

        const version = buffer.readUInt16BE(0);
        const colorize = buffer.readUInt8(2) === 1;

        const masterHue = buffer.readInt16BE(6);
        const masterSat = buffer.readInt16BE(8);
        const masterLight = buffer.readInt16BE(10);

        let redsAdj = { hue: 0, saturation: 0, lightness: 0 };
        let redsBand = null;

        if (buffer.length >= 26) {
            const fStart = buffer.readInt16BE(12);
            const rStart = buffer.readInt16BE(14);
            const rEnd = buffer.readInt16BE(16);
            const fEnd = buffer.readInt16BE(18);
            const rHue = buffer.readInt16BE(20);
            const rSat = buffer.readInt16BE(22);
            const rLight = buffer.readInt16BE(24);

            redsAdj = { hue: rHue, saturation: rSat, lightness: rLight };
            redsBand = { falloffStart: fStart, rangeStart: rStart, rangeEnd: rEnd, falloffEnd: fEnd };
        }

        return {
            type: 'hueSaturation',
            hsvSettings: {
                colorize,
                adjustments: {
                    master: { hue: masterHue, saturation: masterSat, lightness: masterLight },
                    reds: redsAdj
                },
                bands: {
                    reds: redsBand
                }
            }
        };
    }
}

class PSDReader {
    static get BLEND_KEYS() {
        return {
            'norm': 'Normal',
            'mul ': 'Multiply',
            'scrn': 'Screen',
            'over': 'Overlay',
            'dark': 'Darken',
            'lite': 'Lighten',
            'diff': 'Difference',
            'smud': 'Exclusion',
            'sLit': 'Soft Light',
            'hLit': 'Hard Light',
            'colr': 'Color',
            'lum ': 'Luminosity',
            'hue ': 'Hue',
            'sat ': 'Saturation'
        };
    }

    /**
     * Parses an 8BPS Photoshop document binary buffer (PSD or PSB)
     * @param {Buffer|Uint8Array} buf
     * @param {Object} [options] { remainingPixels, cropToCanvas }
     */
    static read(buf, options = {}) {
        const buffer = Buffer.isBuffer(buf) ? buf : Buffer.from(buf);
        if (buffer.length < 4) {
            throw new Error('Invalid PSD: File too small');
        }

        const signature = buffer.toString('utf8', 0, 4);
        if (signature !== '8BPS') {
            throw new Error(`Invalid PSD signature: expected 8BPS, got ${signature}`);
        }

        if (buffer.length < 26) {
            throw new Error('Invalid PSD: File too small for header');
        }

        const version = buffer.readUInt16BE(4);
        if (version !== 1 && version !== 2) {
            throw new Error(`Unsupported PSD version: ${version}`);
        }
        const isPSB = version === 2;

        const channels = buffer.readUInt16BE(12);
        const height = buffer.readUInt32BE(14);
        const width = buffer.readUInt32BE(18);
        const depth = buffer.readUInt16BE(22);
        const colorMode = buffer.readUInt16BE(24);

        let offset = 26;

        // Color Mode Data Section
        const colorModeLen = buffer.readUInt32BE(offset);
        offset += 4 + colorModeLen;

        // Image Resources Section
        let resolution = 72;
        if (offset + 4 <= buffer.length) {
            const resourcesLen = buffer.readUInt32BE(offset);
            offset += 4;
            const resEnd = offset + resourcesLen;
            while (offset + 12 <= resEnd && offset + 12 <= buffer.length) {
                const resSig = buffer.toString('utf8', offset, offset + 4);
                if (resSig !== '8BIM') break;
                const resID = buffer.readUInt16BE(offset + 4);
                offset += 6;
                // Pascal string name padded to even
                const nameLen = buffer.readUInt8(offset);
                offset += 1 + nameLen;
                if ((nameLen + 1) % 2 !== 0) offset++;
                if (offset + 4 > buffer.length) break;
                const dataSize = buffer.readUInt32BE(offset);
                offset += 4;
                if (resID === 0x03ED && dataSize >= 4) { // ResolutionInfo
                    resolution = buffer.readUInt16BE(offset);
                }
                offset += dataSize;
                if (dataSize % 2 !== 0) offset++;
            }
            offset = resEnd;
        }

        // Layer and Mask Information Section
        const layers = [];
        if (offset + (isPSB ? 8 : 4) <= buffer.length) {
            const layerSectionLen = isPSB ? Number(buffer.readBigUInt64BE(offset)) : buffer.readUInt32BE(offset);
            offset += (isPSB ? 8 : 4);
            const layerSectionEnd = offset + layerSectionLen;
            if (layerSectionLen >= (isPSB ? 8 : 4) && offset + (isPSB ? 8 : 4) <= buffer.length) {
                const layerInfoLen = isPSB ? Number(buffer.readBigUInt64BE(offset)) : buffer.readUInt32BE(offset);
                offset += (isPSB ? 8 : 4);
                if (layerInfoLen > 0 && offset + 2 <= buffer.length) {
                    const layerCount = Math.abs(buffer.readInt16BE(offset));
                    offset += 2;

                    for (let i = 0; i < layerCount; i++) {
                        if (offset + 34 > buffer.length) break;
                        const top = buffer.readInt32BE(offset);
                        const left = buffer.readInt32BE(offset + 4);
                        const bottom = buffer.readInt32BE(offset + 8);
                        const right = buffer.readInt32BE(offset + 12);
                        const numChannels = buffer.readUInt16BE(offset + 16);
                        offset += 18;

                        // Skip channel info: 2 ID + (isPSB ? 8 : 4) length
                        const chanLenSize = isPSB ? 8 : 4;
                        offset += numChannels * (2 + chanLenSize);

                        // Blend mode signature
                        const blendSig = buffer.toString('utf8', offset, offset + 4);
                        const blendKey = buffer.toString('utf8', offset + 4, offset + 8);
                        const opacity = buffer.readUInt8(offset + 8) / 255;
                        const clipping = buffer.readUInt8(offset + 9);
                        const flags = buffer.readUInt8(offset + 10);
                        const isVisible = (flags & 2) === 0; // bit 1: 0 = visible, 1 = hidden
                        offset += 12;

                        // Extra data
                        const extraLen = buffer.readUInt32BE(offset);
                        offset += 4;
                        const extraEnd = offset + extraLen;

                        // Layer Mask Data length
                        const maskLen = buffer.readUInt32BE(offset);
                        offset += 4 + maskLen;

                        // Layer Blending Ranges length
                        const blendRangeLen = buffer.readUInt32BE(offset);
                        offset += 4 + blendRangeLen;

                        // Layer Name: Pascal string
                        let layerName = `Layer ${i + 1}`;
                        if (offset < extraEnd) {
                            const nameByteLen = buffer.readUInt8(offset);
                            offset += 1;
                            if (nameByteLen > 0 && offset + nameByteLen <= buffer.length) {
                                layerName = buffer.toString('utf8', offset, offset + nameByteLen);
                                offset += nameByteLen;
                            }
                            if ((nameByteLen + 1) % 4 !== 0) {
                                offset += 4 - ((nameByteLen + 1) % 4);
                            }
                        }

                        // Check for Additional Layer Info records ('8BIM'/'8B64') in remaining extra data
                        let adjustment = null;
                        let artboardRect = null;
                        let sectionDivider = null;
                        while (offset + 12 <= extraEnd && offset + 12 <= buffer.length) {
                            const adjSig = buffer.toString('utf8', offset, offset + 4);
                            if (adjSig === '8BIM' || adjSig === '8B64') {
                                const adjKey = buffer.toString('utf8', offset + 4, offset + 8);
                                const adjLen = buffer.readUInt32BE(offset + 8);
                                offset += 12;
                                const adjData = buffer.slice(offset, offset + adjLen);
                                if (adjKey === 'levl') {
                                    adjustment = PSDAdjustments.levels(adjData);
                                } else if (adjKey === 'hue2' || adjKey === 'hue ') {
                                    adjustment = PSDAdjustments.hue(adjData);
                                } else if (adjKey === 'luni' && adjData.length >= 4) {
                                    const count = adjData.readUInt32BE(0);
                                    if (4 + count * 2 <= adjData.length) {
                                        let s = '';
                                        for (let ci = 0; ci < count; ci++) {
                                            const code = adjData.readUInt16BE(4 + ci * 2);
                                            if (code !== 0) s += String.fromCharCode(code);
                                        }
                                        if (s) layerName = s;
                                    }
                                } else if ((adjKey === 'lsct' || adjKey === 'lsdk') && adjData.length >= 4) {
                                    sectionDivider = adjData.readUInt32BE(0);
                                } else if (adjKey === 'artb' || adjKey === 'artd') {
                                    artboardRect = PSDReader.parseArtboardBlock(adjData);
                                }
                                offset += adjLen;
                                if (adjLen % 2 !== 0) offset++;
                            } else {
                                break;
                            }
                        }

                        offset = extraEnd;

                        let bounds = { x: left, y: top, width: Math.max(0, right - left), height: Math.max(0, bottom - top) };
                        let croppedToCanvas = false;

                        // Check remainingPixels / cropToCanvas budget
                        const remaining = options.remainingPixels !== undefined ? options.remainingPixels : Infinity;
                        const layerPixels = bounds.width * bounds.height;
                        if (layerPixels > remaining || options.cropToCanvas) {
                            croppedToCanvas = true;
                            const newX = Math.max(0, bounds.x);
                            const newY = Math.max(0, bounds.y);
                            const newW = Math.min(width - newX, bounds.width);
                            const newH = Math.min(height - newY, bounds.height);
                            bounds = { x: newX, y: newY, width: Math.max(0, newW), height: Math.max(0, newH) };
                        }

                        layers.push({
                            name: layerName,
                            bounds,
                            blendKey,
                            blendMode: PSDReader.BLEND_KEYS[blendKey] || 'Normal',
                            opacity: Math.max(0, Math.min(1, opacity)),
                            isVisible,
                            clipping: clipping === 1,
                            adjustment,
                            artboardRect,
                            sectionDivider,
                            isGroup: sectionDivider === 1 || sectionDivider === 2,
                            parentGroupIndex: null,
                            croppedToCanvas
                        });
                    }
                }
            }
            offset = layerSectionEnd;
        }

        // Resolve parent group hierarchy (PSD layer order is bottom-to-top)
        const groupStack = [];
        for (let idx = layers.length - 1; idx >= 0; idx--) {
            const div = layers[idx].sectionDivider;
            if (div === 1 || div === 2) {
                layers[idx].parentGroupIndex = groupStack.length ? groupStack[groupStack.length - 1] : null;
                groupStack.push(idx);
            } else if (div === 3) {
                layers[idx].parentGroupIndex = groupStack.length ? groupStack[groupStack.length - 1] : null;
                groupStack.pop();
            } else {
                layers[idx].parentGroupIndex = groupStack.length ? groupStack[groupStack.length - 1] : null;
            }
        }

        const doc = {
            signature,
            version,
            isPSB,
            channels,
            width,
            height,
            depth,
            colorMode,
            resolution,
            layers,
            imageDataOffset: offset
        };
        doc.artboards = PSDReader.artboards(doc);
        return doc;
    }

    /**
     * Parses a Photoshop `artb` / `artd` versioned descriptor block into `{ x, y, width, height }`.
     */
    static parseArtboardBlock(buf) {
        if (!buf || buf.length < 16) return null;
        const b = Buffer.isBuffer(buf) ? buf : Buffer.from(buf);
        if (b.readUInt32BE(0) !== 16) return null;
        let off = 4;
        const readU16Str = () => {
            if (off + 4 > b.length) return null;
            const n = b.readUInt32BE(off); off += 4;
            if (off + n * 2 > b.length) return null;
            off += n * 2;
            return true;
        };
        const readKey = () => {
            if (off + 4 > b.length) return null;
            const rawLen = b.readUInt32BE(off); off += 4;
            const len = rawLen === 0 ? 4 : rawLen;
            if (off + len > b.length) return null;
            const key = b.toString('utf8', off, off + len);
            off += len;
            return key;
        };
        if (!readU16Str() || readKey() === null || off + 4 > b.length) return null;
        const itemCount = b.readUInt32BE(off); off += 4;
        for (let i = 0; i < itemCount; i++) {
            const key = readKey();
            if (key === null || off + 4 > b.length) return null;
            const osType = b.toString('utf8', off, off + 4); off += 4;
            if (key === 'artboardRect' && (osType === 'Objc' || osType === 'GlbO')) {
                if (!readU16Str() || readKey() === null || off + 4 > b.length) return null;
                const count = b.readUInt32BE(off); off += 4;
                let top = null, left = null, bottom = null, right = null;
                for (let j = 0; j < count; j++) {
                    const fk = readKey();
                    if (fk === null || off + 4 > b.length) return null;
                    const ft = b.toString('utf8', off, off + 4); off += 4;
                    if (ft === 'doub' && off + 8 <= b.length) {
                        const val = b.readDoubleBE(off); off += 8;
                        if (fk === 'Top ') top = val;
                        else if (fk === 'Left') left = val;
                        else if (fk === 'Btom') bottom = val;
                        else if (fk === 'Rght') right = val;
                    } else {
                        return null;
                    }
                }
                if (top === null || left === null || bottom === null || right === null) return null;
                const w = Math.max(0, Math.round(right - left));
                const h = Math.max(0, Math.round(bottom - top));
                if (w === 0 || h === 0) return null;
                return { x: Math.round(left), y: Math.round(top), width: w, height: h };
            }
            // Minimal skipper for common preceding descriptor fields
            if (osType === 'doub') off += 8;
            else if (osType === 'long' || osType === 'comp') off += 4;
            else if (osType === 'bool') off += 1;
            else if (osType === 'UntF') off += 12;
            else if (osType === 'TEXT') { if (!readU16Str()) return null; }
            else if (osType === 'enum') { if (readKey() === null || readKey() === null) return null; }
            else return null;
        }
        return null;
    }

    /**
     * Extracts artboards in file order (bottom-to-top), returning `null` if none exist.
     */
    static artboards(psdDoc) {
        const layers = psdDoc?.layers || [];
        const boardIndices = [];
        for (let i = 0; i < layers.length; i++) {
            if (layers[i].artboardRect) boardIndices.push(i);
        }
        if (boardIndices.length === 0) return null;
        const boards = boardIndices.map(idx => ({
            name: layers[idx].name,
            bounds: { ...layers[idx].artboardRect },
            layerIndices: []
        }));
        for (let i = 0; i < layers.length; i++) {
            const l = layers[i];
            if (l.isGroup || l.sectionDivider === 3 || l.artboardRect) continue;
            let cur = l.parentGroupIndex;
            let hops = 0;
            while (cur !== null && cur !== undefined && hops < 64) {
                hops++;
                const pos = boardIndices.indexOf(cur);
                if (pos !== -1) {
                    boards[pos].layerIndices.push(i);
                    break;
                }
                cur = layers[cur]?.parentGroupIndex ?? null;
            }
        }
        return boards;
    }

    /**
     * Splits a decoded PSD payload (from Rust `decodePsdLayers` or `PSDReader.read`) into
     * per-artboard tab documents with layer coordinates translated relative to each artboard's origin.
     * Returns `null` when no artboards exist.
     */
    static splitArtboardDocuments(psd) {
        const boards = Array.isArray(psd?.artboards) && psd.artboards.length > 0
            ? psd.artboards
            : PSDReader.artboards(psd);
        if (!boards || boards.length === 0) return null;
        return boards.map(board => {
            const b = board.bounds;
            const layers = (board.layerIndices || []).map(idx => {
                const src = psd.layers[idx];
                const sx = src.x !== undefined ? src.x : (src.bounds?.x || 0);
                const sy = src.y !== undefined ? src.y : (src.bounds?.y || 0);
                const sw = src.width !== undefined ? src.width : (src.bounds?.width || 0);
                const sh = src.height !== undefined ? src.height : (src.bounds?.height || 0);
                return {
                    ...src,
                    x: sx - b.x,
                    y: sy - b.y,
                    width: sw,
                    height: sh,
                    bounds: { x: sx - b.x, y: sy - b.y, width: sw, height: sh }
                };
            });
            return {
                title: board.name,
                width: b.width,
                height: b.height,
                resolution: psd.resolution || 72,
                layers
            };
        });
    }

    /**
     * Decodes the flattened composite (the Image Data section every PSD/PSB carries) to RGBA.
     * 8-bit RGB and Grayscale, raw or PackBits (RLE); alpha from a fourth/second channel if present.
     */
    static composite(buf, doc = null) {
        const buffer = Buffer.isBuffer(buf) ? buf : Buffer.from(buf);
        doc = doc || PSDReader.read(buffer);
        const { width, height, channels, depth, colorMode, isPSB } = doc;
        if (depth !== 8) throw new Error(`Unsupported PSD bit depth: ${depth}`);
        if (colorMode !== 3 && colorMode !== 1) throw new Error(`Unsupported PSD color mode: ${colorMode}`);
        let offset = doc.imageDataOffset;
        if (offset + 2 > buffer.length) throw new Error('PSD has no composite image data');
        const compression = buffer.readUInt16BE(offset);
        offset += 2;
        const planeSize = width * height;
        const planes = [];
        if (compression === 0) {
            for (let c = 0; c < channels; c++) {
                planes.push(buffer.subarray(offset, offset + planeSize));
                offset += planeSize;
            }
        } else if (compression === 1) {
            const countSize = isPSB ? 4 : 2;
            const counts = [];
            for (let r = 0; r < channels * height; r++) {
                counts.push(isPSB ? buffer.readUInt32BE(offset) : buffer.readUInt16BE(offset));
                offset += countSize;
            }
            for (let c = 0; c < channels; c++) {
                const plane = new Uint8Array(planeSize);
                for (let row = 0; row < height; row++) {
                    const end = offset + counts[c * height + row];
                    let x = 0;
                    const base = row * width;
                    while (offset < end && x < width) {
                        const n = buffer.readInt8(offset++);
                        if (n >= 0) {
                            for (let k = 0; k <= n && x < width; k++) plane[base + x++] = buffer[offset++];
                        } else if (n !== -128) {
                            const v = buffer[offset++];
                            for (let k = 0; k < 1 - n && x < width; k++) plane[base + x++] = v;
                        }
                    }
                    offset = end;
                }
                planes.push(plane);
            }
        } else {
            throw new Error(`Unsupported PSD compression: ${compression}`);
        }
        const data = new Uint8ClampedArray(planeSize * 4);
        const gray = colorMode === 1;
        const alphaPlane = gray ? (channels > 1 ? planes[1] : null) : (channels > 3 ? planes[3] : null);
        for (let i = 0; i < planeSize; i++) {
            const j = i * 4;
            data[j] = planes[0][i];
            data[j + 1] = gray ? planes[0][i] : planes[1][i];
            data[j + 2] = gray ? planes[0][i] : planes[2][i];
            data[j + 3] = alphaPlane ? alphaPlane[i] : 255;
        }
        return { width, height, data };
    }

    /**
     * Converts parsed PSD document to Compositor Engine layers
     */
    static toCompositorLayers(psdDoc) {
        return psdDoc.layers.map((l, index) => ({
            id: `psd_layer_${index + 1}`,
            name: l.name,
            x: l.bounds.x,
            y: l.bounds.y,
            width: l.bounds.width,
            height: l.bounds.height,
            opacity: l.opacity,
            visible: l.isVisible,
            blendMode: l.blendMode,
            adjustment: l.adjustment || null
        }));
    }
}

/**
 * PSDFixture - Builder for valid 8BPS Photoshop binary buffers for tests
 */
class PSDFixture {
    static data(doc, options = {}) {
        const isPSB = typeof options === 'boolean' ? options : (options && (options.largeDocument || options.isPSB));
        const width = doc.width || 8;
        const height = doc.height || 8;
        const resolution = doc.resolution || 72;
        const layers = doc.layers || [];

        const parts = [];

        // 1. Header (26 bytes)
        const header = Buffer.alloc(26);
        header.write('8BPS', 0, 'utf8');
        header.writeUInt16BE(isPSB ? 2 : 1, 4); // version 1 (PSD) or 2 (PSB)
        header.fill(0, 6, 12);      // reserved 6 bytes
        header.writeUInt16BE(3, 12); // 3 channels (RGB)
        header.writeUInt32BE(height, 14);
        header.writeUInt32BE(width, 18);
        header.writeUInt16BE(8, 22); // 8-bit depth
        header.writeUInt16BE(3, 24); // ColorMode 3 = RGB
        parts.push(header);

        // 2. Color Mode Data Section (4 bytes: 0 length)
        const colorModeData = Buffer.alloc(4);
        colorModeData.writeUInt32BE(0, 0);
        parts.push(colorModeData);

        // 3. Image Resources Section (ResolutionInfo: ID 0x03ED = 1005)
        const resBlock = Buffer.alloc(16);
        resBlock.write('8BIM', 0, 'utf8');
        resBlock.writeUInt16BE(0x03ED, 4); // ResolutionInfo
        resBlock.writeUInt16BE(0, 6);       // Empty name (even padded)
        resBlock.writeUInt32BE(4, 8);       // 4 bytes payload
        resBlock.writeUInt16BE(resolution, 12);
        resBlock.writeUInt16BE(0, 14);

        const resSection = Buffer.alloc(4);
        resSection.writeUInt32BE(resBlock.length, 0);
        parts.push(resSection);
        parts.push(resBlock);

        // 4. Layer & Mask Information Section
        const chanLenBytes = isPSB ? 8 : 4;
        const layerRecordsBufs = [];

        for (let i = 0; i < layers.length; i++) {
            const l = layers[i];
            const bounds = l.bounds || { x: 0, y: 0, width, height };
            const top = bounds.y;
            const left = bounds.x;
            const bottom = bounds.y + bounds.height;
            const right = bounds.x + bounds.width;

            const nameBuf = Buffer.from(l.name || `Layer ${i + 1}`, 'utf8');
            const nameLen = Math.min(255, nameBuf.length);
            const namePaddedLen = 1 + nameLen + (4 - ((1 + nameLen) % 4)) % 4;
            const nameField = Buffer.alloc(namePaddedLen);
            nameField.writeUInt8(nameLen, 0);
            nameBuf.copy(nameField, 1, 0, nameLen);

            const extraLen = 4 + 4 + nameField.length; // mask (4) + blend ranges (4) + name
            const rec = Buffer.alloc(18 + (3 * (2 + chanLenBytes)) + 12 + 4 + extraLen);

            let p = 0;
            rec.writeInt32BE(top, p); p += 4;
            rec.writeInt32BE(left, p); p += 4;
            rec.writeInt32BE(bottom, p); p += 4;
            rec.writeInt32BE(right, p); p += 4;
            rec.writeUInt16BE(3, p); p += 2; // 3 channels

            // Channels: Red (0), Green (1), Blue (2)
            for (let c = 0; c < 3; c++) {
                rec.writeInt16BE(c, p); p += 2;
                if (isPSB) {
                    rec.writeBigUInt64BE(2n, p); p += 8;
                } else {
                    rec.writeUInt32BE(2, p); p += 4; // 2 bytes per channel (compression = 0)
                }
            }

            rec.write('8BIM', p, 'utf8'); p += 4;
            const key = (l.blendKey || 'norm').padEnd(4, ' ').slice(0, 4);
            rec.write(key, p, 'utf8'); p += 4;
            rec.writeUInt8(Math.round((l.opacity !== undefined ? l.opacity : 1.0) * 255), p); p += 1;
            rec.writeUInt8(0, p); p += 1; // clipping
            const flags = l.isVisible === false ? 2 : 0;
            rec.writeUInt8(flags, p); p += 1;
            rec.writeUInt8(0, p); p += 1; // filler

            rec.writeUInt32BE(extraLen, p); p += 4;
            rec.writeUInt32BE(0, p); p += 4; // mask len
            rec.writeUInt32BE(0, p); p += 4; // blend ranges len
            nameField.copy(rec, p);

            layerRecordsBufs.push(rec);
        }

        const layerRecordsData = Buffer.concat(layerRecordsBufs);
        const channelPayloads = Buffer.alloc(layers.length * 3 * 2);

        const layerInfoLen = 2 + layerRecordsData.length + channelPayloads.length;
        const layerInfoBuf = Buffer.alloc((isPSB ? 8 : 4) + 2);
        if (isPSB) {
            layerInfoBuf.writeBigUInt64BE(BigInt(layerInfoLen), 0);
            layerInfoBuf.writeInt16BE(layers.length, 8);
        } else {
            layerInfoBuf.writeUInt32BE(layerInfoLen, 0);
            layerInfoBuf.writeInt16BE(layers.length, 4);
        }

        const totalLayerSection = Buffer.concat([
            layerInfoBuf,
            layerRecordsData,
            channelPayloads
        ]);

        const layerSectionHeader = Buffer.alloc(isPSB ? 8 : 4);
        if (isPSB) {
            layerSectionHeader.writeBigUInt64BE(BigInt(totalLayerSection.length), 0);
        } else {
            layerSectionHeader.writeUInt32BE(totalLayerSection.length, 0);
        }
        parts.push(layerSectionHeader);
        parts.push(totalLayerSection);

        // 5. Image Data (composite)
        const imgDataHeader = Buffer.alloc(2);
        imgDataHeader.writeUInt16BE(0, 0); // raw compression
        parts.push(imgDataHeader);

        return Buffer.concat(parts);
    }
}

if (typeof globalThis !== 'undefined') {
    globalThis.PSDReader = PSDReader;
    globalThis.PSDFixture = PSDFixture;
    globalThis.PSDAdjustments = PSDAdjustments;
}

if (typeof module !== 'undefined' && module.exports) {
    module.exports = { PSDReader, PSDFixture, PSDAdjustments };
}
