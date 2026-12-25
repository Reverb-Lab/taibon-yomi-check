// crates/taibon-tts/src/voicevox_http.rs — ローカル起動中の VOICEVOX Engine と HTTP 通信して音声合成するモジュール
// セキュリティ保護のため localhost（自分のパソコン内部）以外の接続先は必ず拒否する

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::Value;

use crate::engine::TtsEngine;
use crate::error::TtsError;
use crate::types::{
    AccentPhraseOverride, DEFAULT_AUDIT_INTONATION_SCALE, DEFAULT_AUDIT_PHRASE_PAUSE_SEC,
    DEFAULT_CONNECTED_SPEED_SCALE, DEFAULT_TWO_PASS_GAP_MS, SynthAudio, SynthRequest,
};
use crate::wav_util::concat_pcm16_mono_wavs_with_silence;

/// VOICEVOX Engine の標準ローカルURL（ポート 50021）。
pub const DEFAULT_VOICEVOX_URL: &str = "http://127.0.0.1:50021";

/// ローカルホスト上で動作する VOICEVOX HTTP API（外部ソフトへ注文を出すためのローカル窓口）連携エンジン。
#[derive(Debug, Clone)]
pub struct VoicevoxHttpEngine {
    /// 検証済みのベースURL（例: "http://127.0.0.1:50021"）。
    base_url: String,
    /// 接続先ホスト名（"127.0.0.1", "localhost", "[::1]" のいずれかのみ許可）。
    host: String,
    /// 接続先ポート番号（通常は 50021）。
    port: u16,
    /// 接続・通信のタイムアウト（応答待ちの制限時間）。
    timeout: Duration,
}

impl VoicevoxHttpEngine {
    // 既定のローカルURL（http://127.0.0.1:50021）でエンジンを作成する。
    // 引数: なし → 戻り値: 構築済みの VoicevoxHttpEngine
    pub fn new_default() -> Self {
        // 既定URLは必ずローカルホストなので unwrap しても安全（設計上の不変条件）。
        Self::new(DEFAULT_VOICEVOX_URL).expect("既定の localhost URL は常に有効であるべきです")
    }

    // 指定したベースURLを厳格に検証し、localhost のみ許可してエンジンを構築する。
    // 引数: base_url（接続先URL文字列） → 戻り値: 成功なら VoicevoxHttpEngine、localhost 以外なら NonLocalhostRejected
    pub fn new(base_url: &str) -> Result<Self, TtsError> {
        // URLの形式チェックと「自分のパソコン内かどうか」の検問所を通す。
        let (host, port) = validate_localhost_url(base_url)?;
        let normalized = base_url.trim_end_matches('/').to_string();

        Ok(Self {
            base_url: normalized,
            host,
            port,
            timeout: Duration::from_secs(5),
        })
    }

    // 通信タイムアウト時間を変更した設定を返す（テストで素早くタイムアウト確認したいとき等に使う）。
    // 引数: timeout（制限時間） → 戻り値: タイムアウト更新後の VoicevoxHttpEngine
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        // 待ち時間の上限だけを差し替えて返す。
        self.timeout = timeout;
        self
    }

    // 検証済みのベースURL文字列を参照する。
    // 引数: なし（&self） → 戻り値: ベースURLの文字列スライス
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    // ローカルの VOICEVOX サーバーへ HTTP POST リクエストを送り、レスポンス本体（バイト列）を受け取る。
    // 引数: path_and_query（リクエスト経路）, content_type（送るデータの形式）, body（送信データ） → 戻り値: 応答バイト列または TtsError
    fn post_http(
        &self,
        path_and_query: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<u8>, TtsError> {
        // まず接続先（ホストとポート）を IP アドレスへ解決し、制限時間付きで TCP（通信回線）を開く。
        let addr_str = format!("{}:{}", self.host, self.port);
        let addrs: Vec<SocketAddr> = addr_str
            .to_socket_addrs()
            .map_err(|e| TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: format!("アドレス解決に失敗: {e}"),
            })?
            .collect();

        // 自分のパソコン内（loopback: ループバックアドレス）だけに接続する二重の安全ガード。
        let target_addr = addrs
            .into_iter()
            .find(|a| a.ip().is_loopback())
            .ok_or_else(|| TtsError::NonLocalhostRejected {
                url: self.base_url.clone(),
            })?;

        let mut stream =
            TcpStream::connect_timeout(&target_addr, self.timeout).map_err(|e| {
                TtsError::EngineUnavailable {
                    engine: self.name().to_string(),
                    detail: format!("ローカルサーバー未起動または接続拒否: {e}"),
                }
            })?;
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));

        // HTTP/1.1 の注文手紙（リクエストヘッダ＋本文）を組み立てて送信する。
        // Connection: close を付けることで、相手が応答を送り終えたら回線を閉じるよう依頼する。
        let mut req_buf = Vec::with_capacity(256 + body.len());
        let header_ctype = match content_type {
            Some(ct) => format!("Content-Type: {ct}\r\n"),
            None => String::new(),
        };
        let head = format!(
            "POST {path_and_query} HTTP/1.1\r\nHost: {}:{}\r\n{header_ctype}Content-Length: {}\r\nConnection: close\r\n\r\n",
            self.host,
            self.port,
            body.len()
        );
        req_buf.extend_from_slice(head.as_bytes());
        req_buf.extend_from_slice(body);

        stream
            .write_all(&req_buf)
            .map_err(|e| TtsError::EngineUnavailable {
                engine: self.name().to_string(),
                detail: format!("リクエスト送信に失敗: {e}"),
            })?;

        // サーバーからの返事（HTTPレスポンス全文）を最後まで読み切る。
        let mut raw_response = Vec::new();
        stream
            .read_to_end(&mut raw_response)
            .map_err(|e| TtsError::ProtocolError {
                engine: self.name().to_string(),
                detail: format!("レスポンス読み込みに失敗: {e}"),
            })?;

        // 受け取った手紙を「封筒（ヘッダ）」と「中身（ボディ）」に分割してステータスコードを確認する。
        parse_http_response(self.name(), &raw_response)
    }
}

impl TtsEngine for VoicevoxHttpEngine {
    // VOICEVOX の 2段階API（/audio_query → /synthesis）を実行する。
    // two_pass_mode == true のときは Pass 1（単語ごとスロー）と Pass 2（一文つなぎ 1.00x）を 550ms 無音付きで結合する。
    // 引数: req（合成リクエスト） → 戻り値: 生成された WAV 入り SynthAudio、失敗時は TtsError
    fn synthesize(&self, req: &SynthRequest) -> Result<SynthAudio, TtsError> {
        // 空の文章はサーバーへ投げる前に弾く（無駄な通信を防ぐ）。
        if req.text.trim().is_empty() {
            return Err(TtsError::InvalidRequest {
                reason: "読み上げテキストが空です".to_string(),
            });
        }

        // 2回読みモード時は、Pass 1（精査スロー）と Pass 2（一文つなぎ 1.00x）を個別に合成して 550ms 無音で繋ぐ。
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

        // 第1工程: テキストを URL エンコード（記号や日本語を通信用の %XX 表現に変換）して /audio_query を呼ぶ。
        let encoded_text = percent_encode_utf8(&req.text);
        let query_path = format!("/audio_query?text={encoded_text}&speaker={}", req.speaker_id);
        let query_bytes = self.post_http(&query_path, None, &[])?;

        // 返ってきた AudioQuery（発音と高低の設計図 JSON）を読み込み、話速・アクセント精査韻律・核上書きを反映する。
        let mut query_json: Value =
            serde_json::from_slice(&query_bytes).map_err(|e| TtsError::ProtocolError {
                engine: self.name().to_string(),
                detail: format!("AudioQuery JSON の解析に失敗: {e}"),
            })?;

        apply_accent_audit_prosody_to_query(&mut query_json, req.speed_scale, req.accent_audit_mode);
        let applied_count = apply_accent_overrides_to_query(&mut query_json, &req.accent_overrides)?;

        // 第2工程: 書き換え済みの設計図 JSON を /synthesis へ送り、実際の WAV 音声を受け取る。
        let synth_body = serde_json::to_vec(&query_json).map_err(|e| TtsError::ProtocolError {
            engine: self.name().to_string(),
            detail: format!("AudioQuery JSON の再シリアライズに失敗: {e}"),
        })?;
        let synth_path = format!("/synthesis?speaker={}", req.speaker_id);
        let wav_bytes = self.post_http(&synth_path, Some("application/json"), &synth_body)?;

        // 返却されたバイナリから WAV ヘッダのサンプルレート等を読み取る（読めなければ VOICEVOX 既定の 24000Hz/Mono）。
        let (sample_rate_hz, channels) = inspect_wav_header(&wav_bytes).unwrap_or((24_000, 1));

        Ok(SynthAudio {
            wav_bytes,
            sample_rate_hz,
            channels,
            engine_name: self.name().to_string(),
            accent_nucleus_applied: applied_count > 0,
        })
    }

    // VOICEVOX は AudioQuery の AccentPhrase.accent を書き換えられるため true を返す。
    // 引数: なし（&self） → 戻り値: true
    fn supports_accent_nucleus(&self) -> bool {
        true
    }

    // エンジン識別名を返す。
    // 引数: なし（&self） → 戻り値: "voicevox-http"
    fn name(&self) -> &str {
        "voicevox-http"
    }
}

// AudioQuery JSON へ話速とアクセント精査スロー韻律（抑揚強調・前後余白・句間ポーズ）を適用する。
// 引数: query_json（AudioQuery JSON）, speed_scale（話速倍率）, accent_audit_mode（精査モード有効化） → 戻り値: なし
pub fn apply_accent_audit_prosody_to_query(
    query_json: &mut Value,
    speed_scale: f32,
    accent_audit_mode: bool,
) {
    let Some(obj) = query_json.as_object_mut() else {
        return;
    };
    obj.insert("speedScale".to_string(), serde_json::json!(speed_scale));

    if !accent_audit_mode {
        return;
    }

    // 精査モードON時は、声の上下差を 1.20 倍へ強調し、発話の前後にも 0.15 秒の余白を置く。
    obj.insert(
        "intonationScale".to_string(),
        serde_json::json!(DEFAULT_AUDIT_INTONATION_SCALE),
    );
    obj.insert("prePhonemeLength".to_string(), serde_json::json!(0.15_f32));
    obj.insert("postPhonemeLength".to_string(), serde_json::json!(0.15_f32));

    // 末尾以外の各アクセント句に短い間（0.28秒、既存の読点ポーズも最低 0.28秒）を差し込み、単語同士の連結を防ぐ。
    if let Some(phrases) = obj.get_mut("accent_phrases").and_then(Value::as_array_mut) {
        let len = phrases.len();
        for (idx, phrase) in phrases.iter_mut().enumerate() {
            if idx + 1 >= len {
                continue;
            }
            let Some(p_obj) = phrase.as_object_mut() else {
                continue;
            };
            match p_obj.get_mut("pause_mora") {
                Some(Value::Object(pm)) => {
                    let cur = pm
                        .get("vowel_length")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let next_len = cur.max(0.28);
                    pm.insert("vowel_length".to_string(), serde_json::json!(next_len));
                }
                _ => {
                    p_obj.insert(
                        "pause_mora".to_string(),
                        serde_json::json!({
                            "text": "、",
                            "consonant": null,
                            "consonant_length": null,
                            "vowel": "pau",
                            "vowel_length": DEFAULT_AUDIT_PHRASE_PAUSE_SEC,
                            "pitch": 0.0
                        }),
                    );
                }
            }
        }
    }
}

// VOICEVOX の AudioQuery JSON の中にある accent_phrases[i].accent を指定されたアクセント核で上書きする。
// 引数: query_json（AudioQuery JSON本体）, overrides（上書き指示一覧） → 戻り値: 上書き適用件数または TtsError
pub fn apply_accent_overrides_to_query(
    query_json: &mut Value,
    overrides: &[AccentPhraseOverride],
) -> Result<usize, TtsError> {
    // 上書き指示がゼロ件なら、元の設計図をそのまま通す。
    if overrides.is_empty() {
        return Ok(0);
    }

    // AudioQuery 内の accent_phrases 配列を取り出す（楽譜の小節リストを取り出すイメージ）。
    let phrases = query_json
        .get_mut("accent_phrases")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| TtsError::ProtocolError {
            engine: "voicevox-http".to_string(),
            detail: "AudioQuery に accent_phrases 配列が含まれていません".to_string(),
        })?;

    // 各上書き指示について、範囲チェックした上で accent フィールドを書き換える。
    // VOICEVOX の仕様では accent は 1 始まり（1..=モーラ数）で、0 を送ると InvalidQueryError になる。
    // そのため日本語アクセント表記の「0（平板型）」が指定された場合は、その句のモーラ数（句末まで下がらない指定）へ自動変換する。
    let phrase_len = phrases.len();
    let mut applied = 0usize;
    for ov in overrides {
        let phrase = phrases
            .get_mut(ov.phrase_index)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| TtsError::InvalidRequest {
                reason: format!(
                    "アクセント句番号 {} は範囲外です（句数: {}）",
                    ov.phrase_index, phrase_len
                ),
            })?;
        let voicevox_accent = if ov.accent_nucleus == 0 {
            phrase
                .get("moras")
                .and_then(Value::as_array)
                .map(|m| m.len().max(1))
                .unwrap_or(1)
        } else {
            ov.accent_nucleus
        };
        phrase.insert("accent".to_string(), serde_json::json!(voicevox_accent));
        applied += 1;
    }

    Ok(applied)
}

// 指定された URL が「http://」かつ「localhost / 127.0.0.1 / [::1]」のみであることを厳格に検証する。
// 引数: raw_url（検証対象のURL文字列） → 戻り値: 成功なら (ホスト名, ポート番号)、NGなら TtsError
pub fn validate_localhost_url(raw_url: &str) -> Result<(String, u16), TtsError> {
    let trimmed = raw_url.trim();

    // まず通信方式（スキーム）を確認。外部向けの https:// や別プロトコルはここで止める。
    let rest = if let Some(after_http) = trimmed.strip_prefix("http://") {
        after_http
    } else if trimmed.starts_with("https://") {
        return Err(TtsError::NonLocalhostRejected {
            url: trimmed.to_string(),
        });
    } else {
        return Err(TtsError::InvalidEndpoint {
            url: trimmed.to_string(),
            reason: "http:// で始まるローカルURLを指定してください".to_string(),
        });
    };

    // パス部分を切り離し、認証情報（user@host のような偽装トリック）が入っていないか検査する。
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('?') {
        return Err(TtsError::InvalidEndpoint {
            url: trimmed.to_string(),
            reason: "ホスト指定が不正か、認証情報(@)が含まれています".to_string(),
        });
    }

    // IPv6（[::1]:50021）と IPv4/ホスト名（127.0.0.1:50021）をそれぞれホストとポートへ分解する。
    let (host, port_str) = if let Some(ipv6_rest) = authority.strip_prefix('[') {
        let (h, p_part) = ipv6_rest
            .split_once(']')
            .ok_or_else(|| TtsError::InvalidEndpoint {
                url: trimmed.to_string(),
                reason: "IPv6アドレスの閉じ括弧 ] がありません".to_string(),
            })?;
        let p = p_part.strip_prefix(':').unwrap_or("");
        (format!("[{h}]"), p)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h.to_string(), p)
    } else {
        (authority.to_string(), "")
    };

    // 厳格なローカルホスト判定。たとえば "127.0.0.1.evil.com" や "0.0.0.0" は完全に拒否する。
    let host_lower = host.to_ascii_lowercase();
    let is_allowed_host =
        host_lower == "127.0.0.1" || host_lower == "localhost" || host_lower == "[::1]";
    if !is_allowed_host {
        return Err(TtsError::NonLocalhostRejected {
            url: trimmed.to_string(),
        });
    }

    // ポート番号が省略された場合は HTTP 既定の 80、指定されていれば 1〜65535 の数値として検証する。
    let port = if port_str.is_empty() {
        80u16
    } else {
        port_str.parse::<u16>().map_err(|_| TtsError::InvalidEndpoint {
            url: trimmed.to_string(),
            reason: format!("ポート番号が不正です: {port_str}"),
        })?
    };

    if port == 0 {
        return Err(TtsError::InvalidEndpoint {
            url: trimmed.to_string(),
            reason: "ポート番号 0 は指定できません".to_string(),
        });
    }

    Ok((host_lower, port))
}

// 文字列を UTF-8 バイト単位で URL クエリ用のパーセントエンコード（%XX 形式）へ変換する。
// 引数: input（変換したい日本語などの文字列） → 戻り値: エンコード済みASCII文字列
fn percent_encode_utf8(input: &str) -> String {
    // 英数字とごく一部の安全な記号はそのまま通し、日本語などは %E6%A9%8B のような16進数コードに変える。
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// 生の HTTP レスポンスバイト列からヘッダとボディを分離し、200 OK の中身（チャンク形式にも対応）を取り出す。
// 引数: engine_name（エラー表示用エンジン名）, raw（受信バイト列） → 戻り値: ボディバイト列または TtsError
fn parse_http_response(engine_name: &str, raw: &[u8]) -> Result<Vec<u8>, TtsError> {
    // ヘッダと本文の区切り目（空行 \r\n\r\n）を探す。
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| TtsError::ProtocolError {
            engine: engine_name.to_string(),
            detail: "HTTPレスポンスのヘッダ終端が見つかりません".to_string(),
        })?;

    let header_text = String::from_utf8_lossy(&raw[..sep]);
    let body_raw = &raw[sep + 4..];

    // 1行目（例: "HTTP/1.1 200 OK"）からステータス番号を読み取り、200番台以外なら失敗にする。
    let status_code = header_text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| TtsError::ProtocolError {
            engine: engine_name.to_string(),
            detail: "HTTPステータス行を解釈できません".to_string(),
        })?;

    if !(200..300).contains(&status_code) {
        return Err(TtsError::SynthesisFailed {
            engine: engine_name.to_string(),
            detail: format!("HTTPステータス {status_code} が返却されました"),
        });
    }

    // Transfer-Encoding: chunked（小分け配送形式）が使われていればつなぎ合わせて元のデータに戻す。
    let is_chunked = header_text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });

    if is_chunked {
        decode_chunked_body(engine_name, body_raw)
    } else {
        Ok(body_raw.to_vec())
    }
}

// HTTP の chunked 転送形式（サイズ行 + データ本体 の繰り返し）を1つの連続バイト列へ復元する。
// 引数: engine_name（エラー表示用）, data（チャンク形式のバイト列） → 戻り値: 復元したバイト列または TtsError
fn decode_chunked_body(engine_name: &str, data: &[u8]) -> Result<Vec<u8>, TtsError> {
    // 小包ごとに貼られた「中身は何バイト」という荷札を読みながら箱を開けて中身を繋ぐ処理。
    let mut out = Vec::new();
    let mut pos = 0usize;

    while pos < data.len() {
        let line_end = data[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| TtsError::ProtocolError {
                engine: engine_name.to_string(),
                detail: "chunked レスポンスのサイズ行が壊れています".to_string(),
            })?;
        let size_str = std::str::from_utf8(&data[pos..pos + line_end])
            .map_err(|_| TtsError::ProtocolError {
                engine: engine_name.to_string(),
                detail: "chunked サイズ行がUTF-8ではありません".to_string(),
            })?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_size = usize::from_str_radix(size_str, 16).map_err(|_| TtsError::ProtocolError {
            engine: engine_name.to_string(),
            detail: format!("chunked サイズ '{size_str}' を16進数として読めません"),
        })?;

        pos += line_end + 2;
        if chunk_size == 0 {
            break;
        }
        if pos + chunk_size + 2 > data.len() {
            return Err(TtsError::ProtocolError {
                engine: engine_name.to_string(),
                detail: "chunked データ本体が途中で切れています".to_string(),
            });
        }
        out.extend_from_slice(&data[pos..pos + chunk_size]);
        pos += chunk_size + 2;
    }

    Ok(out)
}

// WAV ファイルの先頭44バイト（RIFF/WAVE ヘッダ）からサンプリング周波数とチャンネル数を読み取る。
// 引数: wav（WAVバイト列） → 戻り値: 読み取れたら Some((sample_rate_hz, channels))
fn inspect_wav_header(wav: &[u8]) -> Option<(u32, u16)> {
    // 先頭が "RIFF" かつ 8〜12バイト目が "WAVE" であることを確認し、音声仕様の数値を抜き出す。
    if wav.len() < 28 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let channels = u16::from_le_bytes([wav[22], wav[23]]);
    let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
    Some((sample_rate, channels))
}
