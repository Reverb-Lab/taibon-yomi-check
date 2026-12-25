// crates/taibon-tts/src/error.rs — TTS（テキスト読み上げ）処理で起こりうるエラーを型として定義するモジュール

use std::fmt;

/// TTS エンジン（音声を作り出す仕組み）の呼び出し中に発生するエラー一覧。
/// 戻り値の失敗理由を明確に分け、自動フォールバック（代わりのエンジンへ切り替える処理）の判断に使う。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtsError {
    /// localhost（自分のパソコン内部）以外の接続先が指定された場合のセキュリティ拒否エラー。
    NonLocalhostRejected { url: String },
    /// URL（接続先住所）の書式が壊れている、またはポート番号が不正な場合のエラー。
    InvalidEndpoint { url: String, reason: String },
    /// 入力テキストが空など、合成リクエスト（音声生成の注文内容）が不正な場合のエラー。
    InvalidRequest { reason: String },
    /// VOICEVOX などの外部プロセスが未起動・接続拒否・タイムアウト等で利用できないエラー。
    EngineUnavailable { engine: String, detail: String },
    /// HTTP（Web通信の約束事）の応答エラーや、JSON（データの書き方ルール）の解析失敗エラー。
    ProtocolError { engine: String, detail: String },
    /// エンジン内部の予期しない合成失敗。
    SynthesisFailed { engine: String, detail: String },
}

impl TtsError {
    // このエラーが「エンジン未起動など一時的な不在」によるものかを判定する。
    // 引数: なし（&self） → 戻り値: フォールバックすべきなら true、設定ミス等なら false
    pub fn is_fallback_trigger(&self) -> bool {
        // 料理屋で言えば「お店が閉まっていた（EngineUnavailable）」ときだけ別のお店へ案内し、
        // 「注文用紙が白紙だった（InvalidRequest）」ときは案内せずそのまま知らせる仕組み。
        matches!(self, TtsError::EngineUnavailable { .. })
    }
}

impl fmt::Display for TtsError {
    // エラー内容を人間が読める文章に整形する。
    // 引数: f（書き込み先フォーマッタ） → 戻り値: 書き込み成功かどうかの Result
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // エラーの種類ごとに「何が起きたか」を短い日本語で組み立てる工程。
        match self {
            TtsError::NonLocalhostRejected { url } => {
                write!(f, "セキュリティ保護のため localhost 以外のURLは拒否しました: {url}")
            }
            TtsError::InvalidEndpoint { url, reason } => {
                write!(f, "接続先URLが不正です ({url}): {reason}")
            }
            TtsError::InvalidRequest { reason } => {
                write!(f, "音声合成リクエストが不正です: {reason}")
            }
            TtsError::EngineUnavailable { engine, detail } => {
                write!(f, "TTSエンジン '{engine}' に接続できませんでした: {detail}")
            }
            TtsError::ProtocolError { engine, detail } => {
                write!(f, "TTSエンジン '{engine}' との通信解析に失敗しました: {detail}")
            }
            TtsError::SynthesisFailed { engine, detail } => {
                write!(f, "TTSエンジン '{engine}' の音声合成に失敗しました: {detail}")
            }
        }
    }
}

impl std::error::Error for TtsError {}
