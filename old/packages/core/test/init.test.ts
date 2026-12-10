import { readFileSync } from 'node:fs'
import { beforeEach, expect, it, vi } from 'vitest'

const bytes = readFileSync(new URL('../src/wasm/termy_wasm_bg.wasm', import.meta.url))

beforeEach(() => {
  vi.resetModules()
})

it('shares the pending async load and keeps its instance after initialization', async () => {
  const { init, initSync, isInitialized, TermyCore } = await import('../src/index.ts')
  const ready = init(Promise.resolve(bytes))
  const compile = vi.spyOn(WebAssembly, 'Module').mockImplementation(function () {
    throw new Error('unexpected synchronous compilation')
  })
  try {
    expect(init()).toBe(ready)
    expect(isInitialized()).toBe(false)
    expect(() => initSync(bytes)).toThrow(/async Wasm initialization is in progress/)
    expect(compile).not.toHaveBeenCalled()
  } finally {
    compile.mockRestore()
    await ready
  }

  expect(isInitialized()).toBe(true)
  const term = new TermyCore({ cols: 20, rows: 4 })
  try {
    term.write('hello')
    initSync(new Uint8Array())
    expect(init(new Uint8Array())).toBe(ready)
    expect(term.lineText(0)).toBe('hello')
  } finally {
    term.dispose()
  }
})

it('shares the attempt before invoking fetch and allows retry after it fails', async () => {
  const { init, isInitialized } = await import('../src/index.ts')
  const failure = new Error('test fetch failed')
  const fetch = vi.spyOn(globalThis, 'fetch').mockImplementation(async () => {
    expect(init(bytes)).toBe(ready)
    throw failure
  })
  const ready = init('https://example.test/termy.wasm')
  try {
    await expect(ready).rejects.toBe(failure)
    expect(fetch).toHaveBeenCalledTimes(1)
  } finally {
    fetch.mockRestore()
  }

  expect(isInitialized()).toBe(false)
  const retry = init(bytes)
  expect(retry).not.toBe(ready)
  await retry
  expect(isInitialized()).toBe(true)
})

it('allows sync initialization to be retried and later shared with async callers', async () => {
  const { init, initSync, isInitialized } = await import('../src/index.ts')
  const failure = new Error('test compilation failed')
  const compile = vi.spyOn(WebAssembly, 'Module').mockImplementation(function () {
    throw failure
  })
  try {
    expect(() => initSync(bytes)).toThrow(failure)
  } finally {
    compile.mockRestore()
  }

  expect(isInitialized()).toBe(false)
  initSync(new WebAssembly.Module(bytes))
  const ready = init(new Uint8Array())
  await ready
  expect(init()).toBe(ready)
  expect(isInitialized()).toBe(true)
})
