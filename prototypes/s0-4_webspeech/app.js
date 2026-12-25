// app.js — S0-4 Web Speech API 再生ループの制御・音声ウォームアップ・onstart 遅延計測モジュール
// innerHTML / eval / 外部通信を一切使わず、textContent と DOM API（要素生成命令）だけで安全に画面を更新する

"use strict";

/**
 * テスト用の完全オリジナル台本例文（漢字原文と編集用の初期かな）
 */
const PRESETS = [
  {
    kanji: "早急に代替案を精査し、重複した記述を割愛します。",
    kana: "さっきゅうに だいたいあんを せいさし、ちょうふくした きじゅつを かつあいします。",
  },
  {
    kanji: "橋を渡る前に、端の席で箸を置いた。",
    kana: "はしを わたる まえに、はしの せきで はしを おいた。",
  },
  {
    kanji: "冷たい雨が降る午後に、甘い飴をひとつ口に含んだ。",
    kana: "つめたい あめが ふる ごごに、あまい あめを ひとつ くちに ふくんだ。",
  },
];

// 画面の操作部品（DOM: HTML の設計図をプログラムから触るための窓口）をまとめて取得する
const els = {
  apiSupportStatus: document.getElementById("api-support-status"),
  warmupStatus: document.getElementById("warmup-status"),
  voiceCountStatus: document.getElementById("voice-count-status"),
  voiceSelect: document.getElementById("voice-select"),
  voiceList: document.getElementById("voice-list"),
  btnRefreshVoices: document.getElementById("btn-refresh-voices"),
  kanjiInput: document.getElementById("kanji-input"),
  kanaInput: document.getElementById("kana-input"),
  rateRange: document.getElementById("rate-range"),
  rateValue: document.getElementById("rate-value"),
  pitchRange: document.getElementById("pitch-range"),
  pitchValue: document.getElementById("pitch-value"),
  btnSpeak: document.getElementById("btn-speak"),
  btnRapidTest: document.getElementById("btn-rapid-test"),
  btnStop: document.getElementById("btn-stop"),
  btnClearLog: document.getElementById("btn-clear-log"),
  prevUtteranceText: document.getElementById("prev-utterance-text"),
  currUtteranceText: document.getElementById("curr-utterance-text"),
  latestLatency: document.getElementById("latest-latency"),
  statsLatency: document.getElementById("stats-latency"),
  playbackState: document.getElementById("playback-state"),
  historyTbody: document.getElementById("history-tbody"),
};

// ページ起動時刻と、計測結果を蓄積するローカル状態（ネットワーク送信は行わない）
const bootTimeMs = performance.now();
const state = {
  voices: [],
  warmupDoneMs: null,
  runCount: 0,
  lastSentKana: null,
  activeRunId: 0,
  onstartLatenciesMs: [],
  records: [],
};

/**
 * 指定された音声が日本語（ja-JP または ja）かどうかを判定する。
 * voice: SpeechSynthesisVoice オブジェクト → 戻り値: 日本語音声なら true
 */
function isJapaneseVoice(voice) {
  const lang = (voice.lang || "").toLowerCase();
  return lang === "ja" || lang.startsWith("ja-") || lang.startsWith("ja_");
}

/**
 * 日本語音声の中からローカル完結（外部送信なし）かつ自然な既定候補を優先選択する。
 * voices: 利用可能な全音声配列 → 戻り値: 優先選択された音声のインデックス（無ければ -1）
 */
function pickPreferredVoiceIndex(voices) {
  if (voices.length === 0) {
    return -1;
  }
  // プライバシー保護のため、まずローカル完結（localService === true）の日本語音声を最優先で探す
  const preferredLocalNames = ["kyoko", "otoya", "o-ren", "hattori", "haruka", "ayumi", "ichiro"];
  for (const keyword of preferredLocalNames) {
    const idx = voices.findIndex(
      (v) => v.localService && isJapaneseVoice(v) && (v.name || "").toLowerCase().includes(keyword)
    );
    if (idx !== -1) {
      return idx;
    }
  }
  const firstLocalJa = voices.findIndex((v) => v.localService && isJapaneseVoice(v));
  if (firstLocalJa !== -1) {
    return firstLocalJa;
  }
  const firstAnyJa = voices.findIndex((v) => isJapaneseVoice(v));
  return firstAnyJa !== -1 ? firstAnyJa : 0;
}

/**
 * speechSynthesis.getVoices() を呼び出して音声リストを更新し、セレクト欄と一覧へ反映する。
 * sourceLabel: 呼び出し元（例: "初回読込" / "voiceschanged"） → 戻り値: 取得できた音声数
 */
function loadVoices(sourceLabel) {
  if (!("speechSynthesis" in window)) {
    return 0;
  }

  const voices = window.speechSynthesis.getVoices() || [];
  state.voices = voices;

  // 日本語音声を先頭に並べ替えつつ、元の SpeechSynthesisVoice 参照を保持する
  const jaVoices = voices.filter((v) => isJapaneseVoice(v));
  els.voiceCountStatus.textContent = `${voices.length} / ${jaVoices.length}`;

  if (voices.length > 0 && state.warmupDoneMs === null) {
    state.warmupDoneMs = performance.now() - bootTimeMs;
    els.warmupStatus.textContent = `完了（${state.warmupDoneMs.toFixed(1)} ms / ${sourceLabel}）`;
  } else if (voices.length === 0) {
    els.warmupStatus.textContent = `音声 0 件（${sourceLabel} 待機中）`;
  }

  // セレクトボックスと一覧リストを安全な DOM API（createElement + replaceChildren）で作り直す
  const prevSelectedUri = els.voiceSelect.value;
  const selectFrag = document.createDocumentFragment();
  const listFrag = document.createDocumentFragment();

  if (voices.length === 0) {
    const opt = document.createElement("option");
    opt.value = "";
    opt.textContent = "（利用可能な音声がまだ見つかりません）";
    selectFrag.appendChild(opt);
  } else {
    voices.forEach((voice, idx) => {
      const label = `${voice.name} [${voice.lang}]${voice.localService ? " (ローカル)" : " (ネットワーク音声)"}`;

      const opt = document.createElement("option");
      opt.value = String(idx);
      opt.textContent = label;
      selectFrag.appendChild(opt);

      const li = document.createElement("li");
      li.textContent = label;
      if (isJapaneseVoice(voice)) {
        li.classList.add("is-ja");
      }
      listFrag.appendChild(li);
    });
  }

  els.voiceSelect.replaceChildren(selectFrag);
  els.voiceList.replaceChildren(listFrag);

  // ユーザーが既に選んだ音声があれば維持し、未選択なら日本語優先音声を自動選択する
  if (voices.length > 0) {
    const prevIdx = Number(prevSelectedUri);
    if (prevSelectedUri !== "" && Number.isInteger(prevIdx) && prevIdx >= 0 && prevIdx < voices.length) {
      els.voiceSelect.value = prevSelectedUri;
    } else {
      const preferredIdx = pickPreferredVoiceIndex(voices);
      if (preferredIdx >= 0) {
        els.voiceSelect.value = String(preferredIdx);
      }
    }
  }

  return voices.length;
}

/**
 * ページ起動時に音声リストを事前ウォームアップする（voiceschanged と短時間リトライの両方に対応）。
 * 引数なし → 戻り値: なし
 */
function warmupVoices() {
  if (!("speechSynthesis" in window) || typeof window.SpeechSynthesisUtterance !== "function") {
    els.apiSupportStatus.textContent = "非対応（Web Speech API なし）";
    els.warmupStatus.textContent = "利用不可";
    els.btnSpeak.disabled = true;
    els.btnRapidTest.disabled = true;
    els.btnStop.disabled = true;
    return;
  }

  els.apiSupportStatus.textContent = "対応済み（speechSynthesis 利用可）";

  // ブラウザによっては初回 getVoices() が空配列を返し、数ミリ秒後に voiceschanged が届くため両方で受け止める
  loadVoices("初回呼出");
  window.speechSynthesis.addEventListener("voiceschanged", () => {
    loadVoices("voiceschanged");
  });

  // voiceschanged が発火しない環境向けの安全な保険（最大 10 回・150ms 間隔で自動終了）
  let retries = 0;
  const timerId = window.setInterval(() => {
    retries += 1;
    const count = loadVoices(`遅延確認#${retries}`);
    if (count > 0 || retries >= 10) {
      window.clearInterval(timerId);
    }
  }, 150);
}

/**
 * 配列の中央値（大きさ順に並べたど真ん中の値）を計算する。
 * values: 数値配列 → 戻り値: 中央値（空なら null）
 */
function computeMedian(values) {
  if (values.length === 0) {
    return null;
  }
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  if (sorted.length % 2 === 1) {
    return sorted[mid];
  }
  return (sorted[mid - 1] + sorted[mid]) / 2;
}

/**
 * クリック→onstart 遅延の統計表示（中央値 / 最小 / 最大）を更新する。
 * 引数なし → 戻り値: なし
 */
function updateLatencyStats() {
  const arr = state.onstartLatenciesMs;
  if (arr.length === 0) {
    els.statsLatency.textContent = "- / - / - ms";
    return;
  }
  const med = computeMedian(arr);
  const min = Math.min(...arr);
  const max = Math.max(...arr);
  els.statsLatency.textContent = `${med.toFixed(1)} / ${min.toFixed(1)} / ${max.toFixed(1)} ms (n=${arr.length})`;
}

/**
 * 計測履歴テーブルへ新しい1行を先頭追加し、後から onstart / onend セルを書き換えられる参照を返す。
 * record: 履歴データオブジェクト → 戻り値: 更新対象セルの参照マップ
 */
function appendHistoryRow(record) {
  const tr = document.createElement("tr");

  const tdId = document.createElement("td");
  tdId.textContent = String(record.id);

  const tdTime = document.createElement("td");
  tdTime.textContent = record.timestamp;

  const tdText = document.createElement("td");
  tdText.textContent = record.utteranceText;

  const tdDiff = document.createElement("td");
  tdDiff.textContent = record.diffFromKanji ? "はい（かな優先）" : "同一文字列";

  const tdVoice = document.createElement("td");
  tdVoice.textContent = record.voiceLabel;

  const tdStart = document.createElement("td");
  tdStart.textContent = "計測中...";

  const tdEnd = document.createElement("td");
  tdEnd.textContent = "-";

  const tdStatus = document.createElement("td");
  tdStatus.textContent = "queued";

  tr.append(tdId, tdTime, tdText, tdDiff, tdVoice, tdStart, tdEnd, tdStatus);
  els.historyTbody.prepend(tr);

  return { tdStart, tdEnd, tdStatus };
}

/**
 * かな編集欄のテキストを取り出し、cancel() で直前の再生キューを即リセットしてから読み上げを実行する。
 * triggerLabel: 実行契機メモ（通常クリック / 連続検証など） → 戻り値: 計測レコード
 */
function speakEditedKana(triggerLabel) {
  const kanaText = els.kanaInput.value.trim();
  const kanjiText = els.kanjiInput.value.trim();

  if (!kanaText) {
    els.playbackState.textContent = "読み（かな）欄が空です";
    return null;
  }

  // レジの待ち行列を丸ごと空にしてすぐ次の客を呼ぶように、再生直前に cancel() で即リセットする
  const tClick = performance.now();
  window.speechSynthesis.cancel();

  // 重要: 漢字原文ではなく、必ず編集済みのかな文字列だけで SpeechSynthesisUtterance を生成する
  const utterance = new window.SpeechSynthesisUtterance(kanaText);
  utterance.lang = "ja-JP";
  utterance.rate = Number(els.rateRange.value) || 1.0;
  utterance.pitch = Number(els.pitchRange.value) || 1.0;

  const selectedIdx = Number(els.voiceSelect.value);
  let voiceLabel = "ブラウザ既定 (ja-JP)";
  if (Number.isInteger(selectedIdx) && state.voices[selectedIdx]) {
    utterance.voice = state.voices[selectedIdx];
    utterance.lang = state.voices[selectedIdx].lang || "ja-JP";
    voiceLabel = `${state.voices[selectedIdx].name} [${utterance.lang}]`;
  }

  // 変更前後の比較欄を更新し、実際に utterance.text へ渡された文字列を画面上で目視検証できるようにする
  if (state.lastSentKana !== null) {
    els.prevUtteranceText.textContent = state.lastSentKana;
  }
  els.currUtteranceText.textContent = utterance.text;
  state.lastSentKana = utterance.text;

  state.runCount += 1;
  const runId = state.runCount;
  state.activeRunId = runId;

  const now = new Date();
  const timestamp = now.toTimeString().slice(0, 8);
  const record = {
    id: runId,
    timestamp,
    trigger: triggerLabel,
    utteranceText: utterance.text,
    kanjiSourceText: kanjiText,
    diffFromKanji: utterance.text !== kanjiText,
    voiceLabel,
    startLatencyMs: null,
    endLatencyMs: null,
    status: "queued",
  };
  state.records.push(record);
  const rowCells = appendHistoryRow(record);
  els.playbackState.textContent = `#${runId} 再生要求送信 (${triggerLabel})`;

  // 音声の発声が始まった瞬間（onstart）でクリックからの遅延（ms）を確定する
  utterance.onstart = () => {
    const latency = performance.now() - tClick;
    record.startLatencyMs = latency;
    record.status = "started";
    state.onstartLatenciesMs.push(latency);

    rowCells.tdStart.textContent = `${latency.toFixed(1)} ms`;
    rowCells.tdStatus.textContent = "speaking";
    els.latestLatency.textContent = `${latency.toFixed(1)} ms`;
    els.playbackState.textContent = `#${runId} 発声中 (${latency.toFixed(1)} ms)`;
    updateLatencyStats();
  };

  // 読み上げが末尾まで完了したとき（onend）の経過時間を記録する
  utterance.onend = () => {
    const totalMs = performance.now() - tClick;
    record.endLatencyMs = totalMs;
    record.status = "ended";
    rowCells.tdEnd.textContent = `${totalMs.toFixed(1)} ms`;
    rowCells.tdStatus.textContent = "ended";
    if (state.activeRunId === runId) {
      els.playbackState.textContent = `#${runId} 完了 (${totalMs.toFixed(1)} ms)`;
    }
  };

  // cancel() による割り込みキャンセルやエラー（onerror）も隠さずログへ残す
  utterance.onerror = (event) => {
    const errCode = event && event.error ? event.error : "unknown";
    const elapsedMs = performance.now() - tClick;
    record.status = `error:${errCode}`;
    rowCells.tdEnd.textContent = `${elapsedMs.toFixed(1)} ms`;
    rowCells.tdStatus.textContent = errCode === "interrupted" || errCode === "canceled"
      ? `canceled (${errCode})`
      : `error (${errCode})`;
    if (state.activeRunId === runId) {
      els.playbackState.textContent = `#${runId} ${rowCells.tdStatus.textContent}`;
    }
  };

  window.speechSynthesis.speak(utterance);
  return record;
}

/**
 * 指定番号のプリセット例文を漢字欄・かな欄へ読み込む。
 * index: PRESETS の番号 → 戻り値: なし
 */
function applyPreset(index) {
  const preset = PRESETS[index];
  if (!preset) {
    return;
  }
  els.kanjiInput.value = preset.kanji;
  els.kanaInput.value = preset.kana;
}

/**
 * すべてのボタン・スライダーにイベントリスナーを登録し、初期例文と音声ウォームアップを開始する。
 * 引数なし → 戻り値: なし
 */
function initApp() {
  applyPreset(0);
  warmupVoices();

  // プリセット切替ボタン群のクリック処理
  document.querySelectorAll(".btn-chip").forEach((btn) => {
    btn.addEventListener("click", () => {
      const idx = Number(btn.getAttribute("data-preset"));
      applyPreset(idx);
    });
  });

  els.rateRange.addEventListener("input", () => {
    els.rateValue.textContent = Number(els.rateRange.value).toFixed(2);
  });

  els.pitchRange.addEventListener("input", () => {
    els.pitchValue.textContent = Number(els.pitchRange.value).toFixed(2);
  });

  els.btnRefreshVoices.addEventListener("click", () => {
    loadVoices("手動再取得");
  });

  els.btnSpeak.addEventListener("click", () => {
    speakEditedKana("通常再生");
  });

  // 250ms 間隔でかなを微修正して連続再生し、1本目が cancel() で即切り替わるか検証する
  els.btnRapidTest.addEventListener("click", () => {
    speakEditedKana("連続1回目");
    window.setTimeout(() => {
      speakEditedKana("連続2回目(即切替)");
    }, 250);
  });

  els.btnStop.addEventListener("click", () => {
    if ("speechSynthesis" in window) {
      window.speechSynthesis.cancel();
    }
    els.playbackState.textContent = "手動停止 (cancel())";
  });

  els.btnClearLog.addEventListener("click", () => {
    state.onstartLatenciesMs = [];
    state.records = [];
    els.historyTbody.replaceChildren();
    els.latestLatency.textContent = "- ms";
    updateLatencyStats();
    els.playbackState.textContent = "履歴をクリアしました";
  });

  // 自動検証（ローカルブラウザテスト）用に状態参照だけを window へ公開する（外部送信なし）
  window.__S04_STATE__ = state;
}

initApp();
