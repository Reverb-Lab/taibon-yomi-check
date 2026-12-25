# P2-1 Phase 2 Tauri デスクトップ版 ＆ Web 版デュアルモード UI 検証記録

- 実施日: 2026-12-25
- 担当: `pdf-web`
- 対象ディレクトリ: `web/`（`web/pkg/` 非接触・Phase 1 静的 Web 版と Phase 2 Tauri v2 デスクトップ版のデュアルモード構成）
- 判定: **Go（条件付き：Tauri 実ウィンドウ上の実耳試聴・実マイク声登録・実台本 PDF 検証は未確認として明記）**

---

## 1. 結論

既存の `web/` フロントエンドを、**Phase 1 静的 Web 版（ブラウザ単体・ストレージ自動保存ゼロ・Wasm＋Web Speech API）** の完全非退行を保ったまま、**Phase 2 Tauri v2 デスクトップ版（`window.__TAURI__?.core?.invoke` 自動検出）** へシームレスに拡張した。

- **`node --test web/tests/web-e2e.test.mjs`**: 全 **3/3 PASS**（所要 **5.23 s**）
  1. **静的セキュリティ＆CSP監査（`tauri-client.js` 含む）**: 危険 API・許可外外部 URL・インライン `<script>`/`style=`・ストレージ自動保存 **0 件**。
  2. **Phase 1 Web モード完全回帰**: Tier 1+2 合計 **696,407 語**・サンプル解析 **2.0 ms**・話者分離（`なれーたー` 非混入）・`降る→ふる`/`含んだ→ふくんだ` 回帰ガード・難読テスト台本（`おとなげない`/`だいにんき`/`ほしよみ`/ト書きスキップ）・Web Speech 遅延 **34.7 ms**・PDF 3系統・20語録音ゼロ破棄・Desktop `1280×800` / Mobile `390×844` 横はみ出し **0**・Phase 2 専用 UI 非表示確認・コンソールエラー **0**・外部通信 **0**。
  3. **Phase 2 Tauri モック IPC E2E**: 4階層辞書コンテキスト表示・案件辞書オーバーレイ名札（`案件辞書`）・固有名詞デフォルトスコープ強制ガード（初期=`project`、`global_user` は明示承認チェック必須）・声でアクセント登録（JS 側 `Float32Array.fill(0)` 全要素ゼロ消去＋発音採点表記ゼロ）・NDA 案件辞書一括破棄（`purge_project_dict`）・縦書き PDF Stage 2B 列順復元トグル（`reconstruct_vertical: true`）・デスクトップ内蔵 TTS（`VOICEVOX Core (四国めたん)`）・コンソールエラー **0**・外部通信 **0**。

---

## 2. 成果物一覧

| ファイル | 役割 |
|---|---|
| `web/js/tauri-client.js` | 新規：`isTauriDesktop()` 安全検出＋凍結 Tauri IPC コマンド全11種ラッパー＋`registerAccentByVoiceAndWipe`（JS 側 `Float32Array.fill(0)` 保証） |
| `web/index.html` | Phase 2 専用 4階層辞書バー・縦書き復元トグル・モーダル内スコープ選択/固有名詞承認チェック/声登録パネル・登録語一覧ドロワー（Phase 1 ではすべて `is-hidden`） |
| `web/css/app.css` | Phase 2 デスクトップバー・登録語ドロワー・スコープ名札（`.dict-scope-tag`）・声登録パネルのガラススタイル定義 |
| `web/js/app.js` | デュアルモード起動・デスクトップ内蔵 TTS 多段フォールバック再生・4階層辞書保存/削除/NDA 破棄・固有名詞ガード・声登録 UI・縦書き復元 Stage 2B 連携 |
| `web/tests/web-e2e.test.mjs` | 3テスト構成（静的監査＋Phase 1 完全回帰＋Phase 2 モック IPC E2E） |

---

## 3. 凍結 Tauri IPC 連携仕様（`src-tauri` と 1:1 整合）

| IPC コマンド | 用途 | UI 側の安全ガード |
|---|---|---|
| `get_desktop_status` | 内蔵 TTS 一覧（本命 VOICEVOX Core C / Irodori v5 / 次点 piper-plus 1.20 B）・辞書総語数 | 起動時1回取得・音声セレクトへ反映 |
| `list_dict_contexts` / `create_dict_context` | クライアント・案件の一覧・新規作成 | インライン作成フォーム（外部通信なし） |
| `purge_project_dict` | NDA 案件辞書の一括破棄 | 選択中案件のみ破棄→一覧・解析結果を即時更新 |
| `list_user_dict_entries` / `upsert_user_dict_entry` / `delete_user_dict_entry` | 4階層辞書（`案件 > クライアント > 共通 > ベース`・`0600`）管理 | 🔴固有名詞は既定 `project`（未選択時 `client`）、`global_user` は明示承認チェック必須 |
| `analyze_script_desktop` | Tier 1+2 ＋ 4階層辞書オーバーレイ適用解析 | `user_dict_scope` をフレーズ名札（`.dict-scope-tag`）で可視化 |
| `extract_pdf_desktop` | PDF 抽出（`reconstruct_vertical: bool`） | Phase 2 のみ縦書き復元 Stage 2B トグル表示（Phase 1 は警告→手動貼付維持） |
| `register_accent_by_voice` | 助詞付き発話 PCM からの核抽出（入力補助専用） | JS 側 `Float32Array.fill(0)` 即時ゼロ消去＋**発音採点スコア一切非表示** |
| `synthesize_speech_desktop` | VOICEVOX HTTP → VOICEVOX Core → Irodori → piper-plus 1.20 | 失敗時は Web Speech API へ 0 秒フォールバック |

---

## 4. 未確認事項（正直な区分）

- **Tauri 実ウィンドウ（macOS 実バイナリ起動状態）での実 IPC 通し操作・実耳試聴**: 未確認（実アプリ起動での人間確認待ち；今回は実 Chrome へのモック IPC 注入で UI と全11コマンド契約を検証）。
- **実マイクでの「声でアクセント登録（助詞『が』付き2秒発話）」の実録音体験**: 未確認（律さんの実録音確認待ち）。
- **律さん提供の実縦書き台本 PDF での Stage 2B 列順復元精度**: 未確認（実PDF提供待ち・検証後 `_private/` から即時削除）。
