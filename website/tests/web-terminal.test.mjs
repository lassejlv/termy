import assert from 'node:assert/strict';
import { test } from 'node:test';
import { init, initSync, isInitialized, TermyCore } from '../public/web-terminal/core.js';

test('the vendored Core loads its sibling Wasm once and keeps live terminals', async () => {
  const ready = init();
  assert.equal(init(), ready);
  assert.equal(isInitialized(), false);
  assert.throws(() => initSync(new Uint8Array()), /async Wasm initialization is in progress/);
  await ready;
  assert.equal(isInitialized(), true);

  const terminal = new TermyCore({ cols: 20, rows: 4 });
  try {
    terminal.write('demo ready');
    initSync(new Uint8Array());
    assert.equal(init(), ready);
    assert.equal(terminal.lineText(0), 'demo ready');
  } finally {
    terminal.dispose();
  }
});
