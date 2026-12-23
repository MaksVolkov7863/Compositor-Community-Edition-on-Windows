/**
 * PdfImporter — Applies decoded multi-page PDF pages as layers on a new 300 DPI canvas
 * or proportionally fitted into an existing canvas (matching upstream `PDFImportTests.swift`).
 */
(function (root) {
    const DEFAULT_DPI = 300;

    /**
     * Populates `engine` with decoded PDF pages:
     * - `intoExistingCanvas = false`: creates a new canvas sized to Page 1 at `decoded.dpi` (300 DPI),
     *   stacking pages so `Page 1` sits on top (`layers` order `["Page N", ..., "Page 2", "Page 1"]`)
     *   and selects `Page 1` as `activeLayerId`.
     * - `intoExistingCanvas = true`: appends each page as a new layer on the current canvas
     *   (keeping canvas dimensions) and selects `Page 1` as active.
     */
    function applyDecodedPdfToEngine(engine, decoded, { intoExistingCanvas = false } = {}) {
        if (!decoded || !decoded.success || !Array.isArray(decoded.pages) || decoded.pages.length === 0) {
            throw new Error(decoded?.error || 'Damaged or unreadable PDF file');
        }
        const pages = decoded.pages;
        const first = pages[0];
        if (!intoExistingCanvas) {
            engine.newCanvas(Math.max(1, first.width), Math.max(1, first.height), 'transparent');
            engine.resolution = Math.round(decoded.dpi || DEFAULT_DPI);
            engine.layers = [];
        }

        // Stack from last page to first page so Page 1 is topmost (matching upstream `["Page 2", "Page 1"]`).
        let pageOneLayerId = null;
        for (let i = pages.length - 1; i >= 0; i--) {
            const p = pages[i];
            const w = Math.max(1, p.width);
            const h = Math.max(1, p.height);
            const name = `Page ${p.pageNumber || (i + 1)}`;
            const layer = typeof engine.createLayer === 'function'
                ? engine.createLayer(name, w, h)
                : engine.addLayer(name, w, h);
            if (p.rgba && p.rgba.length === w * h * 4 && layer.ctx) {
                const imgData = layer.ctx.createImageData(w, h);
                imgData.data.set(p.rgba);
                layer.ctx.putImageData(imgData, 0, 0);
            }
            if (typeof engine.createLayer === 'function') {
                engine.layers.push(layer);
            }
            if (i === 0) pageOneLayerId = layer.id;
        }

        if (pageOneLayerId) engine.activeLayerId = pageOneLayerId;
        if (!intoExistingCanvas) {
            engine.history = [];
            engine.historyIndex = -1;
        }
        engine.recordHistory(intoExistingCanvas ? 'Import PDF' : 'Open PDF');
        if (!intoExistingCanvas && typeof engine.fitToScreen === 'function') engine.fitToScreen();
        if (typeof engine.render === 'function') engine.render();
        if (typeof engine.notifyUI === 'function') engine.notifyUI();
        return { pageCount: pages.length, activeLayerId: engine.activeLayerId };
    }

    const PdfImporter = { DEFAULT_DPI, applyDecodedPdfToEngine };
    root.PdfImporter = PdfImporter;
    if (typeof module !== 'undefined') module.exports = PdfImporter;
})(globalThis);
