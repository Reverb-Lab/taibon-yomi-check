# Phase 2 アーキテクチャ設計書：Tauri デスクトップ版 `taibon-yomi-check`

- **対象フェーズ**: Phase 2（オフライン完結型デスクトップアプリ — Tauri v2 + Rust バックエンド）
- **ライセンス方針**: 本体コードは **MIT License**（コピーレフト依存ゼロ）。外部音声モデル・キャラクター規約はコード本体と厳密に分離し、Git リポジトリへは同梱しない。
- **プライバシー原則**: **外部送信ゼロ・テレメトリ（利用状況の自動送信）完全無効・ローカル完結**。未公開台本・実音声をクラウドや外部 API へ一切送らない。
- **参照実験記録**:
  - `[S0-1]` `experiments/S0-1_tts_candidates.md`（内蔵 TTS 3候補実機検証＋**律さんブラインド試聴開封確定**：本命 C=`VOICEVOX Core 0.17.1`、次点 B=`piper-plus v2.1.0 (length_scale=1.20)`、不採用 A=`Open JTalk`）
  - `[S0-3]` `experiments/S0-3_f0_nucleus_yin.md`（純 Rust YIN/pYIN 助詞付き F0 核抽出・合成ベンチ 20/20 PASS、**律さん肉声20語は未確認**）
  - `[S0-5]` `experiments/S0-5_pdf_extract_vertical_detect.md`（純 Rust PDF 抽出＆縦書き検知）
  - `[S0-7]` `experiments/S0-7_audio_reproducibility_vs_longtail.md`（`Irodori-TTS v5 Core ML` 高自然度拡張＋`taibon-tts-bridge`）

---

## 1. 全体構成（Phase 1 Web 版から Phase 2 Tauri 版への拡張）

Phase 1 で構築した純 Rust コア群（`taibon-analyzer` / `taibon-pdf` / `taibon-pitch` / `taibon-tts`）をそのまま Tauri（Rust バックエンド＋OS標準 WebView を使う軽量デスクトップアプリ基盤）へ組み込み、ブラウザ制約で実現できない以下の 4 機能を解放する。

```text
+-----------------------------------------------------------------------+
| Frontend (Tauri WebView / 厳格 CSP・外部通信ゼロ・CDNゼロ)               |
|  - 専門記法ゼロ UI（「耳で聞く → タップ → 直す」）                        |
|  - 4階層辞書管理 / 助詞付き声登録ボタン / 内蔵TTS＆VOICEVOX切替          |
+----------------------------------+------------------------------------+
                                   | Tauri IPC（アプリ内部メモリ通信のみ）
+----------------------------------v------------------------------------+
| Rust Core (MIT・コピーレフト依存ゼロ・ローカル実行のみ)                   |
|  1. taibon-analyzer   : 形態素解析＋4階層ユーザー辞書オーバーレイ         |
|  2. taibon-tts        : TtsEngine 抽象化 + FallbackTtsEngine          |
|                         ├─ 内蔵標準 TTS（S0-1 試聴判定後に最終確定）    |
|                         └─ VoicevoxHttpEngine (127.0.0.1:50021 のみ)  |
|  3. taibon-pitch      : 助詞付き YIN/pYIN 核抽出 + PCM 即時ゼロ破棄     |
|  4. taibon-pdf        : 横書き抽出 + 縦書き列順復元（Phase 2 拡張）     |
|  5. Local Vault (SQLite / ローカル暗号化オプション) : 4階層辞書永続化   |
+-----------------------------------------------------------------------+
```

---

## 2. 要件①：4階層辞書アーキテクチャ（固有名詞の誤波及防止）

声優・ナレーターの現場では、同じ漢字でも作品やクライアントによって読み・アクセントが異なる（例：人名・企業名・専門用語の独自読み）。そこで辞書解決を以下の**4階層優先順位**で合成する。

| 優先順位 | 階層名 | 保存先・範囲 | 用途とデフォルト挙動 |
|---:|---|---|---|
| **1（最優先）** | **案件（Project）辞書** | ローカル DB（案件 ID ごとに隔離） | 特定エピソード・単発収録での一時的な指定読み・特例アクセント |
| **2** | **クライアント（Client）辞書** | ローカル DB（クライアント ID ごとに隔離） | 同一クライアントのシリーズ案件・企業名・ブランド名・登場人物名 |
| **3** | **共通（Global User）辞書** | ローカル DB（ユーザー全体共通） | 一般語の自分用デフォルト読み・よく引く標準アクセント修正 |
| **4（最下位）** | **ベース辞書** | 同梱 `tier1_naist_jdic.bin`（読取専用） | `open_jtalk-1.11` `naist-jdic`（BSD-3-Clause）由来の一般語彙ベース |

### 固有名詞のスコープ設計（事故防止ガード）
- **固有名詞・未知語（🔴 `ProperNounOrUnknown`）をユーザーが新規登録・修正するとき、保存先の初期値（デフォルト）は必ず「案件」または「クライアント」スコープ**とする（「共通」へ昇格する場合は明示的なワンタップ確認を挟む）。
- これにより、A社の未公開キャラクター名や固有名詞の読みが、B社の台本チェック時に意図せず混入・推測適用されるリスクを構造的に防ぐ。
- 案件アーカイブ／削除時に「案件辞書のみ一括破棄」でき、NDA（秘密保持契約）案件の情報を端末内に残さない運用に対応する。

---

## 3. 要件②：助詞付き発話による声登録フロー＆ PCM 即時ゼロ破棄

### 3-1. 入力補助専用ポリシー（発音採点を作らない）
- 声登録機能は**「演者本人が決めたアクセント（高低の核）を、記号入力なしで声から1秒で辞書へ登録する入力補助」**専用であり、発音の正誤を採点する機能は実装しない。

### 3-2. 助詞付き発話が必須な音響的理由と S0-3 実測根拠
- 東京式アクセントの 2 拍語では、平板型「端（はし `[0]`）」と尾高型「橋（はし `[2]`）」は単語単体だとどちらも `L-H` となり、F0（基本周波数）だけでは分離できない。
- 登録 UI では名詞に対して自動的に**助詞「が」付きの読み上げガイド**（例：「`橋が` と 1 回発音してください」）を表示する。
- `[S0-3]` の純 Rust `crates/taibon-pitch`（FFT 高速 YIN + 閉形式 `Beta(2, 12)` pYIN + 対数周波数 HMM Viterbi + 等時拍×エネルギー谷 DP モーラ分割）による合成 20 語ベンチマークでは、以下を実測済：
  - 主ベンチマーク（男女混合 20 語）：**20 / 20 正答（100.0%）**、尾高↔平板の相互誤判別率 **0.00%**、処理時間 **566.32 ms**（約 28.3 ms/語）。
  - 平板 6 語の助詞落差（`+0.60〜+0.72 st`）と尾高 6 語の助詞落差（`+4.33〜+4.86 st`）を 3.6 半音以上の余裕で分離。
  - **未確認事項**: 律さん本人の肉声 20 語での実測は**未確認（律さん録音待ち）**。実録音で正答 `>= 14/20` かつ尾高↔平板誤判別 `<= 20%` を達成したことをもって Phase 2 本組み込みの Go 判定とする。

### 3-3. PCM メモリ完結・即時ゼロ埋め破棄フロー
```text
[マイク入力 (cpal / WebAudio)]
    │ 生PCMをRAM上の ZeroizingPcmVec にのみ蓄積（一時ファイル作成ゼロ）
    ▼
[taibon_pitch::analyze_and_wipe(&mut pcm, sample_rate, &config)]
    │ 関数先頭で RAII Drop ガード (PcmWipeGuard) をセット
    │ 1. YIN/pYIN F0抽出 → 助詞付きモーラ核番号 (0..=N) と確信度を算出
    │ 2. 正常終了時・エラー終了時ともに write_volatile + compiler_fence + black_box で全ビット 0x00 上書き
    ▼
[UI へ返すのは「核番号・モーラ別相対高さ・確信度」の軽量数値のみ]
    │ 録音波形データ自体は一切残らない（ディスク書出 0 件・外部送信 0 件）
    ▼
[ユーザー確認 → 4階層辞書へ「読み＋核番号」だけ保存]
```

---

## 4. 要件③：`TtsEngine` トレイト抽象化と内蔵 TTS 確定構成（S0-1 開封確定反映）

### 4-1. `crates/taibon-tts` 多段フォールバック構成（`build_phase2_default_engine`・単体テスト 11/11 PASS 済）
Phase 2 の読み上げ基盤は `crates/taibon-tts` の `TtsEngine` トレイト＋`ChainFallbackTtsEngine` で統一し、利用者のローカル環境に応じて無停止で切り替える。

```text
build_phase2_default_engine() 優先順:
  1. VoicevoxHttpEngine (http://127.0.0.1:50021 任意連携・localhost 限定ガード)
     ↓ 未起動 (EngineUnavailable)
  2. VoicevoxCoreEngine (S0-1 本命確定: 0.vvm 四国めたん ノーマル・AudioQuery 核指定対応)
     ↓ 未配置 (EngineUnavailable・自動DL禁止)
  3. IrodoriCliEngine   (S0-7 採用: Irodori-TTS v5 Core ML・MIT/Apache-2.0・声クローン不使用)
     ↓ 未導入 (EngineUnavailable)
  4. PiperPlusCliEngine (S0-1 次点確定: piper-plus v2.1.0・既定 length_scale=1.20・オプトイン)
```

- **`TtsEngine` トレイト**: `synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError>` / `supports_accent_nucleus(&self) -> bool` / `name(&self) -> &str`。
- **`VoicevoxHttpEngine`**: `http://127.0.0.1:50021` 限定ガード（`validate_localhost_url`＋`is_loopback()` 二重防御）。平板 `0` → `moras.len()` 自動変換付き `AudioQuery.accent` 書き換え。
- **`VoicevoxCoreEngine` (`src/voicevox_core.rs`)**: S0-1 開封確定の本命内蔵標準エンジン。`.vvm` / ORT / Open JTalk 辞書が未配置の場合は自動ダウンロードせずセットアップ案内付き `EngineUnavailable` を返す。
- **`IrodoriCliEngine` (`src/irodori_cli.rs`)**: S0-7 採用の高自然度ローカル Core ML 拡張（`serve` JSONL 常駐・`ref_audio` 不使用）。
- **`PiperPlusCliEngine` (`src/piper_cli.rs`)**: S0-1 次点軽量サブエンジン。律さん試聴メモ（「もう少しゆっくり」）を反映し既定 **`length_scale = 1.20`**（許容範囲 `0.5..=2.5`）、JSONL 経路で `phoneme_ids`＋`prosody_features (a1/a2/a3)` 核制御に対応。

### 4-2. S0-1 開封確定サマリー（律さん試聴判定済）

| 判定 | スロット・候補名 | 律さん試聴評価・実測根拠 | Phase 2 での取り扱い |
|---|---|---|---|
| **本命採用** | **C: `VOICEVOX Core 0.17.1`**（単一話者 `0.vvm` 四国めたん ノーマル） | 自然さ・核再現ともに最良評価。`AudioQuery.accent` 書き換え＋`replace_mora_data` 公式対応 | **内蔵標準 TTS 本命**（`VoicevoxCoreEngine`）。コア MIT / ORT MIT / 辞書 BSD-3-Clause。`.vvm` はキャラ規約のため Git 非同梱・クレジット「`VOICEVOX:四国めたん`」必須 |
| **次点採用** | **B: `piper-plus v2.1.0`**（`tsukuyomi-chan-6lang-fp16.onnx`） | 「もう少しゆっくり」→ `length_scale=1.20` 実測で尺 `1.13〜1.22×` へ改善 | **軽量サブエンジン（オプトイン）**（`PiperPlusCliEngine` 既定 `1.20`）。つくよみちゃんコーパス規約および `MODEL_CARD.md` の `moe-speech-20speakers`（CC-BY-SA-4.0）注記のためオプトイン配置維持 |
| **不採用** | **A: `Open JTalk` 系**（`jpreprocess` + `jbonsai` + `mei_normal.htsvoice`） | 「悪くはないが機械音のせいでアクセントよれる」 | **基準外確定・Pivot**（Phase 2 内蔵候補から除外） |
| **高自然度拡張** | **`Irodori-TTS v5 Core ML`**（`Models-PDD2`/`Models-INT8`） | S0-7 採用（MIT/Apache-2.0、PDD2 84〜140 ms / RTF 0.021〜0.023） | 導入済み Mac 環境で自動連携（`IrodoriCliEngine`・声クローン不使用） |

- 音声モデルファイル（`.vvm` / `.onnx` 等）はいずれも初回セットアップ画面での規約同意・オプトイン配置とし、MIT ソースリポジトリへは一切混入させない。

---

## 5. 要件④：縦書き PDF 列順復元ロードマップ（Phase 2 拡張）

Phase 1 の `crates/taibon-pdf`（`[S0-5]`）は横書きデータ PDF のローカル抽出と、`VerticalDetected`（`-V` / `/WMode 1` または縦進行座標率 `>= 0.45`）・`FragmentedWarning`・`ImageOnlyWarning` の検知＋手動貼付誘導までを担う。Phase 2 では以下 3 段階で縦書き台本 PDF の直接読み込みへ拡張する。

| 段階 | 実装内容 | 完了判定基準 |
|---|---|---|
| **Stage 2A（実台本調査）** | 律さん提供の実台本 PDF（検証後即削除）で頻出する制作ツール（Word / InDesign / 一太郎 / 台本組版ソフト）のフォント・CMap・ルビ配置・ト書き段組パターンを匿名メタ統計のみで把握する | 実台本での文字化け要因・ルビ混入箇所の分類表完成 |
| **Stage 2B（右→左・上→下の列クラスタリング）** | `layout.rs` に縦書きモードを追加。テキスト断片を X 座標で近似クラスタリングして **X 降順（右の列から左の列へ）** に並べ、各列内を **Y 降順（上から下へ）** で結合する。さらに小フォントサイズかつ隣接右側 X 帯に並ぶ断片を「PDF 埋め込みルビ」として本文列から分離・注釈化する | 縦書き合成 PDF および実台本 PDF でセリフ順序とルビ分離の崩れを解消 |
| **Stage 2C（Adobe-Japan1 補助 CID テーブル）** | `ToUnicode` CMap を欠く旧式縦書き PDF 向けに、MIT/BSD 互換の最小 Adobe-Japan1 CID→Unicode 補助マッピングをオプション追加する（スキャン画像 PDF は引き続き OCR 非対応・手動貼付案内を維持） | `ToUnicode` 欠落サンプルで主要仮名・常用漢字の復号を確認 |

---

## 6. 要件⑤：セキュリティ・テレメトリ無効・ライセンス保証

1. **テレメトリ完全無効**: Tauri プラグイン・クラッシュレポータ・自動アップデート通信・アクセス解析を一切組み込まない。
2. **ネットワーク遮断**: Tauri の CSP（Content Security Policy）および Rust 側 HTTP クライアントの両方で外部通信を禁止し、許可するのは `VoicevoxHttpEngine` のループバック（`127.0.0.1` / `localhost` / `[::1]`）のみ。
3. **ライセンス隔離**: `cargo tree --workspace` で GPL / LGPL / AGPL / CC-BY-SA 依存 0 件を CI チェック項目とし、音声モデル等の外部アセットは `.gitignore` かつ別規約明示で運用する。
4. **実データ衛生**: 開発検証で一時配置する実台本・実録音は必ず `_private/` に限定し、作業終了時に `scripts/cleanup_private.sh --execute` で確実に消去する。
