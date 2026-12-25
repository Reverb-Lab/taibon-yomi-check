// wasm.rs — WebAssembly（wasm32-unknown-unknown）向けの公開窓口モジュール（Tier 2 長尾辞書バックグラウンド追加ロード対応）
// JavaScript 側から Tier 1 / Tier 2 辞書バイト列と台本テキストを受け取り、解析結果を JSON で返します。

#[cfg(all(target_arch = "wasm32", feature = "wasm-exports"))]
use crate::{recompute_accent_phrase_json, TaibonAnalyzer};
#[cfg(all(target_arch = "wasm32", feature = "wasm-exports"))]
use wasm_bindgen::prelude::*;

/// JavaScript / TypeScript から直接呼び出せる Wasm 版の台本読み・アクセント解析エンジン
#[cfg(all(target_arch = "wasm32", feature = "wasm-exports"))]
#[wasm_bindgen]
pub struct WasmTaibonAnalyzer {
    inner: TaibonAnalyzer,
}

#[cfg(all(target_arch = "wasm32", feature = "wasm-exports"))]
#[wasm_bindgen]
impl WasmTaibonAnalyzer {
    // Tier 1 バイナリ辞書（Uint8Array）を受け取って解析器を初期化するコンストラクタ。dict_bytes: 辞書バイト列 → 戻り値: WasmTaibonAnalyzer
    #[wasm_bindgen(constructor)]
    pub fn new(dict_bytes: &[u8]) -> Result<WasmTaibonAnalyzer, JsValue> {
        let inner =
            TaibonAnalyzer::from_dict_bytes(dict_bytes).map_err(|e| JsValue::from_str(&e))?;
        Ok(Self { inner })
    }

    // Tier 2 長尾辞書（SudachiDict 統合データ）を追加ロードし、Tier 1+2 の合計トークン件数を返す。tier2_bytes: Tier 2 バイト列 → 戻り値: 合計件数
    pub fn load_tier2(&mut self, tier2_bytes: &[u8]) -> Result<u32, JsValue> {
        self.inner
            .load_tier2(tier2_bytes)
            .map(|n| n as u32)
            .map_err(|e| JsValue::from_str(&e))
    }

    // 台本テキスト全文を解析し、話者分離・インラインルビ反映済みの JSON 文字列を返す。text: 台本文字列 → 戻り値: JSON文字列
    pub fn analyze_json(&self, text: &str) -> Result<String, JsValue> {
        self.inner
            .analyze_script_json(text)
            .map_err(|e| JsValue::from_str(&e))
    }

    // ロードされている全辞書の合計トークン件数を返す。引数なし → 戻り値: トークン件数
    pub fn dict_token_count(&self) -> u32 {
        self.inner.dict_token_count() as u32
    }

    // 明示的な Tier 1 + Tier 2 合計トークン件数取得メソッド。引数なし → 戻り値: トークン件数
    pub fn total_dict_token_count(&self) -> u32 {
        self.inner.total_dict_token_count() as u32
    }
}

// ユーザーがかなやアクセント核位置を手動修正したときに、辞書ロード不要で即座にモーラ・H/L配列を再計算する Wasm 純関数
#[cfg(all(target_arch = "wasm32", feature = "wasm-exports"))]
#[wasm_bindgen]
pub fn recompute_phrase_wasm(reading_kana: &str, accent_nucleus: u8) -> Result<String, JsValue> {
    recompute_accent_phrase_json(reading_kana, accent_nucleus).map_err(|e| JsValue::from_str(&e))
}
