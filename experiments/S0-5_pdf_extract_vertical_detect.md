# S0-5 横書きデータ PDF ローカル抽出＆縦書き崩れ検知（実験記録）

- 実施日: 2026-12-25
- 担当: `pdf-web`
- クレート: `crates/taibon-pdf`（MIT・純 Rust・C/C++ 依存ゼロ）
- 判定: **Go（条件付き：律さん提供の実台本 PDF 検証は「未確認（実PDF提供待ち・検証後 `_private/` から即時削除）」）**

---

## 1. 結論

純 Rust（`lopdf v0.48.0` 最小構成・`default-features = false`）によるローカル専用 PDF テキスト抽出＆縦書き/スキャン検知クレート `crates/taibon-pdf` を実装し、以下をすべて実測で実証した。

- **純 Rust ＆ Wasm 両対応**: `cargo check --target wasm32-unknown-unknown` がエラー 0・警告 0 で通過（C/C++ ツールチェーン不要・ブラウザ内ローカル処理にそのまま組み込み可能）。
- **テスト用合成日本語 PDF 4種＋不正 PDF ガード全 PASS**: `cargo test` 全 **11 件**（単体 1 件＋結合 10 件、CLI バイナリ `taibon-pdf-cli extract` の実ファイル JSON 出力含む）が全 PASS。
- **1,089字横書き日本語 PDF の抽出性能（未最適化デバッグビルド実測）**: 抽出完全一致、処理時間 中央値 **4.260 ms**（最小 **3.516 ms** / 最大 **4.867 ms**）。
- **コピーレフト依存ゼロ**: `cargo tree`（ネイティブおよび `wasm32-unknown-unknown`）にて GPL / LGPL / AGPL / CC-BY-SA クレート **0 件**を確認。

---

## 2. 実装アーキテクチャと対応機能

| ファイル | 役割 |
|---|---|
| `crates/taibon-pdf/Cargo.toml` | スタンドアロン Cargo パッケージ（空 `[workspace]`、`rlib` + `taibon-pdf-cli`、`wasm32` 対応） |
| `crates/taibon-pdf/src/cmap.rs` | 純 Rust `ToUnicode` CMap パーサー（`begincodespacerange` / `beginbfchar` / `beginbfrange` 範囲・配列指定 / UTF-16BE サロゲートペア対応） |
| `crates/taibon-pdf/src/font.rs` | `/Resources` 継承探索、縦書きフォント検知（`-V` 終了・`/WMode 1`）、`Identity-H` 2バイト CID / UTF-16BE / WinAnsi フォールバック復号 |
| `crates/taibon-pdf/src/layout.rs` | `FlateDecode` 等ストリーム展開、`q/Q/cm`＋`BT..ET` 内 `Tm/Td/TD/TL/T*/Tf/Tj/TJ/'/"` 座標追跡、Y 近似クラスタリング＋X 昇順行復元、`/XObject /Image` 再帰カウント |
| `crates/taibon-pdf/src/lib.rs` | 公開 API（`extract_from_bytes` / `extract_from_bytes_json`）と決定論的 `LayoutStatus` 判定 |
| `crates/taibon-pdf/src/main.rs` | CLI バイナリ `taibon-pdf-cli`（`extract <pdf_path>` で JSON 出力、外部通信ゼロ） |
| `crates/taibon-pdf/tests/integration_tests.rs` | 合成日本語 PDF 4種＋崩れ・暗号化・破損・WinAnsi・CLI・1,089字ベンチの自動テスト |

### 決定論的レイアウト判定ルール（`classify_layout`）

誤検出（通常の横書き複数行台本を縦書きと誤認すること）を抑えるため、以下の優先順位で決定論的に分類する。

| 優先順 | `LayoutStatus` | 発火条件 | ユーザー案内（`manual_paste_recommended`） |
|---:|---|---|---|
| 0 | `EncryptedOrCorrupt` | 空入力 / `lopdf` 構造エラー / `/Encrypt` 辞書あり | 破損・暗号化エラー＋手動貼付誘導（`true`） |
| 1 | `ImageOnlyWarning` | `total_chars == 0`（`/XObject /Image` 件数も併記） | スキャン PDF 警告＋OCR 非対応・手動貼付誘導（`true`） |
| 2 | `VerticalDetected` | `has_vertical_font`（`-V` / `/WMode 1`）**または**（`total_step_count >= 4` かつ `vertical_step_ratio >= 0.45`） | 縦書き検知警告＋手動貼付誘導（`true`） |
| 3 | `FragmentedWarning` | `total_lines >= 6` かつ `single_char_line_ratio >= 0.50` | 1文字細切れ行多発（段組・縦書き崩れ疑い）警告＋手動貼付誘導（`true`） |
| 4 | `HorizontalOk` | 上記いずれにも該当しない | 正常抽出・警告なし（`false`） |

> **誤検出低減の工夫**:
> 1. 通常の横書き改行（例: 15文字の行から次の行へ `Td(0, -20)` で移動）は `|Δy| > |Δx|` になるため、単純な移動方向だけでは誤検出する。本実装では **前後とも 1〜2 文字単位の短い断片どうしの縦移動** のみを `vertical_step_count` に計上することで、通常の横書き複数行台本では `vertical_step_ratio = 0.0` を維持した。
> 2. 実用日本語 PDF に多い `TJ` 配列内の微小カーニング調整（例: `-40`）は同一断片へ統合し、文字単位の過剰分断を防いでいる。

---

## 3. 自動テスト・ベンチマーク実測結果

### 3-1. `cargo test` 実測（全 11 件 PASS・警告 0 件）

実行コマンド:
```bash
cd <repo-root>/crates/taibon-pdf && \
CARGO_TARGET_DIR=<repo-root>/target cargo test -- --nocapture
```

| テスト名 | 検証対象 | 実測結果 |
|---|---|---|
| `cmap::tests::parses_bfchar_and_bfrange_and_surrogate_pair` | `bfchar` / `bfrange`（範囲・配列）/ UTF-16BE サロゲートペア（`𠀋` U+2000B） | **PASS** |
| `test_01_normal_horizontal_japanese_pdf_exact_match` | ① 正常横書きデータ PDF（`ToUnicode` + `Identity-H` + `FlateDecode` + サロゲートペア） | **PASS**（`HorizontalOk`・全文完全一致・JSON 妥当） |
| `test_02_horizontal_dialogue_script_pdf_order_restoration` | ② 横書きセリフ台本 PDF（話者名＋複数行、`TJ` カーニング、逆順ストリームからの Y 降順/X 昇順復元） | **PASS**（`HorizontalOk`・行順完全一致・`vertical_step_ratio = 0.0`） |
| `test_03a_vertical_pdf_detected_by_font_and_wmode` | ③-A 縦書き構造 PDF（`Identity-V` + `/WMode 1` + 1文字縦進行） | **PASS**（`VerticalDetected`・`has_vertical_font = true`・`manual_paste_recommended = true`） |
| `test_03b_vertical_pdf_detected_by_coordinate_progression_alone` | ③-B 縦書き構造 PDF（フォント名は横書き `Identity-H` のまま、座標のみ 1文字縦進行） | **PASS**（`VerticalDetected`・`has_vertical_font = false`・`vertical_step_ratio >= 0.9`） |
| `test_04_image_only_scan_pdf_triggers_ocr_warning` | ④ 画像のみスキャン PDF（`/XObject /Image` 1件・テキスト命令 0件） | **PASS**（`ImageOnlyWarning`・`image_xobject_count = 1`・OCR非対応警告） |
| `test_05_fragmented_single_char_lines_triggers_warning` | ⑤ 1文字細切れ行崩れ PDF（段組崩れ疑い） | **PASS**（`FragmentedWarning`・`single_char_line_ratio >= 0.9`） |
| `test_06_corrupt_and_encrypted_pdf_safe_handling` | ⑥ 空データ・破損バイト列・`/Encrypt` 辞書付き暗号化 PDF | **PASS**（すべてパニックせず `EncryptedOrCorrupt`） |
| `test_07_winansi_fallback_and_quote_operators` | ⑦ `ToUnicode` なし WinAnsi フォールバック＋`TL`/`T*`/`'`/`"` 改行オペレータ | **PASS**（4行完全一致） |
| `test_08_cli_extract_json_end_to_end` | ⑧ CLI バイナリ `taibon-pdf-cli extract <pdf_path>` 実ファイル実行＆JSON 検証 | **PASS**（終了コード 0・JSON 正常） |
| `test_09_thousand_char_horizontal_script_speed_and_accuracy` | ⑨ 1,089字（27行・`FlateDecode` 圧縮・1,583 B）日本語台本 PDF 抽出精度＆5回計測 | **PASS**（全文完全一致・中央値 **4.260 ms**） |

### 3-2. 1,089字合成横書き台本 PDF 抽出時間実測（未最適化 `dev/test` プロファイル・5回計測）

- 対象 PDF サイズ: **1,583 bytes**（`FlateDecode` 圧縮）
- 抽出文字数 / 行数: **1,089 文字 / 27 行**（全文完全一致）
- 中央値: **4.260 ms**
- 最小値: **3.516 ms**
- 最大値: **4.867 ms**

### 3-3. `wasm32-unknown-unknown` ビルド確認＆CLI バイナリ実測

- `CARGO_TARGET_DIR=<repo-root>/target cargo check --target wasm32-unknown-unknown`: **成功**（エラー 0・警告 0、`lopdf` の `wasm_js` 機能のみターゲット限定有効化）
- `target/debug/taibon-pdf-cli` サイズ: **4.5 MiB**（`debug = 0`・未最適化バイナリ）

---

## 4. ライセンス監査結果（`cargo tree`）

ネイティブおよび `wasm32-unknown-unknown` の全依存クレートを `cargo tree -f "{p} [{l}]"` で確認した。

- 主要直接依存:
  - `taibon-pdf v0.1.0` — `MIT`
  - `lopdf v0.48.0` — `MIT`（`default-features = false` により `chrono`/`rayon` を除外）
  - `serde v1.0.230` — `MIT OR Apache-2.0`
  - `serde_json v1.0.157` — `MIT OR Apache-2.0`
  - `flate2 v1.1.11`（dev-dependency / `lopdf` 経由、`rust_backend` = `miniz_oxide`）— `MIT OR Apache-2.0`
- 推移的依存に含まれる全ライセンス種別:
  - `MIT`, `Apache-2.0`, `BSD-3-Clause`, `Zlib`, `Unicode-3.0`, `0BSD`, `Unlicense`
- **コピーレフト（GPL / LGPL / AGPL / CC-BY-SA）該当クレート**: **0 件**

---

## 5. 未確認事項と既知の制約（正直な記録）

- **律さん提供の実台本 PDF 検証**: **未確認（実PDF提供待ち・検証後 `_private/` から即時削除）**。
  - 今回の S0-5 検証は、すべてテストコード内でプログラム生成した合成日本語 PDF による再現検証であり、実務の Word / InDesign / Google ドキュメント / Adobe Acrobat 出力 PDF（特にフォントサブセット埋め込み・複雑な `CMap`・ルビ付き行・2段組・枠線付き台本表）での実測は未実施。
- **既知の技術的制約（スコープ外）**:
  - スキャン画像 PDF の OCR（文字認識）は非対応（設計どおり `ImageOnlyWarning` で手動貼付へ誘導）。
  - 暗号化（パスワード保護）PDF の復号は非対応（設計どおり `EncryptedOrCorrupt` で手動貼付へ誘導）。
  - 埋め込み `ToUnicode` CMap を欠落した独自エンコーディング CID フォント（事前定義 Adobe-Japan1 CID 番号表のみに依存する一部旧式 PDF）は、実台本 PDF 検証で遭遇した場合に Phase 2 以降で CID→UCS 補助テーブル追加を検討する。
