const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const CommandRegistry = require('../src/ui/command-registry.js');

describe('P3 Unified Command Registry, Keyboard Layouts & Runtime Telemetry', () => {
    test('Every native Tauri menu item ID in src-tauri/src/lib.rs has a handler in index.html triggerAction', () => {
        const rustSrc = fs.readFileSync(path.resolve(__dirname, '../../src-tauri/src/lib.rs'), 'utf8');
        const htmlSrc = fs.readFileSync(path.resolve(__dirname, '../src/index.html'), 'utf8');

        const rustIds = [...rustSrc.matchAll(/&item\(\s*"([\w-]+)"/g)].map(m => m[1]);
        assert.ok(rustIds.length >= 80, `Expected 80+ native menu items, found ${rustIds.length}`);

        const missing = rustIds.filter(id => !htmlSrc.includes(`case '${id}':`));
        assert.deepEqual(missing, [], `Native menu actions missing triggerAction cases: ${missing.join(', ')}`);
    });

    test('Russian and English keyboard layouts resolve identical physical shortcuts via event.code', () => {
        // Russian 'я' sits on physical KeyZ, 'л' sits on KeyK, 'а' sits on KeyF
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, code: 'KeyZ', key: 'я' }), 'undo');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, shiftKey: true, code: 'KeyZ', key: 'Я' }), 'redo');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, code: 'KeyK', key: 'л' }), 'command-palette');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, code: 'KeyF', key: 'а' }), 'command-palette');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, code: 'KeyG', key: 'п' }), 'group-layers');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, shiftKey: true, code: 'KeyG', key: 'П' }), 'ungroup-layers');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, code: 'BracketRight', key: 'ъ' }), 'layer-bring-forward');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, code: 'BracketLeft', key: 'х' }), 'layer-send-backward');
    });

    test('Typing inside INPUT, TEXTAREA, SELECT, or contentEditable is never hijacked', () => {
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, code: 'KeyZ', key: 'z', target: { tagName: 'INPUT' } }), null);
        assert.equal(CommandRegistry.resolveKeyEvent({ code: 'Delete', key: 'Delete', target: { tagName: 'TEXTAREA' } }), null);
        assert.equal(CommandRegistry.resolveKeyEvent({ code: 'Backspace', key: 'Backspace', target: { tagName: 'DIV', isContentEditable: true } }), null);
    });

    test('Cross-source deduplication prevents double Undo when native menu and DOM keydown both fire', () => {
        CommandRegistry.resetDeduplication();
        assert.equal(CommandRegistry.shouldSuppressDuplicate('undo', 'menu', 1000), false);
        assert.equal(CommandRegistry.shouldSuppressDuplicate('undo', 'keydown', 1020), true);
        // After 80ms window, subsequent Undo fires normally
        assert.equal(CommandRegistry.shouldSuppressDuplicate('undo', 'keydown', 1150), false);
    });

    test('Shortcut profiles and custom overrides switch cleanly', () => {
        CommandRegistry.setProfile('photoshop');
        assert.equal(CommandRegistry.profile, 'photoshop');
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, altKey: true, shiftKey: true, code: 'KeyW', key: 'W' }), 'export-png');

        CommandRegistry.setOverride('undo', ['Ctrl+Alt+Z']);
        assert.equal(CommandRegistry.resolveKeyEvent({ ctrlKey: true, altKey: true, code: 'KeyZ', key: 'z' }), 'undo');

        CommandRegistry.setOverride('undo', null);
        CommandRegistry.setProfile('default');
        assert.equal(CommandRegistry.profile, 'default');
    });

    test('formatRuntimeTelemetry honestly reports wgpu, CPU, Canvas fallback reasons, vision provider, and pending tasks', () => {
        assert.equal(
            CommandRegistry.formatRuntimeTelemetry({ renderBackend: 'Rust · wgpu', lastVisionProvider: 'DirectML', opQueue: { pendingCount: 2 } }),
            'Render: Rust · wgpu | Vision: DirectML | Tasks: 2'
        );
        assert.equal(
            CommandRegistry.formatRuntimeTelemetry({ renderBackend: null, renderFallbackReason: 'rotation, effects' }),
            'Render: Canvas fallback (rotation, effects)'
        );
    });
});
