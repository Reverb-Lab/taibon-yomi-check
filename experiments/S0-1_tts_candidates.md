# S0-1: 内蔵 TTS 3候補 実機検証レポート（ブラインド試聴パッケージ付）

- **実施日**: 2026-12-25（UTC 2026-12-24）
- **実行環境**: macOS arm64（Apple Silicon、`cmake` 未導入環境、`rustc 1.93.1`、`ffmpeg 8.1.2`、`Python 3.12`）
- **担当**: `tts-lab`
- **ブラインド対応表**: `artifacts/s0-1_blind_test/_sealed_mapping.json` に封印済（本レポートでは A / B / C と 3候補の対応を一切ネタバレしない）
- **律さん試聴判定**: **未確認（律さん試聴待ち）**

---

## 1. 共通テスト文（完全オリジナル・5文）

| 番号 | 検証文 | 主な確認観点 |
|---|---|---|
| `01` | 橋を渡る前に、端の席で箸を置いた。 | 同形異音・高低アクセント対比（橋・端・箸） |
| `02` | 早急に代替案を精査し、重複した記述を割愛します。 | 慣用読み・難読漢語（早急・代替・重複・割愛） |
| `03` | 冷たい雨が降る午後に、甘い飴をひとつ口に含んだ。 | 同音異義アクセント対比（雨・飴） |
| `04` | この企画の趣旨を踏まえ、明日の収録までに台本の読みを確認してください。 | 長文の自然なリズム・イントネーション |
| `05` | 本当にその読み方で大丈夫ですか、もう一度だけ声に出して確かめてみましょう。 | 疑問調・丁寧語・読点前後のポーズ |

---

## 2. 3候補の技術・ライセンス・サイズ・核指定 比較（ネタバレ無し）

> **注意**: 以下の候補①〜③の並び順と、第4節のブラインド試聴スロット `A / B / C` の割り当ては無関係（暗号論的乱数 `secrets.SystemRandom` でシャッフルし `_sealed_mapping.json` のみに封印）。

### 2-1. 比較サマリー

| 項目 | 候補① Open JTalk 系（純 Rust） | 候補② `piper-plus` `v2.1.0` | 候補③ `VOICEVOX Core` `0.17.1`（単一話者） |
|---|---|---|---|
| 構成 | `jpreprocess 0.17.0` + `jbonsai 0.4.2` + `naist-jdic-jpreprocess` + `mei_normal.htsvoice` | `piper-plus-rs-cli-osx-arm64` + `tsukuyomi-chan-6lang-fp16.onnx` + `config.json` | `voicevox_core 0.17.1`（wheel）+ `libvoicevox_onnxruntime 1.17.3` + `open_jtalk_dic_utf_8-1.11` + `0.vvm`（話者ID 2: 四国めたん ノーマル） |
| `cmake` 要否 | **不要**（純 Rust ビルド完走） | **不要**（ビルド済 arm64 バイナリ） | **不要**（ビルド済 wheel / dylib） |
| コア/依存ライセンス | `BSD-3-Clause`（推移依存すべて MIT / Apache-2.0 / BSD-3-Clause / Unicode-3.0 / Unlicense / BSL-1.0、コピーレフト 0件） | `MIT`（CLI / ランタイム本体） | `MIT`（`voicevox_core` / `onnxruntime`）、`BSD-3-Clause`（`open_jtalk_dic`） |
| 音声モデル独自規約（Git管理外） | `mei_normal.htsvoice`: **CC-BY 3.0**（MMDAgent Project Team / 名古屋工業大学、帰属表示必須） | **つくよみちゃんコーパス規約**（CC-BY-4.0 準拠・商用可・クレジット「`Piper Plus:つくよみちゃん`」必須・禁止事項掲示義務）。なお `v2.1.0` の `MODEL_CARD.md` 上、6言語ベース学習データに `moe-speech-20speakers`（`CC-BY-SA-4.0`・pending maintainer review）記載あり | **VOICEVOX 音声モデル利用規約**＋**四国めたん利用規約**（商用・非商用可、組み込み再配布可、クレジット「`VOICEVOX:四国めたん`」必須、逆コンパイル禁止） |
| 同梱サイズ（圧縮・実測） | `16,484,063` B（辞書 `.tar.gz`）+ `862,503` B（`.htsvoice`）+ バイナリ `3,649,488` B = **計 `20,996,054` B（約 20.0 MiB）** | `31,641,186` B（CLI `.tar.gz`）+ `39,652,717` B（`.onnx`）+ `6,901` B（`.json`）= **計 `71,300,804` B（約 68.0 MiB）** | `1,604,204` B（`.whl`）+ `13,873,304` B（ORT dylib）+ `59,308,488` B（`0.vvm`）+ 辞書展開済 `107,304,813` B（※未圧縮） |
| 同梱サイズ（展開済・実測） | バイナリ `3,649,488` B + 辞書 `44,450,262` B + `.htsvoice` `862,503` B = **計 `48,962,253` B（約 46.7 MiB）** | CLI `95,626,640` B + `.onnx` `39,652,717` B + `.json` `6,901` B = **計 `135,286,258` B（約 129.0 MiB）** ※初回 CPU 実行時に ORT 最適化キャッシュ `77,788,371` B（約 74.2 MiB）を自動生成 | pylib `3,515,503` B + ORT dylib `13,873,304` B + `0.vvm` `59,308,488` B + MeCab辞書 `107,304,813` B = **計 `184,002,108` B（約 175.5 MiB）** |
| 生成時間（5文実測・ウォーム後含む） | 初期化 `15.8` ms / 各文 `58.1`〜`66.2` ms（平均 `61.8` ms） | CLI 1プロセス起動込み: 初回 `1,243.3` ms（最適化キャッシュ生成込み）、2〜5文目 `392.6`〜`424.5` ms（平均 `406.8` ms）。モデルロード済推論単体は `16` ms（`RTF=0.026`） | 初期化 `975.6` ms / 各文 `946.2`〜`1,434.5` ms（平均 `1,145.0` ms） |
| アクセント核指定（`箸が[1] / 橋が[2] / 端が[0]`） | **◎ 実証済**（NJD CSV の `acc/mora` 列を `1/2`, `2/2`, `0/2` へ書き換え → `make_label` で `A1/A2/A3` と `F2` が変化、合成音声 F0 変化を確認） | **○ 実証済（JSONL 経路）**（`-t` 平文オプション単体では非対応だが、stdin JSONL 入力で `phoneme_ids` の `[`/`]` 記号と `prosody_features` の `a1/a2/a3` を直接指定でき、合成音声 F0 が 3型すべて明確に分離） | **◎ 公式対応・実証済**（`AudioQuery.accent_phrases[0].accent` を `1 / 2 / 3` へ書き換え＋`replace_mora_data` でモーラ F0 と合成音声 F0 が 3型すべて明確に分離。※VOICEVOX は `accent=0` が `InvalidQueryError` のため平板型はモーラ数 `3` を指定） |
| 律さん試聴判定（音質・聴き取りやすさ） | **未確認（律さん試聴待ち）** | **未確認（律さん試聴待ち）** | **未確認（律さん試聴待ち）** |

### 2-2. 取得アーカイブのハッシュ記録（展開後に即削除済）

| アーカイブ名 | バイト数 | SHA-256 | 処理 |
|---|---:|---|---|
| `naist-jdic-jpreprocess.tar.gz` (`jpreprocess v0.17.0`) | `16,484,063` | `d4eeca55d17830325c8d837f12dd003c60d9ccc2ed89dabbbe6fb02c1e275a74` | 展開後に削除済 |
| `mei_normal.htsvoice` (`pyopenjtalk` 経由・MMDAgent 1.8) | `862,503` | `f3be49a6838904a6c218790b64e07c3e83c1886e995dca284b413caab19184de` | 検証後に一時キャッシュ削除済 |
| `piper-plus-rs-cli-osx-arm64.tar.gz` (`v2.1.0`) | `31,641,186` | `32920e1f4947f271c01e33c778668d3be9e5be1def5351897502b1bb30ac3dea` | 展開後に削除済 |
| `voicevox_core-0.17.1-cp310-abi3-macosx_11_0_arm64.whl` | `1,604,204` | `1c3a1c01aa41e560f704c4888d3fb93bf1ee1393cc5ee8417e2a6bd8ca26e2ef` | 展開後に削除済 |

---

## 3. アクセント核指定（「箸が[1] / 橋が[2] / 端が[0]」）の実証結果

3候補すべてについて、同一読み「はしが」（3モーラ: ハ・シ・ガ）に対してアクセント核のみを頭高（1）・尾高（2）・平板（0 / VOICEVOX ではモーラ数 3）へ書き換えて合成し、有声区間を 3 等分（概ね 1モーラ目・2モーラ目・3モーラ目に対応）した自己相関 F0（基本周波数、Hz）を実測した。

| 候補 | 制御経路 | 頭高 `箸が[1]` 3区間 F0 (Hz) | 尾高 `橋が[2]` 3区間 F0 (Hz) | 平板 `端が[0]` 3区間 F0 (Hz) | 確認結果 |
|---|---|---|---|---|---|
| 候補① Open JTalk (`jpreprocess` + `jbonsai`) | `run_frontend` NJD `1/2`, `2/2`, `0/2` 書き換え → `make_label` → `jbonsai::Engine::synthesize` | `[364.9, 412.5, 301.0]`（有声 32 frames） | `[288.6, 406.2, 335.2]`（有声 32 frames） | `[292.0, 388.8, 324.8]`（有声 31 frames） | ラベル `A1/A2/A3`・`F2`（`3_1 / 3_2 / 3_3`）変化および 1モーラ目高始動（`364.9Hz` vs `288.6Hz`）と下降勾配差を確認。ただし HTS 音声 `mei_normal` は句末自然下降が強く、尾高と平板の 3区間目差は小さめ |
| 候補② `piper-plus` `v2.1.0` | stdin JSONL で `phoneme_ids`（`[`=8, `]`=9 配置）＋ `prosody_features`（`a1/a2/a3` 配列）を直接指定 | `[383.4, 316.3, 296.7]`（有声 25 frames） | `[335.7, 349.4, 319.7]`（有声 21 frames） | `[283.1, 310.2, 312.8]`（有声 20 frames） | 頭高（急降下 H-L-L）・尾高（中上がり→3モーラ目下降 L-H-L）・平板（上昇維持 L-H-H）の 3型が波形 F0 で明確に分離 |
| 候補③ `VOICEVOX Core` `0.17.1` | `create_audio_query` → `accent_phrases[0].accent` を `1 / 2 / 3` へ変更 → `replace_mora_data` → `synthesis` | `[395.8, 358.3, 331.8]`（AudioQuery モーラ F0: `[364.7, 400.2, 324.2]`） | `[364.7, 377.1, 369.5]`（AudioQuery モーラ F0: `[289.3, 399.2, 356.6]`） | `[324.6, 363.0, 406.9]`（AudioQuery モーラ F0: `[260.3, 330.4, 382.9]`） | 頭高（H-L-L）・尾高（L-H-L）・平板（L-H-H 継続上昇）の 3型が公式 API で明確に分離。**実機発見**: `accent=0` は `InvalidQueryError` となるため、平板型は句モーラ数（`moras.len()`）へ変換する必要がある |

---

## 4. ブラインド試聴パッケージ検証結果（全15本・ネタバレ無し）

- **配置先**: `artifacts/s0-1_blind_test/{A,B,C}/01..05.wav`
- **封印対応表**: `artifacts/s0-1_blind_test/_sealed_mapping.json`（795 bytes・実在確認済・未開封）
- **均一化条件**: `ffmpeg` 2-pass `loudnorm=I=-16.0:TP=-1.5:LRA=11:linear=true`、`-ar 24000 -ac 1 -c:a pcm_s16le`
- **検証項目**: 全15本について `ffprobe`（`pcm_s16le` / `24000 Hz` / `1 ch`）、`ffmpeg ebur128=peak=true`（非無音・Integrated LUFS・True Peak `<= -1.0 dBTP`）、`md5`、`shasum -a 256` を全数実測済。

| ファイル | バイト数 | 形式 (`ffprobe`) | 長さ (s) | 統合音量 (LUFS) | True Peak (dBTP) | MD5 | SHA-256 |
|---|---:|---|---:|---:|---:|---|---|
| `A/01.wav` | `190158` | `pcm_s16le / 24000Hz / mono` | `3.960` | `-15.9` | `-1.5` | `f0be0003d9f37f52d83b15ed06f31558` | `2b2faf42eec663cd2e3761c3225fc36ddc5834a41344d97a59688ef065b4191b` |
| `A/02.wav` | `246318` | `pcm_s16le / 24000Hz / mono` | `5.130` | `-16.0` | `-1.4` | `6436d4c3a1c2f8e5d733c280845800d0` | `809045a063d794d6598f27a01ea6461422712265ec57aa6cfcc11da96e489766` |
| `A/03.wav` | `223998` | `pcm_s16le / 24000Hz / mono` | `4.665` | `-16.0` | `-1.5` | `521e6487882345b08e6afe89a2c4aa8c` | `e91a3f7469e56cb1ad05c9d98ce189f5b9345a1070cd8b2ef16f24b77875bc1d` |
| `A/04.wav` | `298878` | `pcm_s16le / 24000Hz / mono` | `6.225` | `-16.0` | `-1.4` | `57dcb8135dfef73f444c40b0567c2f81` | `90ad67ceef04190b41d9fb4b5bfde381ec926dd01c3db5bee12f1a8efd7dc9a7` |
| `A/05.wav` | `304638` | `pcm_s16le / 24000Hz / mono` | `6.345` | `-16.0` | `-1.4` | `b61af97528f415a3cae77435f4da4c63` | `47bfdf7302638e411a68163a88bb1c1f605b3fccc2d883fea5de5da6b2d2e637` |
| `B/01.wav` | `115562` | `pcm_s16le / 24000Hz / mono` | `2.406` | `-16.9` | `-1.5` | `1c1611e38a8efdc22c75f346b859fd7a` | `89c4cc11f7ac2df8a0098f6a02401d2ec9d90fa1b8769b5262f8ae5a820370a5` |
| `B/02.wav` | `171290` | `pcm_s16le / 24000Hz / mono` | `3.567` | `-16.0` | `-1.5` | `65bdbea66fc25c9fd6f57683044ce6eb` | `c0cc273aead6b83504cd6131c0401101ded6ad4db871371c2be6677c057e9a38` |
| `B/03.wav` | `159030` | `pcm_s16le / 24000Hz / mono` | `3.312` | `-15.9` | `-1.5` | `ae8183ca28514d60e52bc4709aec3a33` | `659776a0ba259d445ae5d94b9a4d4636c389835178eff2b542ffd98c0d0a32da` |
| `B/04.wav` | `215872` | `pcm_s16le / 24000Hz / mono` | `4.496` | `-16.0` | `-1.5` | `57da56b7fa0edfbbfe89a4d9795b56b7` | `c9a31d3f86cbdfd4dda2e16e9ab38686fb2eba13c8237227eccc6302b728d92d` |
| `B/05.wav` | `212528` | `pcm_s16le / 24000Hz / mono` | `4.426` | `-15.9` | `-1.4` | `000c0be5065a61bdd27e3a3b9da03b64` | `4ec6f569a85acbfb6ba5ec670c960bcdef374bcb7476906de8d3f656102a4457` |
| `C/01.wav` | `154190` | `pcm_s16le / 24000Hz / mono` | `3.211` | `-15.9` | `-1.7` | `1fce00dcaf83f417008d68bb23b60a62` | `ecbbcf9b8722931c43c895548d6d8141c9ed1ffeef819e1d7df69794bf18a30f` |
| `C/02.wav` | `224334` | `pcm_s16le / 24000Hz / mono` | `4.672` | `-16.0` | `-1.5` | `f481b87a355a04048810a696b729abdf` | `5f7ddc9f02f2db667676e8c09a41a7616b45f39fc9be98d93618fc0a04cbb277` |
| `C/03.wav` | `189518` | `pcm_s16le / 24000Hz / mono` | `3.947` | `-16.0` | `-1.5` | `c9320739a9d0a50e2751ca613b6866f9` | `dde6d96fbaf4b29ce6ff227bf9cbec28e2252abc2ac6fc12e30b1e0ef42b6ef4` |
| `C/04.wav` | `261710` | `pcm_s16le / 24000Hz / mono` | `5.451` | `-16.0` | `-1.5` | `ea686f4f11ab03709b773e52788001ac` | `58ea3ef0a57c22a0166648a1503aa74c69d0a3d51499366df82a420b03e5bbb9` |
| `C/05.wav` | `262734` | `pcm_s16le / 24000Hz / mono` | `5.472` | `-16.0` | `-1.5` | `0be8188c38716538ecdb05fd59d8ed89` | `fb17b73bbaffa49c2ae025bb79bc46e69200552b9d776f93c62a2d4973a91674` |

---

## 5. `crates/taibon-tts` 実装・テスト・ライセンス確認

- **パッケージ**: `crates/taibon-tts/`（単独 Cargo パッケージ、`license = "MIT"`）
- **実装モジュール**:
  - `src/engine.rs`: `TtsEngine` トレイト（`synthesize`, `supports_accent_nucleus`, `name`）
  - `src/types.rs`: `SynthRequest`, `AccentPhraseOverride`, `SynthAudio`
  - `src/error.rs`: `TtsError`（`NonLocalhostRejected`, `EngineUnavailable`, `InvalidRequest` 等）
  - `src/voicevox_http.rs`: `VoicevoxHttpEngine`（`http://127.0.0.1:50021` 任意連携、localhost 以外拒否ガード、`AudioQuery.accent_phrases[i].accent` 書き換え（平板 `0` → VOICEVOX 1始まりモーラ数自動変換込み））
  - `src/fallback.rs`: `FallbackTtsEngine`（VOICEVOX 未起動時に内蔵エンジンへ自動フォールバック）
  - `src/mock.rs`: `MockBuiltinEngine`（単体テスト用・有効な 24000Hz PCM16 Mono WAV 生成）
- **単体テスト (`cargo test`)**: **5 passed / 0 failed**
  1. `voicevox_localhost_guard_rejects_non_localhost_urls`
  2. `fallback_engine_switches_to_builtin_when_voicevox_is_down`
  3. `fallback_engine_does_not_mask_invalid_request`
  4. `accent_nucleus_override_rewrites_audio_query_phrases`
  5. `voicevox_http_engine_rewrites_accent_and_receives_wav_over_localhost`
- **依存ライセンス (`cargo tree -f "{p} [{l}]"`)**: `MIT` / `MIT OR Apache-2.0` / `Unlicense OR MIT` / `(MIT OR Apache-2.0) AND Unicode-3.0` のみ（**コピーレフト 0件**）。

---

## 6. ブラインド試聴 正式開封結果・最終採否確定（2026-12-25 律さん試聴完了）

律さんによる A / B / C 計 15 本のブラインド試聴完了後に `artifacts/s0-1_blind_test/_sealed_mapping.json` を正式開封し、以下の通り Phase 2 内蔵 TTS 構成を確定した。

### 6-1. 開封対応と律さん試聴評価

| スロット | 正体（開封結果） | 律さん試聴評価メモ | 最終判定・Phase 2 での役割 |
|---|---|---|---|
| **C（本命）** | **`VOICEVOX Core 0.17.1`** 単一話者（`0.vvm` / 四国めたん ノーマル） | 自然さ・アクセント聴き分けともに最良評価 | **本命採用（Phase 2 内蔵標準 TTS）**。コア MIT / ORT MIT / 辞書 BSD-3-Clause。`.vvm` はキャラ規約のため Git 非同梱・オプトイン配置、クレジット「`VOICEVOX:四国めたん`」必須 |
| **B（次点）** | **`piper-plus v2.1.0`**（`tsukuyomi-chan-6lang-fp16.onnx`） | 「もう少しゆっくり」 | **次点採用（軽量サブエンジン）**。律さんメモを反映し **`length_scale = 1.20`** を既定化（`crates/taibon-tts/src/piper_cli.rs`）。`MODEL_CARD.md` の `moe-speech-20speakers`（CC-BY-SA-4.0）注記およびつくよみちゃんコーパス規約のためオプトイン扱い維持 |
| **A（不採用）** | **`Open JTalk` 系**（純 Rust `jpreprocess` + `jbonsai` + `mei_normal.htsvoice`） | 「悪くはないが機械音のせいでアクセントよれる」 | **不採用確定（基準外・Pivot）**。Phase 2 標準エンジン候補から除外 |
| （S0-7 継続拡張） | **`Irodori-TTS v5 Core ML`**（MIT / Apache-2.0） | Wave 3 採用 | **高自然度ローカル拡張として継続搭載**（`IrodoriCliEngine`・声クローン不使用） |

### 6-2. 次点 `piper-plus` ゆっくり版（`length_scale = 1.20`）実測検証

律さんフィードバック（「もう少しゆっくり」）を検証するため、共通文 `01`・`04` を `--length-scale 1.20` で再生成し、`24000Hz / 16-bit PCM Mono / -16.0 LUFS` 前後（`TP <= -1.0 dBTP`）へ 2-pass `loudnorm` 均一化して `artifacts/s0-6_audio_reproducibility/` へ保存した（一時キャッシュは生成後に即時削除済）。

| ファイル名 | 対象文 | 元の尺 (`B/*.wav`, `1.00`) | ゆっくり版尺 (`1.20`) | 尺変化 | バイト数 | 形式 (`ffprobe`) | 統合音量 (LUFS) | True Peak (dBTP) | MD5 | SHA-256 |
|---|---|---:|---:|---|---:|---|---:|---:|---|---|
| `piper_slow120_01.wav` | 01（橋・端・箸） | `2.406 s` | **`2.928 s`** | `+0.522 s` (`1.217×`) | `140640` | `pcm_s16le / 24000Hz / mono` | `-17.0` | `-1.5` | `30dfff4e86126ea27f59706e209bb27c` | `8499adba78564624c0e436b5455479b111eb1cb0937a74b35a0668ec60113ab8` |
| `piper_slow120_04.wav` | 04（長文リズム） | `4.496 s` | **`5.065 s`** | `+0.569 s` (`1.127×`) | `243178` | `pcm_s16le / 24000Hz / mono` | `-16.0` | `-1.5` | `4338183b4e75d1d8e693882c1f4e26a5` | `320ad120c5a1bc0aa924cf78e80df443b47dc57b3dcac0195758a49504684290` |

- **残る未確認事項**: `piper_slow120_01.wav` / `piper_slow120_04.wav` の実耳聴感確認（律さん試聴待ち）。

### 6-3. アクセント精査スロー版実測検証（Wave 5・律さん「もっとゆっくり。単語のアクセントが確認しづらい」対応）

律さんの Card 1 保留メモ（「もっとゆっくり。単語のアクセントが確認しづらい」）を受け、`VOICEVOX Core 0.17.1`（`0.vvm` 四国めたん ノーマル `style_id=2`）のネイティブ話速スロー（`speed_scale=0.75 / 0.65 / 0.68`）・抑揚強調（`intonation_scale=1.20 / 1.22`）・句間ポーズ（`pause_mora` `0.22s / 0.28s`、既存読点 `>= 0.28s`）および `piper-plus v2.1.0`（`length_scale=1.55 / 1.75`＋句間読点ポーズ）で比較試聴 WAV 6 本を生成し、2-pass `loudnorm`（`24000Hz / 16-bit PCM Mono / -16.0 LUFS` 前後、`TP <= -1.0 dBTP`）後に全数実測した（一時キャッシュ `/tmp/taibon_wave5_tts_cache` は生成直後に完全削除済）。

| ファイル名 | エンジン・設定・内容 | 旧尺比較（元 WAV） | 新尺 (s) | バイト数 | 形式 (`ffprobe`) | 統合音量 (LUFS) | True Peak (dBTP) | MD5 | SHA-256 |
|---|---|---|---:|---:|---|---:|---:|---|---|
| `vvcore_audit075_01.wav` | VOICEVOX Core (`0.75x`, 抑揚 `1.20`, 句間 `0.22s`) 文01 | `C/01.wav` `3.211 s` (`1.844×`) | **`5.920`** | `284238` | `pcm_s16le / 24000Hz / mono` | `-16.1` | `-1.5` | `904f29688444eaa0abd8b17a168ba911` | `c395946fe38f1d26aa1d82606022d899311beec57eba8dd36e6a262e77c5347b` |
| `vvcore_audit065_01.wav` | VOICEVOX Core (`0.65x`, 抑揚 `1.20`, 句間 `0.28s`) 文01 | `C/01.wav` `3.211 s` (`2.249×`) | **`7.221`** | `346702` | `pcm_s16le / 24000Hz / mono` | `-16.0` | `-1.5` | `a20b7897877b2a8a39e3ac2a61a8275d` | `d20ac350ebc9936fd5356912d8a7f1db497da72b6c75efccac749579bafef381` |
| `vvcore_audit075_02.wav` | VOICEVOX Core (`0.75x`, 抑揚 `1.20`, 句間 `0.22s`) 文02 | `C/02.wav` `4.672 s` (`1.813×`) | **`8.469`** | `406606` | `pcm_s16le / 24000Hz / mono` | `-16.5` | `-1.5` | `7bbbf588c5bd486e76c8a7df13ac2a62` | `0e484903d1386bee6b21fe28930a2a51c42e2828fd892cb46cb07cac4e44c62b` |
| `vvcore_word068_hashi_compare.wav` | VOICEVOX Core (`0.68x`, 抑揚 `1.22`) `端が[0]→0.55s→箸が[1]→0.55s→橋が[2]` | 単語3対立連結 | **`4.044`** | `194190` | `pcm_s16le / 24000Hz / mono` | `-15.5` | `-1.5` | `2c4cb2dea87005ec467f993b400fad8f` | `fea204e1d612853a5f8695f41fb2ab68378a11ca7e6119f0c18bb5ebd4aadb5b` |
| `piper_slow155_01.wav` | piper-plus (`length_scale=1.55`＋句間読点) 文01 | `B/01.wav` `2.406 s` (`2.655×`) / `1.20`版 `2.928 s` (`2.182×`) | **`6.388`** | `306708` | `pcm_s16le / 24000Hz / mono` | `-16.0` | `-1.5` | `f43740bcf92ee7a6bb3ffe0d2b1ff219` | `043cc833374129e592cd9d1cd109b0cd9d03e39517df1129db8f849e81ff3cc8` |
| `piper_slow175_01.wav` | piper-plus (`length_scale=1.75`＋句間読点) 文01 | `B/01.wav` `2.406 s` (`2.515×`) | **`6.051`** | `290548` | `pcm_s16le / 24000Hz / mono` | `-16.0` | `-1.5` | `467e5c9f4ff8e8d4bd0afe394e5f16ef` | `3645d59741d580fee1b377d012df11ac727617bc342e8e420933863b006525bc` |

- **実装反映済**: `crates/taibon-tts`（`DEFAULT_AUDIT_SPEED_SCALE=0.65`, `WORD_AUDIT_SPEED_SCALE=0.65`, `DEFAULT_AUDIT_INTONATION_SCALE=1.20`, `DEFAULT_AUDIT_PHRASE_PAUSE_SEC=0.28`, `DEFAULT_CONNECTED_SPEED_SCALE=1.00`, `DEFAULT_TWO_PASS_GAP_MS=550`, `DEFAULT_PIPER_LENGTH_SCALE=1.55` 二重スロー防止）、`src-tauri`、`web/`（速度プリセット 3 種・句間ポーズトグル・2回読みトグル・「〜が」付き単語精査ボタン）。
- **最終試聴確定（Wave 6）**: 律さん試聴により **本命 C `vvcore_audit065_01.wav`（`0.65x`＋句間 `0.28s`＋抑揚 `1.20`）が最高評価・正式採用確定**。既定話速を `0.65x`・句間ポーズを `0.28s` へ引き上げ、さらに「1回目：単語ごと `0.65x` → `0.55s` 無音 → 2回目：一文つなぎ `1.00x`」の **2回読みモード（`two_pass_mode`）** を実装した。

### 6-4. 2回読みモード（`two_pass_mode`）実音 WAV 実測検証（Wave 6）

`VOICEVOX Core 0.17.1`（`0.vvm` 四国めたん ノーマル `style_id=2`）で 1 回目（`0.65x`＋句間 `0.28s`＋抑揚 `1.20`）→ `0.55s` 無音 → 2 回目（`1.00x`・抑揚 `1.00`・ポーズ追加なし一文つなぎ）を結合し、2-pass `loudnorm`（`24000Hz / 16-bit PCM Mono / -16.0 LUFS` 前後、`TP <= -1.0 dBTP`）後に全数実測した（一時キャッシュ `/tmp/taibon_wave6_tts_cache` は即時削除済）。

| ファイル名 | 対象文・構成 | 尺 (s) | バイト数 | 形式 (`ffprobe`) | 統合音量 (LUFS) | True Peak (dBTP) | MD5 | SHA-256 |
|---|---|---:|---:|---|---:|---:|---|---|
| `vvcore_twopass_01.wav` | 文01（`0.65x` 単語ごと → `0.55s` → `1.00x` 一文つなぎ） | **`10.982`** | `527214` | `pcm_s16le / 24000Hz / mono` | `-16.0` | `-1.5` | `233bc36b6138f74d674128d3a9ec6c12` | `cbe1f7bfc64cdd358a1d18d82f8ce7cf9aa1e2a5cf51594d421cc19d95404c30` |
| `vvcore_twopass_02.wav` | 文02（`0.65x` 単語ごと → `0.55s` → `1.00x` 一文つなぎ） | **`15.558`** | `746862` | `pcm_s16le / 24000Hz / mono` | `-16.2` | `-1.5` | `175bf87377d9d84139d369390f20aed9` | `54a4e279c9ec4572e4026b713566e3623ef82218d19951d1fd009db8c6bb3cb9` |

- **未確認事項**: 上記 2 回読み WAV 2 本の実耳聴感確認（律さん試聴待ち）。
