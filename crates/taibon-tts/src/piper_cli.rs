// crates/taibon-tts/src/piper_cli.rs — 次点軽量サブエンジン piper-plus v2.1.0（既定 length_scale=1.20）連携モジュール
// 律さん試聴フィードバック（「もう少しゆっくり」）を反映し既定を 1.20 とする。モデルはオプトイン配置前提で自動取得しない

use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::engine::TtsEngine;
use crate::error::TtsError;
use crate::types::{
    DEFAULT_AUDIT_SPEED_SCALE, DEFAULT_CONNECTED_SPEED_SCALE, DEFAULT_TWO_PASS_GAP_MS, SynthAudio,
    SynthRequest,
};
use crate::wav_util::concat_pcm16_mono_wavs_with_silence;

/// 律さん試聴メモ（「もっとゆっくり。単語のアクセントが確認しづらい」）に基づく既定の音素長さ倍率（1.55 倍）。
pub const DEFAULT_PIPER_LENGTH_SCALE: f32 = 1.55;

/// 許容する `length_scale` の下限（極端な早口による破綻を防ぐ）。
pub const MIN_PIPER_LENGTH_SCALE: f32 = 0.50;

/// 許容する `length_scale` の上限（極端な間延びによる破綻を防ぐ）。
pub const MAX_PIPER_LENGTH_SCALE: f32 = 2.50;

/// 一時 WAV 出力ファイル名の衝突を防ぐ連番カウンタ。
static PIPER_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// OpenJTalk の韻律特徴（A1: 核からの相対位置, A2: 句内順方向位置, A3: 句内モーラ総数）。
/// piper-plus の JSONL 入力へ直接渡すことで、モーラ単位のアクセント核制御を実現する。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PiperProsodyFeature {
    pub a1: i32,
    pub a2: i32,
    pub a3: i32,
}

/// piper-plus CLI へ JSONL 形式で渡す 1 発話分の詳細韻律リクエスト。
#[derive(Debug, Clone, Serialize)]
pub struct PiperJsonlPayload {
    pub phoneme_ids: Vec<i64>,
    pub language_id: i64,
    pub prosody_features: Vec<Option<PiperProsodyFeature>>,
    pub length_scale: f32,
    pub output_file: String,
}

/// `piper-plus-cli` 実行ファイルと ONNX モデルの配置設定。
#[derive(Debug, Clone, PartialEq)]
pub struct PiperPlusConfig {
    /// `piper-plus-cli` 実行ファイルのパス。
    pub cli_path: PathBuf,
    /// ONNX 音声モデル（例: `tsukuyomi-chan-6lang-fp16.onnx`）のパス。
    pub model_path: PathBuf,
    /// 音素長さスケール（大きいほどゆっくり。既定 `1.20`、許容範囲 `0.5..=2.5`）。
    pub length_scale: f32,
    /// 言語指定（既定 `"ja"`）。
    pub language: String,
}

impl PiperPlusConfig {
    // 既定のローカル配置パスと既定 `length_scale = 1.20` で設定を作る。
    // 引数: なし → 戻り値: PiperPlusConfig
    pub fn default_local() -> Self {
        let base = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".cache/taibon-yomi-check/piper-plus");
        Self {
            cli_path: base.join("piper-plus-cli"),
            model_path: base.join("tsukuyomi-chan-6lang-fp16.onnx"),
            length_scale: DEFAULT_PIPER_LENGTH_SCALE,
            language: "ja".to_string(),
        }
    }

    // 任意の CLI パス・モデルパス・`length_scale` で設定を検証構築する。
    // 引数: cli_path, model_path, length_scale（0.5..=2.5） → 戻り値: 妥当なら Ok(PiperPlusConfig)、範囲外なら InvalidRequest
    pub fn new(cli_path: PathBuf, model_path: PathBuf, length_scale: f32) -> Result<Self, TtsError> {
        validate_length_scale(length_scale)?;
        Ok(Self {
            cli_path,
            model_path,
            length_scale,
            language: "ja".to_string(),
        })
    }

    // 実行ファイルとモデルファイルがローカルに存在するか確認する。
    // 引数: なし（&self） → 戻り値: 両方揃っていれば true
    pub fn is_available(&self) -> bool {
        self.cli_path.is_file() && self.model_path.is_file()
    }
}

// `length_scale` が安全範囲（0.5..=2.5 かつ有限値）に収まっているか検証する。
// 引数: scale（音素長さ倍率） → 戻り値: 有効なら Ok(scale)、範囲外なら TtsError::InvalidRequest
pub fn validate_length_scale(scale: f32) -> Result<f32, TtsError> {
    // NaN（非数）や極端な値で音声合成が異常終了しないよう、入口でガードする。
    if !scale.is_finite() || !(MIN_PIPER_LENGTH_SCALE..=MAX_PIPER_LENGTH_SCALE).contains(&scale) {
        return Err(TtsError::InvalidRequest {
            reason: format!(
                "length_scale は {MIN_PIPER_LENGTH_SCALE}..={MAX_PIPER_LENGTH_SCALE} の範囲で指定してください（指定値: {scale}）"
            ),
        });
    }
    Ok(scale)
}

/// 軽量サブ TTS エンジン：`piper-plus v2.1.0` CLI ラッパー（既定 `length_scale = 1.20`）。
/// モデルはオプトイン配置前提とし、未配置時は自動ダウンロードせず `EngineUnavailable` を返す。
#[derive(Debug, Clone)]
pub struct PiperPlusCliEngine {
    /// CLI とモデルの配置設定。
    config: PiperPlusConfig,
}

impl PiperPlusCliEngine {
    // 検証済み設定からエンジンを構築する。
    // 引数: config（PiperPlusConfig） → 戻り値: PiperPlusCliEngine
    pub fn new(config: PiperPlusConfig) -> Result<Self, TtsError> {
        validate_length_scale(config.length_scale)?;
        Ok(Self { config })
    }

    // 既定パス・既定 `length_scale = 1.20` で構築する。
    // 引数: なし → 戻り値: PiperPlusCliEngine
    pub fn new_default() -> Self {
        Self {
            config: PiperPlusConfig::default_local(),
        }
    }

    // 現在の `length_scale` 設定値を返す。
    // 引数: なし（&self） → 戻り値: length_scale（既定 1.20）
    pub fn length_scale(&self) -> f32 {
        self.config.length_scale
    }

    // 音素 ID と OpenJTalk 韻律特徴（A1/A2/A3）を直接 JSONL 入力してアクセント核指定付き合成を行う。
    // 引数: phoneme_ids（音素ID列）, prosody_features（A1/A2/A3列） → 戻り値: SynthAudio または TtsError
    pub fn synthesize_jsonl_prosody(
        &self,
        phoneme_ids: Vec<i64>,
        prosody_features: Vec<Option<PiperProsodyFeature>>,
    ) -> Result<SynthAudio, TtsError> {
        if phoneme_ids.is_empty() {
            return Err(TtsError::InvalidRequest {
                reason: "phoneme_ids が空です".to_string(),
            });
        }
        if !self.config.is_available() {
            return Err(self.unavailable_error());
        }

        let temp_wav = unique_piper_temp_wav();
        let payload = PiperJsonlPayload {
            phoneme_ids,
            language_id: 0,
            prosody_features,
            length_scale: self.config.length_scale,
            output_file: temp_wav.to_string_lossy().into_owned(),
        };
        let mut line = serde_json::to_string(&payload).map_err(|e| TtsError::ProtocolError {
            engine: self.name().to_string(),
            detail: format!("JSONL ペイロード作成に失敗: {e}"),
        })?;
        line.push('\n');

        // `--length-scale` を明示指定したうえで、標準入力から JSONL 1 行を流し込む。
        let mut child = Command::new(&self.config.cli_path)
            .args([
                "-m",
                &self.config.model_path.to_string_lossy(),
                "--length-scale",
                &format!("{:.2}", self.config.length_scale),
                "--no-warmup",
            ])
            .env("PIPER_PLUS_DISABLE_MODEL_NOTICE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: format!("piper-plus-cli 起動失敗: {e}"),
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(line.as_bytes());
        }

        let output = child
            .wait_with_output()
            .map_err(|e| TtsError::SynthesisFailed {
                engine: self.name().to_string(),
                detail: format!("piper-plus-cli 実行待機失敗: {e}"),
            })?;
        if !output.status.success() {
            let _ = fs::remove_file(&temp_wav);
            return Err(TtsError::SynthesisFailed {
                engine: self.name().to_string(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }

        let wav_bytes = fs::read(&temp_wav).map_err(|e| TtsError::SynthesisFailed {
            engine: self.name().to_string(),
            detail: format!("生成WAV読み込み失敗: {e}"),
        })?;
        let _ = fs::remove_file(&temp_wav);
        let (sample_rate_hz, channels) = parse_wav_header(&wav_bytes).unwrap_or((22_050, 1));

        Ok(SynthAudio {
            wav_bytes,
            sample_rate_hz,
            channels,
            engine_name: self.name().to_string(),
            accent_nucleus_applied: true,
        })
    }

    // 未配置時の共通エラーを生成する補助メソッド。
    // 引数: なし（&self） → 戻り値: TtsError::EngineUnavailable
    fn unavailable_error(&self) -> TtsError {
        TtsError::EngineUnavailable {
            engine: self.name().to_string(),
            detail: format!(
                "piper-plus-cli または ONNX モデルが未配置です（オプトイン配置: cli={}, model={}）",
                self.config.cli_path.display(),
                self.config.model_path.display()
            ),
        }
    }
}

// piper-plus へ渡す実効 length_scale を計算する（二重スロー防止ガード付き）。
// 精査モード（accent_audit_mode == true）では既定 1.55 を speed_scale=0.65 基準として扱うため、
// speed_scale=0.65 のまま渡しても 1.55 / 0.65 = 2.38 へ二重に遅くならず 1.55 ちょうどを保つ。
// 引数: base_length_scale（基準倍率）, speed_scale（要求話速）, accent_audit_mode（精査モードか） → 戻り値: クランプ済み実効倍率
pub fn compute_effective_length_scale(
    base_length_scale: f32,
    speed_scale: f32,
    accent_audit_mode: bool,
) -> f32 {
    if !speed_scale.is_finite() || speed_scale <= 0.0 {
        return base_length_scale.clamp(MIN_PIPER_LENGTH_SCALE, MAX_PIPER_LENGTH_SCALE);
    }
    let raw = if accent_audit_mode {
        base_length_scale * (DEFAULT_AUDIT_SPEED_SCALE / speed_scale)
    } else if (speed_scale - 1.0).abs() > 1e-4 {
        base_length_scale / speed_scale
    } else {
        base_length_scale
    };
    raw.clamp(MIN_PIPER_LENGTH_SCALE, MAX_PIPER_LENGTH_SCALE)
}

impl TtsEngine for PiperPlusCliEngine {
    // テキストを `piper-plus-cli`（既定 `--length-scale 1.55`、二重スロー防止＋精査モード句間読点挿入＋2回読み対応）で合成する。
    // 引数: req（合成リクエスト） → 戻り値: SynthAudio または TtsError
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError> {
        if req.text.trim().is_empty() {
            return Err(TtsError::InvalidRequest {
                reason: "読み上げテキストが空です".to_string(),
            });
        }
        if !self.config.is_available() {
            return Err(self.unavailable_error());
        }

        if req.two_pass_mode {
            let pass1_req = req.clone().with_two_pass_mode(false);
            let pass2_req = req
                .clone()
                .with_speed_scale(DEFAULT_CONNECTED_SPEED_SCALE)
                .with_accent_audit_mode(false)
                .with_two_pass_mode(false);
            let a1 = self.synthesize(&pass1_req)?;
            let a2 = self.synthesize(&pass2_req)?;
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
                accent_nucleus_applied: a1.accent_nucleus_applied || a2.accent_nucleus_applied,
            });
        }

        // 二重スローを防ぎつつ、精査モード時は半角空白区切りを「、」へ置換して句間の短い間を作る。
        let effective_scale = compute_effective_length_scale(
            self.config.length_scale,
            req.speed_scale,
            req.accent_audit_mode,
        );
        let prepared_text = if req.accent_audit_mode && req.text.contains(' ') {
            req.text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("、")
        } else {
            req.text.clone()
        };

        let temp_wav = unique_piper_temp_wav();
        let output = Command::new(&self.config.cli_path)
            .args([
                "-m",
                &self.config.model_path.to_string_lossy(),
                "-l",
                &self.config.language,
                "-t",
                &prepared_text,
                "-f",
                &temp_wav.to_string_lossy(),
                "--length-scale",
                &format!("{effective_scale:.2}"),
                "--no-warmup",
            ])
            .env("PIPER_PLUS_DISABLE_MODEL_NOTICE", "1")
            .output()
            .map_err(|e| TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: format!("piper-plus-cli 起動失敗: {e}"),
            })?;

        if !output.status.success() {
            let _ = fs::remove_file(&temp_wav);
            return Err(TtsError::SynthesisFailed {
                engine: self.name().to_string(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }

        let wav_bytes = fs::read(&temp_wav).map_err(|e| TtsError::SynthesisFailed {
            engine: self.name().to_string(),
            detail: format!("生成WAV読み込み失敗: {e}"),
        })?;
        let _ = fs::remove_file(&temp_wav);
        let (sample_rate_hz, channels) = parse_wav_header(&wav_bytes).unwrap_or((22_050, 1));

        Ok(SynthAudio {
            wav_bytes,
            sample_rate_hz,
            channels,
            engine_name: self.name().to_string(),
            accent_nucleus_applied: false,
        })
    }

    // JSONL 経路（prosody_features A1/A2/A3）でアクセント核制御が可能なため true を返す。
    // 引数: なし（&self） → 戻り値: true
    fn supports_accent_nucleus(&self) -> bool {
        true
    }

    // エンジン識別名を返す。
    // 引数: なし（&self） → 戻り値: "piper-plus-cli"
    fn name(&self) -> &str {
        "piper-plus-cli"
    }
}

// 衝突しない一時 WAV パスを OS の一時ディレクトリ内に生成する。
// 引数: なし → 戻り値: 一時 WAV パス
fn unique_piper_temp_wav() -> PathBuf {
    let seq = PIPER_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!(
        "taibon-piper-{}-{nanos}-{seq}.wav",
        std::process::id()
    ))
}

// WAV 先頭ヘッダからサンプルレートとチャンネル数を読み取る。
// 引数: wav（WAVバイト列） → 戻り値: 解析できたら Some((sample_rate_hz, channels))
fn parse_wav_header(wav: &[u8]) -> Option<(u32, u16)> {
    if wav.len() < 28 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let channels = u16::from_le_bytes([wav[22], wav[23]]);
    let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
    Some((sample_rate, channels))
}
