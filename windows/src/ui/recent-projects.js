/**
 * RecentProjects — Persisted LRU recent file list with missing-file pruning
 * and File -> Open Recent menu rendering (matching upstream `RecentProjects.swift`).
 */
(function (root) {
    const STORAGE_KEY = 'compositor.recentProjects.v1';
    const MAX_ITEMS = 15;

    function normalizePath(p) {
        return String(p || '').trim();
    }

    function baseNameOf(p) {
        const clean = normalizePath(p);
        const parts = clean.split(/[\\/]/);
        return parts[parts.length - 1] || clean;
    }

    function createStore(storage = null) {
        const backing = storage || (typeof localStorage !== 'undefined' ? localStorage : null);
        let items = [];

        function load() {
            if (!backing) return items;
            try {
                const raw = backing.getItem(STORAGE_KEY);
                const parsed = raw ? JSON.parse(raw) : [];
                if (Array.isArray(parsed)) {
                    items = parsed
                        .filter(e => e && typeof e.path === 'string' && e.path.trim().length > 0)
                        .slice(0, MAX_ITEMS);
                }
            } catch (_) {
                items = [];
            }
            return items;
        }

        function save() {
            if (!backing) return;
            try {
                backing.setItem(STORAGE_KEY, JSON.stringify(items));
            } catch (_) {}
        }

        function list() {
            return items.slice();
        }

        function add(filePath, meta = {}) {
            const clean = normalizePath(filePath);
            if (!clean) return items.slice();
            const key = clean.toLowerCase();
            items = items.filter(e => e.path.toLowerCase() !== key);
            items.unshift({
                path: clean,
                name: meta.name || baseNameOf(clean),
                width: meta.width || null,
                height: meta.height || null,
                openedAt: meta.openedAt || Date.now()
            });
            if (items.length > MAX_ITEMS) items = items.slice(0, MAX_ITEMS);
            save();
            return items.slice();
        }

        function remove(filePath) {
            const key = normalizePath(filePath).toLowerCase();
            items = items.filter(e => e.path.toLowerCase() !== key);
            save();
            return items.slice();
        }

        function clear() {
            items = [];
            save();
            return [];
        }

        async function pruneMissing(checkExistsFn) {
            if (typeof checkExistsFn !== 'function' || items.length === 0) return items.slice();
            try {
                const flags = await checkExistsFn(items.map(i => i.path));
                if (Array.isArray(flags) && flags.length === items.length) {
                    const before = items.length;
                    items = items.filter((_, idx) => Boolean(flags[idx]));
                    if (items.length !== before) save();
                }
            } catch (_) {}
            return items.slice();
        }

        load();
        return { load, list, add, remove, clear, pruneMissing };
    }

    function renderSubmenu(containerEl, entries, { onOpen, onClear } = {}) {
        if (!containerEl) return;
        containerEl.innerHTML = '';
        if (!entries || entries.length === 0) {
            const empty = document.createElement('div');
            empty.className = 'dropdown-item disabled';
            empty.textContent = 'No Recent Files';
            empty.style.opacity = '0.5';
            empty.style.pointerEvents = 'none';
            containerEl.appendChild(empty);
            return;
        }
        for (const item of entries) {
            const row = document.createElement('div');
            row.className = 'dropdown-item';
            row.title = item.path;
            row.textContent = item.name;
            if (item.width && item.height) {
                const dim = document.createElement('span');
                dim.className = 'shortcut';
                dim.textContent = `${item.width}×${item.height}`;
                row.appendChild(dim);
            }
            row.onclick = (e) => {
                e.stopPropagation();
                if (typeof onOpen === 'function') onOpen(item.path);
            };
            containerEl.appendChild(row);
        }
        const div = document.createElement('div');
        div.className = 'dropdown-divider';
        containerEl.appendChild(div);
        const clearRow = document.createElement('div');
        clearRow.className = 'dropdown-item';
        clearRow.textContent = 'Clear Recent';
        clearRow.onclick = (e) => {
            e.stopPropagation();
            if (typeof onClear === 'function') onClear();
        };
        containerEl.appendChild(clearRow);
    }

    const RecentProjects = {
        STORAGE_KEY,
        MAX_ITEMS,
        createStore,
        renderSubmenu
    };

    root.RecentProjects = RecentProjects;
    if (typeof module !== 'undefined') module.exports = RecentProjects;
})(globalThis);
