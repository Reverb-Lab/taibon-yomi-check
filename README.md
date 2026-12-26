# taibon-yomi-check（台本読み・アクセント下読みチェックツール）

声優・ナレーターが収録前の台本チェックで直面する **「読み間違い・アクセント迷い・固有名詞の確認漏れ」** を、外部へ 1 バイトも送信せず自分のブラウザ／パソコン内だけで素早く洗い出すためのオープンソース（MIT License・`v0.2.0`）ツールです。

- **公開 Web アプリ（Cloudflare Pages）**: <https://taibon-yomi-check.pages.dev>
- **GitHub リポジトリ**: <https://github.com/Reverb-Lab/taibon-yomi-check>

---

## 設計思想と操作原則

- **専門記法ゼロ、「耳で聞く → タップ → 直す」**: 記号や辞書コマンドを覚える必要はありません。本文を貼るだけで自動ルビ・高低ステップ・下がり目 `＼` が表示され、その場で聴いてタップで直せます。
- **既定 `0.65x`＋句間ポーズ `0.28s`＋2回読みモード**: 1回目「単語ごとゆっくり（`0.65x`＋句間 `0.28s`＋抑揚 `1.20`）」→ `550ms` 無音 → 2回目「一文つなぎ標準（`1.00x`）」で、アクセントの滝と文全体の流れを 1 タップで確認できます。
- **推測して誤魔化さない要確認 3 分類**:
  - 🔴 **固有名詞・未知語**（`ProperNounOrUnknown`）: 人名・社名・作品固有語は勝手に決めつけず「要確認」として切り分けます。
  - 🟡 **難読・複数読み**（`MultipleOrRareReading`）: 慣用読みや読み分けが必要な漢語・語彙をハイライトします。
  - 🔵 **アクセント迷い語**（`ConfusableAccent`）: 同形異音・平板/尾高/頭高で迷いやすい語を可視化します。
- **完全ローカル・プライバシー最優先**:
  - 外部 API 送信・CDN（外部配信サーバー）読み込み・アクセス解析・テレメトリ（利用状況送信）はすべて **ゼロ**。
  - 台本本文を `localStorage` へ自動保存せず、厳格な CSP（Content Security Policy＝ブラウザの通信・実行制限ルール）で保護します。
  - Web Speech の読み上げは、ブラウザがローカルと報告する音声（`localService === true`）を使います。対応する音声がない環境では、読み上げ以外の下読み機能を利用できます。

---

## 構成（Phase 1 Web Wasm 版 ＋ Phase 2 Tauri v2 デスクトップ版）

Cloudflare Pages などの静的ホスティング（Phase 1 Web Wasm・**696,407 語** 2階層辞書）と、オフライン完結型デスクトップアプリ（Phase 2 Tauri v2 `v0.2.0`）のデュアル構成です。

| ディレクトリ / クレート | 役割 |
|---|---|
| `web/` | 静的 Web / Tauri デュアル UI（厳格 CSP `_headers`・Light/Dark・`0.65x`＋2回読み既定・20語録音補助タブ） |
| `web/pkg/` | `taibon-wasm` コンパイル済み Wasm ＋ 2階層辞書（Tier 1 `tier1_naist_jdic.bin`＋Tier 2 `tier2_sudachi_longtail.bin` 計 **696,407 語**） |
| `crates/taibon-dict-builder/` | `open_jtalk-1.11` `naist-jdic`（BSD-3-Clause）＋ `SudachiDict`（Apache-2.0）から固有名詞を分離した 2階層辞書ビルダー |
| `crates/taibon-analyzer/` | 純 Rust 日本語形態素解析・アクセント句結合・インラインルビ `《》` 尊重・話者名/ト書き分離・4階層オーバーレイ適用 |
| `crates/taibon-dict-store/` | Phase 2 4階層ローカル永続辞書（`案件 > クライアント > 共通 > ベース`・Unix `0600`・固有名詞デフォルト案件/クライアント隔離・NDA 一括破棄） |
| `crates/taibon-pdf/` | 純 Rust 横書き PDF 抽出＆Stage 2B 縦書き列順復元（右→左・小フォントルビ分離）・スキャン警告検知（Wasm 対応） |
| `crates/taibon-wasm/` | `taibon-analyzer` ＋ `taibon-pdf` をブラウザ向けに統合する単一 Wasm バインディング |
| `crates/taibon-tts/` | `TtsEngine` 抽象化・多段自動フォールバック（`VOICEVOX HTTP` → 本命 `VOICEVOX Core 0.17.1` → `Irodori-TTS v5 Core ML` → 次点 `piper-plus 1.55`）・2回読み結合・`127.0.0.1:50080` ブリッジ |
| `crates/taibon-pitch/` | 純 Rust YIN/pYIN 助詞付き F0 核抽出（促音 `220ms` 安全ブリッジ・入力補助専用・発音採点非実装・PCM 即時ゼロ消去） |
| `src-tauri/` | Phase 2 Tauri v2 デスクトップアプリ本体（`taibon-yomi-check-desktop` `v0.2.0`・テレメトリ無効・7系統 11 IPC コマンド） |
| `scripts/cleanup_private.sh` | `_private/` の実台本・実録音を安全に削除する専用スクリプト（既定 dry-run） |

---

## ローカル起動方法

### Phase 1 Web UI（ブラウザ単体）
```bash
cd web && python3 -m http.server 8765 --bind 127.0.0.1
```
ブラウザで `http://127.0.0.1:8765/` を開いて利用してください（`?demo=1` でサンプル台本 3 秒体験、`?theme=dark` でダークテーマ起動）。使い終わったらターミナルで `Ctrl+C` を押して停止します。
Web UI は縦書き PDF を検知して手動貼付を案内します。列順復元とルビ分離はデスクトップ版の「縦書き PDF 列順復元」で利用できます。

### Phase 2 Tauri v2 デスクトップ版（ローカルビルド＆起動）

Rust と [Tauri の OS 別ビルド前提条件](https://v2.tauri.app/start/prerequisites/) を用意してください。ワークスペース全体のテストにも同じ前提条件が必要です。Ubuntu 22.04 では以下を実行します。

```bash
sudo apt-get update
sudo apt-get install -y --no-install-recommends pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev
```

```bash
CARGO_TARGET_DIR=$PWD/target cargo build -p taibon-yomi-check-desktop
./target/debug/taibon-yomi-check-desktop
```
※内蔵標準 TTS（本命 `VOICEVOX Core 0.17.1` 単一話者 `0.vvm`）を使う場合は、各音声モデルの利用規約に同意のうえ `~/.cache/taibon-yomi-check/voicevox_core/` へ配置してください（自動ダウンロードは行いません）。

---

## テスト・検証の実行方法

Web E2E には Node.js 22 以上と Google Chrome が必要です。標準の場所に Chrome がない場合は環境変数 `TAIBON_CHROME_BIN` に実行ファイルのパスを指定してください。既定の E2E では Web Speech の音声出力をモックし、ブラウザ上で再生制御を検証します。ローカル音声を利用できる環境で、実際の再生開始が 500 ms 未満かを測る場合は `TAIBON_TEST_REAL_SPEECH=1 node --test web/tests/web-e2e.test.mjs` を実行してください。

```bash
# Rust ワークスペース全単体・結合テスト（全 8 クレート）
CARGO_TARGET_DIR=$PWD/target cargo test --workspace

# 現在のターゲットで使われる Cargo 依存の宣言ライセンスを表示
CARGO_TARGET_DIR=$PWD/target cargo tree --workspace -f "{p} [{l}]"

# Phase 1 Web / Phase 2 Tauri モック IPC E2E テスト（Node.js）
node --test web/tests/web-e2e.test.mjs

# S0-3 助詞付き F0 核抽出 20 語合成セルフテスト
CARGO_TARGET_DIR=$PWD/target cargo run --release --bin taibon-pitch-cli -- \
  selftest-synth --list experiments/s0-3_word_list_20.json
```

---

## プライバシーと実データ管理

1. **実台本・実録音は Git に絶対に入れない**: ローカル検証で使う未公開台本 PDF や実録音 WAV は、`.gitignore` 除外済みの `_private/` 配下だけに一時配置してください。
2. **PCM 音声バッファの即時ゼロ消去**: `crates/taibon-pitch` は録音データをディスクへ書かず、解析終了時（エラー終了時含む）に `write_volatile`＋メモリバリアで全サンプルをゼロ上書き破棄します（UI 側の `Float32Array` も `.fill(0)` で即時破棄）。
3. **検証後の掃除**:
   ```bash
   bash scripts/cleanup_private.sh          # まず削除対象を dry-run で確認
   bash scripts/cleanup_private.sh --execute # 確認後に本削除（.gitkeep は自動保持）
   ```

---

## ライセンスと外部音声モデルの取り扱い

- **本体コード**: **MIT License**（詳細は [LICENSE](./LICENSE) および [THIRD_PARTY_LICENSES.md](./THIRD_PARTY_LICENSES.md) を参照）。全ターゲットの Cargo メタデータには、MIT または Apache-2.0 を選べる `r-efi` の2バージョンがあり、選択肢に LGPL-2.1-or-later が含まれます。Linux デスクトップの GTK・WebKitGTK は、LGPL 部分を含む OS 側のライブラリです。
  - Phase 2 デスクトップ版（`src-tauri` / `tauri v2`）の推移依存に含まれる未改変 `MPL-2.0` 5 クレート（`option-ext`, `cssparser`, `cssparser-macros`, `dtoa-short`, `selectors`）の帰属・MIT 両立注記は `THIRD_PARTY_LICENSES.md` §2.1 に明記しています。
- **辞書データ**: `open_jtalk-1.11` `mecab-naist-jdic`（BSD-3-Clause）および `WorksApplications/SudachiDict`（Apache-2.0）から固有名詞を分離した 2 階層ベース辞書を使用しています。
- **外部 TTS 音声モデル非同梱**: 外部音声合成モデル（VOICEVOX `.vvm` / piper-plus ONNX 等）はモデル・キャラクター独自の利用規約（クレジット表記義務・禁止事項等）を持つため、**本 Git リポジトリには同梱していません**（`artifacts/models_cache/` は `.gitignore` 除外済）。

---

## ドキュメント

- **Phase 2 アーキテクチャ設計書**: [`docs/phase2_tauri_architecture.md`](./docs/phase2_tauri_architecture.md)
- **ローカル実機検証ガイド**: [`docs/local_verification_guide.md`](./docs/local_verification_guide.md)
- **設計判断・教訓集（ADR）**: [`knowledge/lessons_and_adrs.md`](./knowledge/lessons_and_adrs.md)
