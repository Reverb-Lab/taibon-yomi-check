// crates/taibon-tts/src/mock.rs — 単体テストやオフライン動作確認に使う内蔵モックTTSエンジンを提供するモジュール

use std::sync::{Arc, Mutex};

use crate::engine::TtsEngine;
use crate::error::TtsError;
use crate::types::{
    DEFAULT_CONNECTED_SPEED_SCALE, DEFAULT_TWO_PASS_GAP_MS, SynthAudio, SynthRequest,
};
use crate::wav_util::concat_pcm16_mono_wavs_with_silence;

/// 外部モデルやネットワーク無しで即座に有効な WAV 音声を返すテスト用内蔵エンジン。
/// 最後に受け取ったリクエストを記録できるため、テストで「核指定が正しく届いたか」を検証できる。
#[derive(Debug, Clone)]
pub struct MockBuiltinEngine {
    /// エンジン識別名（既定値: "mock-builtin"）。
    engine_name: String,
    /// アクセント核指定に対応しているフリをするかどうか。
    accent_supported: bool,
    /// 最後に受け取った合成リクエストの記録箱（スレッド安全に共有する Mutex = 鍵付きロッカー）。
    last_request: Arc<Mutex<Option<SynthRequest>>>,
}

impl MockBuiltinEngine {
    // 標準設定（核指定対応あり）のモック内蔵エンジンを作る。
    // 引数: なし → 戻り値: MockBuiltinEngine
    pub fn new() -> Self {
        // 記録用の鍵付きロッカーを空のまま用意して返す。
        Self {
            engine_name: "mock-builtin".to_string(),
            accent_supported: true,
            last_request: Arc::new(Mutex::new(None)),
        }
    }

    // アクセント核指定への対応可否をテスト条件に合わせて切り替える。
    // 引数: supported（対応するなら true） → 戻り値: 設定変更後の MockBuiltinEngine
    pub fn with_accent_support(mut self, supported: bool) -> Self {
        self.accent_supported = supported;
        self
    }

    // 最後に synthesize へ渡された注文書（SynthRequest）のコピーを取り出す。
    // 引数: なし（&self） → 戻り値: 記録されていれば Some(SynthRequest)
    pub fn last_request(&self) -> Option<SynthRequest> {
        // ロッカーの鍵を開けて中身をコピーして返す。
        self.last_request
            .lock()
            .expect("MockBuiltinEngine のロックが破損しました")
            .clone()
    }
}

impl Default for MockBuiltinEngine {
    // 既定値として MockBuiltinEngine::new() を返す。
    // 引数: なし → 戻り値: MockBuiltinEngine
    fn default() -> Self {
        Self::new()
    }
}

impl TtsEngine for MockBuiltinEngine {
    // リクエストを記録し、24000Hz / 16-bit PCM Mono の短い有効 WAV バイト列を生成して返す。
    // 引数: req（音声合成リクエスト） → 戻り値: モック WAV 入りの SynthAudio または TtsError
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError> {
        // 空テキストは本番エンジンと同じく InvalidRequest で弾く。
        if req.text.trim().is_empty() {
            return Err(TtsError::InvalidRequest {
                reason: "読み上げテキストが空です".to_string(),
            });
        }

        // 受け取った注文書をロッカーに保存し、テストコードから後から点検できるようにする。
        {
            let mut slot = self
                .last_request
                .lock()
                .expect("MockBuiltinEngine のロックが破損しました");
            *slot = Some(req.clone());
        }

        // 2回読みモード時は Pass 1 + 550ms 無音 + Pass 2 の実結合 WAV を返す（単体テストで尺・データ長を検証できる）。
        if req.two_pass_mode {
            let pass1 = req.clone().with_two_pass_mode(false);
            let pass2 = req
                .clone()
                .with_speed_scale(DEFAULT_CONNECTED_SPEED_SCALE)
                .with_accent_audit_mode(false)
                .with_two_pass_mode(false);
            let a1 = self.synthesize(&pass1)?;
            let a2 = self.synthesize(&pass2)?;
            // 元の two_pass_mode=true リクエストが last_request に残るよう書き戻す。
            {
                let mut slot = self
                    .last_request
                    .lock()
                    .expect("MockBuiltinEngine のロックが破損しました");
                *slot = Some(req.clone());
            }
            let wav_bytes = concat_pcm16_mono_wavs_with_silence(
                &a1.wav_bytes,
                &a2.wav_bytes,
                DEFAULT_TWO_PASS_GAP_MS,
            )?;
            return Ok(SynthAudio {
                wav_bytes,
                sample_rate_hz: a1.sample_rate_hz,
                channels: a1.channels,
                engine_name: a1.engine_name,
                accent_nucleus_applied: a1.accent_nucleus_applied,
            });
        }

        // アクセント核指定に応じて基準周波数を少し変えた正弦波 WAV を作る（視覚・数値でも違いがわかる）。
        let sample_rate_hz = 24_000u32;
        let base_freq_hz = match req.accent_overrides.first().map(|o| o.accent_nucleus) {
            Some(1) => 330.0f32, // 頭高型の確認用ダミー周波数
            Some(2) => 262.0f32, // 尾高・中高型の確認用ダミー周波数
            _ => 220.0f32,       // 平板型または指定なし
        };
        let wav_bytes = build_pcm16_mono_wav(sample_rate_hz, base_freq_hz, 240);

        Ok(SynthAudio {
            wav_bytes,
            sample_rate_hz,
            channels: 1,
            engine_name: self.engine_name.clone(),
            accent_nucleus_applied: self.accent_supported && req.has_accent_overrides(),
        })
    }

    // 設定されたアクセント核指定の対応可否を返す。
    // 引数: なし（&self） → 戻り値: accent_supported の値
    fn supports_accent_nucleus(&self) -> bool {
        self.accent_supported
    }

    // エンジン識別名を返す。
    // 引数: なし（&self） → 戻り値: engine_name の文字列スライス
    fn name(&self) -> &str {
        &self.engine_name
    }
}

// 16-bit PCM モノラル形式の最小有効 WAV バイナリ（RIFF/WAVE ヘッダ＋正弦波サンプル）を組み立てる。
// 引数: sample_rate（周波数 Hz）, freq_hz（音の高さ Hz）, sample_count（サンプル数） → 戻り値: WAV バイト列
pub fn build_pcm16_mono_wav(sample_rate: u32, freq_hz: f32, sample_count: usize) -> Vec<u8> {
    // 音楽ファイルの中身（PCM = 音の波を1秒間に何万回も数値で刻んだ配列）をまず用意する。
    let data_bytes_len = (sample_count * 2) as u32;
    let riff_chunk_size = 36u32 + data_bytes_len;
    let byte_rate = sample_rate * 2;

    // WAV ファイル先頭44バイトの「仕様ラベル（ヘッダ）」を規格どおりに書き込む。
    let mut buf = Vec::with_capacity(44 + data_bytes_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_chunk_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt チャンク長
    buf.extend_from_slice(&1u16.to_le_bytes()); // フォーマット 1 = 非圧縮 PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // チャンネル数 = 1 (モノラル)
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes()); // ブロックアライン (1ch * 16bit / 8)
    buf.extend_from_slice(&16u16.to_le_bytes()); // ビット深度 = 16-bit
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes_len.to_le_bytes());

    // 正弦波（なめらかな純音の波）を1サンプルずつ 16-bit 整数へ変換して末尾へ並べる。
    let tau = std::f32::consts::TAU;
    for i in 0..sample_count {
        let t = i as f32 / sample_rate as f32;
        let sample = (tau * freq_hz * t).sin() * 8_000.0;
        buf.extend_from_slice(&(sample as i16).to_le_bytes());
    }

    buf
}
