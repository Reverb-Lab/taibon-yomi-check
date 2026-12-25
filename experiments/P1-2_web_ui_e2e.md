# P1-2 Phase 1 Web 版 OSS（静的構成・Wave 3 Web v2 拡張）実装＆実ブラウザ E2E 検証記録

- 実施日: 2026-12-25
- 担当: `pdf-web`
- 対象ディレクトリ: `web/`（Cloudflare Pages 静的デプロイ対応・`web/pkg/` は `nlp-wasm` 生成物）
- 判定: **Go（条件付き：律さんの実ブラウザ試聴・Mac Safari / Windows Edge 実機確認・実台本 PDF 検証は未確認として明記）**

---

## 1. 結論

「専門記法ゼロ・耳で聞く→タップ→直す」を原則とした **Phase 1 Web 版 OSS（Wave 3 Web v2 拡張：2階層長尾辞書バックグラウンド読込・話者名/ト書き分離・ローカル高音質 TTS ブリッジ任意連携・難読同形異音テスト台本）** を `web/` 配下に実装し、実ローカルの **Google Chrome `159.0.8154.113`（`--headless=new`・隔離プロファイル・`127.0.0.1` 配信＋`_headers` CSP 適用）** にて全機能 E2E テストを実行・全 PASS した。

- **静的セキュリティ＆CSP監査**: 危険 API・許可外外部 URL・CDN・インライン `<script>`・インライン `style=`・ストレージ自動保存 **0 件**。CSP `connect-src` は `'self' http://127.0.0.1:50080 http://127.0.0.1:50021` のみ許可し、外部インターネット通信は引き続き完全遮断。
- **実行時セキュリティ監査**: 実 Chrome でのコンソールエラー / 例外 / CSP 違反 **0 件**、外部通信（`127.0.0.1` / `data:` / `blob:` 以外）**0 件**。ローカル TTS ブリッジ（`127.0.0.1:50080`）未起動時も赤エラーを出さず 0 秒で Web Speech API へフォールバック。
- **2階層辞書バックグラウンドロード**: 起動直後に Tier 1（`210,441` 語）で即時利用可能となり、続いてバックグラウンドで Tier 2（`SudachiDict` 統合 `485,966` 語・非ラティス行除外済）を `load_tier2(bytes)` で追加。バッジへ **`Tier 1+2 長尾辞書（SudachiDict統合）準備完了（696,407 語）`** を表示。
- **話者名・ト書き分離＆インラインルビ＆一般動詞回帰ガード**: 行頭の `ナレーター：` / `担当：` / `司会：` を話者バッジ（`🎙 ナレーター` 等）へ分離し、再生テキスト（`spoken_hiragana` / `utterance.text`）から話者名を完全除外。無音ト書き行（`（静かにページをめくる）`）は `🔇 ト書き` 表示＆発声自動スキップ、`星詠《ほしよみ》` インラインルビ 100% 尊重、`大人気ない`（`おとなげない`）vs `大人気`（`だいにんき`）の同形異音分離、およびデモ台本 #3 行の一般動詞回帰確認（`雨が降る`=`ふる`、`口に含んだ`=`ふくんだ`）をすべて実ブラウザ上で実証。
- **タップ修正 → かな反映 → Web Speech 再生ループ**: 編集モーダルでかなを `そうきゅうに`・核位置 2 へ変更すると `recompute_phrase_wasm` により `そう＼きゅうに` を即時再計算し、行の `spoken_hiragana` へ反映。直後の Web Speech API 再生（`Kyoko [ja-JP] (ローカル)`・`cancel()` 即リセット）で話者名なし・修正後かなのみが `utterance.text` に渡り、click→`onstart` 遅延 **29.8 ms（< 500 ms 合格）**。
- **PDF 抽出＆縦書き・スキャン警告**: `extract_pdf_wasm` にて横書き PDF（`HorizontalOk`）・縦書き PDF（`VerticalDetected`＋警告バナー表示）・画像のみスキャン PDF（`ImageOnlyWarning`＋OCR非対応警告表示）の3系統すべてを実 Wasm 上で疎通確認。
- **レスポンシブ＆テーマ**: デスクトップ `1280×800`（Light: Iridescent Liquid Glass / Dark: Obsidian Micro-Glass）およびスマホ `390×844`（Light）で横はみ出し **0 px**（`scrollWidth === clientWidth`）を実測確認。

---

## 2. 成果物一覧

| ファイル | 役割 |
|---|---|
| `web/index.html` | Phase 1 Web v2 UI 本体（厳格 `<meta CSP>`・Tier 1+2 / ブリッジ状態バッジ・難読テスト台本ボタン・台本チェック／20語録音補助タブ・タップ修正モーダル） |
| `web/_headers` | Cloudflare Pages 用厳格セキュリティヘッダ（`connect-src 'self' http://127.0.0.1:50080 http://127.0.0.1:50021` / `frame-ancestors 'none'` / `Permissions-Policy`） |
| `web/css/design-tokens.css` | ライト（Iridescent Liquid Glass）／ダーク（Obsidian Micro-Glass）配色トークン |
| `web/css/app.css` | ガラスカード・話者バッジ・ト書きバッジ・ルビ＆高低ステップバー・下がり目 `＼`・モーダル・レスポンシブ定義 |
| `web/js/app.js` | 2階層 Wasm 辞書ロード・話者/ト書き分離表示・タップ修正・ローカル高音質ブリッジ任意連携（500msプローブ＆0秒フォールバック）・Web Speech API 再生ループ・PDF 抽出・要確認一覧コピー |
| `web/js/sample-data.js` | 標準3秒体験サンプル台本＋「難読・同形異音テスト台本」（架空オリジナル・実台本/作品名/クライアント名ゼロ） |
| `web/js/recorder.js` | S0-3 助詞付き20語録音ローカル補助（16-bit PCM WAV 生成・Float32 バッファ即時ゼロ埋め破棄） |
| `web/assets/s0-3_word_list_20.json` | 20語録音リスト（`experiments/s0-3_word_list_20.json` の同期コピー） |
| `web/tests/web-e2e.test.mjs` | Node.js 標準テストランナー＋実 Chrome CDP による自動 E2E スイート |

---

## 3. セキュリティ＆プライバシー設計の検証結果

### 3-1. `web/_headers` と `<meta CSP>` の整合
- `_headers` 適用ポリシー:
  `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' http://127.0.0.1:50080 http://127.0.0.1:50021; font-src 'self'; object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'`
- `index.html` の `<meta http-equiv="Content-Security-Policy">` は、meta 非対応の `frame-ancestors` を除き上記と完全一致。
- ローカル高音質 TTS ブリッジ（`http://127.0.0.1:50080`）の自動プローブは `window.location.hostname` が `127.0.0.1` / `localhost` のローカル配信時のみ 500 ms タイムアウトで実行し、外部公開環境からの不要な接続試行やコンソールエラーを防ぐ。
- 静的監査テスト（`web/tests/web-e2e.test.mjs` Test #1）により、`web/`（`pkg/`・`tests/` 除く）で以下がすべて **0 件**であることを自動検証済み:
  - DOM 文字列挿入・動的コード実行系 API
  - インライン `<script>`（`src` なし）およびインライン `style=` 属性
  - 許可された 2 ローカルポート（`127.0.0.1:50080` / `127.0.0.1:50021`）以外の全外部 URL・CDN・アクセス解析
  - ブラウザ永続ストレージへの台本本文自動保存

---

## 4. 実 Chrome E2E テスト実測値（`node --test web/tests/web-e2e.test.mjs`）

- 実行コマンド: `node --test <repo-root>/web/tests/web-e2e.test.mjs`
- ブラウザ: Google Chrome `159.0.8154.113`（`--headless=new`・macOS arm64・一時隔離プロファイル・テスト終了時に即時削除）
- 配信サーバー: `127.0.0.1` 一時ローカル HTTP サーバー（テスト終了時に確実に `server.close()` 停止）

| 検証項目 | 実測結果 | 判定 |
|---|---|---|
| 1. 静的セキュリティ＆CSP整合監査 | 危険 API・許可外外部 URL・ストレージ保存 **0 件**・CSP 整合 | **PASS** |
| 2. 2階層 Wasm 辞書ロード | Tier 1 **210,441 語** → Tier 1+2 合計 **696,407 語**（`SudachiDict統合` バッジ確認） | **PASS** |
| 3. `?demo=1` サンプル解析＆話者分離＆回帰ガード | 167 文字 / 6 文 / **1.8 ms**（🔴2 / 🟡9 / 🔵6）・話者バッジ 4 件・`なれーたー` 非混入・#3 行 `降る→ふる` / `含んだ→ふくんだ` 確認 | **PASS** |
| 4. タップ修正＋`recompute_phrase_wasm` | `そうきゅうに` 核2 → `そう＼きゅうに` 再計算＆行 `spoken_hiragana` 反映 | **PASS** |
| 5. Web Speech API 再生＆ブリッジフォールバック | ブリッジ未起動時 0 秒フォールバック・`Kyoko [ja-JP] (ローカル)`・話者名なし修正かな送信・click→`onstart` **29.8 ms**（`< 500 ms`） | **PASS** |
| 6. 難読・同形異音テスト台本＆インラインルビ | `大人気ない`=`おとなげない` / `大人気`=`だいにんき` / `星詠《ほしよみ》`=`ほしよみ` / ト書き発声スキップ / 話者バッジ 4 件すべて確認 | **PASS** |
| 7. 要確認一覧コピー | 音響監督向け整形テキスト生成・`✅ 要確認一覧をコピーしました` 確認 | **PASS** |
| 8. `extract_pdf_wasm` 疎通（3種） | 横書き `HorizontalOk` / 縦書き `VerticalDetected`＋警告 / 画像 `ImageOnlyWarning`＋OCR警告 | **PASS** |
| 9. 20語録音補助＆ゼロ埋め破棄 | 20 語描画・RIFF/WAVE 52 B 正常生成・Float32 全要素 `0.0` 化確認 | **PASS** |
| 10. デスクトップ `1280×800`（Light / Dark） | `scrollWidth = 1280 / clientWidth = 1280`（横はみ出し 0） | **PASS** |
| 11. スマホ `390×844`（Light） | `scrollWidth = 390 / clientWidth = 390`（横はみ出し 0） | **PASS** |
| 12. コンソールエラー / 外部通信 | エラー **0 件** / 外部通信 **0 件** | **PASS** |

---

## 5. 未確認事項（正直な区分）

- **Mac 通常ウィンドウ（Chrome / Safari）での実耳聴取・スピーカー出音品質**: 未確認（律さんの実ブラウザ試聴待ち）。
- **ローカル高音質ブリッジ（`taibon-tts-bridge` 実起動状態）との実耳通し試聴**: 未確認（実ウィンドウ起動時の人間確認待ち；未起動時 0 秒フォールバックと CSP 許可は E2E 実証済み）。
- **実マイクを使った20語録音（`getUserMedia` 実録音）と S0-3 実声精度検証**: 未確認（律さんの録音手番待ち）。
- **Windows（Edge / Chrome）および iOS Safari 実機での挙動**: 未確認。
- **律さん提供の実台本 PDF の Web UI からの実ドロップ検証**: 未確認（実PDF提供待ち・検証後 `_private/` から即時削除）。
