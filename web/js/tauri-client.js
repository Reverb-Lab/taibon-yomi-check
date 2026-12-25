// tauri-client.js — Phase 2 Tauri v2 デスクトップ版 IPC（プロセス間通信）の安全ラッパーモジュール
// ブラウザ単体（Phase 1 Web 版）では window.__TAURI__ が存在しないため false を返し、静かに Web モードで動作します

/**
 * 現在の実行環境が Tauri デスクトップ（または E2E モック IPC 注入環境）かを安全に判定する。
 * 引数なし → 戻り値: Tauri invoke 関数が利用可能なら true
 */
export function isTauriDesktop() {
  return Boolean(
    typeof window !== "undefined" &&
      window.__TAURI__ &&
      window.__TAURI__.core &&
      typeof window.__TAURI__.core.invoke === "function"
  );
}

/**
 * Tauri IPC コマンドを呼び出す内部ヘルパー（非 Tauri 環境では明示エラーを返す）。
 * cmd: Rust 側コマンド名、args: 引数オブジェクト → 戻り値: Rust 側からの応答 Promise
 */
async function invokeTauri(cmd, args = {}) {
  if (!isTauriDesktop()) {
    throw new Error(`Tauri IPC はデスクトップ版でのみ利用できます (${cmd})`);
  }
  return window.__TAURI__.core.invoke(cmd, args);
}

/**
 * デスクトップ版の利用可能内蔵 TTS エンジン一覧・VOICEVOX 接続状況・辞書総語数を取得する。
 * 引数なし → 戻り値: `{ available_engines, voicevox_http_online, active_default_engine, dict_total_tokens }`
 */
export function getDesktopStatus() {
  return invokeTauri("get_desktop_status");
}

/**
 * 4階層辞書のクライアント一覧・案件一覧を取得する。
 * 引数なし → 戻り値: `{ clients: [{id, name}], projects: [{id, client_id, name}] }`
 */
export function listDictContexts() {
  return invokeTauri("list_dict_contexts");
}

/**
 * 新しいクライアントまたは案件コンテキストを作成する。
 * payload: `{ kind: "client"|"project", name, client_id? }` → 戻り値: 作成レコード
 */
export function createDictContext(payload) {
  return invokeTauri("create_dict_context", payload);
}

/**
 * NDA 案件終了時などに、指定した案件の登録語と案件メタをローカルから一括破棄する。
 * projectId: 破棄対象の案件 ID → 戻り値: 破棄結果
 */
export function purgeProjectDict(projectId) {
  return invokeTauri("purge_project_dict", { project_id: projectId });
}

/**
 * 現在のクライアント・案件文脈で有効なユーザー辞書登録語一覧を取得する。
 * context: `{ client_id?, project_id? }` → 戻り値: 登録語配列
 */
export function listUserDictEntries(context = {}) {
  return invokeTauri("list_user_dict_entries", context);
}

/**
 * 4階層ユーザー辞書へ1語を登録・更新する（固有名詞の共通混入ガードは Rust 側でも二重強制される）。
 * entry: `{ scope, client_id?, project_id?, surface, reading_hiragana, accent_nucleus, is_proper_noun, allow_global_for_proper, note? }`
 * → 戻り値: 保存済みエントリ
 */
export function upsertUserDictEntry(entry) {
  return invokeTauri("upsert_user_dict_entry", entry);
}

/**
 * 指定 ID のユーザー辞書エントリを1件削除する。
 * id: エントリ ID → 戻り値: 削除結果
 */
export function deleteUserDictEntry(id) {
  return invokeTauri("delete_user_dict_entry", { id });
}

/**
 * デスクトップ版ローカル解析（Tier 1+2 辞書＋4階層ユーザー辞書オーバーレイ適用）を実行する。
 * params: `{ text, client_id?, project_id? }` → 戻り値: ScriptAnalysis オブジェクトまたは JSON 文字列
 */
export function analyzeScriptDesktop(params) {
  return invokeTauri("analyze_script_desktop", params);
}

/**
 * デスクトップ版 PDF 抽出（Stage 2B 縦書き列順復元オプション対応）を実行する。
 * params: `{ pdf_bytes: number[], reconstruct_vertical: boolean }` → 戻り値: PdfExtractionResult
 */
export function extractPdfDesktop(params) {
  return invokeTauri("extract_pdf_desktop", params);
}

/**
 * 助詞付き発話の PCM 波形からアクセント核を推定する（入力補助専用・発音採点なし）。
 * Rust 側だけでなく、呼び出し元の JS 側 Float32Array も終了直後に必ずゼロ消去する。
 * float32Pcm: モノラル Float32Array、sampleRate: Hz、wordReadingHiragana: 読み、particleAttached: 助詞付きか
 * → 戻り値: `{ estimated_nucleus, mora_count, moras, accent_category, accented_kana, confidence, pcm_zero_verified }`
 */
export async function registerAccentByVoiceAndWipe(
  float32Pcm,
  sampleRate,
  wordReadingHiragana,
  particleAttached = true
) {
  // 録音データ（メモリ上の音の波）を IPC 送信用配列へ移し、送信直後に両方を 0 で塗り潰して痕跡を消す工程
  const pcmPayload = Array.from(float32Pcm);
  try {
    return await invokeTauri("register_accent_by_voice", {
      pcm: pcmPayload,
      sample_rate: sampleRate,
      word_reading_hiragana: wordReadingHiragana,
      particle_attached: particleAttached,
    });
  } finally {
    if (float32Pcm instanceof Float32Array) {
      float32Pcm.fill(0);
    }
    pcmPayload.fill(0);
  }
}

/**
 * デスクトップ版多段フォールバック TTS（VOICEVOX HTTP → VOICEVOX Core 既定0.65x → Irodori → piper-plus 1.55）で合成する。
 * params: `{ text, engine?, speed_scale?, accent_audit_mode?, two_pass_mode?, accent_overrides? }` → 戻り値: `{ wav_bytes, engine_name, fallback_used }`
 */
export function synthesizeSpeechDesktop(params) {
  return invokeTauri("synthesize_speech_desktop", params);
}
