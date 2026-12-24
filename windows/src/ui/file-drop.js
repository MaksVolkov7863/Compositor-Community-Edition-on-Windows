/**
 * FileDrop — Native Tauri v2 (`tauri://drag-drop`) + browser Drag & Drop routing
 * by file extension (matching upstream `ImageFileDrop.swift`).
 */
(function (root) {
    const PROJECT_EXTS = new Set(['comp']);
    const PSD_EXTS = new Set(['psd', 'psb']);
    const PDF_EXTS = new Set(['pdf']);
    const RAW_EXTS = new Set(['dng', 'cr2', 'cr3', 'nef', 'arw', 'raf', 'orf', 'rw2']);
    const MOVIE_EXTS = new Set(['mp4', 'mov', 'm4v', 'mkv', 'webm', 'avi']);
    const IMAGE_EXTS = new Set(['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'tif', 'tiff', 'heic', 'heif']);

    function extOf(filePath) {
        const s = String(filePath || '');
        const dot = s.lastIndexOf('.');
        return dot === -1 ? '' : s.slice(dot + 1).toLowerCase();
    }

    function classifyDroppedPath(filePath) {
        const ext = extOf(filePath);
        if (PROJECT_EXTS.has(ext)) return 'project';
        if (PSD_EXTS.has(ext)) return 'psd';
        if (PDF_EXTS.has(ext)) return 'pdf';
        if (RAW_EXTS.has(ext)) return 'raw';
        if (MOVIE_EXTS.has(ext)) return 'movie';
        if (IMAGE_EXTS.has(ext)) return 'image';
        return 'unknown';
    }

    /**
     * Routes one or more dropped filesystem paths.
     * - `.comp`, `.psd`/`.psb` always open as documents (or tabs).
     * - Images/PDF/RAW/Movies import as layers into an existing non-blank canvas, or open as new documents when empty.
     */
    async function routeDroppedPaths(paths, handlers, { hasExistingDocument = true } = {}) {
        const list = Array.isArray(paths) ? paths.filter(Boolean) : [];
        const results = [];
        for (const filePath of list) {
            const kind = classifyDroppedPath(filePath);
            if (kind === 'unknown') {
                results.push({ path: filePath, kind, handled: false });
                continue;
            }
            if (kind === 'project' || kind === 'psd') {
                if (typeof handlers.openPath === 'function') await handlers.openPath(filePath);
                results.push({ path: filePath, kind, handled: true, action: 'open' });
            } else if (kind === 'movie') {
                if (typeof handlers.importMoviePath === 'function') {
                    await handlers.importMoviePath(filePath);
                } else if (typeof handlers.openPath === 'function') {
                    await handlers.openPath(filePath);
                }
                results.push({ path: filePath, kind, handled: true, action: 'import-movie' });
            } else if (hasExistingDocument && typeof handlers.importLayerPath === 'function') {
                await handlers.importLayerPath(filePath, kind);
                results.push({ path: filePath, kind, handled: true, action: 'import-layer' });
            } else if (typeof handlers.openPath === 'function') {
                await handlers.openPath(filePath);
                results.push({ path: filePath, kind, handled: true, action: 'open' });
            } else {
                results.push({ path: filePath, kind, handled: false });
            }
        }
        return results;
    }

    function attach({ overlayEl = null, electronAPI = null, targetEl = null, onPaths, onBrowserFiles } = {}) {
        const setVisible = (v) => {
            if (!overlayEl) return;
            overlayEl.classList.toggle('visible', Boolean(v));
        };

        let unlistenTauri = null;
        if (electronAPI && typeof electronAPI.onFileDrop === 'function') {
            unlistenTauri = electronAPI.onFileDrop({
                onEnter: () => setVisible(true),
                onOver: () => setVisible(true),
                onLeave: () => setVisible(false),
                onDrop: (payload) => {
                    setVisible(false);
                    const paths = payload && Array.isArray(payload.paths) ? payload.paths : [];
                    if (paths.length > 0 && typeof onPaths === 'function') {
                        onPaths(paths);
                    }
                }
            });
        }

        const el = targetEl || (typeof document !== 'undefined' ? document.body : null);
        if (el && typeof el.addEventListener === 'function') {
            let dragDepth = 0;
            el.addEventListener('dragenter', (e) => {
                e.preventDefault();
                dragDepth += 1;
                setVisible(true);
            });
            el.addEventListener('dragover', (e) => {
                e.preventDefault();
            });
            el.addEventListener('dragleave', () => {
                dragDepth = Math.max(0, dragDepth - 1);
                if (dragDepth === 0) setVisible(false);
            });
            el.addEventListener('drop', (e) => {
                e.preventDefault();
                dragDepth = 0;
                setVisible(false);
                if (electronAPI && typeof electronAPI.onFileDrop === 'function') {
                    // Tauri native drag-drop already receives full OS paths.
                    return;
                }
                const files = e.dataTransfer && e.dataTransfer.files ? Array.from(e.dataTransfer.files) : [];
                if (files.length > 0 && typeof onBrowserFiles === 'function') {
                    onBrowserFiles(files);
                }
            });
        }

        return () => {
            if (typeof unlistenTauri === 'function') unlistenTauri();
        };
    }

    const FileDrop = {
        classifyDroppedPath,
        routeDroppedPaths,
        attach
    };

    root.FileDrop = FileDrop;
    if (typeof module !== 'undefined') module.exports = FileDrop;
})(globalThis);
