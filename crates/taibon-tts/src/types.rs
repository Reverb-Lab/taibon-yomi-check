// crates/taibon-tts/src/types.rs — 音声合成の注文データ（リクエスト）と出来上がった音声（レスポンス）の型を定義するモジュール

use serde::{Deserialize, Serialize};

/// アクセント精査モードの既定話速（0.65倍。律さん最終試聴確定・1語ずつ高低差を確認しやすい速度）。
pub const DEFAULT_AUDIT_SPEED_SCALE: f32 = 0.65;

/// 単語単体（「〜が」付き）精査試聴時の既定話速（0.65倍。頭高・尾高・平板の滝を明瞭化）。
pub const WORD_AUDIT_SPEED_SCALE: f32 = 0.65;

/// アクセント精査モードの既定抑揚倍率（1.20倍。高低の段差を聞き分けやすく強調する）。
pub const DEFAULT_AUDIT_INTONATION_SCALE: f32 = 1.20;

/// アクセント精査モードで句と句の間に挟む既定ポーズ長（0.28秒。単語同士が繋がるのを防ぐ）。
pub const DEFAULT_AUDIT_PHRASE_PAUSE_SEC: f32 = 0.28;

/// 2回読みモードの 2回目（一文つなぎ再生）で使う標準話速（1.00倍）。
pub const DEFAULT_CONNECTED_SPEED_SCALE: f32 = 1.00;

/// 2回読みモードで 1回目（単語ごと）と 2回目（一文つなぎ）の間に挟む無音長（550ミリ秒）。
pub const DEFAULT_TWO_PASS_GAP_MS: u32 = 550;

/// 1つのアクセント句（ひとまとまりの高低パターンを持つ言葉の単位）に対するアクセント核の指定。
/// 日本語では「どこで音が急降下するか（核の位置）」で「箸(1)・橋(2)・端(0)」の意味が変わる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentPhraseOverride {
    /// 対象となるアクセント句の番号（先頭を 0 とするインデックス）。
    pub phrase_index: usize,
    /// 指定したいアクセント核の位置（0 = 平板型、1 = 頭高型、2以上 = 中高・尾高型）。
    pub accent_nucleus: usize,
    /// 確認・デバッグ用の表層テキスト（例: "箸が"）。合成の必須値ではない。
    pub surface_hint: Option<String>,
}

/// 音声合成エンジンへ渡す注文書（リクエスト）構造体。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SynthRequest {
    /// 読み上げる日本語テキスト本文（確定かな・ルビ解決済みテキストを推奨）。
    pub text: String,
    /// 話者ID（エンジン固有の声の番号。既定値は 0）。
    #[serde(default)]
    pub speaker_id: u32,
    /// 話速の倍率（1.0 が標準速度。0.5〜2.0 の範囲を想定）。
    #[serde(default = "default_speed_scale")]
    pub speed_scale: f32,
    /// アクセント核の上書き指示一覧（空ならエンジンの自動推定に任せる）。
    #[serde(default)]
    pub accent_overrides: Vec<AccentPhraseOverride>,
    /// 声質・話し方スタイル指定（Irodori-TTS v5 Core ML などのスタイル記述向け・任意）。
    #[serde(default)]
    pub style: Option<String>,
    /// 乱数シード（同じ声質を再現したいときに固定値を渡す・任意）。
    #[serde(default)]
    pub seed: Option<u64>,
    /// アクセント精査スロー韻律モード（true のとき抑揚強調＋句間ポーズ挿入を有効化する）。
    #[serde(default)]
    pub accent_audit_mode: bool,
    /// 2回読みモード（true のとき 1回目: 単語ごとスロー → 550ms無音 → 2回目: 一文つなぎ1.00x を1本に結合）。
    #[serde(default)]
    pub two_pass_mode: bool,
}

// JSON で speed_scale が省略されたときの既定話速（1.0倍）を返す補助関数。
// 引数: なし → 戻り値: 1.0_f32
fn default_speed_scale() -> f32 {
    1.0
}

impl SynthRequest {
    // テキストだけを指定して標準設定の注文書を作る（後方互換のため speed_scale=1.0, accent_audit_mode=false, two_pass_mode=false）。
    // 引数: text（読み上げ文字列） → 戻り値: 標準パラメータ入りの SynthRequest
    pub fn new(text: impl Into<String>) -> Self {
        // レストランの「並盛・味付け普通」のデフォルト注文票を1枚作るイメージ。
        Self {
            text: text.into(),
            speaker_id: 0,
            speed_scale: 1.0,
            accent_overrides: Vec::new(),
            style: None,
            seed: None,
            accent_audit_mode: false,
            two_pass_mode: false,
        }
    }

    // アクセント精査スロー韻律（既定 0.65x・句間ポーズ0.28s＋抑揚1.20 ON）の注文書を作る。
    // 引数: text（読み上げ文字列） → 戻り値: 精査モード設定済みの SynthRequest
    pub fn new_accent_audit(text: impl Into<String>) -> Self {
        // 録音前の確認用に「ゆっくり・句ごとにひと呼吸置く」設定を最初から入れた注文票を作る。
        Self {
            text: text.into(),
            speaker_id: 0,
            speed_scale: DEFAULT_AUDIT_SPEED_SCALE,
            accent_overrides: Vec::new(),
            style: None,
            seed: None,
            accent_audit_mode: true,
            two_pass_mode: false,
        }
    }

    // 2回読みモード（1回目: 単語ごと 0.65x・句間 0.28s・抑揚 1.20 → 2回目: 一文つなぎ 1.00x）の注文書を作る。
    // 引数: text（読み上げ文字列） → 戻り値: 2回読み設定済みの SynthRequest
    pub fn new_two_pass_audit(text: impl Into<String>) -> Self {
        Self::new_accent_audit(text).with_two_pass_mode(true)
    }

    // 話速倍率（例: 0.65 や 1.00）を指定した注文書を返す。
    // 引数: speed_scale（話速倍率） → 戻り値: 話速を更新した SynthRequest
    pub fn with_speed_scale(mut self, speed_scale: f32) -> Self {
        self.speed_scale = speed_scale;
        self
    }

    // アクセント精査スロー韻律モード（句間ポーズ・抑揚強調）の有効／無効を切り替える。
    // 引数: enabled（有効にするなら true） → 戻り値: モードを更新した SynthRequest
    pub fn with_accent_audit_mode(mut self, enabled: bool) -> Self {
        self.accent_audit_mode = enabled;
        self
    }

    // 2回読みモード（1回目: 単語ごと → 2回目: 一文つなぎ）の有効／無効を切り替える。
    // 引数: enabled（有効にするなら true） → 戻り値: 2回読みフラグを更新した SynthRequest
    pub fn with_two_pass_mode(mut self, enabled: bool) -> Self {
        self.two_pass_mode = enabled;
        self
    }

    // 話者IDを指定した新しい注文書を返す（メソッドチェーン用）。
    // 引数: speaker_id（話者番号） → 戻り値: 話者IDを更新した SynthRequest
    pub fn with_speaker(mut self, speaker_id: u32) -> Self {
        // 注文票の「担当シェフ（話者）」欄だけを書き換えて返す。
        self.speaker_id = speaker_id;
        self
    }

    // スタイル説明文（例:「落ち着いた聞き取りやすい自然な声。」）を指定する。
    // 引数: style（スタイル文字列） → 戻り値: スタイルを更新した SynthRequest
    pub fn with_style(mut self, style: impl Into<String>) -> Self {
        // 話し方のニュアンスメモを注文票へ書き添える。
        self.style = Some(style.into());
        self
    }

    // 乱数シード（再現用の固定番号）を指定する。
    // 引数: seed（シード番号） → 戻り値: シードを更新した SynthRequest
    pub fn with_seed(mut self, seed: u64) -> Self {
        // 毎回同じ声色で生成されるように、サイコロの出目を固定する番号を控える。
        self.seed = Some(seed);
        self
    }

    // 特定のアクセント句に核位置（0=平板, 1=頭高, 2以降=中高・尾高）を上書き指定する。
    // 引数: phrase_index（句番号）, accent_nucleus（核位置）, surface_hint（メモ文字列） → 戻り値: 更新後の SynthRequest
    pub fn with_accent_override(
        mut self,
        phrase_index: usize,
        accent_nucleus: usize,
        surface_hint: Option<String>,
    ) -> Self {
        // 楽譜の指定小節に「ここで音を下げる」という付箋を1枚貼り足す処理。
        self.accent_overrides.push(AccentPhraseOverride {
            phrase_index,
            accent_nucleus,
            surface_hint,
        });
        self
    }

    // 注文書にアクセント核の上書き指示が1件でも含まれているかを返す。
    // 引数: なし（&self） → 戻り値: 上書き指定があれば true
    pub fn has_accent_overrides(&self) -> bool {
        // 付箋が1枚でも貼られているかを確認するだけ。
        !self.accent_overrides.is_empty()
    }
}

/// 音声合成エンジンが返却する音声データ本体と付帯メタ情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynthAudio {
    /// WAV（無圧縮音声ファイル形式）のバイナリデータ本体。
    pub wav_bytes: Vec<u8>,
    /// サンプリング周波数（1秒間に音の波を何回記録するか。単位 Hz）。
    pub sample_rate_hz: u32,
    /// チャンネル数（1 = モノラル、2 = ステレオ）。
    pub channels: u16,
    /// 実際に音声を生成したエンジン名（フォールバック発生時の追跡に使う）。
    pub engine_name: String,
    /// リクエストのアクセント核指定が実際の合成へ反映されたかどうか。
    pub accent_nucleus_applied: bool,
}
