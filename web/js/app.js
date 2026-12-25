// app.js — 台本読みチェック Phase 1 Web 版のメイン制御モジュール
// 統合 Wasm（形態素・アクセント解析＋横書き PDF 抽出）と Web Speech API 再生ループを完全ローカルで繋ぎます

import initWasm, {
  WasmTaibonAnalyzer,
  recompute_phrase_wasm,
  extract_pdf_wasm,
} from "../pkg/taibon_wasm.js";
import { getSampleScriptText, getLongTailScriptText } from "./sample-data.js";
import { initRecorderTab, encodeWav16BitMono, wipeFloat32Buffer } from "./recorder.js";
import {
  isTauriDesktop,
  getDesktopStatus,
  listDictContexts,
  createDictContext,
  purgeProjectDict,
  listUserDictEntries,
  upsertUserDictEntry,
  deleteUserDictEntry,
  analyzeScriptDesktop,
  extractPdfDesktop,
  registerAccentByVoiceAndWipe,
  synthesizeSpeechDesktop,
} from "./tauri-client.js";

// ローカル高音質 TTS ブリッジの接続先（127.0.0.1 固定・外部インターネットへは一切通信しない）
const LOCAL_TTS_BRIDGE_URL = "http://127.0.0.1:50080";
const BRIDGE_VOICE_VALUE = "__local_tts_bridge__";
const DESKTOP_TTS_VOICE_VALUE = "__desktop_tts__";

// 画面の主要部品（DOM: HTML 構造を操作するための窓口）をまとめて参照する
const dom = {
  rootHtml: document.documentElement,
  btnThemeToggle: document.getElementById("btn-theme-toggle"),
  appModePill: document.getElementById("app-mode-pill"),
  wasmStatusPill: document.getElementById("wasm-status-pill"),
  bridgeStatusPill: document.getElementById("bridge-status-pill"),
  storageModePill: document.getElementById("storage-mode-pill"),
  tabScriptBtn: document.getElementById("tab-script-btn"),
  tabRecorderBtn: document.getElementById("tab-recorder-btn"),
  panelScript: document.getElementById("panel-script"),
  panelRecorder: document.getElementById("panel-recorder"),

  // Phase 2 デスクトップ 4階層辞書コントロール
  desktopDictBar: document.getElementById("desktop-dict-bar"),
  clientSelect: document.getElementById("client-select"),
  projectSelect: document.getElementById("project-select"),
  desktopTtsEngineSelect: document.getElementById("desktop-tts-engine-select"),
  btnAddClient: document.getElementById("btn-add-client"),
  btnAddProject: document.getElementById("btn-add-project"),
  contextCreateRow: document.getElementById("context-create-row"),
  contextCreateInput: document.getElementById("context-create-input"),
  btnContextCreateSave: document.getElementById("btn-context-create-save"),
  btnContextCreateCancel: document.getElementById("btn-context-create-cancel"),
  desktopDictCount: document.getElementById("desktop-dict-count"),
  btnOpenDictDrawer: document.getElementById("btn-open-dict-drawer"),
  btnPurgeProject: document.getElementById("btn-purge-project"),
  desktopDictFeedback: document.getElementById("desktop-dict-feedback"),
  dictDrawerBackdrop: document.getElementById("dict-drawer-backdrop"),
  btnCloseDictDrawer: document.getElementById("btn-close-dict-drawer"),
  dictDrawerList: document.getElementById("dict-drawer-list"),

  scriptInput: document.getElementById("script-input"),
  btnSampleDemo: document.getElementById("btn-sample-demo"),
  btnLongtailDemo: document.getElementById("btn-longtail-demo"),
  btnAnalyze: document.getElementById("btn-analyze"),
  btnClearInput: document.getElementById("btn-clear-input"),
  analyzeTimingLabel: document.getElementById("analyze-timing-label"),

  pdfDropzone: document.getElementById("pdf-dropzone"),
  pdfFileInput: document.getElementById("pdf-file-input"),
  verticalPdfToggleWrap: document.getElementById("vertical-pdf-toggle-wrap"),
  verticalPdfToggle: document.getElementById("vertical-pdf-toggle"),
  pdfStatusText: document.getElementById("pdf-status-text"),
  pdfWarningBanner: document.getElementById("pdf-warning-banner"),
  pdfWarningTitle: document.getElementById("pdf-warning-title"),
  pdfWarningMessage: document.getElementById("pdf-warning-message"),
  btnFocusPaste: document.getElementById("btn-focus-paste"),

  btnPlayAll: document.getElementById("btn-play-all"),
  btnStopSpeech: document.getElementById("btn-stop-speech"),
  voiceSelect: document.getElementById("voice-select"),
  speechRate: document.getElementById("speech-rate"),
  speechRateValue: document.getElementById("speech-rate-value"),
  ratePresetButtons: Array.from(document.querySelectorAll(".rate-preset-btn")),
  accentAuditPauseToggle: document.getElementById("accent-audit-pause-toggle"),
  twoPassModeToggle: document.getElementById("two-pass-mode-toggle"),
  speechLatencyBadge: document.getElementById("speech-latency-badge"),
  speechStateLabel: document.getElementById("speech-state-label"),
  speechKanaPreview: document.getElementById("speech-kana-preview"),

  filterButtons: Array.from(document.querySelectorAll(".filter-chip")),
  countAll: document.getElementById("count-all"),
  countReview: document.getElementById("count-review"),
  countProper: document.getElementById("count-proper"),
  countReading: document.getElementById("count-reading"),
  countAccent: document.getElementById("count-accent"),
  btnCopyReview: document.getElementById("btn-copy-review"),
  copyFeedback: document.getElementById("copy-feedback"),
  sentencesContainer: document.getElementById("sentences-container"),

  // タップ修正モーダル
  modalBackdrop: document.getElementById("edit-modal-backdrop"),
  modalTitle: document.getElementById("edit-modal-title"),
  modalFlagPill: document.getElementById("edit-modal-flag-pill"),
  modalNote: document.getElementById("edit-modal-note"),
  candidatesSection: document.getElementById("edit-candidates-section"),
  candidatesList: document.getElementById("edit-candidates-list"),
  editKanaInput: document.getElementById("edit-kana-input"),
  editMoraPicker: document.getElementById("edit-mora-picker"),
  editAccentSummary: document.getElementById("edit-accent-summary"),
  btnModalAudition: document.getElementById("btn-modal-audition"),
  btnModalAuditionGa: document.getElementById("btn-modal-audition-ga"),
  btnVoiceRegister: document.getElementById("btn-voice-register"),
  voiceRegisterPanel: document.getElementById("voice-register-panel"),
  voiceRegisterStatus: document.getElementById("voice-register-status"),
  editDesktopScopeSection: document.getElementById("edit-desktop-scope-section"),
  editScopeSelect: document.getElementById("edit-scope-select"),
  properGlobalConfirmWrap: document.getElementById("proper-global-confirm-wrap"),
  properGlobalConfirmCheckbox: document.getElementById("proper-global-confirm-checkbox"),
  editScopeWarning: document.getElementById("edit-scope-warning"),
  editConfirmedCheckbox: document.getElementById("edit-confirmed-checkbox"),
  modalPhaseFootnote: document.getElementById("modal-phase-footnote"),
  btnCloseModal: document.getElementById("btn-close-modal"),
  btnCancelModal: document.getElementById("btn-cancel-modal"),
  btnSaveModal: document.getElementById("btn-save-modal"),

  // 20語録音補助タブ
  recorderProgressPill: document.getElementById("recorder-progress-pill"),
  recorderStatusText: document.getElementById("recorder-status-text"),
  recorderWordGrid: document.getElementById("recorder-word-grid"),
  btnWipeAllRecordings: document.getElementById("btn-wipe-all-recordings"),
};

// アプリ全体で共有するメモリ内状態（台本本文はブラウザ外やストレージへ保存しない）
const appState = {
  wasmReady: false,
  tier2Ready: false,
  tier2AddedCount: 0,
  analyzer: null,
  dictTokenCount: 0,
  totalDictTokenCount: 0,
  analysis: null, // ScriptAnalysis（句ごとに confirmed / userEdited メタ情報を追加保持）
  activeFilter: "all",
  theme: "light",
  voices: [],
  userSelectedVoice: false,
  desktop: {
    enabled: false,
    status: null,
    clients: [],
    projects: [],
    selectedClientId: "",
    selectedProjectId: "",
    entries: [],
    creatingKind: null,
  },
  bridge: {
    probed: false,
    available: false,
    engineName: "",
    activeAudio: null,
    activeAudioUrl: null,
  },
  speech: {
    playingAll: false,
    currentSentenceIdx: -1,
    lastLatencyMs: null,
    lastUtteranceText: "",
    lastEngineUsed: "web-speech",
    twoPassTimerId: null,
    speechRunToken: 0,
    records: [],
  },
  modal: {
    sentenceIdx: -1,
    phraseIdx: -1,
    draftKana: "",
    draftNucleus: 0,
    draftRecomputed: null,
    isProperNoun: false,
  },
  lastCopiedReviewText: "",
  lastPdfResult: null,
};

/**
 * ライト（Iridescent Liquid Glass）とダーク（Obsidian Micro-Glass）のテーマを切り替える。
 * nextTheme: "light" または "dark" → 戻り値: なし
 */
function applyTheme(nextTheme) {
  appState.theme = nextTheme === "dark" ? "dark" : "light";
  dom.rootHtml.setAttribute("data-theme", appState.theme);
  dom.btnThemeToggle.textContent =
    appState.theme === "dark" ? "☀ ライトへ切替" : "🌙 ダークへ切替";
}

/**
 * 画面上部タブ（台本チェック ／ 20語録音補助）を切り替える。
 * tabName: "script" または "recorder" → 戻り値: なし
 */
function switchTab(tabName) {
  const isScript = tabName === "script";
  dom.panelScript.classList.toggle("is-hidden", !isScript);
  dom.panelRecorder.classList.toggle("is-hidden", isScript);
  dom.tabScriptBtn.classList.toggle("is-active", isScript);
  dom.tabRecorderBtn.classList.toggle("is-active", !isScript);
  dom.tabScriptBtn.setAttribute("aria-selected", String(isScript));
  dom.tabRecorderBtn.setAttribute("aria-selected", String(!isScript));
}

/**
 * 指定された音声が日本語（ja / ja-JP）かどうかを判定する。
 * voice: SpeechSynthesisVoice → 戻り値: 日本語なら true
 */
function isJapaneseVoice(voice) {
  const lang = (voice.lang || "").toLowerCase();
  return lang === "ja" || lang.startsWith("ja-") || lang.startsWith("ja_");
}

/**
 * プライバシー保護のためローカル完結（localService === true）の日本語音声を最優先で選ぶ。
 * voices: 利用可能音声一覧 → 戻り値: 選択インデックス（無ければ -1）
 */
function pickPreferredVoiceIndex(voices) {
  if (voices.length === 0) {
    return -1;
  }
  const preferredLocal = ["kyoko", "otoya", "o-ren", "hattori", "haruka", "ayumi", "ichiro"];
  for (const name of preferredLocal) {
    const idx = voices.findIndex(
      (v) => v.localService && isJapaneseVoice(v) && (v.name || "").toLowerCase().includes(name)
    );
    if (idx !== -1) {
      return idx;
    }
  }
  const firstLocalJa = voices.findIndex((v) => v.localService && isJapaneseVoice(v));
  if (firstLocalJa !== -1) {
    return firstLocalJa;
  }
  const firstJa = voices.findIndex((v) => isJapaneseVoice(v));
  return firstJa !== -1 ? firstJa : 0;
}

/**
 * Web Speech API（ブラウザ内蔵の音声合成機能）の音声リストを取得しセレクト欄へ反映する。
 * 引数なし → 戻り値: 見つかった音声数
 */
function refreshVoices() {
  const prevVal = dom.voiceSelect.value;
  const frag = document.createDocumentFragment();

  // Phase 2 デスクトップモード時は内蔵多段フォールバック TTS を最優先選択肢として先頭に追加する
  if (appState.desktop.enabled) {
    const deskOpt = document.createElement("option");
    deskOpt.value = DESKTOP_TTS_VOICE_VALUE;
    const defEng = appState.desktop.status?.active_default_engine || "VOICEVOX Core / 自動フォールバック";
    deskOpt.textContent = `デスクトップ内蔵 TTS（${defEng}）`;
    frag.appendChild(deskOpt);
  }

  // ローカル高音質ブリッジが起動していれば、音声リストの先頭に選択肢を追加する
  if (appState.bridge.available) {
    const bridgeOpt = document.createElement("option");
    bridgeOpt.value = BRIDGE_VOICE_VALUE;
    const engineSuffix = appState.bridge.engineName ? ` - ${appState.bridge.engineName}` : "";
    bridgeOpt.textContent = `ローカル高音質（Irodori-TTS v5 / VOICEVOX${engineSuffix}）`;
    frag.appendChild(bridgeOpt);
  }

  if (!("speechSynthesis" in window)) {
    if (!appState.bridge.available) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "音声読み上げ非対応ブラウザ";
      frag.appendChild(opt);
    }
    dom.voiceSelect.replaceChildren(frag);
    return 0;
  }

  const voices = window.speechSynthesis.getVoices() || [];
  appState.voices = voices;

  if (voices.length === 0 && !appState.bridge.available) {
    const opt = document.createElement("option");
    opt.value = "";
    opt.textContent = "音声を読み込み中...";
    frag.appendChild(opt);
  } else {
    voices.forEach((voice, idx) => {
      const opt = document.createElement("option");
      opt.value = String(idx);
      const localTag = voice.localService ? "ローカル" : "ネットワーク";
      opt.textContent = `${voice.name} [${voice.lang}] (${localTag})`;
      frag.appendChild(opt);
    });
  }
  dom.voiceSelect.replaceChildren(frag);

  // ユーザーが明示的に音声を切り替えた場合のみその選択を維持し、それ以外はデスクトップ内蔵→日本語ローカル音声を優先する
  if (appState.userSelectedVoice) {
    if (prevVal === DESKTOP_TTS_VOICE_VALUE && appState.desktop.enabled) {
      dom.voiceSelect.value = DESKTOP_TTS_VOICE_VALUE;
      return voices.length;
    }
    if (prevVal === BRIDGE_VOICE_VALUE && appState.bridge.available) {
      dom.voiceSelect.value = BRIDGE_VOICE_VALUE;
      return voices.length;
    }
    const prevIdx = Number(prevVal);
    if (prevVal !== "" && Number.isInteger(prevIdx) && prevIdx >= 0 && prevIdx < voices.length) {
      dom.voiceSelect.value = prevVal;
      return voices.length;
    }
  }

  if (appState.desktop.enabled) {
    dom.voiceSelect.value = DESKTOP_TTS_VOICE_VALUE;
  } else if (voices.length > 0) {
    const best = pickPreferredVoiceIndex(voices);
    if (best >= 0) {
      dom.voiceSelect.value = String(best);
    }
  } else if (appState.bridge.available) {
    dom.voiceSelect.value = BRIDGE_VOICE_VALUE;
  }
  return voices.length;
}

/**
 * ローカル高音質 TTS ブリッジ（127.0.0.1:50080/health）を 500ms タイムアウトで静かに確認する。
 * 未起動でもエラー画面やコンソール赤エラーを出さず、Web Speech API のまま継続する。
 * baseUrl: 接続先 URL（既定は LOCAL_TTS_BRIDGE_URL） → 戻り値: 利用可能なら true
 */
async function probeLocalTtsBridge(baseUrl = LOCAL_TTS_BRIDGE_URL) {
  appState.bridge.probed = true;
  // 公開 HTTPS サイト上ではローカル HTTP への自動プローブを控え、ローカル実行時のみ静かに確認する
  const host = window.location.hostname;
  if (host !== "127.0.0.1" && host !== "localhost") {
    return false;
  }

  const controller = new AbortController();
  const timerId = window.setTimeout(() => controller.abort(), 500);
  try {
    const resp = await fetch(`${baseUrl}/health`, {
      method: "GET",
      signal: controller.signal,
    });
    window.clearTimeout(timerId);
    if (!resp.ok) {
      return false;
    }
    const info = await resp.json().catch(() => ({}));
    appState.bridge.available = true;
    appState.bridge.engineName =
      info.engine || info.active_engine || (Array.isArray(info.engines) ? info.engines.join("/") : "local");
    dom.bridgeStatusPill.textContent = `✨ ローカル高音質ブリッジ接続済（${appState.bridge.engineName}）`;
    refreshVoices();
    return true;
  } catch {
    window.clearTimeout(timerId);
    appState.bridge.available = false;
    return false;
  }
}

/**
 * ローカルブリッジ経由で再生中の Audio 要素と一時 Blob URL を即座に停止・解放する。
 * 引数なし → 戻り値: なし
 */
function stopBridgeAudio() {
  if (appState.bridge.activeAudio) {
    try {
      appState.bridge.activeAudio.pause();
      appState.bridge.activeAudio.currentTime = 0;
    } catch {
      // 再生停止時の例外は無視する
    }
    appState.bridge.activeAudio = null;
  }
  if (appState.bridge.activeAudioUrl) {
    URL.revokeObjectURL(appState.bridge.activeAudioUrl);
    appState.bridge.activeAudioUrl = null;
  }
}

/**
 * ページ起動時に音声リストを事前ウォームアップする（voiceschanged と短時間リトライ両対応）。
 * 引数なし → 戻り値: なし
 */
function warmupSpeechSynthesis() {
  if (!("speechSynthesis" in window)) {
    return;
  }
  refreshVoices();
  window.speechSynthesis.addEventListener("voiceschanged", refreshVoices);
  let tries = 0;
  const timer = window.setInterval(() => {
    tries += 1;
    if (refreshVoices() > 0 || tries >= 10) {
      window.clearInterval(timer);
    }
  }, 150);
}

/**
 * すべての再生キューを cancel() で即座に止め、ハイライト表示を解除する。
 * 引数なし → 戻り値: なし
 */
function stopSpeechPlayback() {
  appState.speech.playingAll = false;
  appState.speech.currentSentenceIdx = -1;
  // 2回読み（Pass 2）の待機タイマーが残っていれば必ず解除し、停止後に2回目が暴発しないようにする
  appState.speech.speechRunToken += 1;
  if (appState.speech.twoPassTimerId !== null) {
    window.clearTimeout(appState.speech.twoPassTimerId);
    appState.speech.twoPassTimerId = null;
  }
  stopBridgeAudio();
  if ("speechSynthesis" in window) {
    window.speechSynthesis.cancel();
  }
  dom.speechStateLabel.textContent = "停止しました";
  highlightSpeakingSentence(-1);
}

/**
 * 現在読み上げ中の行カードだけに枠線ハイライトを付ける。
 * sentenceIdx: 発声中の行インデックス（-1 なら全解除） → 戻り値: なし
 */
function highlightSpeakingSentence(sentenceIdx) {
  const cards = dom.sentencesContainer.querySelectorAll(".sentence-card");
  cards.forEach((card) => {
    const idx = Number(card.getAttribute("data-sentence-idx"));
    card.classList.toggle("is-speaking", idx === sentenceIdx);
  });
}

/**
 * Phase 2 Tauri デスクトップ内蔵 TTS（VOICEVOX HTTP → VOICEVOX Core 0.65x → Irodori → piper-plus 1.55）で合成再生する。
 * speed_scale・accent_audit_mode・two_pass_mode をバックエンドへ直接渡し、audio.playbackRate は 1.0 固定でピッチ歪みを防ぐ。
 * cleanKana: 再生用かな文字列、options: 再生オプション、tClick: クリック時刻、effectiveRate: 話速、auditPause: 句間ポーズ有効か、twoPass: 2回読み有効か → 戻り値: なし
 */
async function speakViaDesktopTts(cleanKana, options, tClick, effectiveRate, auditPause, twoPass) {
  stopBridgeAudio();
  if (appState.speech.twoPassTimerId !== null) {
    window.clearTimeout(appState.speech.twoPassTimerId);
    appState.speech.twoPassTimerId = null;
  }
  if ("speechSynthesis" in window) {
    window.speechSynthesis.cancel();
  }

  appState.speech.lastUtteranceText = cleanKana;
  appState.speech.lastEngineUsed = "desktop-tts";
  dom.speechKanaPreview.textContent = `再生かな: ${cleanKana}`;
  dom.speechStateLabel.textContent = `${options.label || "再生"} をデスクトップ内蔵 TTS で合成中...`;

  if (typeof options.sentenceIdx === "number") {
    appState.speech.currentSentenceIdx = options.sentenceIdx;
    highlightSpeakingSentence(options.sentenceIdx);
  }

  try {
    const engineChoice = dom.desktopTtsEngineSelect?.value || "auto";
    const res = await synthesizeSpeechDesktop({
      text: cleanKana,
      engine: engineChoice === "auto" ? undefined : engineChoice,
      speed_scale: effectiveRate,
      accent_audit_mode: auditPause,
      two_pass_mode: twoPass,
      accent_overrides: options.accentOverrides || [],
    });
    const wavBytes = new Uint8Array(res.wav_bytes || []);
    const wavBlob = new Blob([wavBytes], { type: "audio/wav" });
    const url = URL.createObjectURL(wavBlob);
    const audio = new Audio(url);
    // バックエンド側でネイティブ韻律生成済みのため、ブラウザ側の時間伸縮（playbackRate）は 1.0 に固定する
    audio.playbackRate = 1.0;
    appState.bridge.activeAudio = audio;
    appState.bridge.activeAudioUrl = url;

    const latency = performance.now() - tClick;
    appState.speech.lastLatencyMs = latency;
    const engineLabel = res.engine_name || "desktop-tts";
    dom.speechLatencyBadge.textContent = `応答遅延: ${latency.toFixed(1)} ms (${engineLabel})`;
    dom.speechStateLabel.textContent = `${options.label || "再生"} 発声中 (${engineLabel})`;

    audio.onended = () => {
      stopBridgeAudio();
      dom.speechStateLabel.textContent = `${options.label || "再生"} 完了`;
      if (typeof options.onFinished === "function") {
        options.onFinished();
      } else if (!appState.speech.playingAll) {
        highlightSpeakingSentence(-1);
      }
    };
    audio.onerror = () => {
      stopBridgeAudio();
    };
    await audio.play().catch(() => {});
  } catch {
    speakViaWebSpeech(cleanKana, options, performance.now(), effectiveRate, auditPause, twoPass);
  }
}

/**
 * ローカル高音質 TTS ブリッジ（POST 127.0.0.1:50080/synthesize）で WAV を取得して再生する。
 * speed_scale・accent_audit_mode・two_pass_mode を送信し、audio.playbackRate は 1.0 に固定する。
 * cleanKana: 再生用かな文字列、options: 再生オプション、tClick: クリック時刻、effectiveRate: 話速、auditPause: 句間ポーズ有効か、twoPass: 2回読み有効か → 戻り値: なし
 */
async function speakViaLocalBridge(cleanKana, options, tClick, effectiveRate, auditPause, twoPass) {
  stopBridgeAudio();
  if (appState.speech.twoPassTimerId !== null) {
    window.clearTimeout(appState.speech.twoPassTimerId);
    appState.speech.twoPassTimerId = null;
  }
  if ("speechSynthesis" in window) {
    window.speechSynthesis.cancel();
  }

  appState.speech.lastUtteranceText = cleanKana;
  appState.speech.lastEngineUsed = "local-bridge";
  dom.speechKanaPreview.textContent = `再生かな: ${cleanKana}`;
  dom.speechStateLabel.textContent = `${options.label || "再生"} をローカル高音質合成中...`;

  if (typeof options.sentenceIdx === "number") {
    appState.speech.currentSentenceIdx = options.sentenceIdx;
    highlightSpeakingSentence(options.sentenceIdx);
  }

  try {
    const resp = await fetch(`${LOCAL_TTS_BRIDGE_URL}/synthesize`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        text: cleanKana,
        engine: "auto",
        style: "落ち着いた聞き取りやすい自然な声。",
        speed_scale: effectiveRate,
        accent_audit_mode: auditPause,
        two_pass_mode: twoPass,
        accent_overrides: options.accentOverrides || [],
      }),
    });
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status}`);
    }
    const wavBlob = await resp.blob();
    const url = URL.createObjectURL(wavBlob);
    const audio = new Audio(url);
    audio.playbackRate = 1.0;
    appState.bridge.activeAudio = audio;
    appState.bridge.activeAudioUrl = url;

    audio.onplaying = () => {
      const latency = performance.now() - tClick;
      appState.speech.lastLatencyMs = latency;
      dom.speechLatencyBadge.textContent = `応答遅延: ${latency.toFixed(1)} ms (ブリッジ)`;
      dom.speechStateLabel.textContent = `${options.label || "再生"} 発声中 (ローカル高音質)`;
    };
    audio.onended = () => {
      stopBridgeAudio();
      dom.speechStateLabel.textContent = `${options.label || "再生"} 完了`;
      if (typeof options.onFinished === "function") {
        options.onFinished();
      } else if (!appState.speech.playingAll) {
        highlightSpeakingSentence(-1);
      }
    };
    audio.onerror = () => {
      stopBridgeAudio();
      speakViaWebSpeech(cleanKana, options, performance.now(), effectiveRate, auditPause, twoPass);
    };
    await audio.play();
  } catch {
    // ローカルブリッジが利用できない場合は 0 秒で Web Speech API へ静かにフォールバックする
    appState.bridge.available = false;
    dom.bridgeStatusPill.textContent = "🔊 再生: ブラウザ内蔵（Web Speech）";
    refreshVoices();
    speakViaWebSpeech(cleanKana, options, performance.now(), effectiveRate, auditPause, twoPass);
  }
}

/**
 * かな文字列を受け取り、選択中の音声（デスクトップ内蔵 / ローカル高音質ブリッジ / Web Speech API）で発声する。
 * kanaText: 編集・確定済みのかな文字列、options: { sentenceIdx, label, onFinished, accentOverrides, rateOverride, auditPauseOverride, twoPassOverride } → 戻り値: なし
 */
function speakKanaText(kanaText, options = {}) {
  // 読み上げ用のかな文字列から未確定マークを除き、空なら中止する
  const cleanKana = (kanaText || "").replace(/［要確認］/g, "、").trim();
  if (!cleanKana) {
    dom.speechStateLabel.textContent = "再生できるかなテキストがありません";
    return;
  }

  // 既定話速（0.65x）・句間ポーズ・2回読みモード（既定 ON）を確定して各音声経路へ渡す
  const effectiveRate = options.rateOverride || Number(dom.speechRate.value) || 0.65;
  const auditPause =
    options.auditPauseOverride !== undefined
      ? Boolean(options.auditPauseOverride)
      : dom.accentAuditPauseToggle
        ? Boolean(dom.accentAuditPauseToggle.checked)
        : true;
  const twoPass =
    options.twoPassOverride !== undefined
      ? Boolean(options.twoPassOverride)
      : dom.twoPassModeToggle
        ? Boolean(dom.twoPassModeToggle.checked)
        : false;

  const tClick = performance.now();
  if (dom.voiceSelect.value === DESKTOP_TTS_VOICE_VALUE && appState.desktop.enabled) {
    speakViaDesktopTts(cleanKana, options, tClick, effectiveRate, auditPause, twoPass);
    return;
  }
  if (dom.voiceSelect.value === BRIDGE_VOICE_VALUE && appState.bridge.available) {
    speakViaLocalBridge(cleanKana, options, tClick, effectiveRate, auditPause, twoPass);
    return;
  }

  speakViaWebSpeech(cleanKana, options, tClick, effectiveRate, auditPause, twoPass);
}

/**
 * Web Speech API で直前キューを cancel() 即リセットしてから編集後かなを発声する。
 * twoPass が真なら「1回目: 単語ごと（effectiveRate）」終了後に 450ms の間を置いて「2回目: 一文つなぎ（1.00x）」を連続再生する。
 * cleanKana: 再生用かな文字列、options: 再生オプション、tClick: クリック時刻、effectiveRate: 話速、auditPause: 句間ポーズ有効か、twoPass: 2回読み有効か → 戻り値: なし
 */
function speakViaWebSpeech(
  cleanKana,
  options,
  tClick,
  effectiveRate = 0.65,
  auditPause = true,
  twoPass = false
) {
  stopBridgeAudio();
  if (appState.speech.twoPassTimerId !== null) {
    window.clearTimeout(appState.speech.twoPassTimerId);
    appState.speech.twoPassTimerId = null;
  }
  if (!("speechSynthesis" in window) || typeof window.SpeechSynthesisUtterance !== "function") {
    dom.speechStateLabel.textContent = "このブラウザは Web Speech API に非対応です";
    return;
  }

  // 今回の再生世代トークンを発行し、途中で停止ボタンや別行クリックが入ったら 2回目を自動キャンセルする
  const runToken = ++appState.speech.speechRunToken;

  // 再生ボタンを押した瞬間の遅延を抑えるため、直前の待機キューを即座にリセットする
  window.speechSynthesis.cancel();

  // 句間ポーズ ON かつ空白区切りの複数句なら、句点直前の不要な「、。」を防ぎつつ空白だけ読点「、」へ置換する
  const spokenPass1 =
    auditPause && cleanKana.includes(" ")
      ? cleanKana
          .replace(/[ ]+/g, "、")
          .replace(/、+/g, "、")
          .replace(/、([。！？!?])/g, "$1")
      : cleanKana.replace(/[ ]+/g, "");
  const connectedPass2 = cleanKana.replace(/[ ]+/g, "");

  const voiceIdx = Number(dom.voiceSelect.value);
  const selectedVoice =
    Number.isInteger(voiceIdx) && appState.voices[voiceIdx] ? appState.voices[voiceIdx] : null;
  const baseLabel = options.label || "再生";

  if (typeof options.sentenceIdx === "number") {
    appState.speech.currentSentenceIdx = options.sentenceIdx;
    highlightSpeakingSentence(options.sentenceIdx);
  }

  // 2回目（一文つなぎ 1.00x）を発声する内部ヘルパー
  const speakSecondPass = () => {
    if (appState.speech.speechRunToken !== runToken) {
      return;
    }
    const utt2 = new window.SpeechSynthesisUtterance(connectedPass2);
    utt2.lang = selectedVoice?.lang || "ja-JP";
    utt2.rate = 1.0;
    if (selectedVoice) {
      utt2.voice = selectedVoice;
    }
    appState.speech.lastUtteranceText = utt2.text;
    dom.speechKanaPreview.textContent = `再生かな(2/2): ${utt2.text}`;

    utt2.onstart = () => {
      if (appState.speech.speechRunToken !== runToken) {
        return;
      }
      dom.speechStateLabel.textContent = `${baseLabel} 発声中 (2/2: 一文つなぎ)`;
    };
    utt2.onend = () => {
      if (appState.speech.speechRunToken !== runToken) {
        return;
      }
      dom.speechStateLabel.textContent = `${baseLabel} 完了`;
      if (typeof options.onFinished === "function") {
        options.onFinished();
      } else if (!appState.speech.playingAll) {
        highlightSpeakingSentence(-1);
      }
    };
    utt2.onerror = (ev) => {
      const code = ev && ev.error ? ev.error : "unknown";
      if (code !== "interrupted" && code !== "canceled") {
        dom.speechStateLabel.textContent = `音声エラー (${code})`;
      }
    };
    window.speechSynthesis.speak(utt2);
  };

  // 1回目（単語ごと／通常）を発声する
  const utterance = new window.SpeechSynthesisUtterance(spokenPass1);
  utterance.lang = selectedVoice?.lang || "ja-JP";
  utterance.rate = effectiveRate;
  if (selectedVoice) {
    utterance.voice = selectedVoice;
  }

  appState.speech.lastUtteranceText = utterance.text;
  appState.speech.lastEngineUsed = "web-speech";
  dom.speechKanaPreview.textContent = twoPass
    ? `再生かな(1/2): ${utterance.text}`
    : `再生かな: ${utterance.text}`;
  dom.speechStateLabel.textContent = twoPass
    ? `${baseLabel} を開始中 (1/2: 単語ごと)...`
    : `${baseLabel} を開始中...`;

  const record = {
    label: baseLabel,
    utteranceText: utterance.text,
    startLatencyMs: null,
    status: "queued",
  };
  appState.speech.records.push(record);

  utterance.onstart = () => {
    if (appState.speech.speechRunToken !== runToken) {
      return;
    }
    const latency = performance.now() - tClick;
    record.startLatencyMs = latency;
    record.status = "started";
    appState.speech.lastLatencyMs = latency;
    dom.speechLatencyBadge.textContent = `応答遅延: ${latency.toFixed(1)} ms`;
    dom.speechStateLabel.textContent = twoPass
      ? `${baseLabel} 発声中 (1/2: 単語ごと)`
      : `${baseLabel} 発声中`;
  };

  utterance.onend = () => {
    if (appState.speech.speechRunToken !== runToken) {
      return;
    }
    record.status = "ended";
    if (twoPass) {
      dom.speechStateLabel.textContent = `${baseLabel} 1/2完了 → 一文つなぎ待機中...`;
      appState.speech.twoPassTimerId = window.setTimeout(() => {
        appState.speech.twoPassTimerId = null;
        speakSecondPass();
      }, 450);
      return;
    }
    dom.speechStateLabel.textContent = `${baseLabel} 完了`;
    if (typeof options.onFinished === "function") {
      options.onFinished();
    } else if (!appState.speech.playingAll) {
      highlightSpeakingSentence(-1);
    }
  };

  utterance.onerror = (ev) => {
    const code = ev && ev.error ? ev.error : "unknown";
    record.status = `error:${code}`;
    if (code !== "interrupted" && code !== "canceled") {
      dom.speechStateLabel.textContent = `音声エラー (${code})`;
    }
  };

  window.speechSynthesis.speak(utterance);
}

/**
 * 解析済みの全行を順番に連続再生する（各行の最新 spoken_hiragana を使用）。
 * startIdx: 開始する行インデックス → 戻り値: なし
 */
function playAllSentencesFrom(startIdx) {
  if (!appState.analysis || appState.analysis.sentences.length === 0) {
    dom.speechStateLabel.textContent = "先に台本を解析してください";
    return;
  }
  // 無音ト書き行（spoken_hiragana が空の行）は読み上げずに自動で次のセリフ行へスキップする
  let idx = startIdx;
  while (
    idx < appState.analysis.sentences.length &&
    !(appState.analysis.sentences[idx].spoken_hiragana || "").trim()
  ) {
    idx += 1;
  }
  if (idx >= appState.analysis.sentences.length) {
    appState.speech.playingAll = false;
    highlightSpeakingSentence(-1);
    dom.speechStateLabel.textContent = "全体再生が完了しました";
    return;
  }
  appState.speech.playingAll = true;
  const sentence = appState.analysis.sentences[idx];
  speakKanaText(sentence.spoken_hiragana, {
    sentenceIdx: idx,
    label: `行 #${idx + 1}`,
    onFinished: () => {
      if (appState.speech.playingAll) {
        playAllSentencesFrom(idx + 1);
      }
    },
  });
}

/**
 * 1つのアクセント句（またはトークン）の最も優先度の高い要注意フラグ種別を返す。
 * flags: ReviewFlag 文字列の配列 → 戻り値: "proper_noun_or_unknown" | "multiple_or_rare_reading" | "confusable_accent" | null
 */
function primaryFlagOf(flags) {
  if (!Array.isArray(flags) || flags.length === 0) {
    return null;
  }
  if (flags.includes("proper_noun_or_unknown")) {
    return "proper_noun_or_unknown";
  }
  if (flags.includes("multiple_or_rare_reading")) {
    return "multiple_or_rare_reading";
  }
  if (flags.includes("confusable_accent")) {
    return "confusable_accent";
  }
  return null;
}

/**
 * フラグ種別を専門用語なしの分かりやすい日本語バッジ表記へ変換する。
 * flag: ReviewFlag 文字列 → 戻り値: 表示ラベル
 */
function formatFlagLabel(flag) {
  if (flag === "proper_noun_or_unknown") {
    return "🔴 固有名詞・未知語（要確認）";
  }
  if (flag === "multiple_or_rare_reading") {
    return "🟡 難読・複数読み";
  }
  if (flag === "confusable_accent") {
    return "🔵 アクセント迷い語";
  }
  return "通常語句";
}

/**
 * 文字列に漢字（CJK 統合漢字・々）が含まれるか判定する（ルビ表示の要否判断用）。
 * text: 表記文字列 → 戻り値: 漢字を含めば true
 */
function containsKanji(text) {
  return /[\u4E00-\u9FFF\u3400-\u4DBF々ヶヵ]/.test(text);
}

/**
 * アクセント核の位置を専門数字ではなく直感的な日本語説明へ言い換える。
 * nucleus: 核位置（0..N）、moras: 拍配列 → 戻り値: 説明文字列
 */
function describeAccentInPlainJapanese(nucleus, moras) {
  if (!moras || moras.length === 0) {
    return "読み未設定";
  }
  if (nucleus === 0) {
    return "下がらない（平坦に読む）";
  }
  if (nucleus === 1) {
    return `1拍目「${moras[0]}」の直後で下がる`;
  }
  if (nucleus <= moras.length) {
    return `${nucleus}拍目「${moras[nucleus - 1]}」の直後で下がる`;
  }
  return "下がらない（平坦に読む）";
}

/**
 * 1行の中の全フレーズ（ユーザー修正分を含む）から、Web Speech API へ渡す最新の spoken_hiragana を再構築する。
 * sentence: SentenceAnalysis オブジェクト → 戻り値: 最新の読み上げ用かな文字列
 */
function rebuildSentenceSpokenKana(sentence) {
  // 各フレーズを順番につなぎ、記号トークン（句読点）も元の順番通りに挟んで自然な間（ま）を保つ
  const phraseByFirstToken = new Map();
  const coveredTokens = new Set();

  for (const phrase of sentence.accent_phrases) {
    if (phrase.token_indices && phrase.token_indices.length > 0) {
      phraseByFirstToken.set(phrase.token_indices[0], phrase);
      for (const ti of phrase.token_indices) {
        coveredTokens.add(ti);
      }
    }
  }

  let out = "";
  sentence.tokens.forEach((tok, idx) => {
    if (phraseByFirstToken.has(idx)) {
      const p = phraseByFirstToken.get(idx);
      const piece = (p.spoken_hiragana || p.reading_hiragana || "").trim();
      out += piece ? `${piece} ` : "";
    } else if (!coveredTokens.has(idx)) {
      // 句読点や記号は読みの間合いとしてそのまま残す
      out += tok.surface;
    }
  });

  sentence.spoken_hiragana = out.trim();
  return sentence.spoken_hiragana;
}

/**
 * 解析結果の各種フィルタ件数（すべて・要確認・🔴・🟡・🔵）を集計してボタン表示を更新する。
 * 引数なし → 戻り値: なし
 */
function updateFilterCounts() {
  if (!appState.analysis) {
    dom.countAll.textContent = "0";
    dom.countReview.textContent = "0";
    dom.countProper.textContent = "0";
    dom.countReading.textContent = "0";
    dom.countAccent.textContent = "0";
    return;
  }

  let all = 0;
  let review = 0;
  let proper = 0;
  let reading = 0;
  let accent = 0;

  for (const s of appState.analysis.sentences) {
    for (const p of s.accent_phrases) {
      all += 1;
      const flags = p.review_flags || [];
      if (flags.length > 0 && !p.confirmed) {
        review += 1;
      }
      if (flags.includes("proper_noun_or_unknown")) {
        proper += 1;
      }
      if (flags.includes("multiple_or_rare_reading")) {
        reading += 1;
      }
      if (flags.includes("confusable_accent")) {
        accent += 1;
      }
    }
  }

  dom.countAll.textContent = String(all);
  dom.countReview.textContent = String(review);
  dom.countProper.textContent = String(proper);
  dom.countReading.textContent = String(reading);
  dom.countAccent.textContent = String(accent);
}

/**
 * 1つのアクセント句に対応する視覚的高低ステップバー（H/L 階段＋下がり目 ＼）を DOM で構築する。
 * phrase: AccentPhrase オブジェクト → 戻り値: HTMLElement
 */
function buildPitchStripElement(phrase) {
  const strip = document.createElement("span");
  strip.className = "pitch-strip";

  if (phrase.has_unknown_reading || !phrase.moras || phrase.moras.length === 0) {
    const unknownText = document.createElement("span");
    unknownText.className = "mora-char";
    unknownText.textContent = "タップして読みを設定";
    strip.appendChild(unknownText);
    return strip;
  }

  // 1拍ごとに高い棒・低い棒を並べ、核位置の直後に赤い下がり目記号「＼」を差し込む工程
  phrase.moras.forEach((mora, idx) => {
    const level = phrase.pitch_pattern && phrase.pitch_pattern[idx] === "H" ? "is-high" : "is-low";
    const cell = document.createElement("span");
    cell.className = `mora-cell ${level}`;

    const bar = document.createElement("span");
    bar.className = "mora-bar";
    const ch = document.createElement("span");
    ch.className = "mora-char";
    ch.textContent = mora;

    cell.append(bar, ch);
    strip.appendChild(cell);

    if (phrase.accent_nucleus > 0 && idx + 1 === phrase.accent_nucleus) {
      const drop = document.createElement("span");
      drop.className = "pitch-drop";
      drop.textContent = "＼";
      strip.appendChild(drop);
    }
  });

  return strip;
}

/**
 * 現在の解析結果とフィルタ条件に基づいて、行カード一覧を安全な DOM API で描画する。
 * 引数なし → 戻り値: なし
 */
function renderAnalysis() {
  updateFilterCounts();

  if (!appState.analysis || appState.analysis.sentences.length === 0) {
    const p = document.createElement("p");
    p.className = "empty-state";
    p.textContent = "解析結果がありません。台本を入力して「解析する」を押してください。";
    dom.sentencesContainer.replaceChildren(p);
    return;
  }

  const frag = document.createDocumentFragment();
  const filter = appState.activeFilter;

  appState.analysis.sentences.forEach((sentence, sIdx) => {
    const card = document.createElement("article");
    card.className = "sentence-card";
    card.setAttribute("data-sentence-idx", String(sIdx));

    // 行ヘッダ（行番号・個別再生ボタン・現在の読み上げかなプレビュー）
    const head = document.createElement("div");
    head.className = "sentence-head";

    const meta = document.createElement("div");
    meta.className = "sentence-meta";

    const lineNum = document.createElement("span");
    lineNum.className = "line-num";
    lineNum.textContent = `#${sIdx + 1}`;
    meta.appendChild(lineNum);

    // 話者ラベル（例: 「ナレーター」「担当」）が分離されていれば名札バッジとして表示し、発声には混ぜない
    if (sentence.speaker_label) {
      const spkBadge = document.createElement("span");
      spkBadge.className = "speaker-badge";
      spkBadge.textContent = `🎙 ${sentence.speaker_label}`;
      meta.appendChild(spkBadge);
    }

    const spokenText = (sentence.spoken_hiragana || "").trim();
    const isSilentStage = !spokenText;

    const playBtn = document.createElement("button");
    playBtn.type = "button";
    playBtn.className = "btn btn-accent-soft btn-sm";
    playBtn.textContent = isSilentStage ? "🔇 ト書き" : "▶ この行を聞く";
    playBtn.disabled = isSilentStage;
    playBtn.setAttribute("data-play-sentence", String(sIdx));
    playBtn.addEventListener("click", () => {
      appState.speech.playingAll = false;
      speakKanaText(sentence.spoken_hiragana, {
        sentenceIdx: sIdx,
        label: `行 #${sIdx + 1}`,
      });
    });

    meta.appendChild(playBtn);

    // 補助ボタン「▶ 一文のみ」：2回読みせず標準1.00x・句間ポーズなしで一文つなぎだけ聴きたいとき用
    if (!isSilentStage) {
      const connectedBtn = document.createElement("button");
      connectedBtn.type = "button";
      connectedBtn.className = "btn btn-sm";
      connectedBtn.textContent = "▶ 一文のみ";
      connectedBtn.setAttribute("data-play-connected", String(sIdx));
      connectedBtn.addEventListener("click", () => {
        appState.speech.playingAll = false;
        speakKanaText(sentence.spoken_hiragana, {
          sentenceIdx: sIdx,
          label: `行 #${sIdx + 1} (一文のみ)`,
          rateOverride: 1.0,
          auditPauseOverride: false,
          twoPassOverride: false,
        });
      });
      meta.appendChild(connectedBtn);
    }

    if (isSilentStage) {
      const stageBadge = document.createElement("span");
      stageBadge.className = "stage-direction-badge";
      stageBadge.textContent = `ト書き（発声スキップ）: ${sentence.original_text}`;
      meta.appendChild(stageBadge);
    } else {
      const spokenPreview = document.createElement("span");
      spokenPreview.className = "sentence-spoken-preview";
      spokenPreview.textContent = `読み: ${spokenText}`;
      meta.appendChild(spokenPreview);
    }

    head.appendChild(meta);

    // 行本文：トークン順を保ちながらアクセント句チップと句読点を並べる
    const flow = document.createElement("div");
    flow.className = "phrases-flow";

    const phraseByFirstToken = new Map();
    const coveredTokens = new Set();
    sentence.accent_phrases.forEach((phrase, pIdx) => {
      if (phrase.token_indices && phrase.token_indices.length > 0) {
        phraseByFirstToken.set(phrase.token_indices[0], { phrase, pIdx });
        for (const ti of phrase.token_indices) {
          coveredTokens.add(ti);
        }
      }
    });

    sentence.tokens.forEach((tok, tIdx) => {
      if (phraseByFirstToken.has(tIdx)) {
        const { phrase, pIdx } = phraseByFirstToken.get(tIdx);
        const pFlag = primaryFlagOf(phrase.review_flags);
        const matchesFilter = matchesActiveFilter(phrase, filter);

        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "phrase-chip";
        chip.setAttribute("data-sentence-idx", String(sIdx));
        chip.setAttribute("data-phrase-idx", String(pIdx));
        if (phrase.confirmed) {
          chip.classList.add("is-confirmed");
        } else if (pFlag === "proper_noun_or_unknown") {
          chip.classList.add("flag-proper");
        } else if (pFlag === "multiple_or_rare_reading") {
          chip.classList.add("flag-reading");
        } else if (pFlag === "confusable_accent") {
          chip.classList.add("flag-accent");
        }
        if (!matchesFilter) {
          chip.classList.add("is-dimmed");
        }

        // 上段：要注意ドット（🔴🟡🔵または✅）＋自動ルビ（<ruby><rt>）
        const topRow = document.createElement("span");
        topRow.className = "phrase-top-row";

        if (phrase.confirmed) {
          const badge = document.createElement("span");
          badge.className = "flag-badge";
          badge.textContent = "✅";
          topRow.appendChild(badge);
        } else if (pFlag === "proper_noun_or_unknown") {
          const badge = document.createElement("span");
          badge.className = "flag-badge";
          badge.textContent = "🔴";
          topRow.appendChild(badge);
        } else if (pFlag === "multiple_or_rare_reading") {
          const badge = document.createElement("span");
          badge.className = "flag-badge";
          badge.textContent = "🟡";
          topRow.appendChild(badge);
        } else if (pFlag === "confusable_accent") {
          const badge = document.createElement("span");
          badge.className = "flag-badge";
          badge.textContent = "🔵";
          topRow.appendChild(badge);
        }

        const ruby = document.createElement("ruby");
        ruby.className = "phrase-ruby";
        ruby.appendChild(document.createTextNode(phrase.surface));
        const rt = document.createElement("rt");
        if (phrase.has_unknown_reading) {
          rt.className = "is-unknown";
          rt.textContent = "？要確認";
        } else if (containsKanji(phrase.surface) || phrase.userEdited) {
          rt.textContent = phrase.reading_hiragana;
        } else {
          rt.textContent = "";
        }
        ruby.appendChild(rt);
        topRow.appendChild(ruby);

        // 4階層ユーザー辞書（案件/クライアント/共通）が適用された語句にはスコープ名札を表示する
        const appliedScope = (phrase.token_indices || [])
          .map((idx) => sentence.tokens[idx]?.user_dict_scope)
          .find(Boolean);
        if (appliedScope) {
          const scopeTag = document.createElement("span");
          scopeTag.className = "dict-scope-tag";
          scopeTag.textContent = appliedScope;
          topRow.appendChild(scopeTag);
        }

        // 下段：視覚的高低ステップバー＋下がり目 ＼
        const pitchStrip = buildPitchStripElement(phrase);
        chip.append(topRow, pitchStrip);

        chip.addEventListener("click", () => openEditModal(sIdx, pIdx));
        flow.appendChild(chip);
      } else if (!coveredTokens.has(tIdx)) {
        const punct = document.createElement("span");
        punct.className = "punct-span";
        punct.textContent = tok.surface;
        flow.appendChild(punct);
      }
    });

    card.append(head, flow);
    frag.appendChild(card);
  });

  dom.sentencesContainer.replaceChildren(frag);
}

/**
 * 1つのフレーズが現在選択中のフィルタ条件に一致するかを返す。
 * phrase: AccentPhrase、filter: フィルタ識別子 → 戻り値: 強調表示対象なら true
 */
function matchesActiveFilter(phrase, filter) {
  const flags = phrase.review_flags || [];
  if (filter === "all") {
    return true;
  }
  if (filter === "review") {
    return flags.length > 0 && !phrase.confirmed;
  }
  return flags.includes(filter);
}

/**
 * タップされたアクセント句の編集モーダルを開き、候補チップ・自由かな入力・拍タップ階段を準備する。
 * sentenceIdx: 行番号、phraseIdx: 句番号 → 戻り値: なし
 */
function openEditModal(sentenceIdx, phraseIdx) {
  const sentence = appState.analysis.sentences[sentenceIdx];
  const phrase = sentence.accent_phrases[phraseIdx];
  if (!phrase) {
    return;
  }

  appState.modal.sentenceIdx = sentenceIdx;
  appState.modal.phraseIdx = phraseIdx;
  appState.modal.draftKana = phrase.has_unknown_reading ? "" : phrase.reading_hiragana;
  appState.modal.draftNucleus = phrase.accent_nucleus || 0;
  appState.modal.isProperNoun = (phrase.review_flags || []).includes("proper_noun_or_unknown");

  // Phase 2 声登録パネルと保存先スコープの初期状態（固有名詞は必ず案件＞クライアントを既定選択）を整える
  dom.voiceRegisterPanel.classList.add("is-hidden");
  dom.voiceRegisterStatus.textContent = "";
  if (appState.desktop.enabled) {
    dom.editDesktopScopeSection.classList.remove("is-hidden");
    dom.btnVoiceRegister.classList.remove("is-hidden");
    dom.properGlobalConfirmCheckbox.checked = false;
    if (appState.modal.isProperNoun) {
      if (appState.desktop.selectedProjectId) {
        dom.editScopeSelect.value = "project";
      } else if (appState.desktop.selectedClientId) {
        dom.editScopeSelect.value = "client";
      } else {
        dom.editScopeSelect.value = "session_only";
      }
    } else if (appState.desktop.selectedProjectId) {
      dom.editScopeSelect.value = "project";
    } else if (appState.desktop.selectedClientId) {
      dom.editScopeSelect.value = "client";
    } else {
      dom.editScopeSelect.value = "global_user";
    }
    updateScopeGuardUi();
  }

  dom.modalTitle.textContent = `「${phrase.surface}」の読み・アクセント`;
  dom.modalFlagPill.textContent = formatFlagLabel(primaryFlagOf(phrase.review_flags));

  // この句に含まれるトークンの注意メモと候補チップを集める
  const notes = [];
  const candidates = [];
  const seenCand = new Set();
  for (const ti of phrase.token_indices || []) {
    const tok = sentence.tokens[ti];
    if (!tok) {
      continue;
    }
    if (tok.review_note && !notes.includes(tok.review_note)) {
      notes.push(tok.review_note);
    }
    for (const c of tok.candidates || []) {
      const key = `${c.reading_hiragana}:${c.accent_nucleus}`;
      if (!seenCand.has(key)) {
        seenCand.add(key);
        candidates.push({ ...c, tokenSurface: tok.surface });
      }
    }
  }

  if (notes.length > 0) {
    dom.modalNote.textContent = notes.join(" ／ ");
    dom.modalNote.classList.remove("is-hidden");
  } else {
    dom.modalNote.classList.add("is-hidden");
  }

  // 候補チップ描画（タップすると即座によみがな・核位置を切り替えて高低を再計算する）
  if (candidates.length > 0) {
    const candFrag = document.createDocumentFragment();
    for (const cand of candidates) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "candidate-btn";
      btn.textContent = `${cand.accented_kana}（${cand.label}）`;
      btn.addEventListener("click", () => {
        // 助詞付き句の場合は先頭語候補の後ろに残りかなを活かせるよう、単純置換＋即再計算する
        const suffixKana = inferPhraseSuffixKana(sentence, phrase, cand.tokenSurface);
        dom.editKanaInput.value = `${cand.reading_hiragana}${suffixKana}`;
        appState.modal.draftKana = dom.editKanaInput.value;
        appState.modal.draftNucleus = cand.accent_nucleus;
        recomputeModalPreview();
      });
      candFrag.appendChild(btn);
    }
    dom.candidatesList.replaceChildren(candFrag);
    dom.candidatesSection.classList.remove("is-hidden");
  } else {
    dom.candidatesSection.classList.add("is-hidden");
  }

  dom.editKanaInput.value = appState.modal.draftKana;
  dom.editConfirmedCheckbox.checked = Boolean(phrase.confirmed);
  recomputeModalPreview();
  dom.modalBackdrop.classList.remove("is-hidden");
  dom.editKanaInput.focus();
}

/**
 * 候補語がアクセント句の先頭自立語（例：「箸」＋助詞「を」）である場合、後ろに続く付属語のかなを補う。
 * sentence: 行データ、phrase: 句データ、candSurface: 候補元トークン表記 → 戻り値: 後ろの付属語かな
 */
function inferPhraseSuffixKana(sentence, phrase, candSurface) {
  const indices = phrase.token_indices || [];
  if (indices.length <= 1) {
    return "";
  }
  const firstTok = sentence.tokens[indices[0]];
  if (!firstTok || firstTok.surface !== candSurface) {
    return "";
  }
  let suffix = "";
  for (let i = 1; i < indices.length; i += 1) {
    const t = sentence.tokens[indices[i]];
    if (t && t.reading_hiragana) {
      suffix += t.reading_hiragana;
    }
  }
  return suffix;
}

/**
 * モーダル内の現在のよみがな・核位置を Wasm の recompute_phrase_wasm へ渡し、拍タップ UI を更新する。
 * 引数なし → 戻り値: なし
 */
function recomputeModalPreview() {
  const kana = dom.editKanaInput.value.trim();
  appState.modal.draftKana = kana;

  if (!kana || !appState.wasmReady) {
    appState.modal.draftRecomputed = null;
    dom.editMoraPicker.replaceChildren();
    dom.editAccentSummary.textContent = "ひらがな・カタカナを入力してください";
    return;
  }

  // Wasm の純関数でモーラ分割と東京式 H/L パターンをミリ秒未満で再計算する
  const rawJson = recompute_phrase_wasm(kana, appState.modal.draftNucleus);
  const recomputed = JSON.parse(rawJson);
  if (appState.modal.draftNucleus > recomputed.mora_count) {
    appState.modal.draftNucleus = recomputed.mora_count;
  }
  const finalRecomputed = JSON.parse(recompute_phrase_wasm(kana, appState.modal.draftNucleus));
  appState.modal.draftRecomputed = finalRecomputed;

  const frag = document.createDocumentFragment();

  // 核＝0（下がらない／平板）選択ボタン
  const flatBtn = document.createElement("button");
  flatBtn.type = "button";
  flatBtn.className = "mora-pick-btn";
  flatBtn.setAttribute("data-nucleus", "0");
  if (finalRecomputed.accent_nucleus === 0) {
    flatBtn.classList.add("is-nucleus");
  }
  flatBtn.textContent = "平坦";
  const flatSub = document.createElement("span");
  flatSub.className = "mora-pick-sub";
  flatSub.textContent = "下がらない";
  flatBtn.appendChild(flatSub);
  flatBtn.addEventListener("click", () => {
    appState.modal.draftNucleus = 0;
    recomputeModalPreview();
  });
  frag.appendChild(flatBtn);

  // 各拍ボタン（タップするとその拍の直後で下がる核位置へ切り替え）
  finalRecomputed.moras.forEach((mora, idx) => {
    const nucValue = idx + 1;
    const isHigh = finalRecomputed.pitch_pattern[idx] === "H";
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = `mora-pick-btn ${isHigh ? "is-high" : "is-low"}`;
    btn.setAttribute("data-nucleus", String(nucValue));
    if (finalRecomputed.accent_nucleus === nucValue) {
      btn.classList.add("is-nucleus");
    }

    const label = document.createElement("span");
    label.textContent =
      finalRecomputed.accent_nucleus === nucValue ? `${mora}＼` : mora;
    const sub = document.createElement("span");
    sub.className = "mora-pick-sub";
    sub.textContent = isHigh ? "高" : "低";
    btn.append(label, sub);

    btn.addEventListener("click", () => {
      appState.modal.draftNucleus = nucValue;
      recomputeModalPreview();
    });
    frag.appendChild(btn);
  });

  dom.editMoraPicker.replaceChildren(frag);
  dom.editAccentSummary.textContent = `${finalRecomputed.accented_kana} — ${describeAccentInPlainJapanese(finalRecomputed.accent_nucleus, finalRecomputed.moras)}`;
}

/**
 * 固有名詞を「共通辞書」へ誤登録しないよう、保存先スコープ選択に応じて承認チェックと保存ボタンを制御する。
 * 引数なし → 戻り値: 保存可能なら true
 */
function updateScopeGuardUi() {
  if (!appState.desktop.enabled) {
    dom.btnSaveModal.disabled = false;
    return true;
  }
  const scope = dom.editScopeSelect.value;
  const needProperConfirm = appState.modal.isProperNoun && scope === "global_user";
  dom.properGlobalConfirmWrap.classList.toggle("is-hidden", !needProperConfirm);

  if (needProperConfirm && !dom.properGlobalConfirmCheckbox.checked) {
    dom.editScopeWarning.textContent =
      "⚠ 固有名詞・未知語は NDA 隔離のため案件またはクライアント辞書が既定です。共通辞書へ保存するには上の承認チェックが必要です。";
    dom.btnSaveModal.disabled = true;
    return false;
  }
  if (scope === "project" && !appState.desktop.selectedProjectId) {
    dom.editScopeWarning.textContent = "⚠ 案件が未選択のため、上部バーで案件を選ぶか別スコープを指定してください。";
    dom.btnSaveModal.disabled = true;
    return false;
  }
  if (scope === "client" && !appState.desktop.selectedClientId) {
    dom.editScopeWarning.textContent = "⚠ クライアントが未選択のため、上部バーでクライアントを選んでください。";
    dom.btnSaveModal.disabled = true;
    return false;
  }
  dom.editScopeWarning.textContent = "";
  dom.btnSaveModal.disabled = false;
  return true;
}

/**
 * 録音波形（Float32Array）を Tauri IPC の声登録 API へ送り、推定核を拍ピッカーへ反映する。
 * 処理直後に JS 側 Float32Array も .fill(0) で即時ゼロ消去し、発音採点スコアは一切表示しない。
 * pcmFloat32: モノラル Float32Array、sampleRate: サンプリング周波数 → 戻り値: IPC 応答オブジェクト
 */
async function runVoiceAccentRegistration(pcmFloat32, sampleRate) {
  const reading = dom.editKanaInput.value.trim();
  if (!reading) {
    if (pcmFloat32 instanceof Float32Array) {
      pcmFloat32.fill(0);
    }
    dom.voiceRegisterStatus.textContent = "先によみがな欄へ読みを入力してください。";
    return null;
  }
  dom.voiceRegisterPanel.classList.remove("is-hidden");
  dom.voiceRegisterStatus.textContent = "助詞付き発話からアクセント核を抽出中...";

  try {
    const res = await registerAccentByVoiceAndWipe(pcmFloat32, sampleRate, reading, true);
    appState.modal.draftNucleus = Number(res.estimated_nucleus || 0);
    recomputeModalPreview();
    // 発音採点スコアは一切表示せず、推定された核位置と波形ゼロ消去完了だけを静かに伝える
    dom.voiceRegisterStatus.textContent = `✅ 声から推定反映: ${res.accented_kana || reading}（波形メモリを即時ゼロ消去済）`;
    return res;
  } catch (err) {
    dom.voiceRegisterStatus.textContent = `⚠ 声からの核抽出に失敗しました（${err.message || err}・波形はゼロ消去済）`;
    return null;
  }
}

/**
 * マイクから約2秒だけモノラル PCM をメモリ取得し、声でアクセント登録を実行する。
 * 引数なし → 戻り値: なし
 */
async function captureVoiceForRegistration() {
  dom.voiceRegisterPanel.classList.remove("is-hidden");
  if (!navigator.mediaDevices || typeof navigator.mediaDevices.getUserMedia !== "function") {
    dom.voiceRegisterStatus.textContent = "この環境ではマイク入力（getUserMedia）を利用できません。";
    return;
  }
  dom.voiceRegisterStatus.textContent = "🎙 2秒録音中... 助詞「が」を付けて自然に読んでください";
  let stream = null;
  let audioCtx = null;
  const chunks = [];
  try {
    stream = await navigator.mediaDevices.getUserMedia({
      audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false },
    });
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    audioCtx = new AudioCtx();
    const source = audioCtx.createMediaStreamSource(stream);
    const processor = audioCtx.createScriptProcessor(4096, 1, 1);
    processor.onaudioprocess = (ev) => {
      chunks.push(new Float32Array(ev.inputBuffer.getChannelData(0)));
    };
    source.connect(processor);
    processor.connect(audioCtx.destination);
    await new Promise((resolve) => window.setTimeout(resolve, 2000));
    processor.disconnect();
    source.disconnect();
    const totalLen = chunks.reduce((acc, c) => acc + c.length, 0);
    const merged = new Float32Array(totalLen);
    let offset = 0;
    for (const c of chunks) {
      merged.set(c, offset);
      offset += c.length;
      c.fill(0);
    }
    const sr = audioCtx.sampleRate;
    await audioCtx.close();
    for (const t of stream.getTracks()) {
      t.stop();
    }
    await runVoiceAccentRegistration(merged, sr);
  } catch (err) {
    for (const c of chunks) {
      c.fill(0);
    }
    if (stream) {
      for (const t of stream.getTracks()) {
        t.stop();
      }
    }
    if (audioCtx) {
      audioCtx.close().catch(() => {});
    }
    dom.voiceRegisterStatus.textContent = `マイク録音を中止しました（${err.message || err}）`;
  }
}

/**
 * 編集モーダルの内容を該当フレーズへ反映し、Phase 2 では選択スコープの永続辞書へも保存する。
 * 引数なし → 戻り値: なし
 */
async function saveEditModal() {
  const { sentenceIdx, phraseIdx, draftRecomputed } = appState.modal;
  if (sentenceIdx < 0 || phraseIdx < 0 || !appState.analysis) {
    closeEditModal();
    return;
  }
  if (!updateScopeGuardUi()) {
    return;
  }

  const sentence = appState.analysis.sentences[sentenceIdx];
  const phrase = sentence.accent_phrases[phraseIdx];

  if (draftRecomputed && draftRecomputed.reading_hiragana) {
    phrase.reading_hiragana = draftRecomputed.reading_hiragana;
    phrase.spoken_hiragana = draftRecomputed.reading_hiragana;
    phrase.accent_nucleus = draftRecomputed.accent_nucleus;
    phrase.mora_count = draftRecomputed.mora_count;
    phrase.moras = draftRecomputed.moras;
    phrase.pitch_pattern = draftRecomputed.pitch_pattern;
    phrase.pitch_string = draftRecomputed.pitch_string;
    phrase.accented_kana = draftRecomputed.accented_kana;
    phrase.accent_category = draftRecomputed.accent_category;
    phrase.has_unknown_reading = false;
    phrase.userEdited = true;
  }

  phrase.confirmed = dom.editConfirmedCheckbox.checked;
  rebuildSentenceSpokenKana(sentence);

  // Phase 2 デスクトップ版で永続スコープが選択されていれば 4階層辞書へ保存して台本全体を再解析する
  const scope = appState.desktop.enabled ? dom.editScopeSelect.value : "session_only";
  if (appState.desktop.enabled && scope !== "session_only" && draftRecomputed?.reading_hiragana) {
    try {
      await upsertUserDictEntry({
        scope,
        client_id: appState.desktop.selectedClientId || null,
        project_id: appState.desktop.selectedProjectId || null,
        surface: phrase.surface,
        reading_hiragana: draftRecomputed.reading_hiragana,
        accent_nucleus: draftRecomputed.accent_nucleus,
        is_proper_noun: appState.modal.isProperNoun,
        allow_global_for_proper: Boolean(dom.properGlobalConfirmCheckbox.checked),
        note: null,
      });
      await refreshDesktopEntries();
      closeEditModal();
      await runScriptAnalysis();
      dom.desktopDictFeedback.textContent = `✅ 「${phrase.surface}」を ${scope} 辞書へ保存しました（パーミッション 0600）。`;
      return;
    } catch (err) {
      dom.editScopeWarning.textContent = `⚠ 保存エラー: ${err.message || err}`;
      return;
    }
  }

  closeEditModal();
  renderAnalysis();
}

/**
 * 編集モーダルを閉じる。引数なし → 戻り値: なし
 */
function closeEditModal() {
  dom.modalBackdrop.classList.add("is-hidden");
  appState.modal.sentenceIdx = -1;
  appState.modal.phraseIdx = -1;
}

/**
 * 音響監督・クライアント確認用にそのまま送れる「要確認一覧」の整形テキストを生成する。
 * 引数なし → 戻り値: プレーンテキスト
 */
function buildReviewSummaryText() {
  if (!appState.analysis) {
    return "";
  }
  const lines = [
    "【収録前 読み・アクセント要確認一覧】",
    "（自動抽出＋手動確認状況。該当箇所の読み・アクセントをご教示いただけますでしょうか）",
    "",
  ];

  let itemNo = 0;
  appState.analysis.sentences.forEach((sentence, sIdx) => {
    for (const phrase of sentence.accent_phrases) {
      const flags = phrase.review_flags || [];
      if (flags.length === 0 && !phrase.userEdited) {
        continue;
      }
      itemNo += 1;
      const pFlag = primaryFlagOf(flags);
      const statusMark = phrase.confirmed ? "[確認済]" : "[要確認]";
      const readingView = phrase.has_unknown_reading
        ? "（読み未確定）"
        : `${phrase.accented_kana}（${describeAccentInPlainJapanese(phrase.accent_nucleus, phrase.moras)}）`;

      lines.push(
        `${itemNo}. ${statusMark} 行#${sIdx + 1}「${phrase.surface}」｜種別: ${formatFlagLabel(pFlag)}｜現在案: ${readingView}`
      );
      lines.push(`   文脈: ${sentence.original_text}`);
    }
  });

  if (itemNo === 0) {
    lines.push("要確認項目はありませんでした。");
  }
  return lines.join("\n");
}

/**
 * テキストをクリップボードへコピーする（navigator.clipboard 失敗時は textarea + execCommand にフォールバック）。
 * text: コピーする文字列 → 戻り値: 成功したら true
 */
async function copyTextWithFallback(text) {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // 権限やサンドボックス環境で失敗した場合は下のフォールバックへ進む
    }
  }

  const ta = document.createElement("textarea");
  ta.value = text;
  ta.setAttribute("readonly", "");
  document.body.appendChild(ta);
  ta.focus();
  ta.select();
  ta.setSelectionRange(0, text.length);
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  ta.remove();
  return ok;
}

/**
 * 入力欄のテキストを Wasm 解析エンジンへ渡し、画面へ描画する。
 * 引数なし → 戻り値: 解析結果オブジェクト（または null）
 */
async function runScriptAnalysis() {
  if (!appState.desktop.enabled && (!appState.wasmReady || !appState.analyzer)) {
    dom.analyzeTimingLabel.textContent = "解析エンジンの準備完了を待っています...";
    return null;
  }

  const text = dom.scriptInput.value.trim();
  if (!text) {
    appState.analysis = null;
    dom.analyzeTimingLabel.textContent = "台本テキストを入力してください。";
    renderAnalysis();
    return null;
  }

  const t0 = performance.now();
  let parsed;
  if (appState.desktop.enabled) {
    const raw = await analyzeScriptDesktop({
      text,
      client_id: appState.desktop.selectedClientId || null,
      project_id: appState.desktop.selectedProjectId || null,
    });
    parsed = typeof raw === "string" ? JSON.parse(raw) : raw;
  } else {
    const jsonStr = appState.analyzer.analyze_json(text);
    parsed = JSON.parse(jsonStr);
  }
  const elapsedMs = performance.now() - t0;

  // 各フレーズへ UI 用の確認済フラグを初期化しておく
  for (const s of parsed.sentences) {
    for (const p of s.accent_phrases) {
      p.confirmed = false;
      p.userEdited = false;
    }
  }
  appState.analysis = parsed;
  const modeNote = appState.desktop.enabled ? "デスクトップ4階層辞書適用" : "ローカル実行";
  dom.analyzeTimingLabel.textContent = `解析完了: ${parsed.char_count}文字 / ${parsed.sentences.length}文（${elapsedMs.toFixed(1)} ms・${modeNote}）`;
  renderAnalysis();
  return parsed;
}

/**
 * PDF バイト列をローカル抽出し、縦書き・スキャン等を自動判定する（Phase 2 では縦書き列順復元 Stage 2B にも対応）。
 * pdfBytes: Uint8Array、fileName: ファイル名表示用 → 戻り値: PdfExtractionResult オブジェクト
 */
async function handlePdfBytes(pdfBytes, fileName) {
  if (!appState.desktop.enabled && !appState.wasmReady) {
    dom.pdfStatusText.textContent = "Wasm エンジン読込中です。完了後にもう一度お試しください。";
    return null;
  }

  let result;
  if (appState.desktop.enabled) {
    const raw = await extractPdfDesktop({
      pdf_bytes: Array.from(pdfBytes),
      reconstruct_vertical: Boolean(dom.verticalPdfToggle?.checked),
    });
    result = typeof raw === "string" ? JSON.parse(raw) : raw;
  } else {
    const resultJson = extract_pdf_wasm(pdfBytes);
    result = JSON.parse(resultJson);
  }
  appState.lastPdfResult = result;

  if (result.status === "HorizontalOk") {
    dom.pdfWarningBanner.classList.add("is-hidden");
    dom.pdfStatusText.textContent = `✅ ${fileName}: 横書き抽出成功（${result.metrics.page_count}ページ / ${result.metrics.total_chars}文字）`;
    dom.scriptInput.value = result.full_text;
    await runScriptAnalysis();
  } else if (result.status === "VerticalDetected" && !result.manual_paste_recommended && result.full_text) {
    // Phase 2 Stage 2B 縦書き列順復元モードで抽出成功した場合：本文を反映しつつ順序目視確認の注意を表示する
    dom.pdfWarningTitle.textContent = "ℹ 縦書き PDF 列順復元モード（Stage 2B）で抽出しました";
    dom.pdfWarningMessage.textContent =
      result.warning_message || "縦書き列順復元モードで抽出済・順序を目視確認してください。";
    dom.pdfWarningBanner.classList.remove("is-hidden");
    dom.pdfStatusText.textContent = `✅ ${fileName}: 縦書き列順復元完了（${result.metrics.total_chars}文字・順序目視確認）`;
    dom.scriptInput.value = result.full_text;
    await runScriptAnalysis();
  } else {
    // 縦書き・細切れ・スキャン画像・暗号化破損の場合は目立つ警告バナーを出して手動貼付へ誘導する
    const titleMap = {
      VerticalDetected: "⚠ 縦書き構造の PDF を検知しました",
      FragmentedWarning: "⚠ 段組・縦書き崩れの疑いを検知しました",
      ImageOnlyWarning: "⚠ 画像のみのスキャン PDF を検知しました（OCR 非対応）",
      EncryptedOrCorrupt: "⚠ 暗号化または破損 PDF のため抽出できませんでした",
    };
    dom.pdfWarningTitle.textContent = titleMap[result.status] || "⚠ PDF 抽出の注意";
    dom.pdfWarningMessage.textContent =
      result.warning_message || "元原稿からテキストを手動でコピー＆ペーストしてください。";
    dom.pdfWarningBanner.classList.remove("is-hidden");
    dom.pdfStatusText.textContent = `⚠ ${fileName}: ${result.status}（手動貼付を推奨）`;
  }

  return result;
}

/**
 * ファイルオブジェクト（File）を ArrayBuffer としてローカル読み込みして PDF 抽出へ渡す。
 * file: File オブジェクト → 戻り値: なし
 */
async function handlePdfFile(file) {
  if (!file) {
    return;
  }
  dom.pdfStatusText.textContent = `読み込み中: ${file.name}...`;
  const buf = await file.arrayBuffer();
  handlePdfBytes(new Uint8Array(buf), file.name);
}

/**
 * すべてのボタン・ドロップゾーン・モーダル・キーボード操作のイベントを登録する。
 * 引数なし → 戻り値: なし
 */
function bindEvents() {
  dom.btnThemeToggle.addEventListener("click", () => {
    applyTheme(appState.theme === "dark" ? "light" : "dark");
  });

  dom.tabScriptBtn.addEventListener("click", () => switchTab("script"));
  dom.tabRecorderBtn.addEventListener("click", () => switchTab("recorder"));

  dom.btnSampleDemo.addEventListener("click", () => {
    dom.pdfWarningBanner.classList.add("is-hidden");
    dom.pdfStatusText.textContent = "未選択（ローカル抽出のみ）";
    dom.scriptInput.value = getSampleScriptText();
    runScriptAnalysis();
  });

  dom.btnLongtailDemo.addEventListener("click", () => {
    dom.pdfWarningBanner.classList.add("is-hidden");
    dom.pdfStatusText.textContent = "未選択（ローカル抽出のみ）";
    dom.scriptInput.value = getLongTailScriptText();
    runScriptAnalysis();
  });

  dom.btnAnalyze.addEventListener("click", () => runScriptAnalysis());

  dom.btnClearInput.addEventListener("click", () => {
    stopSpeechPlayback();
    dom.scriptInput.value = "";
    dom.pdfWarningBanner.classList.add("is-hidden");
    dom.pdfStatusText.textContent = "未選択（ローカル抽出のみ）";
    dom.analyzeTimingLabel.textContent = "";
    appState.analysis = null;
    renderAnalysis();
  });

  dom.btnFocusPaste.addEventListener("click", () => {
    dom.scriptInput.focus();
    dom.scriptInput.scrollIntoView({ behavior: "smooth", block: "center" });
  });

  // PDF ファイル選択＆ドラッグ＆ドロップ
  dom.pdfFileInput.addEventListener("change", (ev) => {
    const file = ev.target.files && ev.target.files[0];
    handlePdfFile(file);
    ev.target.value = "";
  });

  dom.pdfDropzone.addEventListener("dragover", (ev) => {
    ev.preventDefault();
    dom.pdfDropzone.classList.add("is-dragover");
  });
  dom.pdfDropzone.addEventListener("dragleave", () => {
    dom.pdfDropzone.classList.remove("is-dragover");
  });
  dom.pdfDropzone.addEventListener("drop", (ev) => {
    ev.preventDefault();
    dom.pdfDropzone.classList.remove("is-dragover");
    const file = ev.dataTransfer && ev.dataTransfer.files && ev.dataTransfer.files[0];
    handlePdfFile(file);
  });

  // 再生バー（話速スライダーと1タッププリセット3種を常に同期する・既定 0.65x）
  const syncRatePresetUi = (rateValue) => {
    const num = Number(rateValue) || 0.65;
    dom.speechRate.value = num.toFixed(2);
    dom.speechRateValue.textContent = num.toFixed(2);
    dom.ratePresetButtons.forEach((btn) => {
      const presetNum = Number(btn.getAttribute("data-rate-preset"));
      btn.classList.toggle("is-active", Math.abs(presetNum - num) < 0.005);
    });
  };

  dom.btnPlayAll.addEventListener("click", () => playAllSentencesFrom(0));
  dom.btnStopSpeech.addEventListener("click", () => stopSpeechPlayback());
  dom.voiceSelect.addEventListener("change", () => {
    appState.userSelectedVoice = true;
  });
  dom.speechRate.addEventListener("input", () => {
    syncRatePresetUi(dom.speechRate.value);
  });
  dom.ratePresetButtons.forEach((btn) => {
    btn.addEventListener("click", () => {
      const preset = btn.getAttribute("data-rate-preset");
      syncRatePresetUi(preset);
    });
  });

  // フィルタ切替
  dom.filterButtons.forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.activeFilter = btn.getAttribute("data-filter") || "all";
      dom.filterButtons.forEach((b) =>
        b.classList.toggle("is-active", b === btn)
      );
      renderAnalysis();
    });
  });

  // 要確認一覧コピー
  dom.btnCopyReview.addEventListener("click", async () => {
    const text = buildReviewSummaryText();
    if (!text) {
      dom.copyFeedback.textContent = "先に台本を解析してください";
      return;
    }
    appState.lastCopiedReviewText = text;
    const ok = await copyTextWithFallback(text);
    dom.copyFeedback.textContent = ok
      ? "✅ 要確認一覧をコピーしました"
      : "コピーに失敗しました";
    window.setTimeout(() => {
      dom.copyFeedback.textContent = "";
    }, 3500);
  });

  // モーダル操作
  dom.editKanaInput.addEventListener("input", () => recomputeModalPreview());
  dom.editScopeSelect.addEventListener("change", () => updateScopeGuardUi());
  dom.properGlobalConfirmCheckbox.addEventListener("change", () => updateScopeGuardUi());
  dom.btnVoiceRegister.addEventListener("click", () => captureVoiceForRegistration());
  dom.btnModalAudition.addEventListener("click", () => {
    const kana = dom.editKanaInput.value.trim();
    if (!kana) {
      return;
    }
    const slowRate = Math.min(Number(dom.speechRate.value) || 0.65, 0.65);
    speakKanaText(kana, {
      label: "モーダルゆっくり試聴",
      rateOverride: slowRate,
      twoPassOverride: false,
      accentOverrides: [
        {
          phrase_index: 0,
          accent_nucleus: appState.modal.draftNucleus,
          surface_hint: kana,
        },
      ],
    });
  });
  dom.btnModalAuditionGa.addEventListener("click", () => {
    const kana = dom.editKanaInput.value.trim();
    if (!kana) {
      return;
    }
    // 平板と尾高を耳で聞き分けやすくするため、末尾に「が」が無ければ自動付与して 0.65x 単体精査再生する
    const gaKana = kana.endsWith("が") ? kana : `${kana}が`;
    speakKanaText(gaKana, {
      label: "「〜が」付き単語精査",
      rateOverride: 0.65,
      twoPassOverride: false,
      accentOverrides: [
        {
          phrase_index: 0,
          accent_nucleus: appState.modal.draftNucleus,
          surface_hint: gaKana,
        },
      ],
    });
  });
  dom.btnSaveModal.addEventListener("click", () => saveEditModal());
  dom.btnCancelModal.addEventListener("click", () => closeEditModal());
  dom.btnCloseModal.addEventListener("click", () => closeEditModal());

  // Phase 2 デスクトップ 4階層辞書コントロール
  dom.clientSelect.addEventListener("change", async () => {
    appState.desktop.selectedClientId = dom.clientSelect.value;
    renderProjectOptions();
    await refreshDesktopEntries();
    if (dom.scriptInput.value.trim()) {
      await runScriptAnalysis();
    }
  });
  dom.projectSelect.addEventListener("change", async () => {
    appState.desktop.selectedProjectId = dom.projectSelect.value;
    await refreshDesktopEntries();
    if (dom.scriptInput.value.trim()) {
      await runScriptAnalysis();
    }
  });
  dom.btnAddClient.addEventListener("click", () => {
    appState.desktop.creatingKind = "client";
    dom.contextCreateInput.placeholder = "新しいクライアント名（例: 架空クライアントA）";
    dom.contextCreateInput.value = "";
    dom.contextCreateRow.classList.remove("is-hidden");
    dom.contextCreateInput.focus();
  });
  dom.btnAddProject.addEventListener("click", () => {
    appState.desktop.creatingKind = "project";
    dom.contextCreateInput.placeholder = "新しい案件名（例: 架空案件X）";
    dom.contextCreateInput.value = "";
    dom.contextCreateRow.classList.remove("is-hidden");
    dom.contextCreateInput.focus();
  });
  dom.btnContextCreateCancel.addEventListener("click", () => {
    dom.contextCreateRow.classList.add("is-hidden");
    appState.desktop.creatingKind = null;
  });
  dom.btnContextCreateSave.addEventListener("click", async () => {
    const name = dom.contextCreateInput.value.trim();
    if (!name || !appState.desktop.creatingKind) {
      return;
    }
    try {
      await createDictContext({
        kind: appState.desktop.creatingKind,
        name,
        client_id:
          appState.desktop.creatingKind === "project"
            ? appState.desktop.selectedClientId || null
            : undefined,
      });
      dom.contextCreateRow.classList.add("is-hidden");
      appState.desktop.creatingKind = null;
      await refreshDesktopContexts();
      dom.desktopDictFeedback.textContent = `✅ 「${name}」を作成しました。`;
    } catch (err) {
      dom.desktopDictFeedback.textContent = `⚠ 作成エラー: ${err.message || err}`;
    }
  });
  dom.btnPurgeProject.addEventListener("click", async () => {
    const pid = appState.desktop.selectedProjectId;
    if (!pid) {
      dom.desktopDictFeedback.textContent = "破棄する案件を先に選択してください。";
      return;
    }
    try {
      await purgeProjectDict(pid);
      appState.desktop.selectedProjectId = "";
      await refreshDesktopContexts();
      await refreshDesktopEntries();
      if (dom.scriptInput.value.trim()) {
        await runScriptAnalysis();
      }
      dom.desktopDictFeedback.textContent = "🗑 選択中の案件辞書（NDA対象）をローカルから一括破棄しました。";
    } catch (err) {
      dom.desktopDictFeedback.textContent = `⚠ 破棄エラー: ${err.message || err}`;
    }
  });
  dom.btnOpenDictDrawer.addEventListener("click", async () => {
    await refreshDesktopEntries();
    renderDictDrawer();
    dom.dictDrawerBackdrop.classList.remove("is-hidden");
  });
  dom.btnCloseDictDrawer.addEventListener("click", () => {
    dom.dictDrawerBackdrop.classList.add("is-hidden");
  });
  dom.modalBackdrop.addEventListener("click", (ev) => {
    if (ev.target === dom.modalBackdrop) {
      closeEditModal();
    }
  });
  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" && !dom.modalBackdrop.classList.contains("is-hidden")) {
      closeEditModal();
    }
  });
}

/**
 * ユーザーが手動編集した語句が1件でもあるかを確認する（Tier 2 自動再解析で上書きしないための保護）。
 * 引数なし → 戻り値: 手動編集済みが1件でもあれば true
 */
function hasAnyUserEdit() {
  if (!appState.analysis) {
    return false;
  }
  return appState.analysis.sentences.some((s) =>
    s.accent_phrases.some((p) => p.userEdited || p.confirmed)
  );
}

/**
 * バックグラウンドで Tier 2 長尾辞書（SudachiDict 統合）を読み込み、解析エンジンへ追加する。
 * ファイル未配置や失敗時はエラー画面を出さず Tier 1 のまま静かに継続する。
 * 引数なし → 戻り値: Tier 2 読込に成功したら true
 */
async function loadTier2DictionaryInBackground() {
  if (!appState.analyzer || typeof appState.analyzer.load_tier2 !== "function") {
    return false;
  }
  try {
    const resp = await fetch("./pkg/tier2_sudachi_longtail.bin");
    if (!resp.ok) {
      return false;
    }
    const tier2Bytes = new Uint8Array(await resp.arrayBuffer());
    const added = Number(appState.analyzer.load_tier2(tier2Bytes) || 0);
    appState.tier2AddedCount = added;
    appState.totalDictTokenCount =
      typeof appState.analyzer.total_dict_token_count === "function"
        ? Number(appState.analyzer.total_dict_token_count())
        : appState.dictTokenCount + added;
    appState.tier2Ready = true;

    dom.wasmStatusPill.textContent = `✅ Tier 1+2 長尾辞書（SudachiDict統合）準備完了（${appState.totalDictTokenCount.toLocaleString("ja-JP")} 語）`;

    // まだユーザーの手動編集が入っておらずテキストが入力済みなら、Tier 2 の高精度結果へ自動更新する
    if (dom.scriptInput.value.trim() && !hasAnyUserEdit()) {
      runScriptAnalysis();
    }
    return true;
  } catch {
    return false;
  }
}

/**
 * Phase 2 デスクトップ版のクライアント・案件セレクト一覧を再描画する。
 * 引数なし → 戻り値: なし
 */
function renderProjectOptions() {
  const cid = appState.desktop.selectedClientId;
  const filtered = appState.desktop.projects.filter((p) => !cid || p.client_id === cid);
  const frag = document.createDocumentFragment();
  const noneOpt = document.createElement("option");
  noneOpt.value = "";
  noneOpt.textContent = "（案件未選択）";
  frag.appendChild(noneOpt);
  for (const p of filtered) {
    const opt = document.createElement("option");
    opt.value = p.id;
    opt.textContent = p.name;
    frag.appendChild(opt);
  }
  dom.projectSelect.replaceChildren(frag);
  if (filtered.some((p) => p.id === appState.desktop.selectedProjectId)) {
    dom.projectSelect.value = appState.desktop.selectedProjectId;
  } else if (filtered.length > 0) {
    appState.desktop.selectedProjectId = filtered[0].id;
    dom.projectSelect.value = filtered[0].id;
  } else {
    appState.desktop.selectedProjectId = "";
    dom.projectSelect.value = "";
  }
}

/**
 * Tauri IPC からクライアント・案件コンテキスト一覧を取得して UI へ反映する。
 * 引数なし → 戻り値: なし
 */
async function refreshDesktopContexts() {
  const ctx = await listDictContexts();
  appState.desktop.clients = ctx.clients || [];
  appState.desktop.projects = ctx.projects || [];

  const frag = document.createDocumentFragment();
  const noneOpt = document.createElement("option");
  noneOpt.value = "";
  noneOpt.textContent = "（クライアント未選択）";
  frag.appendChild(noneOpt);
  for (const c of appState.desktop.clients) {
    const opt = document.createElement("option");
    opt.value = c.id;
    opt.textContent = c.name;
    frag.appendChild(opt);
  }
  dom.clientSelect.replaceChildren(frag);
  if (appState.desktop.clients.some((c) => c.id === appState.desktop.selectedClientId)) {
    dom.clientSelect.value = appState.desktop.selectedClientId;
  } else if (appState.desktop.clients.length > 0) {
    appState.desktop.selectedClientId = appState.desktop.clients[0].id;
    dom.clientSelect.value = appState.desktop.selectedClientId;
  } else {
    appState.desktop.selectedClientId = "";
  }
  renderProjectOptions();
}

/**
 * 現在のクライアント・案件で有効なユーザー辞書登録語一覧を取得し件数を更新する。
 * 引数なし → 戻り値: なし
 */
async function refreshDesktopEntries() {
  const entries = await listUserDictEntries({
    client_id: appState.desktop.selectedClientId || null,
    project_id: appState.desktop.selectedProjectId || null,
  });
  appState.desktop.entries = Array.isArray(entries) ? entries : [];
  dom.desktopDictCount.textContent = String(appState.desktop.entries.length);
}

/**
 * 登録語一覧ドロワーの中身を安全な DOM API で描画する。
 * 引数なし → 戻り値: なし
 */
function renderDictDrawer() {
  const frag = document.createDocumentFragment();
  if (appState.desktop.entries.length === 0) {
    const p = document.createElement("p");
    p.className = "empty-state";
    p.textContent = "この文脈に登録されている語句はまだありません。";
    frag.appendChild(p);
  } else {
    for (const entry of appState.desktop.entries) {
      const row = document.createElement("div");
      row.className = "dict-entry-row";

      const info = document.createElement("div");
      const title = document.createElement("strong");
      title.textContent = `${entry.surface} → ${entry.reading_hiragana}（核:${entry.accent_nucleus}）`;
      const meta = document.createElement("div");
      meta.className = "helper-text";
      meta.textContent = `スコープ: ${entry.scope}${entry.is_proper_noun ? " / 固有名詞" : ""}`;
      info.append(title, meta);

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-danger btn-sm";
      delBtn.textContent = "削除";
      delBtn.addEventListener("click", async () => {
        await deleteUserDictEntry(entry.id);
        await refreshDesktopEntries();
        renderDictDrawer();
        if (dom.scriptInput.value.trim()) {
          await runScriptAnalysis();
        }
      });

      row.append(info, delBtn);
      frag.appendChild(row);
    }
  }
  dom.dictDrawerList.replaceChildren(frag);
}

/**
 * Phase 2 Tauri デスクトップ環境を検出し、4階層辞書・内蔵 TTS・縦書き復元 UI を有効化する。
 * 引数なし → 戻り値: デスクトップ初期化に成功したら true
 */
async function initDesktopMode() {
  if (!isTauriDesktop()) {
    return false;
  }
  appState.desktop.enabled = true;
  dom.appModePill.textContent = "Phase 2 Desktop (Tauri)";
  dom.storageModePill.textContent = "🗂 4階層ローカル辞書（0600永続・外部送信ゼロ）";
  dom.modalPhaseFootnote.textContent =
    "※ デスクトップ版では選んだスコープのローカル辞書（0600）へ保存されます（台本本文の自動保存は行いません）。";
  dom.desktopDictBar.classList.remove("is-hidden");
  dom.verticalPdfToggleWrap.classList.remove("is-hidden");

  const status = await getDesktopStatus();
  appState.desktop.status = status;
  appState.totalDictTokenCount = Number(status.dict_total_tokens || 0);
  dom.wasmStatusPill.textContent = `✅ Desktop エンジン準備完了（辞書 ${appState.totalDictTokenCount.toLocaleString("ja-JP")} 語）`;
  dom.bridgeStatusPill.textContent = `🔊 内蔵 TTS: ${status.active_default_engine || "VOICEVOX Core"}`;

  // 利用可能エンジン一覧をデスクトップ TTS セレクトへ反映する（右端省略が起きない簡潔表記を維持）
  const engFrag = document.createDocumentFragment();
  const autoOpt = document.createElement("option");
  autoOpt.value = "auto";
  autoOpt.textContent = "自動（VOICEVOX → Core 0.65x → Irodori → piper 1.55）";
  engFrag.appendChild(autoOpt);
  for (const eng of status.available_engines || []) {
    const opt = document.createElement("option");
    opt.value = eng;
    opt.textContent = eng;
    engFrag.appendChild(opt);
  }
  dom.desktopTtsEngineSelect.replaceChildren(engFrag);

  await refreshDesktopContexts();
  await refreshDesktopEntries();
  refreshVoices();
  return true;
}

/**
 * 統合 Wasm モジュールと Tier 1 辞書バイナリを同一オリジンから読み込み、アプリを起動する。
 * Tauri 環境では自動的に Phase 2 デスクトップモード（4階層辞書・内蔵 TTS・声登録・縦書き復元）を有効化する。
 * 引数なし → 戻り値: なし
 */
async function bootstrap() {
  // URL クエリ（?theme=dark / ?demo=1 / ?demo=longtail）を最初に確認して初期状態を揃える
  const params = new URLSearchParams(window.location.search);
  if (params.get("theme") === "dark") {
    applyTheme("dark");
  } else {
    applyTheme("light");
  }

  bindEvents();
  warmupSpeechSynthesis();

  // 20語録音補助タブを並行初期化する
  initRecorderTab({
    progressPill: dom.recorderProgressPill,
    statusText: dom.recorderStatusText,
    wordGrid: dom.recorderWordGrid,
    btnWipeAll: dom.btnWipeAllRecordings,
  });

  // Wasm 本体（モーダル内 recompute_phrase_wasm および Phase 1 Web 解析用）を初期化する
  const tStart = performance.now();
  try {
    await initWasm();
    if (isTauriDesktop()) {
      appState.wasmReady = true;
      await initDesktopMode();
    } else {
      const dictResp = await fetch("./pkg/tier1_naist_jdic.bin");
      if (!dictResp.ok) {
        throw new Error(`辞書取得エラー HTTP ${dictResp.status}`);
      }
      const dictBytes = new Uint8Array(await dictResp.arrayBuffer());
      appState.analyzer = new WasmTaibonAnalyzer(dictBytes);
      appState.dictTokenCount = appState.analyzer.dict_token_count();
      appState.totalDictTokenCount = appState.dictTokenCount;
      appState.wasmReady = true;

      const loadMs = (performance.now() - tStart).toFixed(0);
      dom.wasmStatusPill.textContent = `✅ Wasm 準備完了（Tier 1 辞書 ${appState.dictTokenCount.toLocaleString("ja-JP")} 語 / ${loadMs} ms）`;
    }

    // `?demo=1` または `?demo=longtail` が付いていれば起動直後に即解析する
    if (params.get("demo") === "longtail") {
      dom.scriptInput.value = getLongTailScriptText();
      await runScriptAnalysis();
    } else if (params.get("demo") === "1") {
      dom.scriptInput.value = getSampleScriptText();
      await runScriptAnalysis();
    }

    // Phase 1 Web モード時のみ Tier 2 バックグラウンド読込とローカル高音質ブリッジ確認を行う
    if (!appState.desktop.enabled) {
      loadTier2DictionaryInBackground();
      probeLocalTtsBridge();
    }
  } catch (err) {
    dom.wasmStatusPill.textContent = `⚠ エンジン読込失敗: ${err.message || err}`;
  }

  // ローカル E2E テストから状態参照・PDF バイト列投入・声登録・WAV ユーティリティ検証ができる最小フックを公開する
  window.__TAIBON_APP__ = {
    state: appState,
    handlePdfBytes,
    buildReviewSummaryText,
    encodeWav16BitMono,
    wipeFloat32Buffer,
    probeLocalTtsBridge,
    runVoiceAccentRegistration,
  };
}

bootstrap();
