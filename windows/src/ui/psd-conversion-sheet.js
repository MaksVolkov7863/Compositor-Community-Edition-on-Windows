/**
 * PSDConversionSheet — Builds structured conversion reports when opening PSD/PSB files
 * (artboards, adopted CMYK profile, skipped/rasterized features) matching upstream `PSDConversionSheet.swift`.
 */
(function (root) {
    function buildReport(psd, { fileName = 'Document.psd', artboardCount = 0 } = {}) {
        const notes = [];
        if (!psd) return { fileName, layerCount: 0, artboardCount: 0, colorMode: 'RGB', notes };

        const colorModeMap = { 0: 'Bitmap', 1: 'Grayscale', 2: 'Indexed', 3: 'RGB', 4: 'CMYK', 7: 'Multichannel', 8: 'Duotone', 9: 'Lab' };
        const colorMode = colorModeMap[psd.colorMode] || `Mode ${psd.colorMode ?? 3}`;
        const layers = Array.isArray(psd.layers) ? psd.layers : [];

        if (artboardCount > 0) {
            notes.push({ level: 'info', text: `Split ${artboardCount} PSD artboard${artboardCount === 1 ? '' : 's'} into separate tabs.` });
        }
        if (psd.colorMode === 4) {
            notes.push({
                level: 'info',
                text: `Converted CMYK document to working sRGB and adopted ICC proof profile "${psd.cmykProfileName || 'Generic CMYK Profile'}".`
            });
        }
        if (Array.isArray(psd.conversionNotes)) {
            for (const msg of psd.conversionNotes) {
                notes.push({ level: 'warning', text: String(msg) });
            }
        }
        for (const l of layers) {
            if (Array.isArray(l.conversionNotes)) {
                for (const msg of l.conversionNotes) {
                    notes.push({ level: 'warning', text: `${l.name || 'Layer'}: ${msg}` });
                }
            }
        }

        return {
            fileName,
            width: psd.width || 0,
            height: psd.height || 0,
            layerCount: layers.filter(l => !l.isGroup && l.sectionDivider !== 3).length,
            artboardCount,
            colorMode,
            notes
        };
    }

    function hasActionableWarnings(report) {
        return Boolean(report && Array.isArray(report.notes) && report.notes.some(n => n.level === 'warning'));
    }

    function renderIntoElement(containerEl, report) {
        if (!containerEl || !report) return;
        containerEl.innerHTML = '';

        const meta = document.createElement('div');
        meta.style.cssText = 'font-size:12px; color:var(--text-muted); margin-bottom:8px;';
        meta.textContent = `${report.fileName} · ${report.width}×${report.height} · ${report.colorMode} · ${report.layerCount} layer${report.layerCount === 1 ? '' : 's'}`;
        containerEl.appendChild(meta);

        if (!report.notes || report.notes.length === 0) {
            const ok = document.createElement('div');
            ok.style.cssText = 'font-size:12px; color:var(--text-primary);';
            ok.textContent = 'All layers imported cleanly without rasterization warnings.';
            containerEl.appendChild(ok);
            return;
        }

        const ul = document.createElement('ul');
        ul.style.cssText = 'margin:0; padding-left:18px; display:flex; flex-direction:column; gap:6px; font-size:12px;';
        for (const n of report.notes) {
            const li = document.createElement('li');
            li.style.color = n.level === 'warning' ? '#f5b942' : 'var(--text-primary)';
            li.textContent = n.text;
            ul.appendChild(li);
        }
        containerEl.appendChild(ul);
    }

    const PSDConversionSheet = {
        buildReport,
        hasActionableWarnings,
        renderIntoElement
    };

    root.PSDConversionSheet = PSDConversionSheet;
    if (typeof module !== 'undefined') module.exports = PSDConversionSheet;
})(globalThis);
