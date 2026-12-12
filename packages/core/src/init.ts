import initWasm, { type InitInput, initSync as initWasmSync } from './wasm/termy_wasm.js'

/** Anything `WebAssembly` can instantiate the Termy module from. */
export type WasmSource =
  | string
  | URL
  | Request
  | Response
  | BufferSource
  | WebAssembly.Module
  | Promise<Response | BufferSource | WebAssembly.Module>

type Initialization =
  | { status: 'idle' }
  | { status: 'loading-async'; ready: Promise<void> }
  | { status: 'loading-sync' }
  | { status: 'initialized'; ready: Promise<void> }

let initialization: Initialization = { status: 'idle' }

/**
 * Load the Termy WebAssembly module. Safe to call repeatedly; later calls
 * share the first load. Without `source`, `termy.wasm` is resolved next to
 * this module, which bundlers (Vite, webpack 5, Rspack, esbuild) and Node
 * understand.
 */
export function init(source?: WasmSource): Promise<void> {
  if (initialization.status === 'loading-sync') {
    return Promise.reject(new Error('@termysh/core: synchronous Wasm initialization is in progress'))
  }
  if (initialization.status !== 'idle') return initialization.ready

  const ready = Promise.resolve().then(() => load(source)).then(
    () => {
      initialization = { status: 'initialized', ready }
    },
    (error: unknown) => {
      initialization = { status: 'idle' }
      throw error
    },
  )
  initialization = { status: 'loading-async', ready }
  return ready
}

/**
 * Synchronous init from bytes or a compiled module, e.g. in a worker.
 * Throws if initialization is already in progress. Once ready, this is a no-op.
 */
export function initSync(source: BufferSource | WebAssembly.Module): void {
  if (initialization.status === 'initialized') return
  if (initialization.status === 'loading-async') {
    throw new Error('@termysh/core: async Wasm initialization is in progress; await init() instead')
  }
  if (initialization.status === 'loading-sync') {
    throw new Error('@termysh/core: synchronous Wasm initialization is in progress')
  }

  initialization = { status: 'loading-sync' }
  try {
    initWasmSync({ module: source })
    initialization = { status: 'initialized', ready: Promise.resolve() }
  } catch (error) {
    initialization = { status: 'idle' }
    throw error
  }
}

export function isInitialized(): boolean {
  return initialization.status === 'initialized'
}

/** Throws a helpful error when the module is used before `init()`. */
export function assertInitialized(): void {
  if (!isInitialized()) {
    throw new Error('@termysh/core: call `await init()` before creating a terminal')
  }
}

async function load(source: WasmSource | undefined): Promise<void> {
  const resolved = source ?? new URL('./termy.wasm', import.meta.url)
  if (resolved instanceof URL && resolved.protocol === 'file:') {
    // Node and Bun cannot fetch file: URLs.
    const { readFile } = await import(/* @vite-ignore */ 'node:fs/promises')
    await initWasm({ module_or_path: await readFile(resolved) })
    return
  }
  await initWasm({ module_or_path: resolved as InitInput | Promise<InitInput> })
}
