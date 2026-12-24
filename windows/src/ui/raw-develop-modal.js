/**
 * RawDevelopModal — Interactive Camera RAW Develop sheet with live debounced preview
 * (`previewLimit: 1200`), camera metadata header, exposure/WB/highlights/shadows/boost sliders,
 * As Shot & Reset buttons, and clean Cancel/Apply lifecycle (matching upstream `RawDevelopSheet.swift`).
 */
(function (root) {
    const PREVIEW_LIMIT = 1200;

    function clamp(val, min, max, fallback) {
        const n = Number(val);
        if (!Number.isFinite(n)) return fallback;
        return Math.max(min, Math.min(max, n));
    }

    function sanitizeSettings(raw, baseline = null) {
        const base = baseline || (root.RawImporter ? root.RawImporter.defaultSettings() : {
            exposure: 0,
            temperature: 5000,
            tint: 0,
            highlights: 0,
            shadows: 0,
            boost: 1,
            asShotTemperature: 5000,
            asShotTint: 0
        });
        const src = raw || {};
        return {
            exposure: clamp(src.exposure, -5, 5, base.exposure ?? 0),
            temperature: Math.round(clamp(src.temperature, 2000, 15000, base.temperature ?? 5000)),
            tint: Math.round(clamp(src.tint, -150, 150, base.tint ?? 0)),
            highlights: clamp(src.highlights, -1, 1, base.highlights ?? 0),
            shadows: clamp(src.shadows, -1, 1, base.shadows ?? 0),
            boost: clamp(src.boost, 0, 1, base.boost ?? 1),
            asShotTemperature: Math.round(clamp(
                src.asShotTemperature ?? base.asShotTemperature,
                2000,
                15000,
                5000
            )),
            asShotTint: Math.round(clamp(src.asShotTint ?? base.asShotTint, -150, 150, 0))
        };
    }

    function createSession({ filePath, fileName, probe = null, intoExistingCanvas = false }) {
        const baseline = sanitizeSettings(probe && probe.defaultSettings ? probe.defaultSettings : null);
        return {
            filePath,
            fileName: fileName || String(filePath || 'RAW Image').split(/[\\/]/).pop(),
            cameraModel: (probe && probe.cameraModel) || 'Camera RAW',
            width: (probe && probe.width) || 0,
            height: (probe && probe.height) || 0,
            canPrepare: Boolean(probe && probe.canPrepare),
            intoExistingCanvas: Boolean(intoExistingCanvas),
            baseline: { ...baseline },
            settings: { ...baseline },
            previewRevision: 0,
            inFlight: false,
            lastPreview: null,
            closed: false
        };
    }

    function updateSetting(session, key, value) {
        if (!session || session.closed) return null;
        const next = { ...session.settings, [key]: value };
        session.settings = sanitizeSettings(next, session.baseline);
        session.previewRevision += 1;
        return session.settings;
    }

    function resetToAsShot(session) {
        if (!session || session.closed) return null;
        session.settings.temperature = session.baseline.asShotTemperature;
        session.settings.tint = session.baseline.asShotTint;
        session.previewRevision += 1;
        return session.settings;
    }

    function resetAll(session) {
        if (!session || session.closed) return null;
        session.settings = { ...session.baseline };
        session.previewRevision += 1;
        return session.settings;
    }

    async function renderPreview(session, developFn, canvasEl = null, statusEl = null) {
        if (!session || session.closed || typeof developFn !== 'function') return null;
        const rev = session.previewRevision;
        session.inFlight = true;
        if (statusEl) statusEl.textContent = 'Rendering preview…';
        try {
            const decoded = await developFn(session.filePath, { ...session.settings }, {
                previewLimit: PREVIEW_LIMIT,
                includeDeep16: false
            });
            if (session.closed || rev !== session.previewRevision) return null;
            if (!decoded || !decoded.success) {
                throw new Error(decoded?.error || 'Preview failed');
            }
            session.lastPreview = decoded;
            if (canvasEl && decoded.rgba8 && decoded.width && decoded.height) {
                canvasEl.width = decoded.width;
                canvasEl.height = decoded.height;
                const ctx = canvasEl.getContext('2d');
                if (ctx) {
                    const imgData = ctx.createImageData(decoded.width, decoded.height);
                    imgData.data.set(decoded.rgba8);
                    ctx.putImageData(imgData, 0, 0);
                }
            }
            if (statusEl) {
                const fullW = session.width || decoded.width;
                const fullH = session.height || decoded.height;
                statusEl.textContent = `${session.cameraModel} · ${fullW}×${fullH} (Preview ${decoded.width}×${decoded.height})`;
            }
            return decoded;
        } catch (err) {
            if (statusEl) statusEl.textContent = `Preview error: ${err.message}`;
            throw err;
        } finally {
            session.inFlight = false;
        }
    }

    async function commitSession(session, developFn, applyFn) {
        if (!session || session.closed) return null;
        const decoded = await developFn(session.filePath, { ...session.settings }, {
            includeDeep16: true
        });
        if (!decoded || !decoded.success) {
            throw new Error(decoded?.error || 'Failed to develop Camera RAW file');
        }
        session.closed = true;
        if (typeof applyFn === 'function') {
            return applyFn(decoded, session);
        }
        return decoded;
    }

    async function cancelSession(session, releaseFn) {
        if (!session || session.closed) return;
        session.closed = true;
        if (typeof releaseFn === 'function') {
            try {
                await releaseFn(session.filePath);
            } catch (_) {}
        }
    }

    const RawDevelopModal = {
        PREVIEW_LIMIT,
        sanitizeSettings,
        createSession,
        updateSetting,
        resetToAsShot,
        resetAll,
        renderPreview,
        commitSession,
        cancelSession
    };

    root.RawDevelopModal = RawDevelopModal;
    if (typeof module !== 'undefined') module.exports = RawDevelopModal;
})(globalThis);
