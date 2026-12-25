// crates/taibon-tts/src/voicevox_core.rs — Phase 2 内蔵標準TTS本命（VOICEVOX Core 0.17.1 単一話者 .vvm）連携モジュール
// 音声モデル（.vvm 等）はキャラクター利用規約のため Git 非同梱とし、未配置時は自動ダウンロードせず案内付きでフォールバックする

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::engine::TtsEngine;
use crate::error::TtsError;
use crate::types::{
    AccentPhraseOverride, DEFAULT_TWO_PASS_GAP_MS, SynthAudio, SynthRequest,
};

/// 既定の話者ID（0.vvm 四国めたん ノーマル = 2、クレジット「VOICEVOX:四国めたん」必須）。
pub const DEFAULT_VOICEVOX_CORE_STYLE_ID: u32 = 2;

/// 一時 WAV 出力ファイル名の衝突を防ぐ連番カウンタ。
static VV_CORE_SEQ: AtomicU64 = AtomicU64::new(1);

/// VOICEVOX Core 単一話者エンジンをローカル実行するための配置設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoicevoxCoreConfig {
    /// 実行ランナー（既定は `python3.12` / `python3`、またはテスト用の疑似実行スクリプト）。
    pub runner_path: PathBuf,
    /// `voicevox_core` Python wheel 展開先ディレクトリ（`PYTHONPATH` に渡す）。
    pub pylib_dir: Option<PathBuf>,
    /// `libvoicevox_onnxruntime` 共有ライブラリのパス。
    pub onnxruntime_lib: PathBuf,
    /// Open JTalk 辞書ディレクトリ（`open_jtalk_dic_utf_8-1.11`）。
    pub open_jtalk_dict_dir: PathBuf,
    /// 単一話者音声モデル `.vvm` のパス（例: `0.vvm`）。
    pub vvm_path: PathBuf,
    /// 既定スタイル ID（`0.vvm` 四国めたん ノーマル = `2`）。
    pub default_style_id: u32,
    /// ランナーが Python ではなく単体 CLI/テストスクリプトの場合 true（直接引数渡しで起動する）。
    pub is_custom_script: bool,
}

impl VoicevoxCoreConfig {
    // 既定のローカル配置ディレクトリ（`~/.cache/taibon-yomi-check/voicevox_core` 等）から設定を組み立てる。
    // 引数: なし → 戻り値: 既定パス入りの VoicevoxCoreConfig（実在確認は is_available で行う）
    pub fn default_local() -> Self {
        let base = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".cache/taibon-yomi-check/voicevox_core");
        let python = [
            PathBuf::from("/opt/homebrew/bin/python3.12"),
            PathBuf::from("/usr/bin/python3"),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("python3"));

        Self {
            runner_path: python,
            pylib_dir: Some(base.join("pylib")),
            onnxruntime_lib: base.join("onnxruntime/lib/libvoicevox_onnxruntime.1.17.3.dylib"),
            open_jtalk_dict_dir: base.join("dict/open_jtalk_dic_utf_8-1.11"),
            vvm_path: base.join("models/vvms/0.vvm"),
            default_style_id: DEFAULT_VOICEVOX_CORE_STYLE_ID,
            is_custom_script: false,
        }
    }

    // テストや外部ブリッジスクリプト向けにカスタム実行スクリプト構成を作る。
    // 引数: script_path（実行スクリプト）, vvm_path（.vvm パス）, ort_lib（ORTパス）, dict_dir（辞書パス） → 戻り値: VoicevoxCoreConfig
    pub fn with_custom_script(
        script_path: PathBuf,
        vvm_path: PathBuf,
        onnxruntime_lib: PathBuf,
        open_jtalk_dict_dir: PathBuf,
    ) -> Self {
        Self {
            runner_path: script_path,
            pylib_dir: None,
            onnxruntime_lib,
            open_jtalk_dict_dir,
            vvm_path,
            default_style_id: DEFAULT_VOICEVOX_CORE_STYLE_ID,
            is_custom_script: true,
        }
    }

    // 必須アセット（ランナー・.vvm・ONNX Runtime・Open JTalk 辞書）がすべてローカルに揃っているか判定する。
    // 引数: なし（&self） → 戻り値: 揃っていれば true、1つでも欠けていれば false
    pub fn is_available(&self) -> bool {
        self.runner_path.is_file()
            && self.vvm_path.is_file()
            && self.onnxruntime_lib.is_file()
            && self.open_jtalk_dict_dir.is_dir()
    }
}

/// ランナーへ渡す JSON 注文ペイロード（アクセント核指定・精査スロー韻律・2回読みフラグを含む）。
#[derive(Debug, Serialize)]
struct CoreSynthCommand<'a> {
    text: &'a str,
    style_id: u32,
    speed_scale: f32,
    accent_audit_mode: bool,
    two_pass_mode: bool,
    two_pass_gap_ms: u32,
    accent_overrides: &'a [AccentPhraseOverride],
    onnxruntime_lib: String,
    open_jtalk_dict_dir: String,
    vvm_path: String,
    out_wav: String,
}

/// Phase 2 内蔵標準 TTS 本命：`VOICEVOX Core 0.17.1` 単一話者エンジン。
/// サーバー常駐なしで直接ローカル合成し、`AudioQuery.accent` 書き換え（平板 `0` → `moras.len()` 自動変換）＋ `replace_mora_data` に対応する。
#[derive(Debug, Clone)]
pub struct VoicevoxCoreEngine {
    /// ローカル配置設定。
    config: VoicevoxCoreConfig,
}

impl VoicevoxCoreEngine {
    // 設定を指定して VoicevoxCoreEngine を構築する。
    // 引数: config（ローカル資産パス群） → 戻り値: VoicevoxCoreEngine
    pub fn new(config: VoicevoxCoreConfig) -> Self {
        Self { config }
    }

    // 既定のローカル配置パスで構築する（未配置でも生成自体は成功し、合成時に安全な EngineUnavailable を返す）。
    // 引数: なし → 戻り値: VoicevoxCoreEngine
    pub fn new_default() -> Self {
        Self::new(VoicevoxCoreConfig::default_local())
    }

    // 現在の設定を参照する。
    // 引数: なし（&self） → 戻り値: &VoicevoxCoreConfig
    pub fn config(&self) -> &VoicevoxCoreConfig {
        &self.config
    }
}

/// Python 版 `voicevox_core` ブリッジのインライン実行コード。
/// 1 プロセス内で 0.vvm を 1 回だけロードし、Pass 1（精査スロー韻律・句間 0.28s）および
/// `two_pass_mode` 時の Pass 2（一文つなぎ 1.00x・同じ核上書き）を合成し、無音を挟んで 1 本 WAV へ結合出力する。
const PYTHON_VOICEVOX_CORE_SCRIPT: &str = r#"
import io, json, sys, wave
from voicevox_core import Mora
from voicevox_core.blocking import Onnxruntime, OpenJtalk, Synthesizer, VoiceModelFile

req = json.loads(sys.stdin.read())
ort = Onnxruntime.load_once(filename=req["onnxruntime_lib"])
ojt = OpenJtalk(req["open_jtalk_dict_dir"])
synth = Synthesizer(ort, ojt)
with VoiceModelFile.open(req["vvm_path"]) as model:
    synth.load_voice_model(model)

style_id = int(req["style_id"])
overrides = req.get("accent_overrides") or []

def apply_overrides(q):
    if overrides:
        for ov in overrides:
            idx = int(ov["phrase_index"])
            nuc = int(ov["accent_nucleus"])
            if idx < 0 or idx >= len(q.accent_phrases):
                raise ValueError(f"phrase_index out of range: {idx}")
            phrase = q.accent_phrases[idx]
            phrase.accent = max(1, len(phrase.moras)) if nuc == 0 else nuc
        q.accent_phrases = synth.replace_mora_data(q.accent_phrases, style_id)

q1 = synth.create_audio_query(req["text"], style_id)
q1.speed_scale = float(req["speed_scale"])
apply_overrides(q1)

if req.get("accent_audit_mode"):
    q1.intonation_scale = 1.20
    q1.pre_phoneme_length = 0.15
    q1.post_phoneme_length = 0.15
    n_ph = len(q1.accent_phrases)
    for i, ph in enumerate(q1.accent_phrases):
        if i < n_ph - 1:
            if ph.pause_mora is None:
                ph.pause_mora = Mora(text="、", vowel="pau", vowel_length=0.28, pitch=0.0, consonant=None, consonant_length=None)
            elif isinstance(ph.pause_mora, dict):
                ph.pause_mora["vowel_length"] = max(0.28, float(ph.pause_mora.get("vowel_length", 0.0)))
            else:
                ph.pause_mora.vowel_length = max(0.28, float(ph.pause_mora.vowel_length))

wav1 = synth.synthesis(q1, style_id)

if req.get("two_pass_mode"):
    q2 = synth.create_audio_query(req["text"], style_id)
    q2.speed_scale = 1.00
    q2.intonation_scale = 1.00
    apply_overrides(q2)
    wav2 = synth.synthesis(q2, style_id)
    gap_ms = int(req.get("two_pass_gap_ms", 550))
    with wave.open(io.BytesIO(wav1), "rb") as w1, wave.open(io.BytesIO(wav2), "rb") as w2:
        sr, ch, sw = w1.getframerate(), w1.getnchannels(), w1.getsampwidth()
        pcm1 = w1.readframes(w1.getnframes())
        pcm2 = w2.readframes(w2.getnframes())
    silence = b"\x00" * (int(sr * gap_ms / 1000) * ch * sw)
    with wave.open(req["out_wav"], "wb") as wo:
        wo.setnchannels(ch); wo.setsampwidth(sw); wo.setframerate(sr)
        wo.writeframes(pcm1 + silence + pcm2)
else:
    with open(req["out_wav"], "wb") as f:
        f.write(wav1)
"#;

impl TtsEngine for VoicevoxCoreEngine {
    // 単一話者 `.vvm` を用いてローカル合成を実行する。未配置時は自動ダウンロードせずセットアップ案内付きエラーを返す。
    // 引数: req（音声合成リクエスト） → 戻り値: 生成 WAV 入り SynthAudio、未配置時は EngineUnavailable
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError> {
        if req.text.trim().is_empty() {
            return Err(TtsError::InvalidRequest {
                reason: "読み上げテキストが空です".to_string(),
            });
        }

        // アセット未配置時は絶対にネットワーク取得せず、利用規約同意・手動配置の案内を添えてフォールバックへ委ねる。
        if !self.config.is_available() {
            return Err(TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: format!(
                    "VOICEVOX Core のローカル資産（.vvm / ONNX Runtime / Open JTalk 辞書）が未配置です。\
利用規約に同意のうえ手動配置してください (vvm={}, ort={}, dict={})",
                    self.config.vvm_path.display(),
                    self.config.onnxruntime_lib.display(),
                    self.config.open_jtalk_dict_dir.display(),
                ),
            });
        }

        // 衝突しない一時 WAV パスを用意し、読み込み後は必ず削除する。
        let temp_wav = unique_temp_wav_path();
        let style_id = if req.speaker_id == 0 {
            self.config.default_style_id
        } else {
            req.speaker_id
        };
        let cmd_payload = CoreSynthCommand {
            text: &req.text,
            style_id,
            speed_scale: req.speed_scale,
            accent_audit_mode: req.accent_audit_mode,
            two_pass_mode: req.two_pass_mode,
            two_pass_gap_ms: DEFAULT_TWO_PASS_GAP_MS,
            accent_overrides: &req.accent_overrides,
            onnxruntime_lib: self.config.onnxruntime_lib.to_string_lossy().into_owned(),
            open_jtalk_dict_dir: self
                .config
                .open_jtalk_dict_dir
                .to_string_lossy()
                .into_owned(),
            vvm_path: self.config.vvm_path.to_string_lossy().into_owned(),
            out_wav: temp_wav.to_string_lossy().into_owned(),
        };
        let payload_json =
            serde_json::to_vec(&cmd_payload).map_err(|e| TtsError::ProtocolError {
                engine: self.name().to_string(),
                detail: format!("注文 JSON の作成に失敗: {e}"),
            })?;

        // ランナープロセスを起動し、標準入力から JSON を 1 回だけ渡して完了を待つ。
        let mut command = Command::new(&self.config.runner_path);
        if !self.config.is_custom_script {
            command.args(["-c", PYTHON_VOICEVOX_CORE_SCRIPT]);
        }
        if let Some(pylib) = &self.config.pylib_dir {
            command.env("PYTHONPATH", pylib);
        }
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: format!("VOICEVOX Core ランナーの起動に失敗: {e}"),
            })?;

        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(&payload_json);
        }

        let output = child
            .wait_with_output()
            .map_err(|e| TtsError::SynthesisFailed {
                engine: self.name().to_string(),
                detail: format!("VOICEVOX Core 実行待機に失敗: {e}"),
            })?;

        if !output.status.success() {
            let _ = fs::remove_file(&temp_wav);
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(TtsError::SynthesisFailed {
                engine: self.name().to_string(),
                detail: format!("VOICEVOX Core 合成失敗: {}", stderr.trim()),
            });
        }

        // 生成 WAV を読み込み、一時ファイルはディスクへ残さず即時削除する。
        let wav_bytes = fs::read(&temp_wav).map_err(|e| TtsError::SynthesisFailed {
            engine: self.name().to_string(),
            detail: format!("生成WAVの読み込みに失敗: {e}"),
        })?;
        let _ = fs::remove_file(&temp_wav);

        let (sample_rate_hz, channels) = parse_wav_header(&wav_bytes).unwrap_or((24_000, 1));
        Ok(SynthAudio {
            wav_bytes,
            sample_rate_hz,
            channels,
            engine_name: self.name().to_string(),
            accent_nucleus_applied: req.has_accent_overrides(),
        })
    }

    // VOICEVOX Core は AudioQuery.accent 書き換え＋replace_mora_data に公式対応しているため true。
    // 引数: なし（&self） → 戻り値: true
    fn supports_accent_nucleus(&self) -> bool {
        true
    }

    // エンジン識別名を返す。
    // 引数: なし（&self） → 戻り値: "voicevox-core"
    fn name(&self) -> &str {
        "voicevox-core"
    }
}

// 衝突しない一時 WAV パスを OS の一時ディレクトリ内に生成する。
// 引数: なし → 戻り値: 一時 WAV ファイルパス
fn unique_temp_wav_path() -> PathBuf {
    let seq = VV_CORE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!(
        "taibon-vvcore-{}-{nanos}-{seq}.wav",
        std::process::id()
    ))
}

// WAV 先頭ヘッダからサンプルレートとチャンネル数を読み取る。
// 引数: wav（WAVバイト列） → 戻り値: 解析成功時は Some((sample_rate_hz, channels))
fn parse_wav_header(wav: &[u8]) -> Option<(u32, u16)> {
    if wav.len() < 28 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let channels = u16::from_le_bytes([wav[22], wav[23]]);
    let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
    Some((sample_rate, channels))
}
