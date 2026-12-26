# Third-Party Licenses (`taibon-yomi-check`)

本リポジトリ本体（`crates/*` および `web/*` のオリジナルソースコード）は **MIT License**（[LICENSE](./LICENSE)）で提供されています。
本プロジェクトが利用・リンクするすべてのサードパーティ製 Rust クレートおよびコンパイル済み Tier 1 辞書データのライセンス表示を以下に記載します。

**コピーレフト（GPL / LGPL / AGPL / CC-BY-SA）依存クレートおよび同梱データは 0 件です。**

---

## 1. 同梱 Tier 1 軽量バイナリ辞書（`tier1_naist_jdic.bin`）の原典ライセンス

`web/pkg/tier1_naist_jdic.bin`（および `artifacts/s0-2_wasm/tier1_naist_jdic.bin`）は、`open_jtalk-1.11` に収録された **`mecab-naist-jdic`（NAIST Japanese Dictionary + Open JTalk アクセント拡張）** から、`taibon-dict-builder` を用いてコンパクトバイナリ形式（`TBDC v1`）へコンパイルした派生辞書データです。原典は **BSD-3-Clause License** で配布されています。

### 1.1 NAIST Japanese Dictionary (`naist-jdic`) — BSD-3-Clause

```text
Copyright (c) 2009, Nara Institute of Science and Technology, Japan.

All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

Redistributions of source code must retain the above copyright notice,
this list of conditions and the following disclaimer.
Redistributions in binary form must reproduce the above copyright
notice, this list of conditions and the following disclaimer in the
documentation and/or other materials provided with the distribution.
Neither the name of the Nara Institute of Science and Technology
(NAIST) nor the names of its contributors may be used to endorse or
promote products derived from this software without specific prior
written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR
CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### 1.2 Open JTalk (`mecab-naist-jdic` アクセント核・結合規則拡張) — BSD-3-Clause

```text
The Japanese TTS System "Open JTalk"
developed by HTS Working Group
http://open-jtalk.sourceforge.net/

Copyright (c) 2008-2016  Nagoya Institute of Technology
                         Department of Computer Science

All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:

- Redistributions of source code must retain the above copyright
  notice, this list of conditions and the following disclaimer.
- Redistributions in binary form must reproduce the above
  copyright notice, this list of conditions and the following
  disclaimer in the documentation and/or other materials provided
  with the distribution.
- Neither the name of the HTS working group nor the names of its
  contributors may be used to endorse or promote products derived
  from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND
CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS
BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED
TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY
OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.
```

### 1.3 SudachiDict (`tier2_sudachi_longtail.bin` 長尾一般語・熟字訓・専門語派生元) — Apache License 2.0

`web/pkg/tier2_sudachi_longtail.bin`（および `artifacts/s0-2_wasm/tier2_sudachi_longtail.bin`）は、`open_jtalk-1.11`（`mecab-naist-jdic`, BSD-3-Clause）の長尾一般語に加え、**Works Applications Co., Ltd. が公開する `WorksApplications/SudachiDict`（`v20261015`: `small_lex.csv`, `core_lex.csv`, `notcore_lex.csv`）** から固有名詞を分離した一般語・熟字訓・文語・専門語エントリを `taibon-dict-builder` で `TBD2 v1` バイナリ形式へコンパイルしたものです。

- **Project**: [WorksApplications/SudachiDict](https://github.com/WorksApplications/SudachiDict)
- **Copyright**: `Copyright (c) 2017-2026 Works Applications Co., Ltd.`
- **License**: **Apache License, Version 2.0** (`Apache-2.0`)
- **Modification Notice (Apache-2.0 Section 4(b))**: Original CSV dictionary rows were filtered (excluding proper-noun entries to preserve non-speculative proper-noun isolation), mapped onto quantized connection context IDs, and front-coded into compact `TBD2 v1` columnar binary format by `taibon-dict-builder`.

```text
Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
```

※注：評価専用ベンチマーク（`SakanaAI/speechfreq-yomi-bench` および `sbintuitions/joyo-kanji-yomi-benchmark`）のデータは `artifacts/benchmarks_cache/`（Git 管理外）にて読み取り専用評価のみに使用しており、`tier1_naist_jdic.bin` / `tier2_sudachi_longtail.bin`・ソースコード・製品配布物には一切含まれていません。また、`SakanaAI/longtail-tts` の Non-Commercial モデル重みは一切ダウンロード・使用していません。

---

## 2. Rust ワークスペース依存クレート一覧（`cargo tree --workspace` 監査済み）

ワークスペースの主な依存クレートとその宣言ライセンスは以下の通りです。

| クレート名 | ライセンス（SPDX） | 主な用途 |
| :--- | :--- | :--- |
| `serde`, `serde_core`, `serde_derive`, `serde_json` | `MIT OR Apache-2.0` | JSON シリアライズ・デシリアライズ |
| `itoa` | `MIT OR Apache-2.0` | 整数→文字列高速フォーマット |
| `zmij` | `MIT` | 浮動小数点→文字列フォーマット |
| `memchr` | `Unlicense OR MIT` | 高速バイト列検索 |
| `lopdf` | `MIT` | 純 Rust ローカル PDF 構文解析（`taibon-pdf` / `taibon-wasm`） |
| `nom` | `MIT` | PDF オブジェクト・トークン構文パーサー（`lopdf` 依存） |
| `weezl` | `MIT OR Apache-2.0` | LZW ストリーム展開（`lopdf` 依存） |
| `miniz_oxide`, `adler2`, `simd-adler32`, `crc32fast`, `flate2` | `MIT OR Apache-2.0` / `MIT OR Zlib OR Apache-2.0` / `0BSD OR MIT OR Apache-2.0` / `MIT` | PDF `FlateDecode`（zlib）ストリーム展開・圧縮 |
| `brotli-decompressor`, `alloc-no-stdlib`, `alloc-stdlib` | `BSD-3-Clause/MIT` / `BSD-3-Clause` | PDF Brotli ストリーム展開補助（`lopdf` 依存） |
| `encoding_rs` | `(Apache-2.0 OR MIT) AND BSD-3-Clause` | PDF 文字エンコーディング復号補助 |
| `unicode-bidi`, `unicode-normalization`, `unicode-properties`, `tinyvec`, `stringprep` | `MIT OR Apache-2.0` / `(MIT OR Apache-2.0) AND Unicode-3.0` / `Zlib OR Apache-2.0 OR MIT` | PDF 文字列正規化補助（`lopdf` 依存） |
| `aes`, `cbc`, `ecb`, `md-5`, `sha2`, `digest`, `cipher`, `crypto-common`, `block-buffer`, `block-padding`, `inout`, `hybrid-array`, `typenum`, `const-oid`, `cpufeatures`, `cpubits` | `MIT OR Apache-2.0` / `Apache-2.0 OR MIT` | PDF 暗号化ヘッダ構造解析補助（`lopdf` 依存、本ツールでは暗号化 PDF は復号せず警告切り分け） |
| `rangemap`, `bitflags`, `scopeguard`, `multiversion_no_op` | `MIT OR Apache-2.0` / `Apache-2.0 OR MIT` | 区間マップ・ビットフラグ・スコープガード |
| `indexmap`, `hashbrown`, `equivalent`, `foldhash` | `MIT OR Apache-2.0` / `Apache-2.0 OR MIT` | 順序保持マップ・ハッシュテーブル |
| `thiserror`, `thiserror-impl` | `MIT OR Apache-2.0` | エラー型定義マクロ |
| `log`, `cfg-if` | `MIT OR Apache-2.0` | 軽量ログ抽象・ターゲット条件分岐 |
| `getrandom`, `js-sys`, `wasm-bindgen`, `wasm-bindgen-macro`, `wasm-bindgen-macro-support`, `wasm-bindgen-shared`, `bumpalo`, `once_cell` | `MIT OR Apache-2.0` | `wasm32-unknown-unknown` / JavaScript バインディング |
| `proc-macro2`, `quote`, `syn`, `rustversion` | `MIT OR Apache-2.0` | ビルド時手続きマクロ |
| `unicode-ident` | `(MIT OR Apache-2.0) AND Unicode-3.0` | Unicode 識別子判定（ビルド時マクロ） |

### 2.1 Phase 2 デスクトップ版（`src-tauri` / `tauri v2`）推移依存の弱コピーレフト（MPL-2.0）クレート

`src-tauri`（`taibon-yomi-check-desktop`）が `tauri v2` 経由で未改変のままリンクする推移依存のうち、以下の 5 クレートはファイル単位の弱コピーレフトである **Mozilla Public License 2.0（`MPL-2.0`）** で配布されています。

| クレート名 | ライセンス（SPDX） | 用途・取り扱い |
| :--- | :--- | :--- |
| `option-ext` | `MPL-2.0` | `tauri` 依存ユーティリティ（未改変利用） |
| `cssparser`, `cssparser-macros`, `dtoa-short`, `selectors` | `MPL-2.0` | `tauri-utils` / HTML・CSS 解析補助（未改変利用） |

- **MIT 本体との両立**: 本プロジェクトでは上記 5 クレートを一切改変せず外部ライブラリ依存として利用しているため、MPL-2.0 第 3.3 条に基づき本リポジトリ本体（MIT License）の配布条件と矛盾なく両立します。
- **ソースコード入手先**: 上記 5 クレートの正確なバージョン（`Cargo.lock` 記載）のソースコードは [crates.io](https://crates.io/) から常時入手可能です。
- **ターゲット別の範囲**: 全ターゲットの `cargo metadata --locked --format-version 1` には `r-efi` 5.3.0 と 7.2.0 が含まれます。どちらも `MIT OR Apache-2.0 OR LGPL-2.1-or-later` を宣言しています。Linux デスクトップが利用する GTK・WebKitGTK などの OS ライブラリには、Cargo の一覧とは別に LGPL 部分があります。

---

## 3. 外部音声合成（TTS）モデルに関する非同梱注記（S0-1 / Phase 2）

- **Phase 1（Web 版 OSS）** は OS / ブラウザ標準の **Web Speech API** のみを使用しており、外部の TTS 音声モデルファイルは一切同梱していません。
- **S0-1 技術検証および Phase 2（デスクトップ版 Tauri 予定）** で検討対象となる各 TTS 音声モデル（例：HTS Voice `.htsvoice` における CC-BY 3.0 等のモデル配布条件、つくよみちゃんコーパス利用規約に基づく ONNX モデル、VOICEVOX `.vvm` 音声モデルにおける各キャラクター利用規約等）には、ソフトウェア本体（MIT / BSD-3-Clause）とは独立した**モデル固有の利用規約・クレジット表記要件**が存在します。
- そのため、本 Git リポジトリの公開コード・配布パッケージ（`web/pkg/` 等）には**サードパーティ製 TTS 音声モデルを同梱せず**、Phase 2 で標準内蔵モデルを正式選定・同梱する際は当該モデルの利用規約全文および許諾条件を別枠で明示する設計としています（VOICEVOX Engine 連携はユーザー自身の環境にインストールされた `http://127.0.0.1:50021` へのローカル任意通信のみを行います）。
