# S0-2 実験記録：読み・東京式アクセント推定 OSS 比較検証 ＆ Tier 1 Wasm 軽量辞書・解析エンジン実装

- **実験ID**: S0-2（Wave 1 / Step 0 技術検証ゲート）
- **担当**: `nlp-wasm`
- **検証日**: 2026-12-25
- **判定結論**: **`Go`**（`google/mecari` および標準フル辞書同梱案を No-Go / Pivot とし、純 Rust 実装の `taibon-dict-builder` + `taibon-analyzer` + `BSD-3-Clause` NAIST-JDIC 派生 Tier 1 辞書 `TBDC v1` を採用）
  - **合格ゲート①（Wasm＋Tier 1 辞書 `gzip -c` 合計 `<= 2,097,152 B` = 2.00 MiB）**: **合格** — 実測 **`1,769,009 B`（`1.6871 MiB`、上限比 `84.35%`、余裕 `328,143 B`）**。`brotli -q 11 -c` では **`1,446,959 B`（`1.3799 MiB`）**。
  - **合格ゲート②（1,000字台本 Wasm 解析時間 `<= 2,000 ms`、目標 `< 100 ms`）**: **合格** — 1,041字オリジナル検証台本にて Node.js (`v24.24.0`, V8 Wasm 実機) 5回計測 **中央値 `6.102 ms` / 最大 `10.053 ms`**（ネイティブ `--release` 5回計測 **中央値 `3.754 ms` / 最大 `4.892 ms`**）。かな・核手動修正の純関数再計算は **`0.1565 ms`**。
  - **合格ゲート③（コピーレフト依存ゼロ）**: **合格** — `cargo tree`（ネイティブおよび `wasm32-unknown-unknown`）にて GPL / LGPL / AGPL / CC-BY-SA クレート **0件**（全依存が `MIT`, `Apache-2.0`, `Unlicense`, `Unicode-3.0`、辞書原典 `naist-jdic` は `BSD-3-Clause`）。

---

## 1. 芯（1行結論）

**声優・ナレーター用台本チェックでは「固有名詞をAIに当てずっぽうで推測させず最初から🔴要確認へ分離する」設計が必須であるため、非形態素解析かつ 25 MiB 超の `google/mecari` と 7〜16 MiB 超の標準フル辞書同梱を退け、`naist-jdic`（BSD-3-Clause）から固有名詞 15.2万行を分離・ハッシュ化＋列指向（SoA）前方圧縮した純 Rust `taibon-analyzer`（gzip 合計 1.69 MiB・1,041字 Wasm 解析中央値 6.1 ms）を採用する。**

---

## 2. 候補 OSS・辞書方式の一次情報比較

公式 GitHub Releases API・公式リポジトリ（`README.md` / `MODULE.bazel` / `build.rs`）・crates.io API・実ダウンロード計測に基づく比較表を以下に示す。

| 候補 / 構成 | ライセンス | 読み＋東京式アクセント核 | 品詞タグ・固有名詞の非推測切り分け | 圧縮後モデル / 辞書サイズ（一次情報・実測） | Wasm ビルド・実行要件 | S0-2 判定と理由 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **① `google/mecari`**<br>(`models-20261223` / `20261222`) | 本体・学習済モデルとも `Apache-2.0`（学習データ非公開） | ◎ 読み＋句境界＋下がり目予測あり | **× 不可**<br>公式 README 明記: *"Mecari is not a morphological analyzer, it does not use or predict morphological features, such as part-of-speech tags."*（OOV生成器が未知語も推測読みしてしまう） | `mecari_readings_pitch.bin`: **`29,896,240 B`** (28.51 MiB)<br>`.xz` 圧縮版 (`20261222`): **`26,374,004 B`** (25.15 MiB)<br>※補助 `mecari_pron_aligner.bin`: `556,696 B`<br>→ **2.0 MiB 上限の約 12.6〜14.3 倍超過** | C++20 + **Bazel >= 8.0.0** + **Gloop (`20261006.0`)**（ネイティブは 64-bit Linux kernel>=6.6, `glibc>=2.39`, `Clang>=22`, `libc++>=22` 必須で macOS 非対応）+ `emsdk 7.0.5` + `ICU 78.2` | **No-Go（Pivot）**<br>① 2MB上限を約13倍超過<br>② 品詞タグを持たず固有名詞の「推測せず🔴要確認分離」が構造上不可<br>③ Linux/Bazel8/Gloop 制約が過重 |
| **② `lindera` (`v7.4.3`) + 標準フル辞書**<br>(`lindera-ipadic` / `jpreprocess-naist-jdic` `v0.17.0`) | 本体 `MIT`<br>辞書 `BSD-3-Clause` 等 | △ 標準 IPADIC はアクセント核なし。<br>`jpreprocess-naist-jdic` は核・結合規則あり | ○ 品詞タグあり（ただしフル辞書は固有名詞 15.2万語をそのまま内包） | `mecab-ipadic-2.7.0-20250920.tar.gz` (`Lindera.dev` HTTP Content-Length): **`12,907,073 B`** (12.31 MiB、核なし)<br>`naist-jdic-jpreprocess.tar.gz` (`jpreprocess v0.17.0` Release): **`16,484,063 B`** (15.72 MiB)<br>`open_jtalk_dic_utf_8-1.11.tar.gz`: **`23,643,819 B`** (22.55 MiB) | 純 Rust で Wasm 自体は可能だが、フル辞書バイナリ同梱時点で初回配信 **12〜22 MiB** に肥大化 | **No-Go（フル辞書同梱は不採用）**<br>Web 初回 2.0 MiB ゲートを **約 6〜11 倍超過** |
| **③ `vibrato` (`v0.5.3`) + 標準フル辞書**<br>(`daac-tools/vibrato` `v0.5.0` 配布辞書) | `MIT OR Apache-2.0` | △ 標準 MeCab 用 IPADIC / NAIST-JDIC / UniDic 配布物には OpenJTalk 互換の核結合規則列が含まれない | ○ 品詞タグあり | `ipadic-mecab-2_7_0.tar.xz`: **`7,704,680 B`** (7.35 MiB)<br>`naist-jdic-mecab-0_6_3b.tar.xz`: **`10,332,488 B`** (9.85 MiB)<br>`bccwj-suw+unidic-cwj-3_1_1-extracted+compact.tar.xz`: **`8,493,752 B`** (8.10 MiB)<br>`unidic-mecab-2_1_2.tar.xz`: **`34,047,972 B`** (32.47 MiB) | 高速 Viterbi だが、最強の `.xz` 圧縮状態でも **7.3〜32.5 MiB** あり、さらにアクセント規則統合が別途必要 | **No-Go（フル辞書同梱は不採用）**<br>`.xz` でも 2.0 MiB ゲートを **約 3.7〜16 倍超過** |
| **④ 採用案：`taibon-dict-builder` + `taibon-analyzer` + Tier 1 `TBDC v1` 辞書** | 本体 `MIT`<br>辞書原典 `naist-jdic` (`open_jtalk-1.11`): **`BSD-3-Clause`** | **◎ 完全対応**<br>核位置 `0..N`＋OpenJTalk NJD 句境界規則 01〜18＋核移動規則 (`F1..F5`, `C1..C5`, `P1/P2/P6/P14`)＋モーラ H/L＋手動再計算純関数 | **◎ 確定要件に完全適合**<br>固有名詞 152,835 行を Tier 1 推測語彙から分離し、32-bit FNV-1a ハッシュ表（54,999件）＋OOV/敬称文脈保護で **推測せず🔴要確認へ分離** | `.wasm` + Tier 1 辞書合計：<br>- **`gzip -c`: `1,769,009 B` (1.69 MiB)**<br>- **`gzip -9`: `1,725,170 B` (1.65 MiB)**<br>- **`brotli -q 11`: `1,446,959 B` (1.38 MiB)**<br>（※一般語彙 **333,934 トークン**全数保持！） | 純 Rust（C/C++・cmake 依存ゼロ）、`wasm32-unknown-unknown` 直ビルド可、1,041字解析 Wasm 中央値 **`6.102 ms`** | **`Go`（採用）**<br>全合格ゲートを余裕で通過し、ドメイン要件（非推測分離＋声優要注意語 2,055 語検出）を完全達成 |

### 原典アーカイブ取得・ハッシュ検証記録（一時 `.tar.gz` は展開直後に削除済）

- 取得元: SourceForge 公式 `open-jtalk/Open JTalk/open_jtalk-1.11/open_jtalk-1.11.tar.gz`（内包 `mecab-naist-jdic/` のみ展開し、不要な `unidic-csj.csv` および `.tar.gz` 本体は即時削除済）
- アーカイブ実測サイズ: `19,464,975 B`
- アーカイブ SHA-256: `20fdc6aeb6c757866034abc175820573db43e4284707c866fcd02c8ec18de71f`
- アーカイブ MD5: `e24b0237c2a2d1ee18a735c6e39ac3db`
- ライセンス確認: `mecab-naist-jdic/COPYING` にて奈良先端科学技術大学院大学（2009 NAIST）および名古屋工業大学（2008-2016 Open JTalk HTS Working Group）の **`BSD-3-Clause`** を確認し、バイナリ再配布条項を満たす著作権表示を `artifacts/s0-2_wasm/NAIST_JDIC_LICENSE.txt` に同梱。

---

## 3. Tier 1 軽量辞書（`TBDC v1`）＆解析エンジンのアーキテクチャ

一般語彙の網羅率を一切犠牲にせず `16〜23 MiB` の辞書を **`1.69 MiB`（gzip）/ `1.38 MiB`（brotli）** まで圧縮し、かつ Wasm 上で **6 ms** の高速解析を実現するために採用した 6 つの設計は以下の通り。

1. **固有名詞 152,835 行の Tier 1 分離 ＋ 32-bit FNV-1a 差分ハッシュフィルタ（154.5 KB raw）**：
   - `naist-jdic.csv` 全 `486,757` 行のうち 31.4% を占める `名詞,固有名詞,*`（`152,835` 行：地域 `73,298`・人名 `35,136`・一般 `27,591`・組織 `16,810`）は、中途半端に収録すると「載っている固有名詞だけ勝手に読み、載っていない固有名詞や別読み人名を誤読する」原因になる。
   - そこで固有名詞の読みデータは Tier 1 から完全に切り離し、一般語と衝突しない漢字固有名詞（`54,999` 件）の表層のみを 32-bit FNV-1a ハッシュ化→昇順ソート→LEB128 差分符号化して同梱した。
   - 解析時は、一般語辞書に単一語として存在しない漢字列が固有名詞ハッシュに一致した場合（例：`新宿`、`佐藤`、`青葉山`）、1文字漢字への無理な分解（`新＋宿` 等）を防いで単一の `ReviewFlag::ProperNounOrUnknown`（🔴要確認・推測読み `None`）トークンとして保護する。さらに未知カタカナ列（例：`アルカディア`）、創作漢字連続（例：`蒼月凪`）、人名敬称（`〜さん/様/君/氏` 等）直前の漢字名も同じく🔴要確認へ分離する。
2. **一般語彙 333,934 トークンの全数保持 ＋ 列指向（Structure-of-Arrays）配置**：
   - 固有名詞以外の常用・一般語彙（動詞・形容詞・副詞・助詞・助動詞・接辞・一般名詞・サ変名詞等 **`333,921` 行** ＋ `一日` / `二十日` 等カレンダー熟字訓補完 **`13` 行** ＝ 計 **`333,934` トークン** / **`274,776` ユニーク表記**）を削らず全数収録した。
   - `naist-jdic.csv` の非固有名詞では 333,921 行中 333,921 行（100.00%）で `left_id == right_id` が成立する特性を活かし、文脈 ID を片側 `u16` の上位バイト列・下位バイト列に分離して列指向配置することで gzip / brotli の辞書圧縮効率を最大化した。
3. **送り仮名共通接尾辞ストリップ ＋ 1バイト専用カタカナ符号 ＋ 前方圧縮（Front-Coding）**：
   - 活用語（例：`確かめる` / `確かめれ` / `確かめて`）では表記末尾の送り仮名と読み末尾が一致する。一致する送り仮名文字数 `k_suf` だけを記録して漢字語幹読み（`タシ`）だけを1文字1バイト（`1..=91`）の専用カタカナ符号で前方圧縮することで、33.4万語の読みデータを raw `994,708 B`（gzip 後約 `282 KB`）に収めた。
4. **連接コスト行列（`1,284 × 1,284`）の無飽和 `i8` 量子化 ＋ 1D 行デルタ符号化**：
   - `matrix.def` の最小値 `-13,817`〜最大値 `+4,839` を量子化スケール `110` で丸めることで、クリッピング（飽和）ゼロで `i8`（`-126..=+44`）へ収め、さらに隣接文脈行の類似性を突く 1D 行差分（`row[r] - row[r-1]`）により `24 MB` の元テキスト行列を gzip 後約 `390 KB` に圧縮した。
5. **声優・ナレーター要注意語オーバーレイ（計 `2,055` 語：厳選 47 語 ＋ 自動抽出 2,008 語）**：
   - 放送・ナレーション実務で致命的になりやすい厳選語（`早急`, `重複`, `代替`, `割愛`, `橋/端/箸`, `雨/飴`, `貼付`, `建立`, `相殺`, `踏襲`, `一段落`, `依存`, `間髪`, `出納`, `暫定`, `頒布`, `貼る/張る`, `汎用`, `固執`, `世論`, `御意`, `殊更`, `何卒`, `悉く`, `恰も`, `頗る`, `生業`, `強か`, `流石`, `時雨`, `五月雨`, `紅葉`, `明日`, `昨日`, `今日`, `一日`, `二十日`, `雰囲気`, `シミュレーション`, `コラボレーション` 等 47 語）に加え、`naist-jdic.csv` から自動抽出した **同形異音漢字語 `1,958` 語**（例：`市場`＝`しじょう/いちば`）および **同読み異アクセント衝突語 `50` 語**をバイナリ末尾のオーバーレイ表に統合し、`ReviewFlag::MultipleOrRareReading`（🟡）および `ReviewFlag::ConfusableAccent`（🔵）を候補リスト・高低パターン付きで即座に返す。
6. **ゼロ String アロケーション辞書展開 ＋ OpenJTalk NJD 完全準拠アクセント句エンジン ＋ 手動再計算純関数**：
   - 辞書ロード時は `274,776` 見出し語を単一の連続バイト配列 `surface_arena` に展開し、先頭文字インデックス `first_char_ranges` で探索範囲を平均約 60 語に絞り込むため、Viterbi ラティス構築中のヒープ割り当てがゼロになる。
   - アクセント句境界は OpenJTalk `njd_set_accent_phrase`（Rule 01〜18、連用形 1bit フラグ対応）、核移動は `njd_set_accent_type`（`F1..F5`, `C1..C5` に加え接頭詞 `お/ご` の `P1/P2` 規則を含む）に準拠。これにより `箸が[1]=HLL` / `橋が[2]=LHL` / `端が[0]=LHH` / `お菓子が[2]=LHLL` を正確に生成する。
   - ユーザーが Web UI 上でかなや核位置を書き換えた際は、辞書不要の純関数 `recompute_accent_phrase` / Wasm `recompute_phrase_wasm` が **0.16 ms** でモーラ配列・H/L 配列・下がり目表記（`はし＼が`）を再計算する。

---

## 4. 実測結果（サイズ・ハッシュ・解析速度・ライセンス）

### 4.1 バイナリサイズ・圧縮サイズ・ハッシュ実測表

計測コマンド：macOS 標準 `/usr/bin/gzip -c`（標準レベル6）、`/usr/bin/gzip -9 -c`、`/opt/homebrew/bin/brotli -q 11 -c`、および Node.js `v24.24.0` `zlib`。

| ファイル | 未圧縮 Raw (Bytes) | CLI `gzip -c` (Bytes) | CLI `gzip -9 -c` (Bytes) | CLI `brotli -q 11 -c` (Bytes) | SHA-256 / MD5 |
| :--- | ---: | ---: | ---: | ---: | :--- |
| `artifacts/s0-2_wasm/taibon_analyzer.wasm` | `99,622` | `40,200` | `40,069` | `34,657` | SHA-256: `c592c45f6653171f421cba5bf6f2d0bf41d545ffd310d8bb6ee4d2c54a0a7630`<br>MD5: `eed290cdb389b631ffa605d6658925fa` |
| `artifacts/s0-2_wasm/tier1_naist_jdic.bin` | `6,583,765` | `1,728,809` | `1,685,101` | `1,412,302` | SHA-256: `c967eab8c3546c56277b0b7d468979feffa95a0e4a0d9e08c48e6c042ec4f19d`<br>MD5: `3f2acac833f3f7f63df4ef0398ec31f2` |
| **合計（Wasm + Tier 1 辞書）** | **`6,683,387`**<br>(6.37 MiB) | **`1,769,009`**<br>(**1.6871 MiB**) | **`1,725,170`**<br>(**1.6453 MiB**) | **`1,446,959`**<br>(**1.3799 MiB**) | **合格上限 `2,097,152 B` (2.00 MiB) に対し `-328,143 B` (`84.35%`) で合格** |

※参考：Node.js `zlib` による計測値（`artifacts/s0-2_wasm/benchmark_results.json` 記録）は `gzip(level=6)` 合計 `1,752,842 B`、`gzip(level=9)` 合計 `1,725,166 B`、`brotli(q=11)` 合計 `1,445,812 B` であり、CLI・Node いずれの計測系でも 2.00 MiB ゲートを 328 KB 以上の余裕で通過している。

#### Tier 1 辞書（`tier1_naist_jdic.bin` = `6,583,765 B`）内部セクション内訳

| セクション | Raw サイズ (Bytes) | 内容 |
| :--- | ---: | :--- |
| Header & Tables | `3,538` | `TBDC v1` ヘッダ + 品詞タプル 62種 + 核結合規則 84種 + 未知語カテゴリ 8種 |
| Matrix 1D Row-Delta | `1,648,656` | 活性文脈 `1,284 × 1,284` 量子化 `i8`（`scale=110`）行差分連接コスト表 |
| Front-Coded Surfaces | `1,506,848` | ソート済ユニーク見出し語 `274,776` 件の前方圧縮ストリーム |
| Token Columns (SoA) | `2,003,604` | `333,934` トークンの文脈ID上位/下位・コスト・品詞+連用bit・核・結合規則列 |
| Stem Reading Stream | `994,708` | 送り仮名ストリップ＋1バイトカタカナ前方圧縮読みストリーム |
| Proper-Noun Hashes | `154,521` | 分離固有名詞 `54,999` 件のソート済 32-bit FNV-1a LEB128 差分ハッシュ表 |
| Voice-Actor Hazard Overlay | `271,890` | 要注意語 `2,055` 件（厳選47＋自動抽出同形異音1,958＋異アクセント50）候補・注記表 |

---

### 4.2 1,000字台本（実測 1,041 字）解析速度ベンチマーク（5回計測）

検証テキスト：`artifacts/s0-2_wasm/sample_script_1000chars.txt`（完全オリジナル・実在案件名/作品名ゼロ、**1,041 文字**、解析結果 `577` トークン / `283` アクセント句、`🔴要確認 4件`・`🟡複数読み難読 43件`・`🔵アクセント迷い 16件` 抽出、全文 JSON シリアライズ時間込み）。

| 実行環境 | 5回計測値 (ms) | 最小 (ms) | **中央値 (ms)** | **最大 (ms)** | 合格ゲート (`<= 2,000 ms` / 目標 `< 100 ms`) |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **Node.js 実 `.wasm`** (`v24.24.0`, `darwin-arm64`) | `[10.053, 6.640, 5.729, 5.919, 6.102]` | `5.729` | **`6.102`** | **`10.053`** | **合格（ゲートの約 1/327、目標 100ms の約 1/16）** |
| **ネイティブ Rust (`--release`)** (`rustc 1.93.1`, `aarch64-apple-darwin`) | `[3.565, 3.668, 3.754, 4.017, 4.892]` | `3.565` | **`3.754`** | **`4.892`** | **合格** |
| **ネイティブ Rust (`debug` 未最適化参考)** | `[15.605, 16.121, 16.163, 17.831, 22.664]` | `15.605` | `16.163` | `22.664` | 未最適化ビルドですら 23 ms 以下 |

- **Wasm 初回辞書ロード時間**（`new WasmTaibonAnalyzer(dictBytes)`: 6.58 MB バイナリ展開＋先頭文字インデックス構築）：**`47.431 ms`**（起動時1回のみ）
- **Wasm 手動修正純関数再計算**（`recompute_phrase_wasm("はしが", 2)`）：**`0.1565 ms`**

---

### 4.3 ライセンス監査（`cargo tree` 全数確認）

`taibon-dict-builder` および `taibon-analyzer`（ネイティブ・`wasm32-unknown-unknown` 両ターゲット）の全依存クレートライセンス一覧：

- `taibon-dict-builder v0.1.0`: `MIT`
- `taibon-analyzer v0.1.0`: `MIT`
- `serde v1.0.230` / `serde_core v1.0.230` / `serde_derive v1.0.230`: `MIT OR Apache-2.0`
- `serde_json v1.0.157` / `itoa v1.0.19`: `MIT OR Apache-2.0`
- `zmij v1.0.23`: `MIT`
- `memchr v2.8.4`: `Unlicense OR MIT`
- `proc-macro2 v1.0.107` / `quote v1.0.47` / `syn v3.0.10`: `MIT OR Apache-2.0`
- `unicode-ident v1.0.27`: `(MIT OR Apache-2.0) AND Unicode-3.0`
- `wasm-bindgen v0.2.130` / `wasm-bindgen-macro v0.2.130` / `wasm-bindgen-macro-support v0.2.130` / `wasm-bindgen-shared v0.2.130` / `bumpalo v3.20.4` / `cfg-if v1.0.5` / `rustversion v1.0.23`: `MIT OR Apache-2.0`
- 辞書データ原典（`open_jtalk-1.11` 内 `mecab-naist-jdic`）: `BSD-3-Clause`

**コピーレフト（GPL / LGPL / AGPL / CC-BY-SA）クレートおよび辞書データ：`0 件`**。

---

## 5. 検証済み項目と未確認事項の明確な区分

- **実測・自動テストで検証済み（`cargo test` 計 7 テスト全 PASS ＋ Node.js Wasm 実機検証 PASS）**：
  - 固有名詞・未知語（実在名ハッシュ `新宿`/`佐藤健太`/`青葉山`、創作漢字名 `蒼月凪`、未知カタカナ `アルカディア`）を推測読みせず `ReviewFlag::ProperNounOrUnknown`（🔴要確認・漢字読み `None`）へ切り分けること。
  - 指定された声優・ナレーター重要 43 語すべて（`早急`〜`コラボレーション`）および自動抽出同形異音語（`市場` 等 1,958 語）が `MultipleOrRareReading`（🟡）または `ConfusableAccent`（🔵）と候補一覧付きで検出されること。
  - `箸が[1]=HLL` / `橋が[2]=LHL` / `端が[0]=LHH` / `お菓子が[2]=LHLL` のアクセント句結合・モーラ分割・高低 H/L パターンと、手動かな・核修正の即時再計算 API。
  - Wasm + Tier 1 辞書の `gzip -c` サイズ `1,769,009 B <= 2,097,152 B` および 1,041字 Wasm 解析時間 中央値 `6.102 ms <= 2,000 ms`。
- **Step 0 時点の未確認事項（Step 1 / Wave 2 以降で確認）**：
  - **律さんご自身の実際の収録台本を用いた要注意語ハイライト密度（過剰警告がないか／追加したい現場語彙があるか）の体感評価**：**未確認**（実台本データをリポジトリへ一切入れない方針のため、Step 1 のローカルブラウザ UI 統合後に律さん手元環境で評価予定）。
  - **実ブラウザ（Safari / Chrome / Edge）上での `DecompressionStream('gzip')` を用いた初回ロード＋Web Speech / 内蔵 TTS 連携通し計測**：Node.js V8 Wasm 実測は完了済み、ブラウザ GUI 上の通し計測は Step 1 統合時に実施。

---

## 6. 再現コマンド一覧（独立検収用）

```bash
export CARGO_TARGET_DIR=<repo-root>/target

# 1. 単体・統合テスト実行
cargo test --manifest-path <repo-root>/crates/taibon-dict-builder/Cargo.toml
cargo test --manifest-path <repo-root>/crates/taibon-analyzer/Cargo.toml

# 2. gzip -c 合計サイズ実測（合格条件: <= 2,097,152 B）
W=<repo-root>/artifacts/s0-2_wasm/taibon_analyzer.wasm
D=<repo-root>/artifacts/s0-2_wasm/tier1_naist_jdic.bin
echo $(( $(gzip -c "$W" | wc -c) + $(gzip -c "$D" | wc -c) ))

# 3. Node.js 実 .wasm 1,041字 5回ベンチマーク実行（合格条件: <= 2,000 ms）
node <repo-root>/artifacts/s0-2_wasm/benchmark_wasm.mjs

# 4. ライセンス確認（コピーレフト 0件）
cargo tree --manifest-path <repo-root>/crates/taibon-dict-builder/Cargo.toml -f "{p} [{l}]"
cargo tree --target wasm32-unknown-unknown --manifest-path <repo-root>/crates/taibon-analyzer/Cargo.toml -f "{p} [{l}]"
```
