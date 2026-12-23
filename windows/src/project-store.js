let mockCanvasFactory = null;
if (typeof require !== 'undefined') {
    try {
        const engine = require('./engine.js');
        if (engine && engine.createMockCanvas) {
            mockCanvasFactory = engine.createMockCanvas;
        }
    } catch (_) {}
}

class ProjectStore {
    static createCanvas(w, h) {
        if (typeof document !== 'undefined' && document.createElement) {
            const canvas = document.createElement('canvas');
            canvas.width = w;
            canvas.height = h;
            return canvas;
        }
        if (mockCanvasFactory) {
            return mockCanvasFactory(w, h);
        }
        // Minimal fallback canvas
        return {
            width: w,
            height: h,
            getContext: () => ({
                drawImage: () => {},
                fillRect: () => {},
                clearRect: () => {},
                getImageData: () => ({ data: new Uint8ClampedArray(w * h * 4), width: w, height: h }),
                putImageData: () => {}
            }),
            toDataURL: () => 'data:image/png;base64,'
        };
    }

    static generateUUID() {
        return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, function(c) {
            const r = Math.random() * 16 | 0, v = c === 'x' ? r : (r & 0x3 | 0x8);
            return v.toString(16);
        });
    }

    static isSupportedVersion(version) {
        return Number.isInteger(version) && ((version >= 1 && version <= 25) || version === 27);
    }

    static KNOWN_MANIFEST_KEYS = new Set([
        'format', 'version', 'colorSpace', 'uuid', 'documentID', 'dimensions', 'width', 'height',
        'resolution', 'activeLayerUUID', 'activeLayerID', 'guides', 'layers'
    ]);

    static KNOWN_LAYER_KEYS = new Set([
        'uuid', 'id', 'name', 'visible', 'isVisible', 'opacity', 'blendMode', 'transform',
        'isGroup', 'parentID', 'parentId', 'maskSourceID', 'maskSourceId', 'imageFile',
        'maskFile', 'maskEnabled', 'maskLinked', 'maskPlacement', 'adjustment', 'shape',
        'text', 'effects', 'filterLayerSettings', 'gif', 'movie'
    ]);

    static extractUnknownFields(obj, knownKeys) {
        if (!obj || typeof obj !== 'object') return null;
        let extra = null;
        for (const [k, v] of Object.entries(obj)) {
            if (!knownKeys.has(k)) {
                if (!extra) extra = {};
                extra[k] = v;
            }
        }
        return extra;
    }

    static hasUnsupportedMetadata(project) {
        if (!project) return false;
        if (project.hasUnsupportedMetadata) return true;
        if (project.extraMetadata && Object.keys(project.extraMetadata).length > 0) return true;
        return (project.layers || []).some(l =>
            (l._extra && Object.keys(l._extra).length > 0) ||
            (typeof l.imageFile === 'string' && l.imageFile.toLowerCase().endsWith('.exr'))
        );
    }

    static resolveTransform(t, fallbackWidth, fallbackHeight) {
        const tr = t || {};
        const ox = Array.isArray(tr.origin) ? tr.origin[0] : (tr.x !== undefined ? tr.x : (tr.origin?.x ?? 0));
        const oy = Array.isArray(tr.origin) ? tr.origin[1] : (tr.y !== undefined ? tr.y : (tr.origin?.y ?? 0));
        const sw = Array.isArray(tr.size) ? tr.size[0] : (tr.width || tr.size?.width || fallbackWidth);
        const sh = Array.isArray(tr.size) ? tr.size[1] : (tr.height || tr.size?.height || fallbackHeight);
        return {
            x: Number.isFinite(ox) ? ox : 0,
            y: Number.isFinite(oy) ? oy : 0,
            width: Number.isFinite(sw) && sw > 0 ? sw : fallbackWidth,
            height: Number.isFinite(sh) && sh > 0 ? sh : fallbackHeight,
            rotation: Number.isFinite(tr.rotation) ? tr.rotation : 0,
            flipX: !!tr.flipX,
            flipY: !!tr.flipY,
            sampling: tr.sampling || 'High quality'
        };
    }

    /**
     * Packs the current project state into a .comp package (ZIP format)
     * Uses v9 for legacy layers and v25/v27 for multimedia and filters.
     */
    static async serializeProject(project, JSZip) {
        const zip = new JSZip();
        const imagesFolder = zip.folder("images");

        const { manifest, assets } = this.buildCompPayload(project);
        for (const [key, data] of Object.entries(assets)) {
            imagesFolder.file(key, data, { base64: true });
        }
        zip.file("manifest.json", JSON.stringify(manifest, null, 2));
        const content = await zip.generateAsync({ type: "base64", compression: "DEFLATE" });
        return content;
    }

    /**
     * Unpacks a .comp package and reconstructs the document and layers.
     * Supports manifest versions 1 through 25 and 27 (macOS GIF builds).
     */
    static async deserializeProject(base64Zip, JSZip) {
        const zip = await JSZip.loadAsync(base64Zip, { base64: true });
        const manifestFile = zip.file("manifest.json");
        if (!manifestFile) {
            throw new Error("Invalid Compositor file: missing manifest.json");
        }

        const manifestText = await manifestFile.async("string");
        const manifest = JSON.parse(manifestText);

        if (manifest.format !== "com.compositor.project") {
            throw new Error(`Invalid Compositor project format: ${manifest.format}`);
        }

        const version = typeof manifest.version === 'number' ? manifest.version : parseInt(manifest.version, 10);
        if (!this.isSupportedVersion(version)) {
            throw new Error(`Unsupported project format version: ${manifest.version}. This app supports versions 1–25 and 27.`);
        }

        const width = manifest.width ?? manifest.dimensions?.width;
        const height = manifest.height ?? manifest.dimensions?.height;
        const extraMetadata = this.extractUnknownFields(manifest, this.KNOWN_MANIFEST_KEYS);

        const project = {
            uuid: manifest.documentID || manifest.uuid || this.generateUUID(),
            version: version,
            width: width,
            height: height,
            resolution: manifest.resolution || 72,
            activeLayerId: manifest.activeLayerID || manifest.activeLayerUUID || null,
            guides: { horizontal: [], vertical: [] },
            layers: [],
            extraMetadata,
            hasUnsupportedMetadata: !!extraMetadata
        };

        // Restore alignment guides if present (manifest v8+)
        if (Array.isArray(manifest.guides)) {
            for (const g of manifest.guides) {
                if (g.axis === 'horizontal') {
                    project.guides.horizontal.push(g.position);
                } else if (g.axis === 'vertical') {
                    project.guides.vertical.push(g.position);
                }
            }
        }

        const readFrame = key => (zip.file("images/" + key) || zip.file(key))?.async("base64");
        const layersList = manifest.layers || [];
        for (const record of layersList) {
            const tr = this.resolveTransform(record.transform, project.width, project.height);
            const layerExtra = this.extractUnknownFields(record, this.KNOWN_LAYER_KEYS);
            if (layerExtra || (typeof record.imageFile === 'string' && record.imageFile.toLowerCase().endsWith('.exr'))) {
                project.hasUnsupportedMetadata = true;
            }

            const layer = {
                id: record.id || record.uuid,
                name: record.name,
                visible: record.isVisible !== undefined ? record.isVisible : (record.visible !== false),
                opacity: record.opacity !== undefined ? record.opacity : 1.0,
                blendMode: record.blendMode || "Normal",
                x: tr.x,
                y: tr.y,
                width: tr.width,
                height: tr.height,
                rotation: tr.rotation,
                flipX: tr.flipX,
                flipY: tr.flipY,
                sampling: tr.sampling,
                isGroup: !!record.isGroup,
                parentId: record.parentID || record.parentId || null,
                maskSourceId: record.maskSourceID || record.maskSourceId || null,
                imageFile: record.imageFile || null,
                hasMask: !!record.maskFile,
                maskEnabled: record.maskEnabled !== false,
                maskLinked: record.maskLinked !== false,
                maskPlacement: record.maskPlacement ?? null,
                adjustment: record.adjustment || null,
                shape: record.shape || null,
                shapeType: record.shape ? record.shape.kind : null,
                shapeCornerRadius: record.shape ? (record.shape.cornerRadius || 0) : 0,
                effects: record.effects || null,
                isFilterLayer: !!record.filterLayerSettings,
                filterLayerSettings: record.filterLayerSettings || null,
                gif: null,
                movie: record.movie || null,
                _extra: layerExtra
            };

            // Reconstruct text style
            if (record.text) {
                layer.liveText = {
                    content: record.text.content || 'Text',
                    font: record.text.fontName || 'Segoe UI',
                    fontSize: record.text.fontSize || 48,
                    alignment: record.text.alignment || 'left',
                    tracking: record.text.tracking || 0,
                    leading: record.text.leading || 0,
                    boxSize: record.text.boxSize || null,
                    colorRuns: record.text.colorRuns || null,
                    fontRuns: record.text.fontRuns || null
                };
            }

            // Reconstruct layer canvas from PNG asset
            if (record.imageFile) {
                const imgFile = zip.file(`images/${record.imageFile}`) || zip.file(record.imageFile);
                if (imgFile) {
                    const imgBase64 = await imgFile.async("base64");
                    const img = await this.loadImage(`data:image/png;base64,${imgBase64}`);
                    const canvas = this.createCanvas(layer.width, layer.height);
                    const ctx = canvas.getContext('2d');
                    ctx.drawImage(img, 0, 0, layer.width, layer.height);
                    layer.canvas = canvas;
                    layer.ctx = ctx;
                }
            } else if (!layer.isGroup) {
                // Blank layer
                const canvas = this.createCanvas(layer.width, layer.height);
                layer.canvas = canvas;
                layer.ctx = canvas.getContext('2d');
            }

            // Reconstruct mask canvas
            if (record.maskFile) {
                const maskFile = zip.file(`images/${record.maskFile}`) || zip.file(record.maskFile);
                if (maskFile) {
                    const maskBase64 = await maskFile.async("base64");
                    const maskImg = await this.loadImage(`data:image/png;base64,${maskBase64}`);
                    const maskCanvas = this.createCanvas(layer.width, layer.height);
                    const maskCtx = maskCanvas.getContext('2d');
                    maskCtx.drawImage(maskImg, 0, 0, layer.width, layer.height);
                    layer.maskCanvas = maskCanvas;
                    layer.maskCtx = maskCtx;
                }
            }

            await this.restoreMedia(layer, record, readFrame);
            project.layers.push(layer);
        }

        return project;
    }

    /**
     * Builds `{ manifest, assets }` (base64 PNGs) for native Rust `compositor-format` saving.
     * Writes canonical macOS Swift keys (`documentID`, `width`, `height`, `activeLayerID`,
     * `id`, `isVisible`, `transform.origin`, `transform.size`, `transform.sampling`)
     * alongside legacy Windows aliases so Mac <-> Windows interchange works seamlessly.
     */
    static buildCompPayload(project) {
        const docId = project.uuid || project.documentID || this.generateUUID();
        const activeId = project.activeLayerId || null;
        let version = 9;
        if (project.sourceVersion && this.isSupportedVersion(project.sourceVersion) && project.sourceVersion > version) {
            version = project.sourceVersion;
        }
        const manifest = {
            ...(project.extraMetadata || {}),
            format: "com.compositor.project",
            version,
            colorSpace: project.colorSpace || "sRGB",
            documentID: docId,
            uuid: docId,
            width: project.width,
            height: project.height,
            dimensions: { width: project.width, height: project.height },
            resolution: project.resolution || 72,
            activeLayerID: activeId,
            activeLayerUUID: activeId,
            layers: []
        };
        if (project.guides) {
            manifest.guides = [];
            if (Array.isArray(project.guides)) {
                manifest.guides = project.guides.map(g => ({
                    id: g.id || this.generateUUID(),
                    axis: g.axis,
                    position: g.position
                }));
            } else if (typeof project.guides === 'object') {
                for (const pos of project.guides.horizontal || []) {
                    manifest.guides.push({ id: this.generateUUID(), axis: 'horizontal', position: pos });
                }
                for (const pos of project.guides.vertical || []) {
                    manifest.guides.push({ id: this.generateUUID(), axis: 'vertical', position: pos });
                }
            }
        }
        const assets = {};
        for (const layer of project.layers) {
            const x = layer.x || 0;
            const y = layer.y || 0;
            const isVis = layer.visible !== false;
            const record = {
                ...(layer._extra || {}),
                id: layer.id,
                uuid: layer.id,
                name: layer.name,
                isVisible: isVis,
                visible: isVis,
                opacity: layer.opacity !== undefined ? layer.opacity : 1.0,
                blendMode: layer.blendMode || "Normal",
                transform: {
                    origin: [x, y],
                    size: [layer.width, layer.height],
                    x,
                    y,
                    width: layer.width,
                    height: layer.height,
                    rotation: layer.rotation || 0,
                    flipX: !!layer.flipX,
                    flipY: !!layer.flipY,
                    sampling: layer.sampling || 'High quality'
                }
            };
            if (layer.isGroup) record.isGroup = true;
            if (layer.parentId) record.parentID = layer.parentId;
            if (layer.maskSourceId) record.maskSourceID = layer.maskSourceId;
            if (layer.adjustment) record.adjustment = layer.adjustment;
            if (layer.shape || layer.shapeType) {
                record.shape = layer.shape || { kind: layer.shapeType || 'rectangle', cornerRadius: layer.shapeCornerRadius || 0 };
            }
            if (layer.liveText || layer.text) {
                const textObj = layer.liveText || layer.text;
                record.text = {
                    content: textObj.content || textObj.text || 'Text',
                    fontName: textObj.font || textObj.fontName || 'Segoe UI',
                    fontSize: textObj.fontSize || 48,
                    alignment: textObj.alignment || 'left',
                    tracking: textObj.tracking || 0,
                    leading: textObj.leading || 0,
                    boxSize: textObj.boxSize || null
                };
                if (textObj.colorRuns) record.text.colorRuns = textObj.colorRuns;
                if (textObj.fontRuns) record.text.fontRuns = textObj.fontRuns;
            }
            if (layer.effects && Object.keys(layer.effects).length > 0) record.effects = layer.effects;
            if (!layer.isGroup && layer.canvas) {
                const imageFilename = `${layer.id}.png`;
                assets[imageFilename] = layer.canvas.toDataURL('image/png').replace(/^data:image\/png;base64,/, '');
                record.imageFile = imageFilename;
            }
            if (layer.maskCanvas && layer.hasMask) {
                const maskFilename = `${layer.id}.mask.png`;
                assets[maskFilename] = layer.maskCanvas.toDataURL('image/png').replace(/^data:image\/png;base64,/, '');
                record.maskFile = maskFilename;
                record.maskEnabled = layer.maskEnabled !== false;
                if (layer.maskLinked === false || layer.maskPlacement) {
                    record.maskLinked = layer.maskLinked !== false;
                    if (layer.maskPlacement) record.maskPlacement = layer.maskPlacement;
                    if (manifest.version < 25) manifest.version = 25;
                }
            }
            if (layer.isFilterLayer || layer.movie || layer.gif) {
                if (manifest.version < 25) manifest.version = 25;
            }
            if (layer.isFilterLayer) record.filterLayerSettings = layer.filterLayerSettings;
            if (layer.movie) record.movie = layer.movie;
            if (layer.gif) {
                const { frames = [], activeFrame = 0, loopCount = 0 } = layer.gif;
                const sourceFile = layer.gif.sourceFile || `${layer.id}.gif`;
                if (layer.gif.sourceBytesBase64) {
                    assets[sourceFile] = layer.gif.sourceBytesBase64;
                }
                const frameFiles = [];
                const framePixels = [];
                const frameDelays = [];
                const frameOrder = layer.gif.frameOrder
                    ? layer.gif.frameOrder.slice()
                    : frames.map((_, i) => ({ index: i, sourceIndex: i }));

                for (let i = 0; i < frames.length; i++) {
                    const frame = frames[i];
                    const key = `${layer.id}.${i}.rgba`;
                    const bytes = i === activeFrame && layer.ctx
                        ? layer.ctx.getImageData(0, 0, layer.width, layer.height).data : frame.rgba;
                    if (bytes && bytes.length !== layer.width * layer.height * 4) {
                        throw new Error('GIF frame dimensions changed');
                    }
                    if (bytes) {
                        let binary = '';
                        for (let j = 0; j < bytes.length; j += 32768) {
                            binary += String.fromCharCode(...bytes.subarray(j, j + 32768));
                        }
                        assets[key] = btoa(binary);
                        frameFiles.push(key);
                        const pngKey = `${layer.id}.frame-${i}.png`;
                        const frameCanvas = this.createCanvas(layer.width, layer.height);
                        const fctx = frameCanvas.getContext('2d');
                        if (fctx.createImageData && fctx.putImageData) {
                            const imgData = fctx.createImageData(layer.width, layer.height);
                            imgData.data.set(bytes);
                            fctx.putImageData(imgData, 0, 0);
                        }
                        assets[pngKey] = frameCanvas.toDataURL('image/png').replace(/^data:image\/png;base64,/, '');
                        framePixels.push({ index: i, imageFile: pngKey });
                    }
                    const delaySec = Math.max(0.02, Math.min(655.35, (Number(frame.delayMs) || 100) / 1000));
                    frameDelays.push({ index: i, duration: delaySec });
                }

                const uniformDelay = frameDelays.length ? frameDelays[0].duration : 0.1;
                record.gif = {
                    // Canonical macOS ProjectGIFRecord fields
                    sourceFile,
                    selectedFrameIndex: activeFrame,
                    framePixels,
                    deletedFrameIndices: layer.gif.deletedFrameIndices || [],
                    frameOrder,
                    timing: layer.gif.timing || {
                        mode: 'Frame delay',
                        uniformDelay,
                        frameDelays
                    },
                    // Backward-compatible Windows fields
                    activeFrame,
                    loopCount,
                    frameFiles,
                    delaysMs: frames.map(f => Number(f.delayMs) || 100)
                };
                if (layer.gif.geometry) record.gif.geometry = layer.gif.geometry;
            }
            manifest.layers.push(record);
        }
        return { manifest, assets };
    }

    /**
     * Reconstructs an in-memory project from native Rust `comp_load` `{ manifest, assets }`.
     */
    static async reconstructFromManifest(manifest, assets = {}) {
        const version = typeof manifest.version === 'number' ? manifest.version : parseInt(manifest.version, 10);
        if (!this.isSupportedVersion(version)) {
            throw new Error(`Unsupported project format version: ${manifest.version}. This app supports versions 1–25 and 27.`);
        }
        const width = manifest.width ?? manifest.dimensions?.width;
        const height = manifest.height ?? manifest.dimensions?.height;
        const extraMetadata = this.extractUnknownFields(manifest, this.KNOWN_MANIFEST_KEYS);
        const project = {
            uuid: manifest.documentID || manifest.uuid || this.generateUUID(),
            version,
            width,
            height,
            resolution: manifest.resolution || 72,
            activeLayerId: manifest.activeLayerID || manifest.activeLayerUUID || null,
            guides: { horizontal: [], vertical: [] },
            layers: [],
            extraMetadata,
            hasUnsupportedMetadata: !!extraMetadata
        };
        if (Array.isArray(manifest.guides)) {
            for (const g of manifest.guides) {
                if (g.axis === 'horizontal') project.guides.horizontal.push(g.position);
                else if (g.axis === 'vertical') project.guides.vertical.push(g.position);
            }
        }
        const readFrame = key => assets[key];
        for (const record of manifest.layers || []) {
            const tr = this.resolveTransform(record.transform, project.width, project.height);
            const layerExtra = this.extractUnknownFields(record, this.KNOWN_LAYER_KEYS);
            if (layerExtra || (typeof record.imageFile === 'string' && record.imageFile.toLowerCase().endsWith('.exr'))) {
                project.hasUnsupportedMetadata = true;
            }
            const layer = {
                id: record.id || record.uuid,
                name: record.name,
                visible: record.isVisible !== undefined ? record.isVisible : (record.visible !== false),
                opacity: record.opacity !== undefined ? record.opacity : 1.0,
                blendMode: record.blendMode || "Normal",
                x: tr.x,
                y: tr.y,
                width: tr.width,
                height: tr.height,
                rotation: tr.rotation,
                flipX: tr.flipX,
                flipY: tr.flipY,
                sampling: tr.sampling,
                isGroup: !!record.isGroup,
                parentId: record.parentID || record.parentId || null,
                maskSourceId: record.maskSourceID || record.maskSourceId || null,
                imageFile: record.imageFile || null,
                hasMask: !!record.maskFile,
                maskEnabled: record.maskEnabled !== false,
                maskLinked: record.maskLinked !== false,
                maskPlacement: record.maskPlacement ?? null,
                adjustment: record.adjustment || null,
                shape: record.shape || null,
                shapeType: record.shape ? record.shape.kind : null,
                shapeCornerRadius: record.shape ? (record.shape.cornerRadius || 0) : 0,
                effects: record.effects || null,
                _extra: layerExtra
            };
            if (record.text) {
                layer.liveText = {
                    content: record.text.content || 'Text',
                    font: record.text.fontName || 'Segoe UI',
                    fontSize: record.text.fontSize || 48,
                    alignment: record.text.alignment || 'left',
                    tracking: record.text.tracking || 0,
                    leading: record.text.leading || 0,
                    boxSize: record.text.boxSize || null,
                    colorRuns: record.text.colorRuns || null,
                    fontRuns: record.text.fontRuns || null
                };
            }
            if (record.imageFile && assets[record.imageFile]) {
                const img = await this.loadImage(`data:image/png;base64,${assets[record.imageFile]}`);
                const canvas = this.createCanvas(layer.width, layer.height);
                const ctx = canvas.getContext('2d');
                ctx.drawImage(img, 0, 0, layer.width, layer.height);
                layer.canvas = canvas;
                layer.ctx = ctx;
            } else if (!layer.isGroup) {
                const canvas = this.createCanvas(layer.width, layer.height);
                layer.canvas = canvas;
                layer.ctx = canvas.getContext('2d');
            }
            if (record.maskFile && assets[record.maskFile]) {
                const maskImg = await this.loadImage(`data:image/png;base64,${assets[record.maskFile]}`);
                const maskCanvas = this.createCanvas(layer.width, layer.height);
                const maskCtx = maskCanvas.getContext('2d');
                maskCtx.drawImage(maskImg, 0, 0, layer.width, layer.height);
                layer.maskCanvas = maskCanvas;
                layer.maskCtx = maskCtx;
            }
            await this.restoreMedia(layer, record, readFrame);
            project.layers.push(layer);
        }
        return project;
    }

    static async restoreMedia(layer, record, readFrame) {
        layer.isFilterLayer = !!record.filterLayerSettings;
        layer.filterLayerSettings = record.filterLayerSettings || null;
        layer.movie = record.movie || null;
        if (record.gif) {
            const gif = record.gif;
            const frames = [];
            const delayMap = new Map();
            if (gif.timing && Array.isArray(gif.timing.frameDelays)) {
                for (const d of gif.timing.frameDelays) {
                    delayMap.set(d.index, Math.round(Number(d.duration) * 1000));
                }
            }
            const uniformDelayMs = gif.timing && Number.isFinite(gif.timing.uniformDelay)
                ? Math.round(gif.timing.uniformDelay * 1000)
                : 100;

            if (Array.isArray(gif.frameFiles) && gif.frameFiles.length > 0) {
                for (let idx = 0; idx < gif.frameFiles.length; idx++) {
                    const key = gif.frameFiles[idx];
                    const data = await readFrame(key);
                    if (!data) throw new Error('Missing GIF frame');
                    const raw = atob(data);
                    if (raw.length !== layer.width * layer.height * 4) throw new Error('Invalid GIF frame size');
                    const rgba = new Uint8ClampedArray(raw.length);
                    for (let i = 0; i < raw.length; i++) rgba[i] = raw.charCodeAt(i);
                    const delayMs = Number(gif.delaysMs?.[idx]) || delayMap.get(idx) || uniformDelayMs;
                    frames.push({ rgba, delayMs });
                }
            } else if (Array.isArray(gif.framePixels) && gif.framePixels.length > 0) {
                // macOS ProjectGIFRecord format: framePixels [{ index, imageFile }] + optional frameOrder/timing
                const orderedEntries = Array.isArray(gif.frameOrder) && gif.frameOrder.length > 0
                    ? gif.frameOrder.map(ref => ({
                        index: ref.index,
                        rec: gif.framePixels.find(fp => fp.index === ref.index || fp.index === ref.sourceIndex)
                    }))
                    : gif.framePixels.map(rec => ({ index: rec.index, rec }));

                for (const item of orderedEntries) {
                    const delayMs = delayMap.get(item.index) || uniformDelayMs;
                    if (item.rec && item.rec.imageFile) {
                        const data = await readFrame(item.rec.imageFile);
                        if (data) {
                            const img = await this.loadImage(`data:image/png;base64,${data}`);
                            const c = this.createCanvas(layer.width, layer.height);
                            const cctx = c.getContext('2d');
                            cctx.drawImage(img, 0, 0, layer.width, layer.height);
                            frames.push({ rgba: cctx.getImageData(0, 0, layer.width, layer.height).data, delayMs });
                            continue;
                        }
                    }
                    if (layer.ctx) {
                        frames.push({ rgba: new Uint8ClampedArray(layer.ctx.getImageData(0, 0, layer.width, layer.height).data), delayMs });
                    }
                }
            }

            let sourceBytesBase64 = null;
            if (gif.sourceFile) {
                sourceBytesBase64 = (await readFrame(gif.sourceFile)) || null;
            }
            if (!frames.length && layer.ctx) {
                frames.push({ rgba: layer.ctx.getImageData(0, 0, layer.width, layer.height).data, delayMs: uniformDelayMs });
            }
            if (frames.length) {
                const rawActive = gif.selectedFrameIndex !== undefined ? gif.selectedFrameIndex : (gif.activeFrame | 0);
                layer.gif = {
                    ...gif,
                    sourceBytesBase64,
                    frames,
                    activeFrame: Math.min(frames.length - 1, Math.max(0, rawActive))
                };
            }
        }
    }

    static loadImage(src) {
        return new Promise((resolve, reject) => {
            const img = new Image();
            img.onload = () => resolve(img);
            img.onerror = (e) => reject(new Error("Failed to load image asset: " + e));
            img.src = src;
        });
    }
}

if (typeof module !== 'undefined') {
    module.exports = ProjectStore;
}
