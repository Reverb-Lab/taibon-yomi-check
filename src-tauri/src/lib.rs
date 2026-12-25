// src-tauri/src/lib.rs — Phase 2 Tauri v2 デスクトップ版の IPC（画面と Rust 本体を繋ぐ専用窓口）全 7 系統を実装するモジュール
// 外部通信・テレメトリは一切行わず、4階層辞書・縦書きPDF復元・声登録PCMゼロ消去・多段フォールバックTTSをローカル完結で提供する

use std::env;
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::State;

use taibon_analyzer::{ScriptAnalysis, TaibonAnalyzer};
use taibon_dict_store::{
    ClientRecord, DictScope, ProjectRecord, PurgeProjectReport, RegisterEntryRequest,
    UserDictEntry, UserDictStore,
};
use taibon_pdf::{PdfExtractOptions, PdfExtractionResult, extract_from_bytes_with_options};
use taibon_pitch::{VoiceAccentRegistration, extract_voice_accent_for_registration};
use taibon_tts::{
    AccentPhraseOverride, ChainFallbackTtsEngine, IrodoriCliEngine, PiperPlusCliEngine,
    SynthRequest, TtsEngine, VoicevoxCoreEngine, VoicevoxHttpEngine, build_phase2_default_engine,
};

/// デスクトップアプリ全体で共有するローカル状態（鍵付きロッカー Mutex で安全に共有する）。
pub struct DesktopState {
    /// 4階層ローカル永続辞書ストア（Unix 0600 パーミッション・アトミック保存）。
    pub dict_store: Mutex<UserDictStore>,
    /// Tier 1+2 辞書を読み込んだ日本語解析エンジン（遅延初期化して起動を速くする）。
    pub analyzer: Mutex<Option<TaibonAnalyzer>>,
    /// 多段自動フォールバック TTS エンジン（VOICEVOX HTTP → VOICEVOX Core → Irodori → Piper 1.55）。
    pub tts_chain: ChainFallbackTtsEngine,
}

impl DesktopState {
    // ローカル保存先の辞書ファイルと既定 TTS チェーンを組み立ててアプリ状態を作る。
    // 引数: dict_path（4階層ユーザー辞書 JSON の保存先パス） → 戻り値: 構築済み DesktopState またはエラー
    pub fn initialize(dict_path: PathBuf) -> Result<Self, String> {
        let store = UserDictStore::open_or_create(&dict_path)
            .map_err(|e| format!("4階層ユーザー辞書の初期化に失敗しました: {e}"))?;
        let analyzer = try_load_local_analyzer().ok();
        let tts_chain = build_phase2_default_engine();
        Ok(Self {
            dict_store: Mutex::new(store),
            analyzer: Mutex::new(analyzer),
            tts_chain,
        })
    }
}

/// `get_desktop_status` の返却構造体（画面上部のステータス表示・エンジン切替 UI に使う）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopStatus {
    /// 利用可能な内蔵・連携 TTS エンジン一覧（S0-1 確定本命 VOICEVOX Core / Irodori / 次点 piper 1.55）。
    pub available_engines: Vec<String>,
    /// ローカル VOICEVOX Engine（http://127.0.0.1:50021）が現在起動中か。
    pub voicevox_http_online: bool,
    /// 現在最優先で選ばれる既定エンジン識別名。
    pub active_default_engine: String,
    /// 読み込み済みのベース辞書語彙数（Tier 1+2 合計、未読込なら 0）。
    pub dict_total_tokens: usize,
}

/// `list_dict_contexts` の返却構造体（クライアント一覧と案件一覧）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictContextsResponse {
    pub clients: Vec<ClientRecord>,
    pub projects: Vec<ProjectRecord>,
}

/// `synthesize_speech_desktop` の返却構造体（WAV バイナリ配列と実際に使われたエンジン名）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopSynthResponse {
    /// 生成された WAV バイト列（JS 側で Uint8Array → Blob URL として即再生する）。
    pub wav_bytes: Vec<u8>,
    /// 実際に音声を生成したエンジン名。
    pub engine_name: String,
    /// 主希望エンジンから下位エンジンへ自動フォールバックが発生したか。
    pub fallback_used: bool,
}

// ============================================================================
// IPC 系統①: デスクトップ状態・エンジン一覧 (`get_desktop_status`)
// ============================================================================

// ローカルで利用可能な TTS エンジン・VOICEVOX 起動状態・読み込み済み辞書語彙数を返す。
// 引数: state（共有アプリ状態） → 戻り値: DesktopStatus
#[tauri::command(rename_all = "snake_case")]
fn get_desktop_status(state: State<'_, DesktopState>) -> Result<DesktopStatus, String> {
    let voicevox_http_online = probe_localhost_port(50_021);
    let mut available_engines = Vec::new();
    if voicevox_http_online {
        available_engines.push("voicevox-http".to_string());
    }
    if VoicevoxCoreEngine::new_default().config().is_available() {
        available_engines.push("voicevox-core".to_string());
    }
    if IrodoriCliEngine::discover_default().is_some() {
        available_engines.push("irodori-v5-cli".to_string());
    }
    if PiperPlusCliEngine::new_default().length_scale() > 0.0 {
        // 次点サブエンジン（length_scale=1.55）は設定上利用可能候補として把握しつつ、実ファイル有無は合成時にフォールバック判定する。
        let piper_cfg = taibon_tts::PiperPlusConfig::default_local();
        if piper_cfg.is_available() {
            available_engines.push("piper-plus-cli".to_string());
        }
    }

    let active_default_engine = available_engines
        .first()
        .cloned()
        .unwrap_or_else(|| "voicevox-core (未配置・要セットアップ)".to_string());

    let dict_total_tokens = state
        .analyzer
        .lock()
        .map_err(|_| "解析エンジンのロック取得に失敗しました".to_string())?
        .as_ref()
        .map(|a| a.total_dict_token_count())
        .unwrap_or(0);

    Ok(DesktopStatus {
        available_engines,
        voicevox_http_online,
        active_default_engine,
        dict_total_tokens,
    })
}

// ============================================================================
// IPC 系統②: クライアント・案件コンテキスト管理＆NDA一括破棄
// ============================================================================

// 登録済みのクライアント一覧と案件一覧を返す。
// 引数: state（共有アプリ状態） → 戻り値: DictContextsResponse
#[tauri::command(rename_all = "snake_case")]
fn list_dict_contexts(state: State<'_, DesktopState>) -> Result<DictContextsResponse, String> {
    let store = state
        .dict_store
        .lock()
        .map_err(|_| "辞書ストアのロック取得に失敗しました".to_string())?;
    Ok(DictContextsResponse {
        clients: store.clients().to_vec(),
        projects: store.projects().to_vec(),
    })
}

// クライアントまたは案件を新規作成して 0600 ローカル JSON へ永続化する。
// 引数: kind（"client" または "project"）, name（表示名）, client_id（案件作成時の親クライアントID） → 戻り値: 作成レコード JSON
#[tauri::command(rename_all = "snake_case")]
fn create_dict_context(
    state: State<'_, DesktopState>,
    kind: String,
    name: String,
    client_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut store = state
        .dict_store
        .lock()
        .map_err(|_| "辞書ストアのロック取得に失敗しました".to_string())?;

    let id = generate_context_id(&kind);
    match kind.trim() {
        "client" => {
            let rec = store
                .upsert_client(&id, &name)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(rec).map_err(|e| e.to_string())
        }
        "project" => {
            let cid = client_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "案件の作成には client_id が必要です".to_string())?;
            let rec = store
                .upsert_project(&id, cid, &name)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(rec).map_err(|e| e.to_string())
        }
        other => Err(format!(
            "kind は \"client\" または \"project\" を指定してください（指定値: {other}）"
        )),
    }
}

// 特定案件の登録語と案件メタを完全に削除する（NDA 終了時の一括破棄機能）。
// 引数: project_id（破棄したい案件ID） → 戻り値: PurgeProjectReport
#[tauri::command(rename_all = "snake_case")]
fn purge_project_dict(
    state: State<'_, DesktopState>,
    project_id: String,
) -> Result<PurgeProjectReport, String> {
    let mut store = state
        .dict_store
        .lock()
        .map_err(|_| "辞書ストアのロック取得に失敗しました".to_string())?;
    store
        .purge_project(&project_id)
        .map_err(|e| e.to_string())
}

// ============================================================================
// IPC 系統③: 4階層ユーザー辞書エントリ CRUD（固有名詞スコープ強制ガード付）
// ============================================================================

// 指定したクライアント・案件に関係するユーザー辞書エントリ一覧を返す。
// 引数: client_id（任意）, project_id（任意） → 戻り値: 条件に該当する UserDictEntry 一覧
#[tauri::command(rename_all = "snake_case")]
fn list_user_dict_entries(
    state: State<'_, DesktopState>,
    client_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<UserDictEntry>, String> {
    let store = state
        .dict_store
        .lock()
        .map_err(|_| "辞書ストアのロック取得に失敗しました".to_string())?;
    let cid = client_id.as_deref().filter(|s| !s.trim().is_empty());
    let pid = project_id.as_deref().filter(|s| !s.trim().is_empty());

    // 共通辞書・指定クライアント辞書・指定案件辞書の3階層に該当するエントリだけ抽出して返す。
    let filtered = store
        .entries()
        .iter()
        .filter(|e| match e.scope {
            DictScope::GlobalUser => true,
            DictScope::Client => cid.is_some() && e.client_id.as_deref() == cid,
            DictScope::Project => pid.is_some() && e.project_id.as_deref() == pid,
        })
        .cloned()
        .collect();
    Ok(filtered)
}

// 4階層ユーザー辞書へ単語を登録・上書きする（固有名詞はデフォルトで案件/クライアントスコープへ強制割当）。
// 引数: scope, client_id, project_id, surface, reading_hiragana, accent_nucleus, is_proper_noun, allow_global_for_proper, note → 戻り値: UserDictEntry
#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
fn upsert_user_dict_entry(
    state: State<'_, DesktopState>,
    scope: Option<String>,
    client_id: Option<String>,
    project_id: Option<String>,
    surface: String,
    reading_hiragana: String,
    accent_nucleus: u8,
    is_proper_noun: bool,
    allow_global_for_proper: Option<bool>,
    note: Option<String>,
) -> Result<UserDictEntry, String> {
    let parsed_scope = match scope.as_deref().map(str::trim) {
        None | Some("") | Some("auto") => None,
        Some("project") => Some(DictScope::Project),
        Some("client") => Some(DictScope::Client),
        Some("global_user") | Some("global") => Some(DictScope::GlobalUser),
        Some(other) => return Err(format!("不正な辞書スコープです: {other}")),
    };

    let req = RegisterEntryRequest {
        scope: parsed_scope,
        client_id,
        project_id,
        surface,
        reading_hiragana,
        accent_nucleus,
        is_proper_noun,
        allow_global_for_proper: allow_global_for_proper.unwrap_or(false),
        note,
    };

    let mut store = state
        .dict_store
        .lock()
        .map_err(|_| "辞書ストアのロック取得に失敗しました".to_string())?;
    store.register_entry(req).map_err(|e| e.to_string())
}

// ユーザー辞書から指定 ID の単語エントリを 1 件削除する。
// 引数: id（エントリID） → 戻り値: 削除できたら true
#[tauri::command(rename_all = "snake_case")]
fn delete_user_dict_entry(
    state: State<'_, DesktopState>,
    id: String,
) -> Result<bool, String> {
    let mut store = state
        .dict_store
        .lock()
        .map_err(|_| "辞書ストアのロック取得に失敗しました".to_string())?;
    store.delete_entry(&id).map_err(|e| e.to_string())
}

// ============================================================================
// IPC 系統④: 台本解析（Tier 1+2 辞書＋4階層ユーザー辞書オーバーレイ適用）
// ============================================================================

// 台本テキストを解析し、現在のクライアント・案件に有効な4階層辞書オーバーレイを適用した ScriptAnalysis を返す。
// 引数: text（台本本文）, client_id（任意）, project_id（任意） → 戻り値: ScriptAnalysis
#[tauri::command(rename_all = "snake_case")]
fn analyze_script_desktop(
    state: State<'_, DesktopState>,
    text: String,
    client_id: Option<String>,
    project_id: Option<String>,
) -> Result<ScriptAnalysis, String> {
    let overlays = {
        let store = state
            .dict_store
            .lock()
            .map_err(|_| "辞書ストアのロック取得に失敗しました".to_string())?;
        store.resolve_effective_overlays(
            client_id.as_deref().filter(|s| !s.trim().is_empty()),
            project_id.as_deref().filter(|s| !s.trim().is_empty()),
        )
    };

    // ベース辞書が未ロードであればここで遅延ロードを試みる。
    let mut guard = state
        .analyzer
        .lock()
        .map_err(|_| "解析エンジンのロック取得に失敗しました".to_string())?;
    if guard.is_none() {
        *guard = Some(try_load_local_analyzer()?);
    }
    let analyzer = guard.as_ref().expect("直前で Some を格納済");
    Ok(analyzer.analyze_script_with_user_dict(&text, &overlays))
}

// ============================================================================
// IPC 系統⑤: ローカル PDF テキスト抽出（Stage 2B 縦書き列順復元オプション対応）
// ============================================================================

// PDF バイト列をローカル抽出し、`reconstruct_vertical == true` なら縦書き PDF の右→左列順復元を実行する。
// 引数: pdf_bytes（PDF生バイト配列）, reconstruct_vertical（縦書き列順復元を有効にするか） → 戻り値: PdfExtractionResult
#[tauri::command(rename_all = "snake_case")]
fn extract_pdf_desktop(
    pdf_bytes: Vec<u8>,
    reconstruct_vertical: bool,
) -> Result<PdfExtractionResult, String> {
    let opts = PdfExtractOptions {
        reconstruct_vertical,
    };
    Ok(extract_from_bytes_with_options(&pdf_bytes, opts))
}

// ============================================================================
// IPC 系統⑥: 助詞付き声登録（入力補助専用・PCM 即時揮発ゼロ消去・採点なし）
// ============================================================================

// フロントから受け取ったモノラル PCM 波形からアクセント核位置を抽出し、Rust 側バッファを揮発ゼロ消去してから返す。
// ディスクへの書き出しは一切行わず、発音採点スコアも存在しない（演者本人のアクセント入力補助専用）。
// 引数: pcm（モノラル波形）, sample_rate（周波数 Hz）, word_reading_hiragana（読み仮名）, particle_attached（助詞付きか） → 戻り値: VoiceAccentRegistration
#[tauri::command(rename_all = "snake_case")]
fn register_accent_by_voice(
    mut pcm: Vec<f32>,
    sample_rate: u32,
    word_reading_hiragana: String,
    particle_attached: bool,
) -> Result<VoiceAccentRegistration, String> {
    // taibon-pitch 内部の analyze_and_wipe により正常・エラー問わず全ビット 0x00 へ揮発上書き消去される。
    extract_voice_accent_for_registration(
        &mut pcm,
        sample_rate,
        &word_reading_hiragana,
        particle_attached,
    )
}

// ============================================================================
// IPC 系統⑦: デスクトップ多段フォールバック TTS 合成
// ============================================================================

// 指定エンジン（省略時は VOICEVOX HTTP → VOICEVOX Core → Irodori → Piper 1.55 の自動フォールバック）で WAV を合成する。
// 省略時はアクセント精査スロー韻律（speed_scale=0.65, accent_audit_mode=true, two_pass_mode=false）を既定適用する。
// 引数: text, engine（任意）, accent_overrides（任意）, speed_scale（既定0.65）, accent_audit_mode（既定true）, two_pass_mode（既定false） → 戻り値: DesktopSynthResponse
#[tauri::command(rename_all = "snake_case")]
fn synthesize_speech_desktop(
    state: State<'_, DesktopState>,
    text: String,
    engine: Option<String>,
    accent_overrides: Option<Vec<AccentPhraseOverride>>,
    speed_scale: Option<f32>,
    accent_audit_mode: Option<bool>,
    two_pass_mode: Option<bool>,
) -> Result<DesktopSynthResponse, String> {
    let mut req = SynthRequest::new(text)
        .with_speed_scale(speed_scale.unwrap_or(taibon_tts::DEFAULT_AUDIT_SPEED_SCALE))
        .with_accent_audit_mode(accent_audit_mode.unwrap_or(true))
        .with_two_pass_mode(two_pass_mode.unwrap_or(false));
    if let Some(ov) = accent_overrides {
        req.accent_overrides = ov;
    }

    // 明示的に特定エンジンが指定された場合でも、未起動/未配置時は安全に既定チェーンへフォールバックする。
    let requested = engine.as_deref().map(str::trim).unwrap_or("auto");
    let primary_names = state.tts_chain.engine_names();
    let expected_top = primary_names.first().copied().unwrap_or("voicevox-http");

    let audio = match requested {
        "voicevox-http" => VoicevoxHttpEngine::new_default()
            .synthesize(&req)
            .or_else(|_| state.tts_chain.synthesize(&req)),
        "voicevox-core" => VoicevoxCoreEngine::new_default()
            .synthesize(&req)
            .or_else(|_| state.tts_chain.synthesize(&req)),
        "piper-plus-cli" => PiperPlusCliEngine::new_default()
            .synthesize(&req)
            .or_else(|_| state.tts_chain.synthesize(&req)),
        _ => state.tts_chain.synthesize(&req),
    }
    .map_err(|e| e.to_string())?;

    let fallback_used = if requested == "auto" || requested.is_empty() {
        audio.engine_name != expected_top
    } else {
        audio.engine_name != requested
    };

    Ok(DesktopSynthResponse {
        wav_bytes: audio.wav_bytes,
        engine_name: audio.engine_name,
        fallback_used,
    })
}

// ============================================================================
// 内部ユーティリティ（ローカル辞書パス解決・ループバックポート確認・アプリ起動）
// ============================================================================

// リポジトリ同梱またはアプリデータ配置の Tier 1 / Tier 2 辞書を探して TaibonAnalyzer を構築する。
// 引数: なし → 戻り値: 構築済み TaibonAnalyzer またはエラー文字列
fn try_load_local_analyzer() -> Result<TaibonAnalyzer, String> {
    let candidates = candidate_dict_dirs();
    let tier1_path = candidates
        .iter()
        .map(|d| d.join("tier1_naist_jdic.bin"))
        .find(|p| p.is_file())
        .ok_or_else(|| "Tier 1 辞書 (tier1_naist_jdic.bin) がローカルに見つかりません".to_string())?;

    let tier1_bytes =
        fs::read(&tier1_path).map_err(|e| format!("Tier 1 辞書の読み込み失敗: {e}"))?;
    let mut analyzer = TaibonAnalyzer::from_dict_bytes(&tier1_bytes)?;

    // Tier 2 長尾辞書（SudachiDict 統合版）が存在すれば併せて読み込む（無ければ Tier 1 のみで継続）。
    if let Some(tier2_path) = candidates
        .iter()
        .map(|d| d.join("tier2_sudachi_longtail.bin"))
        .find(|p| p.is_file())
    {
        if let Ok(tier2_bytes) = fs::read(&tier2_path) {
            let _ = analyzer.load_tier2(&tier2_bytes);
        }
    }

    Ok(analyzer)
}

// 辞書バイナリ探索候補ディレクトリ一覧を返す（開発実行・バンドル実行の両方に対応）。
// 引数: なし → 戻り値: 探索順の PathBuf ベクタ
fn candidate_dict_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        dirs.push(cwd.join("web/pkg"));
        dirs.push(cwd.join("../web/pkg"));
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("resources"));
            dirs.push(parent.join("../Resources"));
        }
    }
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".cache/taibon-yomi-check/dicts"));
    }
    dirs
}

// 127.0.0.1 上の指定ポートへ極短時間（150ms）で TCP 接続できるかだけ確認する（外部送信ゼロ）。
// 引数: port（ローカルポート番号） → 戻り値: 接続できれば true
fn probe_localhost_port(port: u16) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_ok()
}

// クライアント・案件用の衝突しにくいローカル ID を生成する。
// 引数: prefix（"client" または "project"） → 戻り値: 一意な識別子文字列
fn generate_context_id(prefix: &str) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{nanos}")
}

// 4階層ユーザー辞書の既定保存先パス（`~/.config/taibon-yomi-check/user_dict.json`）を返す。
// 引数: なし → 戻り値: ローカル辞書ファイルパス
fn default_user_dict_path() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config/taibon-yomi-check/user_dict.json")
}

// Tauri v2 アプリ本体を起動し、全 7 系統の IPC コマンドを登録する。
// 引数: なし → 戻り値: なし（アプリ終了までイベントループを実行）
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = DesktopState::initialize(default_user_dict_path())
        .expect("台本読みチェック デスクトップ状態の初期化に失敗しました");

    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            get_desktop_status,
            list_dict_contexts,
            create_dict_context,
            purge_project_dict,
            list_user_dict_entries,
            upsert_user_dict_entry,
            delete_user_dict_entry,
            analyze_script_desktop,
            extract_pdf_desktop,
            register_accent_by_voice,
            synthesize_speech_desktop,
        ])
        .run(tauri::generate_context!())
        .expect("台本読みチェック Tauri アプリの起動中にエラーが発生しました");
}

#[cfg(test)]
mod tests {
    use super::*;

    // 声登録 IPC 関数がエラー時でも PCM バッファを全要素ゼロ消去することを確認する。
    #[test]
    fn register_accent_ipc_wipes_pcm_even_on_short_error() {
        let mut pcm = vec![0.42f32; 128];
        let res = extract_voice_accent_for_registration(&mut pcm, 24_000, "はし", true);
        assert!(res.is_err());
        assert!(pcm.iter().all(|&s| s.to_bits() == 0));
    }

    // PDF 抽出 IPC 関数が空バイト入力でパニックせず EncryptedOrCorrupt を返すことを確認する。
    #[test]
    fn extract_pdf_ipc_handles_empty_input_safely() {
        let res = extract_pdf_desktop(Vec::new(), true).unwrap();
        assert!(res.manual_paste_recommended);
    }

    // DesktopState が一時パス上で 4階層辞書ストアと多段 TTS チェーンを安全に初期化できることを確認する。
    #[test]
    fn desktop_state_initializes_with_temp_dict_and_tts_chain() {
        let tmp = env::temp_dir().join(format!("taibon-desktop-state-{}.json", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let state = DesktopState::initialize(tmp.clone()).unwrap();
        let names = state.tts_chain.engine_names();
        assert_eq!(names[0], "voicevox-http");
        assert_eq!(names[1], "voicevox-core");
        assert_eq!(*names.last().unwrap(), "piper-plus-cli");
        let _ = fs::remove_file(&tmp);
    }
}
