// crates/taibon-tts/src/fallback.rs — 主エンジン未起動時に自動で次候補へ切り替える 2段・多段フォールバックモジュール

use crate::engine::TtsEngine;
use crate::error::TtsError;
use crate::irodori_cli::IrodoriCliEngine;
use crate::piper_cli::PiperPlusCliEngine;
use crate::types::{SynthAudio, SynthRequest};
use crate::voicevox_core::VoicevoxCoreEngine;
use crate::voicevox_http::VoicevoxHttpEngine;

/// 優先エンジン（例: ローカル VOICEVOX）を試し、未起動など利用不可のときだけ内蔵エンジンへ自動フォールバックする2段ラッパー。
/// レストランで「第1希望のお店が満席・準備中なら、すぐ隣の内蔵キッチンで同じ注文を作る」役割を持つ。
pub struct FallbackTtsEngine {
    /// 優先して使いたい任意連携エンジン（例: VoicevoxHttpEngine）。
    primary: Box<dyn TtsEngine>,
    /// 常に手元で動く内蔵フォールバックエンジン（例: VoicevoxCore / PiperPlus / MockBuiltinEngine）。
    builtin: Box<dyn TtsEngine>,
}

impl FallbackTtsEngine {
    // 優先エンジンと内蔵エンジンの2つを受け取って自動フォールバック構成を作る。
    // 引数: primary（優先エンジン）, builtin（内蔵エンジン） → 戻り値: FallbackTtsEngine
    pub fn new(primary: Box<dyn TtsEngine>, builtin: Box<dyn TtsEngine>) -> Self {
        // 主役と控え役を1つの窓口へ束ねる。
        Self { primary, builtin }
    }

    // 優先エンジンの識別名を取得する（診断・UI表示用）。
    // 引数: なし（&self） → 戻り値: 優先エンジン名
    pub fn primary_name(&self) -> &str {
        self.primary.name()
    }

    // 内蔵フォールバックエンジンの識別名を取得する（診断・UI表示用）。
    // 引数: なし（&self） → 戻り値: 内蔵エンジン名
    pub fn builtin_name(&self) -> &str {
        self.builtin.name()
    }
}

impl TtsEngine for FallbackTtsEngine {
    // まず優先エンジンで音声合成を試み、未起動エラーのときだけ内蔵エンジンへ自動切り替えする。
    // 引数: req（音声合成リクエスト） → 戻り値: 生成された SynthAudio、または致命的エラー
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError> {
        // 第1希望（primary）に注文を出す。成功したらそのまま返す。
        match self.primary.synthesize(req) {
            Ok(audio) => Ok(audio),
            // 「未起動・接続拒否」など不在エラーのときだけ、内蔵エンジン（builtin）へ自動で切り替える。
            Err(err) if err.is_fallback_trigger() => self.builtin.synthesize(req),
            // テキスト空・URL違反など注文側の問題や仕様違反は隠さずそのまま呼び出し元へ返す。
            Err(other_err) => Err(other_err),
        }
    }

    // 優先または内蔵のどちらかがアクセント核指定に対応していれば true を返す。
    // 引数: なし（&self） → 戻り値: 核指定対応の有無
    fn supports_accent_nucleus(&self) -> bool {
        // 実際に反映されたかどうかは結果側の SynthAudio.accent_nucleus_applied でも確認できる。
        self.primary.supports_accent_nucleus() || self.builtin.supports_accent_nucleus()
    }

    // フォールバックラッパー自身の識別名を返す。
    // 引数: なし（&self） → 戻り値: "fallback-tts"
    fn name(&self) -> &str {
        "fallback-tts"
    }
}

/// 複数のエンジンを優先順に並べ、`EngineUnavailable` が起きたときだけ次の候補へ自動的に引き継ぐ多段フォールバックチェーン。
/// 駅伝のタスキリレーのように、第1走者が不在なら第2走者→第3走者→第4走者へと途切れずバトンを渡す。
pub struct ChainFallbackTtsEngine {
    /// 優先順に並んだエンジン一覧（先頭が最優先）。
    engines: Vec<Box<dyn TtsEngine>>,
}

impl ChainFallbackTtsEngine {
    // 優先順のエンジン配列から多段フォールバックチェーンを作成する。
    // 引数: engines（優先順の TtsEngine 一覧） → 戻り値: ChainFallbackTtsEngine
    pub fn new(engines: Vec<Box<dyn TtsEngine>>) -> Self {
        Self { engines }
    }

    // 登録されているエンジン名を優先順に一覧取得する（ヘルス表示・デバッグ確認用）。
    // 引数: なし（&self） → 戻り値: エンジン名の一覧
    pub fn engine_names(&self) -> Vec<&str> {
        self.engines.iter().map(|e| e.name()).collect()
    }
}

impl TtsEngine for ChainFallbackTtsEngine {
    // 先頭から順に合成を試み、`EngineUnavailable` 以外のエラー（入力空など）は即座に返却して隠さない。
    // 引数: req（音声合成リクエスト） → 戻り値: 最初に成功したエンジンの SynthAudio、全滅時は最後のエラー
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError> {
        if self.engines.is_empty() {
            return Err(TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: "利用可能な TTS エンジンが1つも登録されていません".to_string(),
            });
        }

        let mut last_unavailable: Option<TtsError> = None;
        for engine in &self.engines {
            match engine.synthesize(req) {
                Ok(audio) => return Ok(audio),
                Err(err) if err.is_fallback_trigger() => {
                    last_unavailable = Some(err);
                }
                Err(fatal) => return Err(fatal),
            }
        }

        Err(last_unavailable.unwrap_or_else(|| TtsError::EngineUnavailable {
            engine: self.name().to_string(),
            detail: "すべての TTS エンジンが利用不可でした".to_string(),
        }))
    }

    // チェーン内のいずれかのエンジンがアクセント核指定に対応していれば true。
    // 引数: なし（&self） → 戻り値: 核指定対応の有無
    fn supports_accent_nucleus(&self) -> bool {
        self.engines.iter().any(|e| e.supports_accent_nucleus())
    }

    // 多段チェーン自身の識別名を返す。
    // 引数: なし（&self） → 戻り値: "chain-fallback-tts"
    fn name(&self) -> &str {
        "chain-fallback-tts"
    }
}

// Phase 2 Tauri デスクトップ版の標準多段フォールバックチェーンを構築するファクトリ関数。
// 優先順:
//   1. VoicevoxHttpEngine (http://127.0.0.1:50021 任意連携・起動中なら最優先)
//   2. VoicevoxCoreEngine (S0-1 開封確定・内蔵標準本命 0.vvm 四国めたん ノーマル)
//   3. IrodoriCliEngine   (S0-7 採用・高自然度ローカル Core ML 拡張・導入済み時のみ)
//   4. PiperPlusCliEngine (S0-1 次点・length_scale=1.20 軽量サブエンジン)
// 引数: なし → 戻り値: 4段（Irodori未導入時は3段）構成の ChainFallbackTtsEngine
pub fn build_phase2_default_engine() -> ChainFallbackTtsEngine {
    let mut chain: Vec<Box<dyn TtsEngine>> = Vec::with_capacity(4);
    chain.push(Box::new(VoicevoxHttpEngine::new_default()));
    chain.push(Box::new(VoicevoxCoreEngine::new_default()));
    if let Some(irodori) = IrodoriCliEngine::discover_default() {
        chain.push(Box::new(irodori));
    }
    chain.push(Box::new(PiperPlusCliEngine::new_default()));
    ChainFallbackTtsEngine::new(chain)
}
