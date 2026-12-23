/**
 * FontMenuFaces — System font family & face enumeration and multi-word search.
 * Matches upstream macOS `FontMenuFacesTests.swift` semantics:
 *  - Preserves fonts currently in use in open `.comp` documents even if not installed locally.
 *  - Pulls all faces of a family whenever one face of that family is in use.
 *  - Matches every whitespace-separated word of a search query case-insensitively.
 *  - Resolves families from typed queries even when trailing style words follow the family name.
 */
(function (root) {
    function asciiSort(a, b) {
        return a < b ? -1 : (a > b ? 1 : 0);
    }

    /**
     * Builds a normalized family lookup map from `FontFaceInfo[]` (from Rust `list_system_fonts`)
     * or from an existing plain object `{ FamilyName: ['Face1', 'Face2'] }`.
     *
     * Returns `{ byFamily: Map<string, string[]>, faceToFamily: Map<string, string> }`.
     */
    function buildFamilyMap(source) {
        const byFamily = new Map();
        const faceToFamily = new Map();

        const addEntry = (familyName, faceName) => {
            const fam = String(familyName || '').trim();
            const face = String(faceName || '').trim();
            if (!fam || !face) return;
            const famKey = fam.toLowerCase();
            let list = byFamily.get(famKey);
            if (!list) {
                list = new Set();
                byFamily.set(famKey, list);
            }
            list.add(face);
            faceToFamily.set(face.toLowerCase(), famKey);
        };

        if (source && source.byFamily instanceof Map && source.faceToFamily instanceof Map) {
            return source;
        }
        if (Array.isArray(source)) {
            for (const item of source) {
                if (!item || typeof item !== 'object') continue;
                const face = item.postscriptName || item.postscript_name || item.name || item.family;
                const fam = item.family || face;
                addEntry(fam, face);
            }
        } else if (source && typeof source === 'object') {
            for (const [fam, faces] of Object.entries(source)) {
                if (Array.isArray(faces)) {
                    for (const f of faces) addEntry(fam, f);
                }
            }
        }

        const normalized = new Map();
        for (const [k, set] of byFamily.entries()) {
            normalized.set(k, [...set].sort(asciiSort));
        }
        return { byFamily: normalized, faceToFamily };
    }

    /**
     * Combines available faces and document in-use faces, pulls sibling faces for any
     * in-use face whose family is known, ignores empty names, deduplicates, and sorts.
     */
    function names({ available = [], inUse = [], familyMap = null } = {}) {
        const map = buildFamilyMap(familyMap);
        const result = new Set();

        for (const name of available) {
            const trimmed = String(name || '').trim();
            if (trimmed) result.add(trimmed);
        }

        for (const name of inUse) {
            const trimmed = String(name || '').trim();
            if (!trimmed) continue;
            result.add(trimmed);
            const famKey = map.faceToFamily.get(trimmed.toLowerCase()) ||
                (map.byFamily.has(trimmed.toLowerCase()) ? trimmed.toLowerCase() : null);
            if (famKey) {
                for (const sibling of map.byFamily.get(famKey) || []) {
                    result.add(sibling);
                }
            }
        }

        return [...result].sort(asciiSort);
    }

    /**
     * Case-insensitive multi-word substring match: every whitespace-separated word
     * in `query` must appear somewhere in `faceName`. Empty/whitespace queries match all.
     */
    function matches(faceName, query) {
        const q = String(query || '').trim().toLowerCase();
        if (!q) return true;
        const target = String(faceName || '').toLowerCase();
        const words = q.split(/\s+/);
        return words.every(w => target.includes(w));
    }

    /**
     * Finds all faces of the family named by `query` (or by a leading word prefix of `query`,
     * so typing `"helvetica bold"` still finds family `"Helvetica"` and returns its faces
     * before `matches` narrows by `"bold"`).
     */
    function family(familyMap, query) {
        const map = buildFamilyMap(familyMap);
        const q = String(query || '').trim().toLowerCase();
        if (!q) return [];
        const words = q.split(/\s+/);
        for (let len = words.length; len >= 1; len--) {
            const candidate = words.slice(0, len).join(' ');
            const hit = map.byFamily.get(candidate);
            if (hit && hit.length > 0) return hit.slice();
        }
        return [];
    }

    /**
     * Collects font names currently referenced by text layers or Type Tool settings.
     */
    function collectInUse(engine) {
        const used = [];
        if (engine?.toolSettings?.type?.font) used.push(engine.toolSettings.type.font);
        for (const layer of engine?.layers || []) {
            if (layer?.liveText?.font) used.push(layer.liveText.font);
            for (const run of layer?.liveText?.runs || []) {
                if (run?.font) used.push(run.font);
            }
        }
        return used;
    }

    /**
     * Filters and merges candidate font names for a search query in the Type Tool menu.
     */
    function search({ available = [], inUse = [], familyMap = null, query = '' } = {}) {
        const base = names({ available, inUse, familyMap });
        const fromFamily = family(familyMap, query);
        const merged = fromFamily.length > 0
            ? [...new Set([...base, ...fromFamily])].sort(asciiSort)
            : base;
        return merged.filter(face => matches(face, query));
    }

    const FontMenuFaces = { buildFamilyMap, names, matches, family, collectInUse, search };
    root.FontMenuFaces = FontMenuFaces;
    if (typeof module !== 'undefined') module.exports = FontMenuFaces;
})(globalThis);
