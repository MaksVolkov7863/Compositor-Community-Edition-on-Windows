/**
 * Unified Command Registry, Layout-Independent Keyboard Resolver,
 * Duplicate-Accelerator Guard, Shortcut Profiles, and Runtime Telemetry.
 */
(function (root) {
    const STORAGE_KEY_PROFILE = 'compositor.shortcutProfile';
    const STORAGE_KEY_OVERRIDES = 'compositor.shortcutOverrides';

    const PROFILES = {
        default: {
            'command-palette': ['Ctrl+K', 'Ctrl+F'],
            'undo': ['Ctrl+Z'],
            'redo': ['Ctrl+Shift+Z', 'Ctrl+Y'],
            'new-canvas': ['Ctrl+N'],
            'new-layer': ['Ctrl+Shift+N'],
            'open-file': ['Ctrl+O'],
            'save-project': ['Ctrl+S'],
            'save-as-project': ['Ctrl+Shift+S'],
            'export-as': ['Ctrl+Alt+Shift+E'],
            'export-png': ['Ctrl+Shift+E'],
            'export-jpeg': ['Ctrl+Alt+Shift+S'],
            'close-tab': ['Ctrl+W'],
            'select-all': ['Ctrl+A'],
            'select-subject': ['Ctrl+Alt+A'],
            'filter-camera-raw': ['Ctrl+Shift+A'],
            'deselect': ['Ctrl+D'],
            'invert-selection': ['Ctrl+Shift+I'],
            'free-transform': ['Ctrl+T'],
            'duplicate-layer': ['Ctrl+J'],
            'merge-layers': ['Ctrl+E'],
            'group-layers': ['Ctrl+G'],
            'ungroup-layers': ['Ctrl+Shift+G'],
            'toggle-clipping-mask': ['Ctrl+Alt+G'],
            'layer-bring-forward': ['Ctrl+]'],
            'layer-send-backward': ['Ctrl+['],
            'filter-levels': ['Ctrl+L'],
            'auto-levels': ['Ctrl+Shift+L'],
            'auto-contrast': ['Ctrl+Alt+Shift+L'],
            'filter-curves': ['Ctrl+M'],
            'filter-huesat': ['Ctrl+U'],
            'filter-invert': ['Ctrl+I'],
            'image-size': ['Ctrl+Alt+I'],
            'canvas-size': ['Ctrl+Alt+C'],
            'zoom-fit': ['Ctrl+0'],
            'zoom-100': ['Ctrl+1'],
            'zoom-in': ['Ctrl+='],
            'zoom-out': ['Ctrl+-'],
            'toggle-rulers': ['Ctrl+R'],
            'toggle-guides': ['Ctrl+;'],
            'toggle-grid': ["Ctrl+'"],
            'filter-last': ['Ctrl+Alt+F'],
            'delete-selection-or-layer': ['Delete', 'Backspace']
        },
        photoshop: {
            'command-palette': ['Ctrl+F', 'Ctrl+K'],
            'undo': ['Ctrl+Z'],
            'redo': ['Ctrl+Shift+Z', 'Ctrl+Y'],
            'new-canvas': ['Ctrl+N'],
            'new-layer': ['Ctrl+Shift+N'],
            'open-file': ['Ctrl+O'],
            'save-project': ['Ctrl+S'],
            'save-as-project': ['Ctrl+Shift+S'],
            'export-as': ['Ctrl+Alt+Shift+E'],
            'export-png': ['Ctrl+Alt+Shift+W', 'Ctrl+Shift+E'],
            'export-jpeg': ['Ctrl+Alt+Shift+S'],
            'close-tab': ['Ctrl+W'],
            'select-all': ['Ctrl+A'],
            'select-subject': ['Ctrl+Alt+A'],
            'filter-camera-raw': ['Ctrl+Shift+A'],
            'deselect': ['Ctrl+D'],
            'invert-selection': ['Ctrl+Shift+I'],
            'free-transform': ['Ctrl+T'],
            'duplicate-layer': ['Ctrl+J'],
            'merge-layers': ['Ctrl+E'],
            'group-layers': ['Ctrl+G'],
            'ungroup-layers': ['Ctrl+Shift+G'],
            'toggle-clipping-mask': ['Ctrl+Alt+G'],
            'layer-bring-forward': ['Ctrl+]'],
            'layer-send-backward': ['Ctrl+['],
            'filter-levels': ['Ctrl+L'],
            'auto-levels': ['Ctrl+Shift+L'],
            'auto-contrast': ['Ctrl+Alt+Shift+L'],
            'filter-curves': ['Ctrl+M'],
            'filter-huesat': ['Ctrl+U'],
            'filter-invert': ['Ctrl+I'],
            'image-size': ['Ctrl+Alt+I'],
            'canvas-size': ['Ctrl+Alt+C'],
            'zoom-fit': ['Ctrl+0'],
            'zoom-100': ['Ctrl+1'],
            'zoom-in': ['Ctrl+='],
            'zoom-out': ['Ctrl+-'],
            'toggle-rulers': ['Ctrl+R'],
            'toggle-guides': ['Ctrl+;'],
            'toggle-grid': ["Ctrl+'"],
            'filter-last': ['Ctrl+Alt+F'],
            'delete-selection-or-layer': ['Delete', 'Backspace']
        }
    };

    const CODE_TO_KEY = {
        BracketLeft: '[',
        BracketRight: ']',
        Equal: '=',
        Minus: '-',
        Semicolon: ';',
        Quote: "'",
        Delete: 'Delete',
        Backspace: 'Backspace'
    };

    function physicalKeyOf(e) {
        const code = e.code || '';
        if (code.startsWith('Key') && code.length === 4) return code.slice(3).toUpperCase();
        if (code.startsWith('Digit') && code.length === 6) return code.slice(5);
        if (CODE_TO_KEY[code]) return CODE_TO_KEY[code];
        const k = e.key || '';
        if (k === '+') return '=';
        return k.length === 1 ? k.toUpperCase() : k;
    }

    function comboOfEvent(e) {
        const parts = [];
        if (e.ctrlKey || e.metaKey) parts.push('Ctrl');
        if (e.altKey) parts.push('Alt');
        if (e.shiftKey) parts.push('Shift');
        const key = physicalKeyOf(e);
        if (!key || key === 'Control' || key === 'Shift' || key === 'Alt' || key === 'Meta') return null;
        parts.push(key);
        return parts.join('+');
    }

    function isTypingTarget(target) {
        if (!target) return false;
        const tag = (target.tagName || '').toUpperCase();
        return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || !!target.isContentEditable;
    }

    let activeProfile = 'default';
    let customOverrides = {};
    let lastDispatch = { action: null, source: null, time: 0 };

    function loadPersisted() {
        try {
            if (typeof localStorage !== 'undefined') {
                const p = localStorage.getItem(STORAGE_KEY_PROFILE);
                if (p && PROFILES[p]) activeProfile = p;
                const raw = localStorage.getItem(STORAGE_KEY_OVERRIDES);
                if (raw) customOverrides = JSON.parse(raw) || {};
            }
        } catch (_) {}
    }

    loadPersisted();

    const CommandRegistry = {
        get profile() { return activeProfile; },
        get profiles() { return Object.keys(PROFILES); },

        setProfile(name) {
            if (!PROFILES[name]) return false;
            activeProfile = name;
            try { if (typeof localStorage !== 'undefined') localStorage.setItem(STORAGE_KEY_PROFILE, name); } catch (_) {}
            return true;
        },

        setOverride(action, combos) {
            if (!combos || (Array.isArray(combos) && combos.length === 0)) {
                delete customOverrides[action];
            } else {
                customOverrides[action] = Array.isArray(combos) ? combos : [combos];
            }
            try { if (typeof localStorage !== 'undefined') localStorage.setItem(STORAGE_KEY_OVERRIDES, JSON.stringify(customOverrides)); } catch (_) {}
        },

        getBindings() {
            return Object.assign({}, PROFILES[activeProfile] || PROFILES.default, customOverrides);
        },

        isTypingTarget,
        physicalKeyOf,
        comboOfEvent,

        resolveKeyEvent(e) {
            if (!e || isTypingTarget(e.target)) return null;
            const combo = comboOfEvent(e);
            if (!combo) return null;
            const bindings = this.getBindings();
            for (const [action, list] of Object.entries(bindings)) {
                if (list.includes(combo)) return action;
            }
            return null;
        },

        /**
         * Prevents native Tauri menu accelerator + DOM keydown from double-firing the
         * same action (e.g. double Undo or double Save) within an 80ms window.
         */
        shouldSuppressDuplicate(action, source = 'keydown', nowMs = Date.now()) {
            const isDup = lastDispatch.action === action &&
                lastDispatch.source !== source &&
                (nowMs - lastDispatch.time) < 80;
            if (!isDup) {
                lastDispatch = { action, source, time: nowMs };
            }
            return isDup;
        },

        resetDeduplication() {
            lastDispatch = { action: null, source: null, time: 0 };
        },

        formatRuntimeTelemetry(engine) {
            if (!engine) return '';
            const backend = engine.renderBackend
                ? engine.renderBackend
                : (engine.renderFallbackReason ? `Canvas fallback (${engine.renderFallbackReason})` : 'Canvas 2D');
            const vision = engine.lastVisionProvider ? ` | Vision: ${engine.lastVisionProvider}` : '';
            const pending = engine.opQueue && engine.opQueue.pendingCount > 0
                ? ` | Tasks: ${engine.opQueue.pendingCount}`
                : '';
            return `Render: ${backend}${vision}${pending}`;
        }
    };

    root.CommandRegistry = CommandRegistry;
    if (typeof module !== 'undefined') {
        module.exports = CommandRegistry;
    }
})(typeof globalThis !== 'undefined' ? globalThis : this);
