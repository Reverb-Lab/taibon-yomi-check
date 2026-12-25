# P1-1 実験・検収記録：Phase 1 統合 Wasm パッケージ（`taibon-wasm`）＋ルートワークスペース統合

- **実験ID**: P1-1（Wave 2 / Phase 1 Web 統合 Wasm 検証）
- **担当**: `nlp-wasm`
- **検証日**: 2026-12-25
- **判定結論**: **`Go`（全ゲート合格・`web/pkg/` 凍結 API 確定）**
  - **合格ゲート①（統合 `web/pkg/taibon_wasm_bg.wasm` + `web/pkg/tier1_naist_jdic.bin` の `gzip -c` 合計 `<= 2,097,152 B` = 2.00 MiB）**: **合格** — CLI `gzip -c` 合計 **`2,088,176 B`（`1.9914 MiB`、上限以下）**、`gzip -9 -c` 合計 **`2,043,196 B`（`1.9485 MiB`）**、Cloudflare Pages 実配信相当の `brotli -q 11 -c` 合計 **`1,691,599 B`（`1.6132 MiB`、上限に対し `-405,553 B` = `80.66%`）**。
  - **合格ゲート②（実 `.wasm` 1,000字台本解析 `<= 2,000 ms` ＋ `extract_pdf_wasm` 横書き/縦書き疎通）**: **合格** — `web/pkg/taibon_wasm.js` を Node.js `v24.24.0` ESM で直接ロードし、1,041字台本 5回計測 **中央値 `6.062 ms` / 最大 `10.410 ms`**、合成横書き日本語 PDF 抽出 `HorizontalOk` 完全一致・合成縦書き PDF 検知 `VerticalDetected`（`manual_paste_recommended: true`）を確認。
  - **合格ゲート③（全6クレート統合ワークスペース `cargo test --workspace` 全 PASS ＆ `cargo tree --workspace` コピーレフト 0件）**: **合格** — 全6クレート計 **39/39 テスト PASS**、GPL / LGPL / AGPL / CC-BY-SA クレート **0件**。

---

## 1. 芯（1行結論）

**読み・アクセント解析（`taibon-analyzer`）と純 Rust ローカル PDF 抽出・縦書き検知（`taibon-pdf` / `lopdf`）を単一の `crates/taibon-wasm`（`web/pkg/taibon_wasm.js`）へ統合しても、Tier 1 辞書 33.4 万トークン込みで `gzip -c` 合計 `2,088,176 B`（1.99 MiB）・`brotli -q 11` 合計 `1,691,599 B`（1.61 MiB）に収まり、外部サーバー通信ゼロで PDF 抽出から読み・アクセント解析まで単一 Wasm モジュールで完結できることを実証した。**

---

## 2. ルートワークスペース統合構成と凍結 JS/Wasm API

### 2.1 ルート `Cargo.toml` ワークスペース（6クレート統合）

省ディスク・最小 Wasm バイナリのプロファイル（`debug = 0`, `incremental = false`, `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`）をルート `Cargo.toml` に一本化し、以下の全6クレートを単一ワークスペースへ統合した。

| クレート | 役割 | `cargo test --workspace` 結果 |
| :--- | :--- | :--- |
| `crates/taibon-tts` | `TtsEngine` 抽象化・localhost VOICEVOX 連携・自動フォールバック | 5 / 5 PASS |
| `crates/taibon-dict-builder` | `naist-jdic`（BSD-3-Clause）→ `TBDC v1` Tier 1 辞書コンパイラ | 2 / 2 PASS |
| `crates/taibon-analyzer` | 読み・東京式アクセント句・固有名詞非推測分離・要注意語 2,055語検出 | 5 / 5 PASS（単体1＋統合4） |
| `crates/taibon-pitch` | 純 Rust YIN/pYIN F0 推定・助詞付きモーラ核抽出・PCM 即時ゼロ消去 | 15 / 15 PASS |
| `crates/taibon-pdf` | 横書き日本語 PDF ローカル抽出・縦書き/細切れ/スキャン警告検知 | 11 / 11 PASS（単体1＋統合10） |
| `crates/taibon-wasm` | Phase 1 Web UI 用 `taibon-analyzer` + `taibon-pdf` 統合 Wasm 窓口 | 1 / 1 PASS |
| **合計** | **全 6 クレート統合** | **39 / 39 PASS** |

※`taibon-analyzer` には既定有効の `wasm-exports` feature を設け、`taibon-wasm` からは `default-features = false` で `rlib` リンクすることで、S0-2 単体 Wasm ビルド互換性を保ったまま `#[wasm_bindgen]` シンボル重複を排除した。

### 2.2 凍結 JS/Wasm API（`web/pkg/taibon_wasm.js`）

`pdf-web`（`web/js/app.js`）と共有する公開エクスポート4種を以下の通り確定・実機検証した。

1. `default` (`init(module_or_path?)`): Wasm モジュール初期化
2. `class WasmTaibonAnalyzer`:
   - `new WasmTaibonAnalyzer(dict_bytes: Uint8Array)`
   - `analyze_json(text: string): string`（`taibon_analyzer::ScriptAnalysis` JSON）
   - `dict_token_count(): number`（`333934`）
3. `recompute_phrase_wasm(reading_kana: string, accent_nucleus: number): string`（`taibon_analyzer::RecomputedPhrase` JSON）
4. `extract_pdf_wasm(pdf_bytes: Uint8Array): string`（`taibon_pdf::PdfExtractionResult` JSON）

---

## 3. 実測サイズ・ハッシュ・解析速度・PDF 抽出疎通

### 3.1 `web/pkg/` 配布物サイズ・圧縮サイズ・ハッシュ実測表

| ファイル | 未圧縮 Raw (Bytes) | CLI `gzip -c` (Bytes) | CLI `gzip -9 -c` (Bytes) | CLI `brotli -q 11 -c` (Bytes) | SHA-256 / MD5 |
| :--- | ---: | ---: | ---: | ---: | :--- |
| `web/pkg/taibon_wasm_bg.wasm`<br>(`analyzer` + `pdf`/`lopdf` 統合) | `901,497` | `359,367` | `358,095` | `279,297` | SHA-256: `94242a6fda4b84271dedf559d0aaafe088ac09760778fc2305518657088e0213`<br>MD5: `4a489c9dafca63ea99ab7f35fe1d59db` |
| `web/pkg/tier1_naist_jdic.bin`<br>(`TBDC v1` Tier 1 辞書) | `6,583,765` | `1,728,809` | `1,685,101` | `1,412,302` | SHA-256: `c967eab8c3546c56277b0b7d468979feffa95a0e4a0d9e08c48e6c042ec4f19d`<br>MD5: `3f2acac833f3f7f63df4ef0398ec31f2` |
| **合計（統合 Wasm + Tier 1 辞書）** | **`7,485,262`**<br>(7.14 MiB) | **`2,088,176`**<br>(**1.9914 MiB**) | **`2,043,196`**<br>(**1.9485 MiB**) | **`1,691,599`**<br>(**1.6132 MiB**) | **上限 `2,097,152 B` (2.00 MiB) 以下で合格** |

※補助グルーコード `web/pkg/taibon_wasm.js` は raw `13,570 B`（`gzip -c` で約 `3.9 KB`）。Node.js `zlib` による計測値（`artifacts/s0-2_wasm/integrated_wasm_benchmark.json`）でも `gzip(level=6)` 合計 `2,076,943 B`、`brotli(q=11)` 合計 `1,690,452 B` でともに 2.00 MiB 上限以下を確認済み。
※S0-2 単体 `taibon_analyzer.wasm`（raw `99,622 B` / `gzip -c` `40,200 B`）からの増分 `319,167 B`（gzip）は、純 Rust PDF 解析器 `lopdf`（`FlateDecode` / `LZW` / `Brotli` ストリーム展開＋文字エンコーディング復号 `encoding_rs`＋`ToUnicode` CMap パーサー）の統合によるものであり、外部 JS PDF ライブラリ（`pdf.js` 数 MiB）を一切読み込まず厳格 CSP（CDN ゼロ）のまま 2.0 MiB 以内に収めている。

### 3.2 Node.js 実 `.wasm` パフォーマンス＆`extract_pdf_wasm` 疎通実測

検証スクリプト：`artifacts/s0-2_wasm/verify_integrated_wasm.mjs`（Node.js `v24.24.0`, `darwin-arm64`）

- **凍結エクスポート4種の型・存在検査**: `default`, `WasmTaibonAnalyzer`, `recompute_phrase_wasm`, `extract_pdf_wasm` 全件 PASS
- **Tier 1 辞書初期化時間**（`new WasmTaibonAnalyzer(dictBytes)`、`333,934` トークン）: **`47.553 ms`**
- **1,041字オリジナル台本 5回連続解析（全文 JSON シリアライズ込み）**:
  - 5回計測値: **`[10.410, 6.908, 6.024, 6.062, 5.393] ms`**
  - **中央値: `6.062 ms`** / **最大値: `10.410 ms`**（合格上限 `2,000 ms` の約 1/330）
  - 検出内訳: `577` トークン / `283` アクセント句 / 🔴要確認 `4` 件 / 🟡複数読み・難読 `43` 件 / 🔵アクセント迷い `16` 件
- **手動修正再計算 API（`recompute_phrase_wasm("さっきゅうに", 0)`）**: `pitch_string: "LHHHH"` 一致確認
- **`extract_pdf_wasm` 合成日本語 PDF 2種疎通**:
  1. **横書き Type0 (`Identity-H` + `ToUnicode` CMap) PDF**: `status === "HorizontalOk"`, `full_text === "早急に代替案を精査し、重複した記述を割愛します。"` 完全一致
  2. **縦書き Type0 (`Identity-V` + `/WMode 1` + `ToUnicode` CMap) PDF**: `status === "VerticalDetected"`, `manual_paste_recommended === true` 警告発火一致

---

## 4. ライセンス整備と未確認区分

- **ライセンス文書整備済み**:
  - [LICENSE](../LICENSE): `MIT License`（`Copyright (c) 2026 Reverb Lab`）
  - [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md): 全ワークスペース依存クレート（`MIT` / `Apache-2.0` / `BSD-3-Clause` / `Zlib` / `0BSD` / `Unlicense` / `Unicode-3.0`、コピーレフト **0件**）、`naist-jdic` および `Open JTalk` の `BSD-3-Clause` 著作権表示全文、および S0-1 / Phase 2 外部 TTS 音声モデル非同梱・独自利用規約分離方針を明記。
- **未確認事項の引き継ぎ**:
  - 実ブラウザ UI 上での `web/pkg/taibon_wasm.js` 読み込み・DOM レンダリング・Web Speech 連携 E2E は `pdf-web` レーン（`P1-2_web_ui_e2e.md`）で検収する。
  - 律さんご提供の実台本・実 PDF による現場体感確認は手番ガイド（`docs/local_verification_guide.md`）に従いローカル環境で実施予定（現時点では **未確認**）。

---

## 5. 再現コマンド（独立検収用）

```bash
export CARGO_TARGET_DIR=<repo-root>/target
cd <repo-root>

# 1. 全6クレート統合テスト（計39テスト）
cargo test --workspace

# 2. web/pkg/ の CLI gzip -c 合計サイズ実測（合格条件: <= 2,097,152 B）
echo $(( $(gzip -c web/pkg/taibon_wasm_bg.wasm | wc -c) + $(gzip -c web/pkg/tier1_naist_jdic.bin | wc -c) ))

# 3. Node.js ESM による web/pkg/taibon_wasm.js 実機ベンチ＆PDF疎通検証
node artifacts/s0-2_wasm/verify_integrated_wasm.mjs

# 4. ワークスペース全体および Wasm ターゲットのライセンス監査
cargo tree --workspace -f "{p} [{l}]"
cargo tree -p taibon-wasm --target wasm32-unknown-unknown -f "{p} [{l}]"
```
