const { describe, it } = require('node:test');
const assert = require('assert');
const RecentProjects = require('../src/ui/recent-projects');
const FileDrop = require('../src/ui/file-drop');

describe('Block 1.2: RecentProjects & FileDrop', () => {
    function makeMemStorage() {
        const map = new Map();
        return {
            getItem: (k) => (map.has(k) ? map.get(k) : null),
            setItem: (k, v) => map.set(k, String(v))
        };
    }

    it('RecentProjects deduplicates case-insensitively, caps at 15, persists, and prunes missing files', async () => {
        const storage = makeMemStorage();
        const store = RecentProjects.createStore(storage);
        for (let i = 0; i < 18; i++) {
            store.add(`C:\\Work\\Doc_${i}.comp`, { width: 1000 + i, height: 800 });
        }
        assert.strictEqual(store.list().length, RecentProjects.MAX_ITEMS);
        assert.strictEqual(store.list()[0].name, 'Doc_17.comp');

        // Re-adding an existing path with different case moves it to top without duplicates
        store.add('c:\\work\\doc_10.comp', { width: 1010, height: 800 });
        assert.strictEqual(store.list()[0].path, 'c:\\work\\doc_10.comp');
        assert.strictEqual(store.list().length, RecentProjects.MAX_ITEMS);

        // Reload from storage preserves state
        const reloaded = RecentProjects.createStore(storage);
        assert.strictEqual(reloaded.list().length, RecentProjects.MAX_ITEMS);
        assert.strictEqual(reloaded.list()[0].name, 'doc_10.comp');

        // Prune missing files
        await reloaded.pruneMissing(async (paths) => paths.map((p) => p.includes('10') || p.includes('17')));
        assert.strictEqual(reloaded.list().length, 2);

        reloaded.clear();
        assert.strictEqual(reloaded.list().length, 0);
    });

    it('FileDrop classifies extensions and routes dropped paths properly', async () => {
        assert.strictEqual(FileDrop.classifyDroppedPath('a.comp'), 'project');
        assert.strictEqual(FileDrop.classifyDroppedPath('b.PSD'), 'psd');
        assert.strictEqual(FileDrop.classifyDroppedPath('c.pdf'), 'pdf');
        assert.strictEqual(FileDrop.classifyDroppedPath('d.NEF'), 'raw');
        assert.strictEqual(FileDrop.classifyDroppedPath('e.mp4'), 'movie');
        assert.strictEqual(FileDrop.classifyDroppedPath('f.webp'), 'image');
        assert.strictEqual(FileDrop.classifyDroppedPath('g.txt'), 'unknown');

        const events = [];
        const res = await FileDrop.routeDroppedPaths(
            ['C:\\a.comp', 'C:\\b.png', 'C:\\c.dng', 'C:\\d.txt'],
            {
                openPath: async (p) => events.push(['open', p]),
                importLayerPath: async (p, kind) => events.push(['import', p, kind])
            },
            { hasExistingDocument: true }
        );
        assert.strictEqual(res.length, 4);
        assert.deepStrictEqual(events, [
            ['open', 'C:\\a.comp'],
            ['import', 'C:\\b.png', 'image'],
            ['import', 'C:\\c.dng', 'raw']
        ]);
        assert.strictEqual(res[3].handled, false);
    });
});
