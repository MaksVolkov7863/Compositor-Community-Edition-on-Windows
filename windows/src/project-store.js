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

    /**
     * Packs the current project state into a .comp package (ZIP format)
     * Uses v9 for legacy layers and v25 for multimedia and filters.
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
     * Supports manifest versions 1 through 25.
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
        if (isNaN(version) || version < 1 || version > 25) {
            throw new Error(`Unsupported project format version: ${manifest.version}. This app supports versions 1–25.`);
        }

        const width = manifest.dimensions ? manifest.dimensions.width : manifest.width;
        const height = manifest.dimensions ? manifest.dimensions.height : manifest.height;

        const project = {
            uuid: manifest.uuid || manifest.documentID || this.generateUUID(),
            version: version,
            width: width,
            height: height,
            resolution: manifest.resolution || 72,
            activeLayerId: manifest.activeLayerUUID || manifest.activeLayerID,
            guides: { horizontal: [], vertical: [] },
            layers: []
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

        const readFrame = key => zip.file("images/" + key)?.async("base64");
        const layersList = manifest.layers || [];
        for (const record of layersList) {
            const layerTransform = record.transform || {};
            const layerWidth = layerTransform.width || project.width;
            const layerHeight = layerTransform.height || project.height;

            const layer = {
                id: record.uuid || record.id,
                name: record.name,
                visible: record.visible !== undefined ? record.visible : (record.isVisible !== false),
                opacity: record.opacity !== undefined ? record.opacity : 1.0,
                blendMode: record.blendMode || "Normal",
                x: layerTransform.x !== undefined ? layerTransform.x : (layerTransform.origin?.x || 0),
                y: layerTransform.y !== undefined ? layerTransform.y : (layerTransform.origin?.y || 0),
                width: layerWidth,
                height: layerHeight,
                rotation: layerTransform.rotation || 0,
                flipX: !!layerTransform.flipX,
                flipY: !!layerTransform.flipY,
                isGroup: !!record.isGroup,
                parentId: record.parentID || record.parentId || null,
                maskSourceId: record.maskSourceID || record.maskSourceId || null,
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
                movie: record.movie || null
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
                    boxSize: record.text.boxSize || null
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
     */
    static buildCompPayload(project) {
        const manifest = {
            format: "com.compositor.project",
            version: 9,
            colorSpace: "sRGB",
            uuid: project.uuid || this.generateUUID(),
            dimensions: { width: project.width, height: project.height },
            resolution: project.resolution || 72,
            activeLayerUUID: project.activeLayerId || null,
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
            const record = {
                uuid: layer.id,
                name: layer.name,
                visible: layer.visible !== false,
                opacity: layer.opacity !== undefined ? layer.opacity : 1.0,
                blendMode: layer.blendMode || "Normal",
                transform: {
                    x: layer.x || 0,
                    y: layer.y || 0,
                    width: layer.width,
                    height: layer.height,
                    rotation: layer.rotation || 0,
                    flipX: !!layer.flipX,
                    flipY: !!layer.flipY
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
                    manifest.version = 25;
                }
            }
            if (layer.isFilterLayer || layer.movie || layer.gif) manifest.version = 25;
            if (layer.isFilterLayer) record.filterLayerSettings = layer.filterLayerSettings;
            if (layer.movie) record.movie = layer.movie;
            if (layer.gif) {
                const { frames, activeFrame, loopCount } = layer.gif;
                const frameFiles = frames.map((frame, i) => {
                    const key = layer.id + '.' + i + '.rgba';
                    const bytes = i === activeFrame && layer.ctx
                        ? layer.ctx.getImageData(0, 0, layer.width, layer.height).data : frame.rgba;
                    if (bytes.length !== layer.width * layer.height * 4) throw new Error('GIF frame dimensions changed');
                    let binary = '';
                    for (let j = 0; j < bytes.length; j += 32768) {
                        binary += String.fromCharCode(...bytes.subarray(j, j + 32768));
                    }
                    assets[key] = btoa(binary);
                    return key;
                });
                record.gif = { activeFrame, loopCount, frameFiles, delaysMs: frames.map(f => f.delayMs) };
            }
            manifest.layers.push(record);
        }
        return { manifest, assets };
    }

    /**
     * Reconstructs an in-memory project from native Rust `comp_load` `{ manifest, assets }`.
     */
    static async reconstructFromManifest(manifest, assets = {}) {
        const width = manifest.dimensions ? manifest.dimensions.width : manifest.width;
        const height = manifest.dimensions ? manifest.dimensions.height : manifest.height;
        const project = {
            uuid: manifest.uuid || manifest.documentID || this.generateUUID(),
            version: manifest.version,
            width,
            height,
            resolution: manifest.resolution || 72,
            activeLayerId: manifest.activeLayerUUID || manifest.activeLayerID,
            guides: { horizontal: [], vertical: [] },
            layers: []
        };
        if (Array.isArray(manifest.guides)) {
            for (const g of manifest.guides) {
                if (g.axis === 'horizontal') project.guides.horizontal.push(g.position);
                else if (g.axis === 'vertical') project.guides.vertical.push(g.position);
            }
        }
        const readFrame = key => assets[key];
        for (const record of manifest.layers || []) {
            const t = record.transform || {};
            const layerWidth = t.width || project.width;
            const layerHeight = t.height || project.height;
            const layer = {
                id: record.uuid || record.id,
                name: record.name,
                visible: record.visible !== undefined ? record.visible : (record.isVisible !== false),
                opacity: record.opacity !== undefined ? record.opacity : 1.0,
                blendMode: record.blendMode || "Normal",
                x: t.x !== undefined ? t.x : 0,
                y: t.y !== undefined ? t.y : 0,
                width: layerWidth,
                height: layerHeight,
                rotation: t.rotation || 0,
                flipX: !!t.flipX,
                flipY: !!t.flipY,
                isGroup: !!record.isGroup,
                parentId: record.parentID || record.parentId || null,
                maskSourceId: record.maskSourceID || record.maskSourceId || null,
                hasMask: !!record.maskFile,
                maskEnabled: record.maskEnabled !== false,
                maskLinked: record.maskLinked !== false,
                maskPlacement: record.maskPlacement ?? null,
                adjustment: record.adjustment || null,
                shape: record.shape || null,
                shapeType: record.shape ? record.shape.kind : null,
                shapeCornerRadius: record.shape ? (record.shape.cornerRadius || 0) : 0,
                effects: record.effects || null
            };
            if (record.text) {
                layer.liveText = {
                    content: record.text.content || 'Text',
                    font: record.text.fontName || 'Segoe UI',
                    fontSize: record.text.fontSize || 48,
                    alignment: record.text.alignment || 'left',
                    tracking: record.text.tracking || 0,
                    leading: record.text.leading || 0,
                    boxSize: record.text.boxSize || null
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
            for (const key of gif.frameFiles || []) {
                const data = await readFrame(key);
                if (!data) throw new Error('Missing GIF frame');
                const raw = atob(data);
                if (raw.length !== layer.width * layer.height * 4) throw new Error('Invalid GIF frame size');
                const rgba = new Uint8ClampedArray(raw.length);
                for (let i = 0; i < raw.length; i++) rgba[i] = raw.charCodeAt(i);
                frames.push({ rgba, delayMs: Number(gif.delaysMs?.[frames.length]) || 100 });
            }
            if (!frames.length && layer.ctx) {
                frames.push({ rgba: layer.ctx.getImageData(0, 0, layer.width, layer.height).data, delayMs: 100 });
            }
            if (frames.length) layer.gif = { ...gif, frames, activeFrame: Math.min(frames.length - 1, Math.max(0, gif.activeFrame | 0)) };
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
