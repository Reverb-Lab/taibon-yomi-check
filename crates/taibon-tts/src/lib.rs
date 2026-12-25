// crates/taibon-tts/src/lib.rs — taibon-tts クレートの公開窓口と単体テスト一式をまとめるモジュール

pub mod bridge;
pub mod engine;
pub mod error;
pub mod fallback;
pub mod irodori_cli;
pub mod mock;
pub mod piper_cli;
pub mod types;
pub mod voicevox_core;
pub mod voicevox_http;
pub mod wav_util;

pub use bridge::{
    BridgeHealthResponse, BridgeRouter, BridgeSynthPayload, DEFAULT_BRIDGE_PORT,
    bind_localhost_bridge, handle_connection, is_allowed_localhost_host,
    is_allowed_localhost_origin, is_json_content_type, validate_bridge_bind_addr,
};
pub use engine::TtsEngine;
pub use error::TtsError;
pub use fallback::{ChainFallbackTtsEngine, FallbackTtsEngine, build_phase2_default_engine};
pub use irodori_cli::{
    DEFAULT_IRODORI_SEED, DEFAULT_IRODORI_STYLE, IrodoriCliEngine, IrodoriConfig,
};
pub use mock::MockBuiltinEngine;
pub use piper_cli::{
    DEFAULT_PIPER_LENGTH_SCALE, MAX_PIPER_LENGTH_SCALE, MIN_PIPER_LENGTH_SCALE,
    PiperJsonlPayload, PiperPlusCliEngine, PiperPlusConfig, PiperProsodyFeature,
    compute_effective_length_scale, validate_length_scale,
};
pub use types::{
    AccentPhraseOverride, DEFAULT_AUDIT_INTONATION_SCALE, DEFAULT_AUDIT_PHRASE_PAUSE_SEC,
    DEFAULT_AUDIT_SPEED_SCALE, DEFAULT_CONNECTED_SPEED_SCALE, DEFAULT_TWO_PASS_GAP_MS, SynthAudio,
    SynthRequest, WORD_AUDIT_SPEED_SCALE,
};
pub use voicevox_core::{
    DEFAULT_VOICEVOX_CORE_STYLE_ID, VoicevoxCoreConfig, VoicevoxCoreEngine,
};
pub use voicevox_http::{
    DEFAULT_VOICEVOX_URL, VoicevoxHttpEngine, apply_accent_audit_prosody_to_query,
    apply_accent_overrides_to_query, validate_localhost_url,
};
pub use wav_util::concat_pcm16_mono_wavs_with_silence;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use crate::mock::build_pcm16_mono_wav;

    // localhost ガードが正当なローカルURLだけを許可し、外部ホストや偽装URLをすべて拒否することを検証する。
    #[test]
    fn voicevox_localhost_guard_rejects_non_localhost_urls() {
        // 許可されるべきローカルアドレス3パターンを確認する。
        assert!(VoicevoxHttpEngine::new("http://127.0.0.1:50021").is_ok());
        assert!(VoicevoxHttpEngine::new("http://localhost:50021").is_ok());
        assert!(VoicevoxHttpEngine::new("http://[::1]:50021").is_ok());

        // 外部送信になりうる URL や偽装ホスト名はすべて NonLocalhostRejected で弾く。
        let forbidden = [
            "https://example.com:50021",
            "http://example.com:50021",
            "http://192.168.1.10:50021",
            "http://0.0.0.0:50021",
            "http://127.0.0.1.evil.com:50021",
            "http://localhost.evil.com:50021",
        ];
        for url in forbidden {
            let err = VoicevoxHttpEngine::new(url).unwrap_err();
            assert!(
                matches!(err, TtsError::NonLocalhostRejected { .. }),
                "拒否されるべきURLが通ったか想定外エラーでした: {url} -> {err:?}"
            );
        }

        // user@host 形式の認証情報トリックも不正エンドポイントとして弾く。
        let err = VoicevoxHttpEngine::new("http://evil@127.0.0.1:50021").unwrap_err();
        assert!(matches!(err, TtsError::InvalidEndpoint { .. }));
    }

    // VOICEVOX が未起動のポートへ向いているとき、FallbackTtsEngine が内蔵エンジンへ自動フォールバックすることを検証する。
    #[test]
    fn fallback_engine_switches_to_builtin_when_voicevox_is_down() {
        // 空きポートを一度だけ確保してすぐ閉じることで「確実に誰も待機していないポート番号」を得る。
        let unused_port = {
            let listener = TcpListener::bind("127.0.0.1:0").expect("テスト用空きポートの取得に失敗");
            listener.local_addr().unwrap().port()
        };

        let primary = VoicevoxHttpEngine::new(&format!("http://127.0.0.1:{unused_port}"))
            .unwrap()
            .with_timeout(Duration::from_millis(500));
        let builtin = MockBuiltinEngine::new();
        let builtin_inspector = builtin.clone();

        // FallbackTtsEngine に「箸が（頭高=1）」の注文を投げ、自動で内蔵モックから音声が返ることを確認する。
        let engine = FallbackTtsEngine::new(Box::new(primary), Box::new(builtin));
        let req = SynthRequest::new("箸が").with_accent_override(0, 1, Some("箸が".to_string()));
        let audio = engine
            .synthesize(&req)
            .expect("VOICEVOX未起動時は内蔵エンジンへ自動フォールバックするべき");

        assert_eq!(audio.engine_name, "mock-builtin");
        assert_eq!(audio.sample_rate_hz, 24_000);
        assert_eq!(audio.channels, 1);
        assert!(audio.accent_nucleus_applied);
        assert_eq!(&audio.wav_bytes[0..4], b"RIFF");
        assert_eq!(&audio.wav_bytes[8..12], b"WAVE");

        // 内蔵エンジンへ元のリクエスト（核指定=1を含む）がそのまま引き継がれていることも確認する。
        let recorded = builtin_inspector
            .last_request()
            .expect("内蔵エンジンがリクエストを受け取っているはず");
        assert_eq!(recorded.text, "箸が");
        assert_eq!(recorded.accent_overrides.len(), 1);
        assert_eq!(recorded.accent_overrides[0].accent_nucleus, 1);
    }

    // 空テキストなど注文側の入力ミスは、フォールバックで隠さず InvalidRequest を返すことを検証する。
    #[test]
    fn fallback_engine_does_not_mask_invalid_request() {
        let primary = VoicevoxHttpEngine::new_default();
        let builtin = MockBuiltinEngine::new();
        let engine = FallbackTtsEngine::new(Box::new(primary), Box::new(builtin));

        let err = engine
            .synthesize(&SynthRequest::new("   "))
            .expect_err("空白のみのテキストはエラーになるべき");
        assert!(matches!(err, TtsError::InvalidRequest { .. }));
    }

    // AudioQuery の AccentPhrase.accent を「箸が[1] / 橋が[2] / 端が[0]」へ正しく書き換えられる構造テスト。
    #[test]
    fn accent_nucleus_override_rewrites_audio_query_phrases() {
        // VOICEVOX /audio_query が返す JSON 構造の最小モデルを用意する。
        let base_query = serde_json::json!({
            "accent_phrases": [
                { "moras": [{"text": "ハ"}, {"text": "シ"}, {"text": "ガ"}], "accent": 0 }
            ],
            "speedScale": 1.0
        });

        // 箸が(1=頭高), 橋が(2=尾高), 端が(0=平板→VOICEVOX仕様のモーラ数3へ自動変換) を順に検証する。
        for (label, target_accent, expected_voicevox_accent) in [
            ("箸が", 1usize, 1usize),
            ("橋が", 2usize, 2usize),
            ("端が", 0usize, 3usize),
        ] {
            let mut query = base_query.clone();
            let overrides = vec![AccentPhraseOverride {
                phrase_index: 0,
                accent_nucleus: target_accent,
                surface_hint: Some(label.to_string()),
            }];
            let applied = apply_accent_overrides_to_query(&mut query, &overrides).unwrap();
            assert_eq!(applied, 1);
            assert_eq!(query["accent_phrases"][0]["accent"], expected_voicevox_accent);
        }

        // 存在しない句番号を指定した場合は InvalidRequest になることを確認する。
        let mut query = base_query;
        let bad = vec![AccentPhraseOverride {
            phrase_index: 9,
            accent_nucleus: 1,
            surface_hint: None,
        }];
        let err = apply_accent_overrides_to_query(&mut query, &bad).unwrap_err();
        assert!(matches!(err, TtsError::InvalidRequest { .. }));
    }

    // ローカルの仮 HTTP サーバーを起動し、VoicevoxHttpEngine の /audio_query → 核書き換え → /synthesis の一連通信を検証する。
    #[test]
    fn voicevox_http_engine_rewrites_accent_and_receives_wav_over_localhost() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("テストサーバー起動に失敗");
        let port = listener.local_addr().unwrap().port();
        let captured_synth_body = Arc::new(Mutex::new(String::new()));
        let captured_clone = Arc::clone(&captured_synth_body);

        // 別スレッドで 2回だけ応答する簡易ローカル VOICEVOX モックサーバーを動かす。
        let server_handle = thread::spawn(move || {
            for step in 0..2 {
                let (mut stream, _) = listener.accept().expect("接続受け入れに失敗");
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req_text = String::from_utf8_lossy(&buf[..n]).to_string();

                if step == 0 {
                    // 1回目: /audio_query に対して初期 accent=0 の設計図 JSON を返す。
                    assert!(req_text.starts_with("POST /audio_query?"));
                    let body = r#"{"accent_phrases":[{"moras":[{"text":"ハ"},{"text":"シ"},{"text":"ガ"}],"accent":0}],"speedScale":1.0}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    // 2回目: /synthesis が受け取った書き換え済み JSON を記録し、有効な WAV を返す。
                    assert!(req_text.starts_with("POST /synthesis?speaker=3"));
                    if let Some((_, body_part)) = req_text.split_once("\r\n\r\n") {
                        *captured_clone.lock().unwrap() = body_part.to_string();
                    }
                    let wav = build_pcm16_mono_wav(24_000, 262.0, 120);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        wav.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&wav);
                }
            }
        });

        let primary = VoicevoxHttpEngine::new(&format!("http://127.0.0.1:{port}")).unwrap();
        let builtin = MockBuiltinEngine::new();
        let engine = FallbackTtsEngine::new(Box::new(primary), Box::new(builtin));

        // 話者3・アクセント核=2（橋が・尾高型）を指定して合成を実行する。
        let req = SynthRequest::new("橋が")
            .with_speaker(3)
            .with_accent_override(0, 2, Some("橋が".to_string()));
        let audio = engine.synthesize(&req).expect("ローカルVOICEVOX通信は成功するべき");

        server_handle.join().expect("モックサーバースレッドの終了に失敗");

        assert_eq!(audio.engine_name, "voicevox-http");
        assert!(audio.accent_nucleus_applied);
        assert_eq!(audio.sample_rate_hz, 24_000);
        assert_eq!(&audio.wav_bytes[0..4], b"RIFF");

        // サーバーへ届いた JSON の accent が 0 → 2 に書き換わっていたことを実測確認する。
        let sent_json: serde_json::Value =
            serde_json::from_str(&captured_synth_body.lock().unwrap()).unwrap();
        assert_eq!(sent_json["accent_phrases"][0]["accent"], 2);
    }

    // Irodori-TTS CLI が未導入の環境では安全に EngineUnavailable を返し、FallbackTtsEngine が内蔵エンジンへ逃がすことを検証する。
    #[test]
    fn irodori_missing_binary_falls_back_cleanly_to_builtin() {
        let missing_cfg = IrodoriConfig::new(
            std::path::PathBuf::from("/nonexistent/path/irodori-v5-cli"),
            std::path::PathBuf::from("/nonexistent/path/models"),
            "pdd2",
        );
        assert!(!missing_cfg.is_available());

        let primary = IrodoriCliEngine::new(missing_cfg);
        let builtin = MockBuiltinEngine::new();
        let engine = FallbackTtsEngine::new(Box::new(primary), Box::new(builtin));

        let req = SynthRequest::new("おとなげないふたりが、だいにんきのかしをうばいあう。")
            .with_style(DEFAULT_IRODORI_STYLE)
            .with_seed(DEFAULT_IRODORI_SEED);
        let audio = engine
            .synthesize(&req)
            .expect("Irodori 未導入時は内蔵エンジンへ自動フォールバックするべき");

        assert_eq!(audio.engine_name, "mock-builtin");
        assert_eq!(&audio.wav_bytes[0..4], b"RIFF");
    }

    // 疑似的な serve (JSONL) シェルスクリプトを使って IrodoriCliEngine の起動・合成・一時ファイル削除までを通しで検証する。
    #[cfg(unix)]
    #[test]
    fn irodori_cli_engine_serve_jsonl_roundtrip() {
        use std::os::unix::fs::PermissionsExt;

        let tmp_dir = std::env::temp_dir().join(format!(
            "taibon-irodori-test-{}",
            std::process::id()
        ));
        let model_dir = tmp_dir.join("Models-PDD2");
        std::fs::create_dir_all(&model_dir).unwrap();

        // テスト用に有効な最小 WAV を1枚だけ用意し、ダミー serve スクリプトが指定 out パスへコピーするようにする。
        let sample_wav = tmp_dir.join("sample.wav");
        std::fs::write(&sample_wav, build_pcm16_mono_wav(24_000, 330.0, 240)).unwrap();

        let fake_cli = tmp_dir.join("fake-irodori-cli.sh");
        let script = format!(
            "#!/bin/sh\necho '{{\"ready\":true,\"model\":\"pdd2\"}}'\nwhile IFS= read -r line; do\n  case \"$line\" in\n    *'\"cmd\":\"quit\"'*) exit 0 ;;\n  esac\n  out=$(printf '%s' \"$line\" | sed -n 's/.*\"out\":\"\\([^\"]*\\)\".*/\\1/p')\n  cp '{}' \"$out\"\n  echo '{{\"ok\":true}}'\ndone\n",
            sample_wav.display()
        );
        std::fs::write(&fake_cli, script).unwrap();
        let mut perms = std::fs::metadata(&fake_cli).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_cli, perms).unwrap();

        let engine = IrodoriCliEngine::new(IrodoriConfig::new(fake_cli, tmp_dir.clone(), "pdd2"));
        let audio = engine
            .synthesize(&SynthRequest::new("しめんそかのぶしょうは").with_seed(11))
            .expect("疑似 Irodori serve 合成は成功するべき");

        assert_eq!(audio.engine_name, "irodori-v5-cli");
        assert_eq!(audio.sample_rate_hz, 24_000);
        assert_eq!(audio.channels, 1);
        assert!(!audio.accent_nucleus_applied);
        assert_eq!(&audio.wav_bytes[0..4], b"RIFF");

        drop(engine);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    // ローカルブリッジ（taibon-tts-bridge）の非 localhost バインド拒否・CORS ガード・/health・/synthesize を検証する。
    #[test]
    fn bridge_enforces_localhost_cors_and_serves_health_and_wav() {
        // 0.0.0.0 や外部 IP へのバインドは必ず拒否される。
        let non_local: std::net::SocketAddr = "0.0.0.0:50080".parse().unwrap();
        assert!(matches!(
            validate_bridge_bind_addr(non_local),
            Err(TtsError::NonLocalhostRejected { .. })
        ));
        let lan_ip: std::net::SocketAddr = "192.168.1.5:50080".parse().unwrap();
        assert!(matches!(
            validate_bridge_bind_addr(lan_ip),
            Err(TtsError::NonLocalhostRejected { .. })
        ));

        // Origin 判定は http://127.0.0.1(:port) と http://localhost(:port) のみ許可する。
        assert!(is_allowed_localhost_origin("http://127.0.0.1:8765"));
        assert!(is_allowed_localhost_origin("http://localhost:8765"));
        assert!(!is_allowed_localhost_origin("https://example.com"));
        assert!(!is_allowed_localhost_origin("http://127.0.0.1.evil.com:8765"));

        // 空きポートで 127.0.0.1 ブリッジを起動し、Host/Origin/Content-Type 保護と正常応答を全 5 ケース実通信テストする。
        let listener = bind_localhost_bridge(0).expect("127.0.0.1 空きポートバインドに失敗");
        let port = listener.local_addr().unwrap().port();
        let router = Arc::new(BridgeRouter::new(Arc::new(MockBuiltinEngine::new())));
        let router_srv = Arc::clone(&router);

        let srv = thread::spawn(move || {
            for _ in 0..5 {
                let (stream, _) = listener.accept().unwrap();
                handle_connection(stream, &router_srv);
            }
        });

        // 1回目: 正当 Host + localhost Origin 付きの GET /health → 200 OK + CORS 許可ヘッダあり
        let mut s1 = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s1.write_all(
            format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:8765\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
        let mut r1 = String::new();
        s1.read_to_string(&mut r1).unwrap();
        assert!(r1.starts_with("HTTP/1.1 200 OK"), "unexpected r1: {r1}");
        assert!(r1.contains("Access-Control-Allow-Origin: http://127.0.0.1:8765"));
        assert!(r1.contains("\"mock-builtin\""));

        // 2回目: 許可外 Origin 付きの GET /health → 403 Forbidden（CORS 許可ヘッダも返さない）
        let mut s2 = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s2.write_all(
            format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
        let mut r2 = String::new();
        s2.read_to_string(&mut r2).unwrap();
        assert!(r2.starts_with("HTTP/1.1 403 Forbidden"), "unexpected r2: {r2}");
        assert!(!r2.contains("Access-Control-Allow-Origin:"));

        // 3回目: DNS リバインディング模擬（Host: attacker.example:<port>）→ 403 Forbidden
        let mut s3 = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s3.write_all(
            format!("GET /health HTTP/1.1\r\nHost: attacker.example:{port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
        let mut r3 = String::new();
        s3.read_to_string(&mut r3).unwrap();
        assert!(r3.starts_with("HTTP/1.1 403 Forbidden"), "unexpected r3: {r3}");

        // 4回目: POST /synthesize に Content-Type: text/plain（CORS 単純リクエスト偽装）→ 415 Unsupported Media Type
        let body = r#"{"text":"はしが","engine":"auto","style":"落ち着いた声","accent_overrides":[{"phrase_index":0,"accent_nucleus":2,"surface_hint":"橋が"}]}"#;
        let mut s4 = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s4.write_all(
            format!(
                "POST /synthesize HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:8765\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .as_bytes(),
        )
        .unwrap();
        let mut r4 = String::new();
        s4.read_to_string(&mut r4).unwrap();
        assert!(
            r4.starts_with("HTTP/1.1 415 Unsupported Media Type"),
            "unexpected r4: {r4}"
        );

        // 5回目: 正当 Host + localhost Origin + application/json の POST /synthesize → 200 OK + audio/wav
        let req5 = format!(
            "POST /synthesize HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:8765\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let mut s5 = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s5.write_all(req5.as_bytes()).unwrap();
        let mut r5 = Vec::new();
        s5.read_to_end(&mut r5).unwrap();
        let sep = r5.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head5 = String::from_utf8_lossy(&r5[..sep]);
        let wav5 = &r5[sep + 4..];
        assert!(head5.starts_with("HTTP/1.1 200 OK"), "unexpected head5: {head5}");
        assert!(head5.contains("Content-Type: audio/wav"));
        assert!(head5.contains("Access-Control-Allow-Origin: http://localhost:8765"));
        assert_eq!(&wav5[0..4], b"RIFF");
        assert_eq!(&wav5[8..12], b"WAVE");

        srv.join().unwrap();
    }

    // VoicevoxCoreEngine が未配置時に自動ダウンロードせず安全な EngineUnavailable を返し、
    // 疑似スクリプト経由ではアクセント核指定（0=平板・2=尾高）を正しく受け渡せることを検証する。
    #[cfg(unix)]
    #[test]
    fn voicevox_core_engine_handles_missing_assets_and_custom_script_roundtrip() {
        use std::os::unix::fs::PermissionsExt;

        // 1. 未配置時は EngineUnavailable（セットアップ案内付き）になること。
        let missing_cfg = VoicevoxCoreConfig::with_custom_script(
            std::path::PathBuf::from("/nonexistent/vv-core-runner"),
            std::path::PathBuf::from("/nonexistent/0.vvm"),
            std::path::PathBuf::from("/nonexistent/libort.dylib"),
            std::path::PathBuf::from("/nonexistent/open_jtalk_dic"),
        );
        assert!(!missing_cfg.is_available());
        let missing_eng = VoicevoxCoreEngine::new(missing_cfg);
        let err = missing_eng
            .synthesize(&SynthRequest::new("はしが"))
            .unwrap_err();
        assert!(matches!(err, TtsError::EngineUnavailable { .. }));

        // 2. 疑似スクリプトによる往復テスト: 標準入力JSONの accent_overrides を記録し有効WAVを出力する。
        let tmp_dir = std::env::temp_dir().join(format!(
            "taibon-vvcore-test-{}",
            std::process::id()
        ));
        let dict_dir = tmp_dir.join("dict");
        std::fs::create_dir_all(&dict_dir).unwrap();
        let dummy_vvm = tmp_dir.join("0.vvm");
        let dummy_ort = tmp_dir.join("libort.dylib");
        let sample_wav = tmp_dir.join("sample.wav");
        let captured_json = tmp_dir.join("captured.json");
        std::fs::write(&dummy_vvm, b"vvm").unwrap();
        std::fs::write(&dummy_ort, b"ort").unwrap();
        std::fs::write(&sample_wav, build_pcm16_mono_wav(24_000, 310.0, 240)).unwrap();

        let script_path = tmp_dir.join("fake-vvcore.sh");
        let script = format!(
            "#!/bin/sh\npayload=$(cat)\nprintf '%s' \"$payload\" > '{}'\nout=$(printf '%s' \"$payload\" | sed -n 's/.*\"out_wav\":\"\\([^\"]*\\)\".*/\\1/p')\ncp '{}' \"$out\"\n",
            captured_json.display(),
            sample_wav.display()
        );
        std::fs::write(&script_path, script).unwrap();
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();

        let engine = VoicevoxCoreEngine::new(VoicevoxCoreConfig::with_custom_script(
            script_path,
            dummy_vvm,
            dummy_ort,
            dict_dir,
        ));
        assert!(engine.supports_accent_nucleus());
        assert_eq!(engine.name(), "voicevox-core");

        let req = SynthRequest::new("はしが").with_accent_override(0, 2, Some("橋が".to_string()));
        let audio = engine
            .synthesize(&req)
            .expect("疑似 VOICEVOX Core 合成は成功するべき");
        assert_eq!(audio.engine_name, "voicevox-core");
        assert!(audio.accent_nucleus_applied);
        assert_eq!(&audio.wav_bytes[0..4], b"RIFF");

        // ランナーへ渡された JSON に style_id=2（四国めたん ノーマル）と accent_nucleus=2 が入っていることを確認。
        let sent: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&captured_json).unwrap()).unwrap();
        assert_eq!(sent["style_id"], DEFAULT_VOICEVOX_CORE_STYLE_ID);
        assert_eq!(sent["accent_overrides"][0]["accent_nucleus"], 2);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    // PiperPlusCliEngine の既定 length_scale=1.55・範囲検証・二重スロー防止・未配置フォールバック・JSONL 韻律往復を検証する。
    #[cfg(unix)]
    #[test]
    fn piper_plus_cli_engine_defaults_to_155_and_supports_jsonl_prosody() {
        use std::os::unix::fs::PermissionsExt;

        // 既定 length_scale が 1.55 であることと、0.5..=2.5 の境界検証・二重スロー防止計算（0.65x 基準）を確認する。
        let def = PiperPlusCliEngine::new_default();
        assert!((def.length_scale() - 1.55).abs() < 1e-5);
        assert!((compute_effective_length_scale(1.55, 0.65, true) - 1.55).abs() < 1e-4);
        assert!((compute_effective_length_scale(1.55, 0.75, true) - (1.55 * (0.65 / 0.75))).abs() < 1e-4);
        assert!((compute_effective_length_scale(1.55, 1.0, false) - 1.55).abs() < 1e-4);
        assert!(validate_length_scale(0.50).is_ok());
        assert!(validate_length_scale(1.55).is_ok());
        assert!(validate_length_scale(2.50).is_ok());
        assert!(validate_length_scale(0.49).is_err());
        assert!(validate_length_scale(2.51).is_err());
        assert!(validate_length_scale(f32::NAN).is_err());

        // 未配置時は EngineUnavailable。
        let missing_cfg = PiperPlusConfig::new(
            std::path::PathBuf::from("/nonexistent/piper-plus-cli"),
            std::path::PathBuf::from("/nonexistent/tsukuyomi.onnx"),
            1.55,
        )
        .unwrap();
        let err = PiperPlusCliEngine::new(missing_cfg)
            .unwrap()
            .synthesize(&SynthRequest::new("はしが"))
            .unwrap_err();
        assert!(matches!(err, TtsError::EngineUnavailable { .. }));

        // 疑似 piper-plus-cli を使って --length-scale 1.55・空白→読点置換・JSONL prosody_features 送信を検証する。
        let tmp_dir = std::env::temp_dir().join(format!(
            "taibon-piper-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let dummy_model = tmp_dir.join("tsukuyomi.onnx");
        let sample_wav = tmp_dir.join("sample.wav");
        let captured_args = tmp_dir.join("args.txt");
        let captured_jsonl = tmp_dir.join("jsonl.txt");
        std::fs::write(&dummy_model, b"onnx").unwrap();
        std::fs::write(&sample_wav, build_pcm16_mono_wav(24_000, 290.0, 240)).unwrap();

        let fake_cli = tmp_dir.join("fake-piper-cli.sh");
        let script = format!(
            "#!/bin/sh\nprintf '%s' \"$*\" > '{}'\nout=\"\"\nprev=\"\"\nfor a in \"$@\"; do\n  if [ \"$prev\" = \"-f\" ]; then out=\"$a\"; fi\n  prev=\"$a\"\ndone\nif [ -z \"$out\" ]; then\n  line=$(cat)\n  printf '%s' \"$line\" > '{}'\n  out=$(printf '%s' \"$line\" | sed -n 's/.*\"output_file\":\"\\([^\"]*\\)\".*/\\1/p')\nfi\ncp '{}' \"$out\"\n",
            captured_args.display(),
            captured_jsonl.display(),
            sample_wav.display()
        );
        std::fs::write(&fake_cli, script).unwrap();
        let mut perms = std::fs::metadata(&fake_cli).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_cli, perms).unwrap();

        let cfg = PiperPlusConfig::new(fake_cli, dummy_model, DEFAULT_PIPER_LENGTH_SCALE).unwrap();
        let engine = PiperPlusCliEngine::new(cfg).unwrap();

        // 1) 精査スローモード（speed_scale=0.75, accent_audit_mode=true）で --length-scale 1.55（二重スローなし）＆空白→読点を確認。
        let a1 = engine
            .synthesize(&SynthRequest::new_accent_audit("はしを わたる まえに"))
            .unwrap();
        assert_eq!(a1.engine_name, "piper-plus-cli");
        let args_str = std::fs::read_to_string(&captured_args).unwrap();
        assert!(args_str.contains("--length-scale 1.55"), "args: {args_str}");
        assert!(args_str.contains("はしを、わたる、まえに"), "args: {args_str}");

        // 2) JSONL 韻律経路で phoneme_ids・prosody_features(a1/a2/a3)・length_scale=1.55 が渡ることを確認。
        let a2 = engine
            .synthesize_jsonl_prosody(
                vec![1, 0, 54, 0, 10, 0, 2],
                vec![
                    None,
                    None,
                    Some(PiperProsodyFeature { a1: 0, a2: 1, a3: 3 }),
                    None,
                    Some(PiperProsodyFeature { a1: 0, a2: 1, a3: 3 }),
                    None,
                    None,
                ],
            )
            .unwrap();
        assert!(a2.accent_nucleus_applied);
        let j: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&captured_jsonl).unwrap()).unwrap();
        assert_eq!(j["prosody_features"][2]["a1"], 0);
        assert_eq!(j["prosody_features"][2]["a3"], 3);
        assert!((j["length_scale"].as_f64().unwrap() - 1.55).abs() < 1e-4);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    // apply_accent_audit_prosody_to_query が抑揚 1.20・前後余白 0.15・句間 pause_mora 0.28・既存読点 >= 0.28 を適用することを検証する。
    #[test]
    fn accent_audit_prosody_inserts_phrase_pauses_and_enhances_intonation() {
        let mut q = serde_json::json!({
            "accent_phrases": [
                { "moras": [{"text": "ハ"}, {"text": "シ"}, {"text": "オ"}], "accent": 2, "pause_mora": null },
                { "moras": [{"text": "ワ"}, {"text": "タ"}, {"text": "ル"}], "accent": 3, "pause_mora": { "text": "、", "vowel": "pau", "vowel_length": 0.18, "pitch": 0.0 } },
                { "moras": [{"text": "マ"}, {"text": "エ"}, {"text": "ニ"}], "accent": 1, "pause_mora": null }
            ],
            "speedScale": 1.0,
            "intonationScale": 1.0
        });

        apply_accent_audit_prosody_to_query(&mut q, DEFAULT_AUDIT_SPEED_SCALE, true);

        assert!((q["speedScale"].as_f64().unwrap() - 0.65).abs() < 1e-4);
        assert!((q["intonationScale"].as_f64().unwrap() - 1.20).abs() < 1e-4);
        assert!((q["prePhonemeLength"].as_f64().unwrap() - 0.15).abs() < 1e-4);
        assert!((q["postPhonemeLength"].as_f64().unwrap() - 0.15).abs() < 1e-4);
        // 第1句（null）へ 0.28s ポーズ挿入
        assert!((q["accent_phrases"][0]["pause_mora"]["vowel_length"].as_f64().unwrap() - 0.28).abs() < 1e-4);
        // 第2句（既存 0.18s）が 0.28s へ引き上げ
        assert!((q["accent_phrases"][1]["pause_mora"]["vowel_length"].as_f64().unwrap() - 0.28).abs() < 1e-4);
        // 末尾句は null のまま
        assert!(q["accent_phrases"][2]["pause_mora"].is_null());
    }

    // チャンク走査 WAV 結合（JUNK チャンク付・サンプルレート不一致エラー）および two_pass_mode の 550ms 無音長結合を検証する。
    #[test]
    fn wav_concat_and_two_pass_mode_produce_exact_pass1_gap_pass2_length() {
        // JUNK チャンクを挟んだ 24000Hz WAV と通常 WAV を 550ms 無音で結合できること。
        let w1 = build_pcm16_mono_wav(24_000, 260.0, 240);
        let mut w1_with_junk = Vec::new();
        w1_with_junk.extend_from_slice(b"RIFF");
        let new_riff_size = u32::from_le_bytes([w1[4], w1[5], w1[6], w1[7]]) + 12;
        w1_with_junk.extend_from_slice(&new_riff_size.to_le_bytes());
        w1_with_junk.extend_from_slice(b"WAVE");
        w1_with_junk.extend_from_slice(b"JUNK");
        w1_with_junk.extend_from_slice(&4u32.to_le_bytes());
        w1_with_junk.extend_from_slice(&[0u8; 4]);
        w1_with_junk.extend_from_slice(&w1[12..]);

        let w2 = build_pcm16_mono_wav(24_000, 330.0, 240);
        let merged = concat_pcm16_mono_wavs_with_silence(&w1_with_junk, &w2, DEFAULT_TWO_PASS_GAP_MS).unwrap();
        let expected_data_bytes = (240 + (24_000 * 550 / 1000) + 240) * 2;
        assert_eq!(merged.len(), 44 + expected_data_bytes);

        // サンプルレート不一致（24000Hz vs 48000Hz）は ProtocolError で拒否されること。
        let w_48k = build_pcm16_mono_wav(48_000, 330.0, 240);
        assert!(matches!(
            concat_pcm16_mono_wavs_with_silence(&w1, &w_48k, 550),
            Err(TtsError::ProtocolError { .. })
        ));

        // MockBuiltinEngine の two_pass_mode=true が Pass1(240) + 550ms(13200) + Pass2(240) を返すこと。
        let mock = MockBuiltinEngine::new();
        let req = SynthRequest::new_two_pass_audit("橋を渡る前に、端の席で箸を置いた。");
        assert!((req.speed_scale - 0.65).abs() < 1e-5);
        assert!(req.accent_audit_mode);
        assert!(req.two_pass_mode);
        let audio = mock.synthesize(&req).unwrap();
        assert_eq!(audio.wav_bytes.len(), 44 + expected_data_bytes);
    }

    // 多段フォールバックチェーン（ChainFallbackTtsEngine）と build_phase2_default_engine の優先順・自動切替を検証する。
    #[test]
    fn phase2_chain_fallback_cascades_across_unavailable_engines() {
        // ファクトリが VOICEVOX HTTP → VOICEVOX Core → (Irodori) → PiperPlus(1.20) の優先順で組まれることを確認。
        let default_chain = build_phase2_default_engine();
        let names = default_chain.engine_names();
        assert_eq!(names[0], "voicevox-http");
        assert_eq!(names[1], "voicevox-core");
        assert_eq!(*names.last().unwrap(), "piper-plus-cli");
        assert!(default_chain.supports_accent_nucleus());

        // 空きポートの VOICEVOX HTTP ＋ 未配置の VOICEVOX Core ＋ 未配置の Irodori ＋ 未配置の Piper → 末尾モックへ到達。
        let unused_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let chain = ChainFallbackTtsEngine::new(vec![
            Box::new(
                VoicevoxHttpEngine::new(&format!("http://127.0.0.1:{unused_port}"))
                    .unwrap()
                    .with_timeout(Duration::from_millis(300)),
            ),
            Box::new(VoicevoxCoreEngine::new(
                VoicevoxCoreConfig::with_custom_script(
                    std::path::PathBuf::from("/nonexistent/vv"),
                    std::path::PathBuf::from("/nonexistent/0.vvm"),
                    std::path::PathBuf::from("/nonexistent/ort"),
                    std::path::PathBuf::from("/nonexistent/dic"),
                ),
            )),
            Box::new(IrodoriCliEngine::new(IrodoriConfig::new(
                std::path::PathBuf::from("/nonexistent/irodori"),
                std::path::PathBuf::from("/nonexistent/models"),
                "pdd2",
            ))),
            Box::new(
                PiperPlusCliEngine::new(
                    PiperPlusConfig::new(
                        std::path::PathBuf::from("/nonexistent/piper"),
                        std::path::PathBuf::from("/nonexistent/model.onnx"),
                        1.20,
                    )
                    .unwrap(),
                )
                .unwrap(),
            ),
            Box::new(MockBuiltinEngine::new()),
        ]);

        let audio = chain
            .synthesize(&SynthRequest::new("早急に代替案を精査します。"))
            .expect("上位4エンジンが未起動/未配置でも最後の内蔵モックへフォールバックするべき");
        assert_eq!(audio.engine_name, "mock-builtin");
        assert_eq!(&audio.wav_bytes[0..4], b"RIFF");
    }
}
