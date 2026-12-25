# S0-4 Web Speech API 再生ループ最小検証（実験記録）

- 実施日: 2026-12-25
- 担当: `pdf-web`
- 判定: **Go（条件付き：律さんの実耳試聴・Safari / Windows Edge 実機確認を残タスクとして明記）**

---

## 1. 結論

ブラウザ内蔵の **Web Speech API**（`window.speechSynthesis` / `SpeechSynthesisUtterance`）を用いた「かな修正 → `cancel()` 即リセット → 再再生」の最小検証プロトタイプをローカル完結で実装し、実ローカルの **Google Chrome `159.0.8154.113`（`--headless=new`・macOS arm64・隔離プロファイル）** 上で実測した。

- **音声事前ウォームアップ（`voiceschanged`）**: 起動から **392.3 ms** で完了。利用可能音声 **199 件**のうち日本語（`ja-JP`）音声 **10 件**（ローカル音声 9 件＋ネットワーク音声 1 件）を検出し、外部送信を行わないローカル音声 **`Kyoko [ja-JP] (ローカル)`** を自動優先選択できた。
- **かな編集後テキストの実送信保証**: 漢字原文欄と編集可能な「読み（かな）」欄を分離し、`SpeechSynthesisUtterance` には必ず編集済みのかな文字列のみを渡す構造（全5試行で `diffFromKanji = true`）を実証した。
- **クリック → `onstart` 応答遅延（5試行実測）**: 中央値 **5.5 ms**（最小 **3.9 ms** / 最大 **22.7 ms**）。再生中に別ボタンまたは 250 ms 間隔で連続クリックした場合も、`cancel()` で直前の発声が `error:interrupted` として即時破棄され、次の発声が **3.9〜7.3 ms** で開始した。
- **外部送信ゼロ・安全性**: 厳格な CSP（`default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'`）、CDN 不使用、`innerHTML` / `eval` 不使用（`textContent` + DOM API のみ）を遵守し、実行時のコンソールエラー・CSP 違反は **0 件**。

---

## 2. 成果物一覧

| ファイル | 役割 |
|---|---|
| `prototypes/s0-4_webspeech/index.html` | 厳格 CSP 付き最小検証 UI（音声ウォームアップ・漢字/かな比較・再生ループ・履歴表） |
| `prototypes/s0-4_webspeech/style.css` | 外部フォント・CDN 不使用の最小スタイルシート |
| `prototypes/s0-4_webspeech/app.js` | `getVoices()` ウォームアップ、`localService` 優先選択、`cancel()` 即リセット、遅延計測ロジック |

---

## 3. 検証環境と OS 日本語音声の確認結果

### 3-1. OS 側日本語音声（`say -v '?'` 実測）
macOS arm64 環境で `say -v '?' | grep -i ja` を実行し、ローカル日本語音声の存在を確認した。

- `Kyoko (日本語（日本）) ja_JP`
- `Eddy / Flo / Grandma / Grandpa / Reed / Rocko / Sandy / Shelley (日本語（日本）) ja_JP`

### 3-2. 実ブラウザ環境（隔離プロファイル・ローカル `127.0.0.1` HTTP 配信）
- ブラウザ: `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`（**Google Chrome `159.0.8154.113`**）
- 起動条件: `--headless=new --no-first-run --no-default-browser-check --autoplay-policy=no-user-gesture-required` + 一時隔離 `--user-data-dir`（検証終了後に即時削除）
- 配信元: Node.js ローカル HTTP サーバー（`127.0.0.1` のみ、外部通信なし）
- コンソールエラー / 例外 / CSP 違反: **0 件**

### 3-3. `speechSynthesis.getVoices()` で取得できた日本語音声一覧（実測 10 件 / 全 199 件）

| 音声名 | 言語タグ | `localService`（外部送信なし） | 備考 |
|---|---|---|---|
| **Kyoko** | `ja-JP` | `true`（ローカル） | **既定で自動優先選択** |
| Eddy (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Flo (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Grandma (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Grandpa (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Reed (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Rocko (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Sandy (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Shelley (日本語（日本）) | `ja-JP` | `true`（ローカル） | macOS 内蔵 |
| Google 日本語 | `ja-JP` | `false`（ネットワーク音声） | プライバシー保護のため既定選択から除外し、UI 上でも `(ネットワーク音声)` と明示 |

> **重要な設計知見**: Chrome には `Google 日本語 (localService: false)` が含まれるため、単純に `ja-JP` で名前一致するとネットワーク送信型音声が選ばれるリスクがある。`app.js` の `pickPreferredVoiceIndex()` では `voice.localService === true` かつ `ja` のローカル音声を最優先するよう実装し、未公開台本テキストの意図しない外部送信を防いだ。

---

## 4. クリック → `onstart` 遅延・かな修正切替の実測値（5試行）

ウォームアップ完了時刻: **392.3 ms**（`voiceschanged` イベント経由）  
使用音声: **`Kyoko [ja-JP] (ローカル)`**

| 試行 # | 契機 | 漢字原文（非送信） | `utterance.text` 実送信かな | 漢字と別か | click→`onstart` (ms) | click→`onend` (ms) | 最終状態 |
|---:|---|---|---|---:|---:|---:|---|
| 1 | 通常再生（完走確認） | 早急に確認します。 | `さっきゅうに かくにんします。` | はい | **22.7** | 2982.0 | `ended` |
| 2 | かな修正後再生 | 早急に確認します。 | `そうきゅうに かくにんします。` | はい | **5.5** | - | `error:interrupted`（#3 で即切替） |
| 3 | プリセット切替＋再生 | 橋を渡る前に、端の席で箸を置いた。 | `はしを わたる まえに、はしの せきで はしを おいた。` | はい | **7.3** | - | `error:interrupted`（#4 で即切替） |
| 4 | 連続クリック1回目 | 橋を渡る前に、端の席で箸を置いた。 | `はしを わたる まえに、はしの せきで はしを おいた。` | はい | **4.8** | - | `error:interrupted`（#5 で即切替） |
| 5 | 連続クリック2回目（250ms後） | 橋を渡る前に、端の席で箸を置いた。 | `はしを わたる まえに、はしの せきで はしを おいた。` | はい | **3.9** | - | `error:interrupted`（停止ボタン） |

### 集計サマリ（実ブラウザ実測・`n = 5`）
- **中央値**: **5.5 ms**
- **最小値**: **3.9 ms**
- **最大値**: **22.7 ms**（初回発声時）
- **完走確認（`onend`）**: 試行 #1 で `2,982 ms` 後に正常終了を確認。
- **即キャンセル切替確認**: 試行 #2→#3、#3→#4、#4→#5（250 ms 間隔）のいずれもハング・遅延蓄積なしで即時切替できた。

---

## 5. 実測済み範囲と未確認事項の区分（正直な記録）

### 実測済み（事実）
- 実ローカル Google Chrome `159.0.8154.113`（`--headless=new`・macOS arm64）での DOM 動作、`voiceschanged` ウォームアップ、`localService: true` の `Kyoko [ja-JP]` 選択、`utterance.text` へのかな編集反映、`cancel()` 即リセット、`onstart` / `onend` / `onerror(interrupted)` イベント発火およびミリ秒計測。
- セキュリティ静的点検（`innerHTML` / `outerHTML` / `eval` / `Function` / 外部 URL / `fetch` / `XMLHttpRequest` / `WebSocket` 呼び出し 0 件）。

### 未確認（人間の実機確認待ち）
- **Mac 通常ウィンドウ（Google Chrome / Safari）での実耳聴取**: ヘッドレス実行では Web Speech API イベントと OS 音声パイプラインの起動遅延までは実測できたが、スピーカーからの実際の音質・かな修正後の聞き取りやすさ・アクセントの自然さは **未確認（律さんの実ブラウザ試聴待ち）**。
- **Safari 固有挙動（ユーザージェスチャ制約・`voiceschanged` 発火タイミング）**: **未確認（Mac Safari 実機確認待ち）**。
- **Windows（Edge / Chrome）環境での日本語音声（Microsoft Haruka / Ayumi 等）と遅延**: **未確認（Windows 実機確認待ち）**。

---

## 6. 律さん向け Mac 実ブラウザ確認手順（所要 1 分）

1. ターミナルで以下を実行してローカル専用サーバーを起動する（外部公開されない `127.0.0.1` のみ）：
   ```bash
   python3 -m http.server 8765 --bind 127.0.0.1 --directory <repo-root>/prototypes/s0-4_webspeech
   ```
2. Chrome または Safari で `http://127.0.0.1:8765/` を開く。
3. 「使用音声」に `Kyoko [ja-JP] (ローカル)` が自動選択されていることを確認する。
4. 「▶ かなで再生」を押し、次に「読み（かな）」欄の `さっきゅう` を `そうきゅう` へ書き換えてすぐ「▶ かなで再生」を押し、前音声が即止まって修正後のかなで読み上げられること・画面の遅延（ms）を実耳で確認する。
5. 確認後、ターミナルで `Ctrl+C` を押してサーバーを停止する。
