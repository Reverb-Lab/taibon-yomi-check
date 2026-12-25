// crates/taibon-tts/src/irodori_cli.rs — ローカル導入済み Irodori-TTS v5 Core ML を serve (JSONL) モードで呼び出すモジュール
// 実在人物の声クローン（ref_audio）は一切使わず、自然なナレーションスタイル指定のみで完全ローカル合成する

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::engine::TtsEngine;
use crate::error::TtsError;
use crate::types::{
    DEFAULT_CONNECTED_SPEED_SCALE, DEFAULT_TWO_PASS_GAP_MS, SynthAudio, SynthRequest,
};
use crate::wav_util::concat_pcm16_mono_wavs_with_silence;

/// 既定の自然なナレーションスタイル文（クローン音声ではなくテキスト指示のみで声質を制御する）。
pub const DEFAULT_IRODORI_STYLE: &str = "落ち着いた聞き取りやすい自然な声。";

/// 既定の固定シード値（毎回安定した声色を再現するための番号）。
pub const DEFAULT_IRODORI_SEED: u64 = 11;

/// 一時WAVファイル名の衝突を防ぐための連番カウンタ。
static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Irodori-TTS v5 Core ML 実行ファイルとモデルの配置設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrodoriConfig {
    /// `irodori-v5-cli` バイナリの絶対パス（既定: `~/.local/bin/irodori-v5-cli`）。
    pub cli_path: PathBuf,
    /// Core ML モデル群を格納したルートディレクトリ（既定: `~/.cache/irodori-v5-coreml`）。
    pub model_dir: PathBuf,
    /// 使用するモデル種別（`"pdd2"` または `"int8"`）。
    pub model_kind: String,
    /// 既定のスタイル記述文。
    pub default_style: String,
    /// 既定の乱数シード値。
    pub default_seed: u64,
    /// 起動時ウォームアップ（初回推論の事前準備）に使う短い文。
    pub warmup_text: String,
}

impl IrodoriConfig {
    // 現在のホームディレクトリから Irodori-TTS v5 CLI と Core ML モデル（PDD2 優先・無ければ INT8）を自動検出する。
    // 引数: なし → 戻り値: 実行ファイルとモデルの双方が揃っていれば Some(IrodoriConfig)、未導入なら None
    pub fn discover_default() -> Option<Self> {
        let home = env::var_os("HOME").map(PathBuf::from)?;
        let cli_candidates = [
            home.join(".local/bin/irodori-v5-cli"),
            PathBuf::from("/opt/homebrew/bin/irodori-v5-cli"),
            PathBuf::from("/usr/local/bin/irodori-v5-cli"),
        ];
        let cli_path = cli_candidates.into_iter().find(|p| p.is_file())?;
        let model_dir = home.join(".cache/irodori-v5-coreml");

        // 高速な Models-PDD2 があれば優先し、無ければ Models-INT8 を選ぶ。
        let model_kind = if model_dir.join("Models-PDD2").is_dir() {
            "pdd2".to_string()
        } else if model_dir.join("Models-INT8").is_dir() {
            "int8".to_string()
        } else {
            return None;
        };

        Some(Self {
            cli_path,
            model_dir,
            model_kind,
            default_style: DEFAULT_IRODORI_STYLE.to_string(),
            default_seed: DEFAULT_IRODORI_SEED,
            warmup_text: "はい、わかりました。".to_string(),
        })
    }

    // 任意のパスでテスト用・カスタム用の設定を組み立てる。
    // 引数: cli_path（実行ファイル）, model_dir（モデル格納先）, model_kind（"pdd2" 等） → 戻り値: IrodoriConfig
    pub fn new(cli_path: PathBuf, model_dir: PathBuf, model_kind: impl Into<String>) -> Self {
        Self {
            cli_path,
            model_dir,
            model_kind: model_kind.into(),
            default_style: DEFAULT_IRODORI_STYLE.to_string(),
            default_seed: DEFAULT_IRODORI_SEED,
            warmup_text: "はい、わかりました。".to_string(),
        }
    }

    // CLI とモデルディレクトリが実際に存在するか確認する。
    // 引数: なし（&self） → 戻り値: 起動可能な状態なら true
    pub fn is_available(&self) -> bool {
        if !self.cli_path.is_file() {
            return false;
        }
        let sub = if self.model_kind.eq_ignore_ascii_case("int8") {
            "Models-INT8"
        } else {
            "Models-PDD2"
        };
        self.model_dir.join(sub).is_dir() || self.model_dir.is_dir()
    }
}

/// 常駐させている `irodori-v5-cli serve` 子プロセスの通信ハンドル。
/// レストランの「厨房と繋がった専用インターホン」のように、起動後は1行ずつ JSONL（1行1JSON形式）で注文を送る。
struct ServeSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl ServeSession {
    // `irodori-v5-cli serve` を子プロセス起動し、最初の `{"ready": true}` 合図を受信するまで待つ。
    // 引数: cfg（CLIとモデルの設定） → 戻り値: 準備完了した ServeSession または TtsError
    fn spawn(cfg: &IrodoriConfig) -> Result<Self, TtsError> {
        // 実行ファイルやモデルディレクトリが無ければ即座に EngineUnavailable を返し、フォールバックを促す。
        if !cfg.cli_path.is_file() {
            return Err(TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("CLI バイナリが見つかりません: {}", cfg.cli_path.display()),
            });
        }
        if !cfg.model_dir.is_dir() {
            return Err(TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("モデルディレクトリが見つかりません: {}", cfg.model_dir.display()),
            });
        }

        // ref_audio（声クローン引数）は一切渡さず、スタイル文とシードだけでローカル常駐プロセスを起動する。
        let mut child = Command::new(&cfg.cli_path)
            .args([
                "serve",
                "--model",
                &cfg.model_kind,
                "--model-dir",
                &cfg.model_dir.to_string_lossy(),
                "--style",
                &cfg.default_style,
                "--seed",
                &cfg.default_seed.to_string(),
                "--warmup-text",
                &cfg.warmup_text,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("irodori-v5-cli の起動に失敗: {e}"),
            })?;

        let stdin = child.stdin.take().ok_or_else(|| TtsError::EngineUnavailable {
            engine: "irodori-v5-cli".to_string(),
            detail: "子プロセスの標準入力を開けませんでした".to_string(),
        })?;
        let stdout_pipe = child.stdout.take().ok_or_else(|| TtsError::EngineUnavailable {
            engine: "irodori-v5-cli".to_string(),
            detail: "子プロセスの標準出力を開けませんでした".to_string(),
        })?;
        let mut stdout = BufReader::new(stdout_pipe);

        // 起動完了の合図（JSON 1行: {"ready": true, ...}）を読み取って確認する。
        let mut ready_line = String::new();
        let read_bytes = stdout
            .read_line(&mut ready_line)
            .map_err(|e| TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("起動応答の読み込みに失敗: {e}"),
            })?;
        if read_bytes == 0 {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: "起動直後にプロセスが終了しました".to_string(),
            });
        }

        let ready_msg: ReadyReply =
            serde_json::from_str(ready_line.trim()).map_err(|e| TtsError::ProtocolError {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("起動応答 JSON の解析に失敗: {e}"),
            })?;
        if !ready_msg.ready {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: "irodori-v5-cli が ready:false を返しました".to_string(),
            });
        }

        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    // 1文分の合成注文（JSON 1行）を送り、生成完了の応答（{"ok": true}）を受け取る。
    // 引数: text（読み上げ文）, out_path（一時WAV出力先）, style（スタイル）, seed（シード） → 戻り値: Ok(()) または TtsError
    fn request_wav(
        &mut self,
        text: &str,
        out_path: &Path,
        style: &str,
        seed: u64,
    ) -> Result<(), TtsError> {
        let payload = ServeRequest {
            text,
            out: &out_path.to_string_lossy(),
            style,
            seed,
        };
        let mut line = serde_json::to_string(&payload).map_err(|e| TtsError::ProtocolError {
            engine: "irodori-v5-cli".to_string(),
            detail: format!("リクエスト JSON の作成に失敗: {e}"),
        })?;
        line.push('\n');

        // 注文を標準入力へ流し込み、即座にフラッシュして厨房へ届ける。
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("serve プロセスへの送信に失敗: {e}"),
            })?;

        // 完了通知 JSON を 1 行読み取り、ok == true かどうかを検査する。
        let mut reply_line = String::new();
        let n = self
            .stdout
            .read_line(&mut reply_line)
            .map_err(|e| TtsError::ProtocolError {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("応答行の読み込みに失敗: {e}"),
            })?;
        if n == 0 {
            return Err(TtsError::EngineUnavailable {
                engine: "irodori-v5-cli".to_string(),
                detail: "合成応答を待っている間にプロセスが終了しました".to_string(),
            });
        }

        let reply: ServeReply =
            serde_json::from_str(reply_line.trim()).map_err(|e| TtsError::ProtocolError {
                engine: "irodori-v5-cli".to_string(),
                detail: format!("応答 JSON の解析に失敗: {e}"),
            })?;
        if !reply.ok {
            return Err(TtsError::SynthesisFailed {
                engine: "irodori-v5-cli".to_string(),
                detail: reply
                    .error
                    .unwrap_or_else(|| "Irodori-TTS が合成失敗を返しました".to_string()),
            });
        }
        Ok(())
    }

    // 終了合図 {"cmd":"quit"} を送って子プロセスをきれいに片付ける。
    // 引数: なし（&mut self） → 戻り値: なし
    fn shutdown(&mut self) {
        let _ = self.stdin.write_all(b"{\"cmd\":\"quit\"}\n");
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ServeSession {
    // エンジンが破棄されるときに常駐プロセスが残らないよう自動で終了させる。
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Serialize)]
struct ServeRequest<'a> {
    text: &'a str,
    out: &'a str,
    style: &'a str,
    seed: u64,
}

#[derive(Deserialize)]
struct ReadyReply {
    #[serde(default)]
    ready: bool,
}

#[derive(Deserialize)]
struct ServeReply {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    error: Option<String>,
}

/// Apple Silicon ローカルで動作する `Irodori-TTS v5 Core ML` 連携エンジン（MIT / Apache-2.0・完全ローカル）。
/// 未導入環境では自動で `TtsError::EngineUnavailable` を返し、`FallbackTtsEngine` へ安全に引き継ぐ。
pub struct IrodoriCliEngine {
    /// 実行ファイルとモデルの設定。
    config: IrodoriConfig,
    /// 常駐子プロセスをスレッド安全に共有するためのロック付きスロット。
    session: Mutex<Option<ServeSession>>,
}

impl IrodoriCliEngine {
    // 設定を指定して IrodoriCliEngine を作成する（子プロセスは初回合成時まで遅延起動する）。
    // 引数: config（実行パスとモデル設定） → 戻り値: IrodoriCliEngine
    pub fn new(config: IrodoriConfig) -> Self {
        // 起動コストを節約するため、実際に読み上げが呼ばれるまでプロセスは立ち上げない。
        Self {
            config,
            session: Mutex::new(None),
        }
    }

    // 既定のホームディレクトリ配置から自動検出して作成する。
    // 引数: なし → 戻り値: 導入済みなら Some(IrodoriCliEngine)、未導入なら None
    pub fn discover_default() -> Option<Self> {
        IrodoriConfig::discover_default().map(Self::new)
    }

    // 現在の設定を参照する。
    // 引数: なし（&self） → 戻り値: &IrodoriConfig
    pub fn config(&self) -> &IrodoriConfig {
        &self.config
    }
}

impl TtsEngine for IrodoriCliEngine {
    // 確定かな／テキストをローカル `irodori-v5-cli serve` へ送り、生成 WAV をメモリへ読み込んで即一時ファイルを消す。
    // 引数: req（合成リクエスト） → 戻り値: WAV 入り SynthAudio または TtsError
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError> {
        if req.text.trim().is_empty() {
            return Err(TtsError::InvalidRequest {
                reason: "読み上げテキストが空です".to_string(),
            });
        }

        // 未導入環境ではプロセス起動を試みる前に即座に EngineUnavailable を返す。
        if !self.config.cli_path.is_file() || !self.config.model_dir.is_dir() {
            return Err(TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: format!(
                    "Irodori-TTS v5 が未導入です (cli={}, model_dir={})",
                    self.config.cli_path.display(),
                    self.config.model_dir.display()
                ),
            });
        }

        // 2回読みモード時は Pass 1 と Pass 2 を合成し、550ms の無音を挟んで 1 本 WAV へ結合する。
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
                accent_nucleus_applied: false,
            });
        }

        // OS の一時フォルダに衝突しない出力パスを作り、読み込み後に必ず削除する。
        let temp_wav = build_unique_temp_wav_path();
        let style = req
            .style
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.config.default_style);
        let seed = req.seed.unwrap_or(self.config.default_seed);

        let mut guard = self
            .session
            .lock()
            .map_err(|_| TtsError::SynthesisFailed {
                engine: self.name().to_string(),
                detail: "セッションロックの取得に失敗しました".to_string(),
            })?;

        // 常駐プロセスがまだ無ければここで起動する。
        if guard.is_none() {
            *guard = Some(ServeSession::spawn(&self.config)?);
        }

        // 合成を実行。もし通信切れが起きたら次回のために壊れたセッションを破棄する。
        let synth_res = guard
            .as_mut()
            .expect("直前で Some を格納済")
            .request_wav(&req.text, &temp_wav, style, seed);
        if let Err(err) = synth_res {
            if err.is_fallback_trigger() {
                *guard = None;
            }
            let _ = fs::remove_file(&temp_wav);
            return Err(err);
        }
        drop(guard);

        // 生成された一時 WAV をメモリへ読み込み、ディスク上の一時ファイルは直ちに削除する。
        let wav_bytes = fs::read(&temp_wav).map_err(|e| TtsError::SynthesisFailed {
            engine: self.name().to_string(),
            detail: format!("生成WAVの読み込みに失敗: {e}"),
        })?;
        let _ = fs::remove_file(&temp_wav);

        let (sample_rate_hz, channels) = parse_wav_meta(&wav_bytes).unwrap_or((48_000, 1));

        Ok(SynthAudio {
            wav_bytes,
            sample_rate_hz,
            channels,
            engine_name: self.name().to_string(),
            accent_nucleus_applied: false,
        })
    }

    // Irodori-TTS v5 は自然な発声と確定かな読み再現に強いが、モーラ単位の核番号直接指定は非対応のため false。
    // 引数: なし（&self） → 戻り値: false
    fn supports_accent_nucleus(&self) -> bool {
        false
    }

    // エンジン識別名を返す。
    // 引数: なし（&self） → 戻り値: "irodori-v5-cli"
    fn name(&self) -> &str {
        "irodori-v5-cli"
    }
}

// 一時 WAV ファイルの重複しないパスを生成する。
// 引数: なし → 戻り値: OS 一時フォルダ内のユニークな .wav パス
fn build_unique_temp_wav_path() -> PathBuf {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!(
        "taibon-irodori-{}-{nanos}-{seq}.wav",
        std::process::id()
    ))
}

// WAV ヘッダ（RIFF/WAVE）からサンプリング周波数とチャンネル数を抽出する。
// 引数: wav（WAVバイト列） → 戻り値: 解析できたら Some((sample_rate_hz, channels))
fn parse_wav_meta(wav: &[u8]) -> Option<(u32, u16)> {
    if wav.len() < 28 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let channels = u16::from_le_bytes([wav[22], wav[23]]);
    let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
    Some((sample_rate, channels))
}
