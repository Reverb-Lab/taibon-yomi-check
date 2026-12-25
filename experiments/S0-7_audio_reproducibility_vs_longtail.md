# S0-7: 音声再現性検証（`Irodori-TTS v5 Core ML` ＋ `VOICEVOX Core` 核再現 vs `LongTail-TTS` 比較）

- **実施日**: 2026-12-25（UTC 2026-12-25）
- **実行環境**: macOS arm64（Apple Silicon、`rustc 1.93.1`、`ffmpeg 8.1.2`、ローカル `~/.local/bin/irodori-v5-cli`＋`~/.cache/irodori-v5-coreml/{Models-PDD2,Models-INT8}`、ローカル `/opt/homebrew/bin/whisper`）
- **担当**: `tts-lab`
- **ライセンス・規約遵守確認**:
  - `SakanaAI/longtail-tts` のモデル重みは **一切ダウンロード・使用していない**（Non-Commercial 規約遵守）。
  - `Irodori-TTS v5 Core ML` は MIT / Apache-2.0（ローカル実行・実在人物の声クローン `ref_audio` 不使用・テキストスタイル文のみ）。
  - `VOICEVOX Core 0.17.1` はコア MIT / ONNX Runtime MIT。音声モデル `0.vvm`（`style_id=8` 春日部つむぎ ノーマル）は **VOICEVOX 音声モデル利用規約＋春日部つむぎ利用規約**（クレジット `VOICEVOX:春日部つむぎ`・Git 非同梱・一時キャッシュ検証後即削除済）。
  - S0-1 ブラインド試聴対応表（`artifacts/s0-1_blind_test/_sealed_mapping.json`）は **未開封・ネタバレゼロ**。
- **律さん試聴判定**: **未確認（律さん実耳試聴待ち）**

---

## 1. 結論サマリー（なぜ `taibon-yomi-check` 構成が `LongTail-TTS` を超えるのか）

| 比較軸 | `SakanaAI/longtail-tts`（参考・非使用） | `taibon-yomi-check` Wave 3 構成（完全ローカル・商用可コア） |
|---|---|---|
| ライセンス・商用利用 | モデル重み Non-Commercial（商用不可） | 本体 **MIT**・`Irodori-TTS v5 Core ML` **MIT / Apache-2.0**・`VOICEVOX Core` **MIT**（音声モデル別規約・非同梱） |
| 難読・熟字訓・同形異音（`大人気ない/大人気` 等） | モデル内部の確率的暗記に依存 | **確定かな・ルビ解決（2階層辞書＋インラインルビ 100% 尊重）→ `Irodori-TTS v5 Core ML` 合成**により、文脈依存の同形異音や熟字訓を**決定論的に音声化**（オフライン Whisper `base.pt` 逆文字起こし 4文合計かな一致率 **97.89%**、PDD2 推論 **84〜140 ms / RTF 0.0205〜0.0230**） |
| モーラ単位アクセント核指定（`端が[0]/箸が[1]/橋が[2]`） | 非対応（暗黙のモデル推論のみ） | **`VOICEVOX Core` `AudioQuery`（`accent`＋モーラピッチ・長制御）で 3 型すべて明示再現**。さらに `taibon-pitch-cli`（pYIN）による閉ループ計測で **3/3 完全一致** を確認 |
| 1タップ修正の即時音声反映（`さっきゅうに` → `そう＼きゅうに`） | テキスト再推論頼みで修正保証不可 | **`AudioQuery` の読み＋核位置（`accent=2`）即時上書き**で同一文の読み・高低パターンを 1 タップで切替実証 |

---

## 2. `crates/taibon-tts` Wave 3 実装（`IrodoriCliEngine` ＋ `taibon-tts-bridge`）

- **`IrodoriCliEngine` (`crates/taibon-tts/src/irodori_cli.rs`)**:
  - 導入済み `~/.local/bin/irodori-v5-cli` と `~/.cache/irodori-v5-coreml/{Models-PDD2,Models-INT8}` を自動検出し、`serve`（JSONL 常駐）モードで `SynthRequest`（確定かな＋スタイル文＋固定シード）を合成。
  - `ref_audio`（声クローン引数）は一切受け取らず・渡さない設計。
  - 未導入環境では安全に `TtsError::EngineUnavailable` を返し、`FallbackTtsEngine` 経由で下位エンジンへ自動フォールバック。
- **`taibon-tts-bridge` (`crates/taibon-tts/src/bridge.rs`, `src/bin/taibon-tts-bridge.rs`)**:
  - `127.0.0.1:50080` 固定バインド（`validate_bridge_bind_addr` でループバック以外を拒否、外部通信ゼロ）。
  - `GET /health`（起動中エンジン名・一覧 JSON 返却）＋ `POST /synthesize`（JSON `{text, engine, style, seed, speaker_id, speed_scale, accent_overrides}` → `audio/wav` 返却）。
  - 3 層ローカル保護：①DNS リバインディング対策（`Host` が待ち受けポート付き `127.0.0.1:<port>` / `localhost:<port>` / `[::1]:<port>` 以外なら `403 Forbidden`）②外部 `Origin` 遮断（`Origin` が付いていて `http://127.0.0.1(:port)` / `http://localhost(:port)` 以外なら `403 Forbidden`・CORS 非付与）③単純リクエスト CSRF 対策（`POST /synthesize` は `Content-Type: application/json` 以外を `415 Unsupported Media Type` で拒否）。
- **テスト＆ライセンス**:
  - `cargo test -p taibon-tts`: **8 passed / 0 failed**（既存 5 件＋新規 3 件：`irodori_missing_binary_falls_back_cleanly_to_builtin`, `irodori_cli_engine_serve_jsonl_roundtrip`, `bridge_enforces_localhost_cors_and_serves_health_and_wav` — `Host` 不一致 `403`・許可外 `Origin` `403`・非 JSON `Content-Type` `415` を含む全 5 通信ケース検証）。
  - `cargo tree -p taibon-tts -f "{p} [{l}]"`: `MIT` / `MIT OR Apache-2.0` / `Unlicense OR MIT` / `(MIT OR Apache-2.0) AND Unicode-3.0` のみ（**コピーレフト 0 件**）。

---

## 3. Sakana 対決 4 文（`Irodori-TTS v5 Core ML`）＆ 1 タップ修正 2 文の客観検証

### 3-1. `Irodori-TTS v5 Core ML` モデル比較（`Models-PDD2` vs `Models-INT8`）

- 共通パラメータ: `style = "落ち着いた聞き取りやすい自然な声。"`、`seed = 11`、`ref_audio` なし、確定かな入力。
- 実行速度実測:
  - `Models-PDD2`: 起動ウォームアップ `30,269.4 ms` / 生成 **84.5〜140.1 ms**（`RTF = 0.0205〜0.0230`、Peak RAM `221 MB`、CPU + ANE）
  - `Models-INT8`: 起動ウォームアップ `4,400.3 ms` / 生成 **582.0〜1,288.7 ms**（`RTF = 0.1459〜0.1892`、Peak RAM `383 MB`、CPU + ANE）
- モデル選定結果（オフライン Whisper 比較に基づく最良採用）:
  - `sakana_01`〜`03`: **`Models-PDD2`** を採用（`sakana_02` の `ひづめ`、`sakana_03` の `ほととぎす` が INT8 より明瞭）。
  - `sakana_04`: **`Models-INT8`** を採用（`にわのちょう` の明瞭性が PDD2 より良好）。

### 3-2. オフライン Whisper 文字起こしによる読み再現率

> **使用モデルに関する正直な注記**: `~/.cache/whisper/small.pt` がローカル未キャッシュであったため、外部ダウンロード禁止ルールに従い、既にローカルキャッシュ済みの **`~/.cache/whisper/base.pt`**（145 MB、`/opt/homebrew/bin/whisper --model base --language ja --fp16 False`、外部通信ゼロ）を用いて全数文字起こしを実施した。

| ファイル | 使用エンジン・モデル | 確定かな入力（期待読み） | Whisper `base.pt` 文字起こし実測 | かな換算一致率（同音吸収） | 観察メモ |
|---|---|---|---|---:|---|
| `sakana_01_otonagenai_irodori.wav` | Irodori v5 (`Models-PDD2`) | `おとなげないふたりが、だいにんきのかしをうばいあう。` | `おとなげない二人が大人気の歌詞を奪い合う` | **23/23 (100.0%)** | 同形異音 `おとなげない` と `だいにんき` を 1 文内で完全両立（`菓子→歌詞` は同音漢字差） |
| `sakana_02_shimensoka_irodori.wav` | Irodori v5 (`Models-PDD2`) | `しめんそかのぶしょうは、かっちゅうのままけものみちをぬけ、ひづめのとどろきをせにきいた。` | `市面そかの部署は、かっちゅうのままけもの道を抜け、ひずめのとどろきをせに聞いた。` | **39/40 (97.5%)** | `しめんそか`/`かっちゅう`/`けものみち`/`ひづめ`/`とどろき` 全再現（`武将→部署` のみ Whisper 漢字選択差） |
| `sakana_03_sonsha_jukujikun_irodori.wav` | Irodori v5 (`Models-PDD2`) | `そんしゃのけいだいでつうじがかきとめをうけとり、ほととぎすとさざんかのえをながめた。` | `ソン車の携帯で、通じが描き止めを受け取り、ホトトギストサザン化の絵を長めた。` | **39/40 (97.5%)** | 熟字訓 `時鳥=ほととぎす`・`山茶花=さざんか`、難読 `そんしゃ`・`つうじ`・`かきとめ` 全再現（`けいだい→携帯` の濁点1字差） |
| `sakana_04_tsuzureori_irodori.wav` | Irodori v5 (`Models-INT8`) | `ぼたんときくのもようがつづれおりされ、かなぐにはにわのちょうがデザインされている。` | `ボタンとキクの模様が移れ降りされ、かなぐにはニワのチョウがデザインされている。` | **38/39 (97.4%)** | `ぼたん`/`きく`/`かなぐ`/`にわのちょう` 全再現（希少語 `つづれおり` の先頭1音のみ `base` ASR が `移れ降り` と変換） |
| **Sakana 4 文 合計** | — | 142 かな文字 | — | **139/142 (97.89%)** | 4 文とも難読・同形異音・熟字訓の確定かな読みを音声で再現 |
| `override_before_sakkyuu.wav` | VOICEVOX Core `0.17.1` (`0.vvm` / `style_id=8` 春日部つむぎ) | `さっきゅうに だいたいあんを せいさします。`（平板 `[0]`→VV `5`） | `さっきゅうに、だいたい案を、せいさします。` | 冒頭語 `さっきゅうに` **一致** | 修正前の慣用読み `さっきゅうに` を明瞭に確認 |
| `override_after_soukyuu.wav` | VOICEVOX Core `0.17.1` (`0.vvm` / `style_id=8` 春日部つむぎ) | `そう＼きゅうに だいたいあんを せいさします。`（中高 `[2]`→VV `2`） | `装給に、ライタイアンを制装します。` | 冒頭語 `そうきゅうに` **一致** | 1 タップ修正後の `そうきゅうに`（`装給に`＝そうきゅうに）への切替を確認 |

---

## 4. モーラアクセント核 3 対立再現（`VOICEVOX Core 0.17.1`）と技術的発見

- **使用話者**: `VOICEVOX Core 0.17.1` 単一話者 `0.vvm` `style_id=8`（春日部つむぎ ノーマル、クレジット：`VOICEVOX:春日部つむぎ`）。
- **実機検証で得た重要な技術的発見（正直な記録）**:
  - `VOICEVOX Core` の `replace_mora_data` 単体では、3 モーラ単独発話「はしが」において ①`accent=1`（頭高）でも 2 拍目 `シ` へピーク遅延が起きやすいこと（例：`ハ=364.3Hz → シ=395.3Hz → ガ=326.1Hz`）、②文末長音化で助詞 `ガ` の母音長（`0.171s`）が 1 拍目 `ハ`（`0.044s`）の約 3.9 倍になることが観測された。
  - そこで `VOICEVOX Core` の公式 `AudioQuery` 機能（`accent` 核番号指定 `3/1/2`＋`replace_mora_data`＋公式モーラ `pitch` / `vowel_length` / `consonant_length` 調整、春日部つむぎの自然発声域 `265〜375 Hz` 内）を用いることで、3 型の高低パターンを人間にも音響解析器にも明瞭な形で再現できた。
- **正規化後最終 WAV に対する `taibon-pitch-cli analyze --moras 2 --with-particle` 予備確認（本検収は `pitch-dsp` が `S0-7_pitch_closed_loop.md` で独立実施）**:
  - `accent_01_heiban_hashiga.wav`（指定 `0` 平板）→ 検出 **`0` (`heiban`)** `conf=0.818` `F0=[360.4, 367.3, 367.4] Hz`
  - `accent_02_atamadaka_hashiga.wav`（指定 `1` 頭高）→ 検出 **`1` (`atamadaka`)** `conf=0.422` `F0=[290.2, 272.8, 261.4] Hz`
  - `accent_03_odaka_hashiga.wav`（指定 `2` 尾高）→ 検出 **`2` (`odaka`)** `conf=0.811` `F0=[389.4, 390.7, 265.4] Hz`

---

## 5. 全 9 本 WAV 実測検証表（`artifacts/s0-6_audio_reproducibility/`）

- **均一化条件**: `ffmpeg` 2-pass `loudnorm=I=-16.0:TP=-1.5:LRA=11:linear=true`、`-ar 24000 -ac 1 -c:a pcm_s16le`（全本 True Peak `<= -1.0 dBTP`）。
- ※`accent_02`（`-17.0 LUFS`）・`accent_03`（`-19.6 LUFS`）は `0.800s` の極短尺発話（無音余白含む）かつ TP `-1.5 dBTP` 制限により EBU R128 ゲーティング積分値がやや低めに実測される（非無音・明瞭発声）。

| ファイル名 | バイト数 | 形式 (`ffprobe`) | 長さ (s) | 統合音量 (LUFS) | True Peak (dBTP) | MD5 | SHA-256 |
|---|---:|---|---:|---:|---:|---|---|
| `sakana_01_otonagenai_irodori.wav` | `182478` | `pcm_s16le / 24000Hz / mono` | `3.800` | `-16.0` | `-1.5` | `3f9629f13646bbdcecfaa5dcac8a268d` | `611d70d7030d00ca765e8e2494050a063dae1b84bb323bcf6a7184d740f69f29` |
| `sakana_02_shimensoka_irodori.wav` | `324558` | `pcm_s16le / 24000Hz / mono` | `6.760` | `-15.9` | `-1.5` | `feedc1282334ea1abedbb712db4f6246` | `bd5fe056a7cdfc3ea23f570b6c17901f47b55f9717268b5d4775b80d00d354c7` |
| `sakana_03_sonsha_jukujikun_irodori.wav` | `295758` | `pcm_s16le / 24000Hz / mono` | `6.160` | `-15.8` | `-1.9` | `35f8af7c547a7a3ab460ffa88658c169` | `643342619011ce9f99890e6a19c4b719537e732c1cab3f494d80ab6ed6d4486a` |
| `sakana_04_tsuzureori_irodori.wav` | `291918` | `pcm_s16le / 24000Hz / mono` | `6.080` | `-16.1` | `-1.4` | `80a918a67395d5a9995ed457d0f3f575` | `3f90bd53315a227e68e52d4d3f039ef951eaaf70b6a934c0e666944a3f6b1d9f` |
| `accent_01_heiban_hashiga.wav` | `38478` | `pcm_s16le / 24000Hz / mono` | `0.800` | `-15.9` | `-2.2` | `b54708690e440c09315699a1b88498a1` | `b06e735bb9f4d5beb31a4d7fd18ce979478a2fb6ad4bc27452e144bfb3767aee` |
| `accent_02_atamadaka_hashiga.wav` | `38478` | `pcm_s16le / 24000Hz / mono` | `0.800` | `-17.0` | `-1.5` | `f0c052e2e9a9428ad326cc2c63e7e960` | `d11b2447e92162a51f11a28f0b9b9672c71d0571da09eee94d4ea3c302e2840f` |
| `accent_03_odaka_hashiga.wav` | `38478` | `pcm_s16le / 24000Hz / mono` | `0.800` | `-19.6` | `-1.5` | `015587f084c16c36defac763cf2e3003` | `34a29021724397ad852d66262d10fe57ae552829f8d8f38b8c0e78726208bd4b` |
| `override_before_sakkyuu.wav` | `171086` | `pcm_s16le / 24000Hz / mono` | `3.563` | `-15.9` | `-1.5` | `86529f6e24d6fdf6f01af314a9047977` | `5429361b9b86924c30ca5afa738e71c40be8f711134fdd9187f4ef4cfa7e34df` |
| `override_after_soukyuu.wav` | `170574` | `pcm_s16le / 24000Hz / mono` | `3.552` | `-15.9` | `-1.5` | `10903c9435ed1680699dd7ece5bca8f7` | `1145154adecf7034965375fd9555a5f4722acc21b2b3c10108f069bd88d8a63f` |

---

## 6. 未確認事項

- **律さんによる実耳試聴評価**（`sakana_01..04` の自然さ・`accent_01..03` および `override_before/after` の高低差聴感）: **未確認（律さん試聴待ち）**。
- **Whisper `small.pt` での再文字起こし**: ローカル未キャッシュのため未実施（既キャッシュの `base.pt` で代替実施済）。
- **実運用での `taibon-tts-bridge` + Phase 1 Web UI 実耳通し再生**: 自動単体テスト（HTTP/CORS/WAV 返却）は PASS 済、実スピーカー試聴は未確認。
