// crates/taibon-tts/src/bin/taibon-tts-bridge.rs — 127.0.0.1:50080 固定で起動するローカル高音質TTSブリッジ実行ファイル
// Phase 1 Web UI からローカルの Irodori-TTS v5 Core ML や VOICEVOX Engine を安全に呼び出すための窓口

use std::sync::Arc;

use taibon_tts::bridge::{BridgeRouter, DEFAULT_BRIDGE_PORT, bind_localhost_bridge, handle_connection};
use taibon_tts::{
    FallbackTtsEngine, IrodoriCliEngine, MockBuiltinEngine, TtsEngine, VoicevoxHttpEngine,
};

// ローカルで利用可能なエンジンを組み立てて 127.0.0.1:50080 で待ち受けループを開始する。
// 引数: なし → 戻り値: 正常終了なら Ok(())、ポート競合等ならエラー文字列
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 利用可能なローカルエンジンを検出してルーターへ登録する。
    // 優先順: 導入済みなら Irodori-TTS v5 Core ML → 接続可能ならローカル VOICEVOX → 最終フォールバック内蔵モック。
    let voicevox: Arc<dyn TtsEngine> = Arc::new(VoicevoxHttpEngine::new_default());
    let fallback_vv_to_mock: Box<dyn TtsEngine> = Box::new(FallbackTtsEngine::new(
        Box::new(VoicevoxHttpEngine::new_default()),
        Box::new(MockBuiltinEngine::new()),
    ));

    let mut router = if let Some(irodori) = IrodoriCliEngine::discover_default() {
        let primary: Arc<dyn TtsEngine> = Arc::new(FallbackTtsEngine::new(
            Box::new(irodori),
            fallback_vv_to_mock,
        ));
        BridgeRouter::new(primary)
    } else {
        let primary: Arc<dyn TtsEngine> = Arc::from(fallback_vv_to_mock);
        BridgeRouter::new(primary)
    };

    // 明示的に "voicevox" を選んだ場合はローカル VOICEVOX（127.0.0.1:50021）へ直送できるようにする。
    router = router.with_engine("voicevox", voicevox);
    if let Some(irodori_direct) = IrodoriCliEngine::discover_default() {
        router = router.with_engine("irodori", Arc::new(irodori_direct));
    }

    // 127.0.0.1:50080 固定でバインド（外部ネットワークには一切公開しない）。
    let listener = bind_localhost_bridge(DEFAULT_BRIDGE_PORT)?;
    let health = router.health();
    eprintln!(
        "[taibon-tts-bridge] listening on http://127.0.0.1:{DEFAULT_BRIDGE_PORT} (default={}, engines={:?})",
        health.engine, health.engines
    );

    // リクエストを1件ずつ安全に処理する（ローカル単一ユーザー用途のためシンプルに逐次実行）。
    for incoming in listener.incoming() {
        if let Ok(stream) = incoming {
            handle_connection(stream, &router);
        }
    }

    Ok(())
}
