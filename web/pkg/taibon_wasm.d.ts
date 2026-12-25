/* tslint:disable */
/* eslint-disable */

/**
 * Web UI（JavaScript）から直接インスタンス化して使う統合版の台本読み・アクセント解析クラス
 */
export class WasmTaibonAnalyzer {
    free(): void;
    [Symbol.dispose](): void;
    analyze_json(text: string): string;
    dict_token_count(): number;
    load_tier2(tier2_bytes: Uint8Array | number[]): number;
    constructor(dict_bytes: Uint8Array | number[]);
    total_dict_token_count(): number;
}

export function extract_pdf_wasm(pdf_bytes: Uint8Array | number[]): string;

export function recompute_phrase_wasm(reading_kana: string, accent_nucleus: number): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_wasmtaibonanalyzer_free: (a: number, b: number) => void;
    readonly extract_pdf_wasm: (a: number, b: number, c: number) => void;
    readonly recompute_phrase_wasm: (a: number, b: number, c: number, d: number) => void;
    readonly wasmtaibonanalyzer_analyze_json: (a: number, b: number, c: number, d: number) => void;
    readonly wasmtaibonanalyzer_dict_token_count: (a: number) => number;
    readonly wasmtaibonanalyzer_load_tier2: (a: number, b: number, c: number, d: number) => void;
    readonly wasmtaibonanalyzer_new: (a: number, b: number, c: number) => void;
    readonly wasmtaibonanalyzer_total_dict_token_count: (a: number) => number;
    readonly __wbindgen_export: (a: number) => void;
    readonly __wbindgen_export2: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_add_to_stack_pointer: (a: number) => number;
    readonly __wbindgen_export3: (a: number, b: number) => number;
    readonly __wbindgen_export4: (a: number, b: number, c: number) => void;
    readonly __wbindgen_export5: (a: number) => void;
    readonly __wbindgen_export6: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
