// crates/taibon-tts/src/bridge.rs — Phase 1 Web UI からローカル高音質TTSを安全に呼ぶための localhost 専用 HTTP ブリッジ
// 127.0.0.1 以外へのバインドと外部オリジンからの CORS 要求を厳格に拒否し、外部通信ゼロを保証する

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::engine::TtsEngine;
use crate::error::TtsError;
use crate::types::{AccentPhraseOverride, SynthRequest};

/// ローカルブリッジの既定ポート番号（127.0.0.1:50080 固定）。
pub const DEFAULT_BRIDGE_PORT: u16 = 50_080;

/// HTTP リクエスト本文の最大許容サイズ（256 KiB。極端に巨大な入力によるメモリ枯渇を防ぐ）。
const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// `POST /synthesize` でブラウザから受け取る JSON 注文書。
#[derive(Debug, Clone, Deserialize)]
pub struct BridgeSynthPayload {
    /// 読み上げる確定かな／テキスト本文。
    pub text: String,
    /// 使用したいエンジン名（省略または `"auto"` の場合は既定エンジンを使用）。
    #[serde(default)]
    pub engine: Option<String>,
    /// スタイル説明文（Irodori-TTS 向け・任意）。
    #[serde(default)]
    pub style: Option<String>,
    /// 乱数シード（任意）。
    #[serde(default)]
    pub seed: Option<u64>,
    /// 話者ID（VOICEVOX 向け・任意）。
    #[serde(default)]
    pub speaker_id: Option<u32>,
    /// 話速倍率（任意）。
    #[serde(default)]
    pub speed_scale: Option<f32>,
    /// アクセント精査スロー韻律モード（任意）。
    #[serde(default)]
    pub accent_audit_mode: Option<bool>,
    /// 2回読みモード（任意: 1回目 単語ごと0.65x → 550ms無音 → 2回目 一文つなぎ1.00x）。
    #[serde(default)]
    pub two_pass_mode: Option<bool>,
    /// アクセント核の上書き指定（VOICEVOX 等向け・任意）。
    #[serde(default)]
    pub accent_overrides: Vec<AccentPhraseOverride>,
}

/// `GET /health` で返す死活・対応エンジン情報 JSON。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BridgeHealthResponse {
    pub status: String,
    pub engine: String,
    pub engines: Vec<String>,
    pub supports_accent_nucleus: bool,
}

/// 複数のローカル TTS エンジンを束ね、`GET /health` と `POST /synthesize` を捌くブリッジ本体。
pub struct BridgeRouter {
    /// 既定エンジン（`engine` 指定なし・`"auto"` 時に使用）。
    default_engine: Arc<dyn TtsEngine>,
    /// 名前指定で選べる補助エンジン群（例: `"irodori"`, `"voicevox"`）。
    named_engines: HashMap<String, Arc<dyn TtsEngine>>,
}

impl BridgeRouter {
    // 既定エンジン1つだけで最小構成のルーターを作る。
    // 引数: default_engine（既定で呼ばれる TTS エンジン） → 戻り値: BridgeRouter
    pub fn new(default_engine: Arc<dyn TtsEngine>) -> Self {
        let mut named = HashMap::new();
        named.insert(default_engine.name().to_string(), Arc::clone(&default_engine));
        Self {
            default_engine,
            named_engines: named,
        }
    }

    // 別名（エイリアス）で呼び出せるエンジンを追加登録する（例: "irodori", "voicevox"）。
    // 引数: alias（指定名）, engine（エンジン本体） → 戻り値: 登録済み BridgeRouter
    pub fn with_engine(mut self, alias: impl Into<String>, engine: Arc<dyn TtsEngine>) -> Self {
        self.named_engines.insert(alias.into(), engine);
        self
    }

    // 現在のヘルス情報を生成する。
    // 引数: なし（&self） → 戻り値: BridgeHealthResponse
    pub fn health(&self) -> BridgeHealthResponse {
        let mut names: Vec<String> = self.named_engines.keys().cloned().collect();
        names.sort();
        BridgeHealthResponse {
            status: "ok".to_string(),
            engine: self.default_engine.name().to_string(),
            engines: names,
            supports_accent_nucleus: self.default_engine.supports_accent_nucleus(),
        }
    }

    // 注文 JSON から対象エンジンを選んで合成を実行する。
    // 引数: payload（POST /synthesize の JSON 内容） → 戻り値: WAV バイト列と使用エンジン名、または TtsError
    pub fn dispatch_synthesize(
        &self,
        payload: BridgeSynthPayload,
    ) -> Result<(Vec<u8>, String), TtsError> {
        // エンジン名が指定されていれば一致するものを探し、未指定/"auto" なら既定エンジンを使う。
        let target: &Arc<dyn TtsEngine> = match payload.engine.as_deref().map(str::trim) {
            None | Some("") | Some("auto") => &self.default_engine,
            Some(requested) => self
                .named_engines
                .get(requested)
                .unwrap_or(&self.default_engine),
        };

        let mut req = SynthRequest::new(payload.text);
        if let Some(sp) = payload.speaker_id {
            req = req.with_speaker(sp);
        }
        if let Some(spd) = payload.speed_scale {
            req.speed_scale = spd;
        }
        if let Some(audit) = payload.accent_audit_mode {
            req.accent_audit_mode = audit;
        }
        if let Some(tp) = payload.two_pass_mode {
            req.two_pass_mode = tp;
        }
        if let Some(st) = payload.style {
            req = req.with_style(st);
        }
        if let Some(sd) = payload.seed {
            req = req.with_seed(sd);
        }
        req.accent_overrides = payload.accent_overrides;

        let audio = target.synthesize(&req)?;
        Ok((audio.wav_bytes, audio.engine_name))
    }
}

// バインド先アドレスが必ずループバック（127.0.0.1 / ::1）であることを強制し、外部公開を物理的に防ぐ。
// 引数: addr（待ち受けアドレス） → 戻り値: 許可なら Ok(())、外部IPなら NonLocalhostRejected
pub fn validate_bridge_bind_addr(addr: SocketAddr) -> Result<(), TtsError> {
    // 0.0.0.0 や LAN IP で待ち受けると他の端末からアクセス可能になるため、ここで完全に遮断する。
    if !addr.ip().is_loopback() {
        return Err(TtsError::NonLocalhostRejected {
            url: format!("http://{addr}"),
        });
    }
    Ok(())
}

// ブラウザから届く Origin ヘッダが「http://127.0.0.1(:port)」または「http://localhost(:port)」のみか検査する。
// 引数: origin（HTTP Origin ヘッダ文字列） → 戻り値: ローカル画面からの呼び出しなら true、外部サイトなら false
pub fn is_allowed_localhost_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    // 外部の https サイトや evil.com に悪用されないよう、厳格なローカルホスト一致のみ通す。
    let Some(rest) = trimmed.strip_prefix("http://") else {
        return false;
    };
    if rest.contains('/') || rest.contains('@') || rest.contains('?') {
        return false;
    }
    let host = rest.split(':').next().unwrap_or("");
    matches!(host, "127.0.0.1" | "localhost")
}

// HTTP の Host ヘッダが「待ち受けポート付きの 127.0.0.1 / localhost / [::1]」であるかを検証する。
// DNS リバインディング（悪意あるドメインを 127.0.0.1 に向けて同一オリジン扱いさせる攻撃）を防ぐ検問所。
// 引数: host_header（Host ヘッダ値）, expected_port（このブリッジが実際に待ち受けているポート番号） → 戻り値: 正当なら true
pub fn is_allowed_localhost_host(host_header: &str, expected_port: u16) -> bool {
    let trimmed = host_header.trim().to_ascii_lowercase();
    trimmed == format!("127.0.0.1:{expected_port}")
        || trimmed == format!("localhost:{expected_port}")
        || trimmed == format!("[::1]:{expected_port}")
}

// Content-Type ヘッダのメディア型が application/json（charset パラメータ付可）かを検証する。
// CORS 事前確認（プリフライト）をすり抜ける単純リクエスト（text/plain 等）による合成実行を防ぐ。
// 引数: content_type（Content-Type ヘッダ値） → 戻り値: application/json なら true
pub fn is_json_content_type(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .map(str::trim)
        .is_some_and(|mime| mime.eq_ignore_ascii_case("application/json"))
}

// 127.0.0.1 上に待ち受けソケットを開く（ポート 0 指定時は OS が空きポートを自動割当しテストに使える）。
// 引数: port（ポート番号。通常は DEFAULT_BRIDGE_PORT = 50080） → 戻り値: TcpListener または TtsError
pub fn bind_localhost_bridge(port: u16) -> Result<TcpListener, TtsError> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    validate_bridge_bind_addr(addr)?;
    TcpListener::bind(addr).map_err(|e| TtsError::EngineUnavailable {
        engine: "taibon-tts-bridge".to_string(),
        detail: format!("127.0.0.1:{port} のバインドに失敗: {e}"),
    })
}

// 1 件の HTTP 接続を読み取り、Host/Origin/Content-Type の安全検証を通過した要求だけ応答して閉じる。
// 引数: stream（クライアント接続）, router（エンジンルーター） → 戻り値: なし
pub fn handle_connection(mut stream: TcpStream, router: &BridgeRouter) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let bound_port = stream
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(DEFAULT_BRIDGE_PORT);

    // ヘッダ終端（\r\n\r\n）まで読み込み、さらに Content-Length 分のボディを安全に受け取る。
    let Some(raw) = read_http_request(&mut stream) else {
        write_response(&mut stream, "400 Bad Request", "application/json", None, br#"{"error":"invalid request"}"#);
        return;
    };

    let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        write_response(&mut stream, "400 Bad Request", "application/json", None, br#"{"error":"missing headers"}"#);
        return;
    };

    let head_str = String::from_utf8_lossy(&raw[..sep]);
    let body = &raw[sep + 4..];

    let mut lines = head_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").split('?').next().unwrap_or("");

    // Host・Origin・Content-Type の 3 つのセキュリティ関連ヘッダをまとめて抜き出す。
    let mut host_header: Option<String> = None;
    let mut origin_header: Option<String> = None;
    let mut content_type_header: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("host") {
                host_header = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("origin") {
                origin_header = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("content-type") {
                content_type_header = Some(v.trim().to_string());
            }
        }
    }

    // 防御① DNS リバインディング対策: Host が 127.0.0.1:<port> / localhost:<port> / [::1]:<port> 以外なら 403。
    if !host_header
        .as_deref()
        .is_some_and(|h| is_allowed_localhost_host(h, bound_port))
    {
        write_response(
            &mut stream,
            "403 Forbidden",
            "application/json; charset=utf-8",
            None,
            br#"{"error":"forbidden host"}"#,
        );
        return;
    }

    // 防御② 外部オリジン遮断: Origin ヘッダが付いていて許可外なら 403（CORS ヘッダも付けない）。
    let allowed_origin = match origin_header {
        Some(orig) if is_allowed_localhost_origin(&orig) => Some(orig),
        Some(_) => {
            write_response(
                &mut stream,
                "403 Forbidden",
                "application/json; charset=utf-8",
                None,
                br#"{"error":"forbidden origin"}"#,
            );
            return;
        }
        None => None,
    };

    match (method, path) {
        ("OPTIONS", "/health" | "/synthesize") => {
            write_response(&mut stream, "204 No Content", "text/plain", allowed_origin.as_deref(), b"");
        }
        ("GET", "/health") => {
            let json = serde_json::to_vec(&router.health()).unwrap_or_else(|_| b"{}".to_vec());
            write_response(&mut stream, "200 OK", "application/json; charset=utf-8", allowed_origin.as_deref(), &json);
        }
        ("POST", "/synthesize") => {
            // 防御③ 単純リクエスト CSRF 対策: POST /synthesize は application/json 以外は 415 で拒否する。
            if !content_type_header
                .as_deref()
                .is_some_and(is_json_content_type)
            {
                write_response(
                    &mut stream,
                    "415 Unsupported Media Type",
                    "application/json; charset=utf-8",
                    allowed_origin.as_deref(),
                    br#"{"error":"Content-Type must be application/json"}"#,
                );
                return;
            }
            match serde_json::from_slice::<BridgeSynthPayload>(body) {
                Ok(payload) => match router.dispatch_synthesize(payload) {
                    Ok((wav_bytes, _used_engine)) => {
                        write_response(&mut stream, "200 OK", "audio/wav", allowed_origin.as_deref(), &wav_bytes);
                    }
                    Err(err) => {
                        let status = match err {
                            TtsError::InvalidRequest { .. } => "400 Bad Request",
                            TtsError::EngineUnavailable { .. } => "503 Service Unavailable",
                            _ => "500 Internal Server Error",
                        };
                        let err_json = serde_json::to_vec(&serde_json::json!({ "error": err.to_string() }))
                            .unwrap_or_else(|_| br#"{"error":"synthesis failed"}"#.to_vec());
                        write_response(&mut stream, status, "application/json; charset=utf-8", allowed_origin.as_deref(), &err_json);
                    }
                },
                Err(e) => {
                    let err_json = serde_json::to_vec(&serde_json::json!({
                        "error": format!("JSON 解析に失敗しました: {e}")
                    }))
                    .unwrap_or_else(|_| br#"{"error":"invalid json"}"#.to_vec());
                    write_response(&mut stream, "400 Bad Request", "application/json; charset=utf-8", allowed_origin.as_deref(), &err_json);
                }
            }
        }
        _ => {
            write_response(&mut stream, "404 Not Found", "application/json; charset=utf-8", allowed_origin.as_deref(), br#"{"error":"not found"}"#);
        }
    }
}

// ソケットから HTTP リクエスト全文（ヘッダ＋Content-Length 分のボディ）を読み取る。
// 引数: stream（接続ストリーム） → 戻り値: 受信バイト列（上限超過・切断時は None）
fn read_http_request(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut expected_total: Option<usize> = None;

    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_REQUEST_BYTES {
            return None;
        }
        if expected_total.is_none() {
            if let Some(sep) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..sep]);
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                expected_total = Some(sep + 4 + content_len);
            }
        }
        if let Some(total) = expected_total {
            if buf.len() >= total {
                buf.truncate(total);
                break;
            }
        }
    }

    if buf.is_empty() { None } else { Some(buf) }
}

// HTTP/1.1 レスポンスを組み立ててクライアントへ返信する（許可済み localhost Origin のみ CORS 付与）。
// 引数: stream, status, content_type, allowed_origin, body → 戻り値: なし
fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    allowed_origin: Option<&str>,
    body: &[u8],
) {
    let cors_headers = match allowed_origin {
        Some(origin) => format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\n"
        ),
        None => String::new(),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{cors_headers}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}
