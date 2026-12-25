// crates/taibon-tts/src/engine.rs — 各種音声合成エンジンを共通の窓口で扱うためのトレイト（約束事）を定義するモジュール

use crate::error::TtsError;
use crate::types::{SynthAudio, SynthRequest};

/// すべての TTS（Text-to-Speech: 文章を音声に変える仕組み）エンジンが満たすべき共通トレイト。
/// トレイトとは「電源プラグの形状」のような約束事で、これに従えば VOICEVOX でも内蔵エンジンでも同じコードで差し替えられる。
pub trait TtsEngine: Send + Sync {
    // 注文書（SynthRequest）を受け取り、合成した音声データ（SynthAudio）を返す。
    // 引数: req（テキスト・話者・アクセント核指定を含む注文書） → 戻り値: 成功なら SynthAudio、失敗なら TtsError
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError>;

    // このエンジンが「アクセント核（音の高さが急降下する位置）の明示指定」に対応しているかを返す。
    // 引数: なし（&self） → 戻り値: 対応していれば true、自動推定のみなら false
    fn supports_accent_nucleus(&self) -> bool;

    // ログ出力やフォールバック追跡に使うエンジン識別名を返す。
    // 引数: なし（&self） → 戻り値: エンジンの短い固定名（例: "voicevox-http"）
    fn name(&self) -> &str;
}
