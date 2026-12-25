// recorder.js — S0-3 助詞付き20語録音補助モジュール（ブラウザ内メモリ完結・WAV生成・即時ゼロ埋め破棄）
// 録音音声を外部へ一切送信せず、Float32Array バッファから16-bit PCM WAV を生成して手元へ保存します

/**
 * 浮動小数点 PCM（音の波形データ配列）の全要素を 0.0 で上書きし、メモリ上の音声データを即時破棄する。
 * samples: 録音波形の Float32Array → 戻り値: ゼロ埋めしたサンプル数
 */
export function wipeFloat32Buffer(samples) {
  if (!(samples instanceof Float32Array)) {
    return 0;
  }
  // 録音テープに無音を上書きして跡形もなく消す処理
  samples.fill(0.0);
  return samples.length;
}

/**
 * 複数の Float32Array チャンクを1本のモノラル配列へ連結し、元のチャンク配列は即座にゼロ埋め破棄する。
 * chunks: 録音中に集まった Float32Array の配列 → 戻り値: 連結済みの Float32Array
 */
function mergeAndWipeChunks(chunks) {
  let totalLength = 0;
  for (const chunk of chunks) {
    totalLength += chunk.length;
  }
  const merged = new Float32Array(totalLength);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.length;
    wipeFloat32Buffer(chunk);
  }
  chunks.length = 0;
  return merged;
}

/**
 * モノラル Float32Array 波形を 16-bit PCM WAV ファイル（RIFF 形式バイナリ）へローカル変換する。
 * samples: -1.0〜1.0 の波形配列、sampleRate: サンプリング周波数（Hz） → 戻り値: WAV バイナリの ArrayBuffer
 */
export function encodeWav16BitMono(samples, sampleRate) {
  const numChannels = 1;
  const bitsPerSample = 16;
  const bytesPerSample = bitsPerSample / 8;
  const dataByteLength = samples.length * bytesPerSample;
  const buffer = new ArrayBuffer(44 + dataByteLength);
  const view = new DataView(buffer);

  // WAV ファイル先頭 44 バイトの「名札（ヘッダ）」を1項目ずつ書き込む工程
  writeAscii(view, 0, "RIFF");
  view.setUint32(4, 36 + dataByteLength, true);
  writeAscii(view, 8, "WAVE");
  writeAscii(view, 12, "fmt ");
  view.setUint32(16, 16, true); // PCM フォーマットチャンク長
  view.setUint16(20, 1, true); // リニア PCM（無圧縮）
  view.setUint16(22, numChannels, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * numChannels * bytesPerSample, true);
  view.setUint16(32, numChannels * bytesPerSample, true);
  view.setUint16(34, bitsPerSample, true);
  writeAscii(view, 36, "data");
  view.setUint32(40, dataByteLength, true);

  // -1.0〜1.0 の小数波形を 16 ビット整数（-32768〜32767）へ量子化して並べる
  let offset = 44;
  for (let i = 0; i < samples.length; i += 1) {
    const clamped = Math.max(-1, Math.min(1, samples[i]));
    const int16 = clamped < 0 ? Math.round(clamped * 0x8000) : Math.round(clamped * 0x7fff);
    view.setInt16(offset, int16, true);
    offset += 2;
  }

  return buffer;
}

/**
 * DataView の指定位置へ ASCII 文字列を書き込む補助関数。
 * view: 書き込み先 DataView、offset: 開始バイト位置、str: ASCII 文字列 → 戻り値: なし
 */
function writeAscii(view, offset, str) {
  for (let i = 0; i < str.length; i += 1) {
    view.setUint8(offset + i, str.charCodeAt(i));
  }
}

/**
 * カテゴリの英語コードを分かりやすい日本語ラベルへ変換する。
 * category: "heiban" | "odaka" | "atamadaka" | "nakadaka" → 戻り値: 日本語ラベル
 */
function formatCategoryLabel(category) {
  const map = {
    heiban: "平板 (0)",
    odaka: "尾高 (N)",
    atamadaka: "頭高 (1)",
    nakadaka: "中高",
  };
  return map[category] || category;
}

/**
 * 20語録音補助タブを初期化する（word_list JSON の読み込み・録音 UI 生成・ゼロ破棄制御）。
 * dom: 画面要素の参照マップ → 戻り値: なし
 */
export async function initRecorderTab(dom) {
  const recState = {
    words: [],
    entries: new Map(), // id -> { pcm: Float32Array | null, sampleRate: number, blobUrl: string | null, saved: boolean, wiped: boolean }
    activeId: null,
    audioCtx: null,
    mediaStream: null,
    sourceNode: null,
    processorNode: null,
    chunks: [],
  };

  /**
   * 録音進捗バッジ（何語録音済みか）を更新する。引数なし → 戻り値: なし
   */
  function updateProgress() {
    let recordedCount = 0;
    for (const entry of recState.entries.values()) {
      if (entry.pcm !== null || entry.saved) {
        recordedCount += 1;
      }
    }
    dom.progressPill.textContent = `録音進捗: ${recordedCount} / ${recState.words.length} 語`;
  }

  /**
   * 特定1語分の録音バッファ（Float32Array）とローカル Blob URL を安全にゼロ埋め破棄する。
   * wordId: 語ID（例: "01"） → 戻り値: なし
   */
  function wipeWordBuffer(wordId) {
    const entry = recState.entries.get(wordId);
    if (!entry) {
      return;
    }
    if (entry.pcm) {
      wipeFloat32Buffer(entry.pcm);
      entry.pcm = null;
    }
    if (entry.blobUrl) {
      URL.revokeObjectURL(entry.blobUrl);
      entry.blobUrl = null;
    }
    entry.wiped = true;
    renderWordGrid();
    updateProgress();
  }

  /**
   * 進行中のマイク録音を停止し、収集した波形を1本の Float32Array へ確定する。
   * 引数なし → 戻り値: なし
   */
  async function stopActiveRecording() {
    const wordId = recState.activeId;
    if (!wordId) {
      return;
    }
    recState.activeId = null;

    if (recState.processorNode) {
      recState.processorNode.disconnect();
      recState.processorNode.onaudioprocess = null;
      recState.processorNode = null;
    }
    if (recState.sourceNode) {
      recState.sourceNode.disconnect();
      recState.sourceNode = null;
    }
    if (recState.mediaStream) {
      for (const track of recState.mediaStream.getTracks()) {
        track.stop();
      }
      recState.mediaStream = null;
    }

    const sampleRate = recState.audioCtx ? recState.audioCtx.sampleRate : 44100;
    if (recState.audioCtx) {
      try {
        await recState.audioCtx.close();
      } catch {
        // AudioContext の終了例外は無視して続行する
      }
      recState.audioCtx = null;
    }

    // 録音チャンクを連結し、古いバッファが残っていれば先にゼロ埋めして差し替える
    const mergedPcm = mergeAndWipeChunks(recState.chunks);
    const prev = recState.entries.get(wordId);
    if (prev && prev.pcm) {
      wipeFloat32Buffer(prev.pcm);
    }
    if (prev && prev.blobUrl) {
      URL.revokeObjectURL(prev.blobUrl);
    }

    const wavBuffer = encodeWav16BitMono(mergedPcm, sampleRate);
    const wavBlob = new Blob([wavBuffer], { type: "audio/wav" });
    const blobUrl = URL.createObjectURL(wavBlob);

    recState.entries.set(wordId, {
      pcm: mergedPcm,
      sampleRate,
      blobUrl,
      saved: prev ? prev.saved : false,
      wiped: false,
    });

    const durationSec = (mergedPcm.length / sampleRate).toFixed(2);
    dom.statusText.textContent = `語 #${wordId} の録音を停止しました（${durationSec} 秒 / ${sampleRate} Hz・メモリ内のみ保持）`;
    renderWordGrid();
    updateProgress();
  }

  /**
   * 指定した語のマイク録音を開始する（ブラウザ内蔵の Web Audio API で生 PCM を取得）。
   * wordId: 語ID → 戻り値: なし
   */
  async function startRecording(wordId) {
    if (recState.activeId) {
      await stopActiveRecording();
    }
    if (!navigator.mediaDevices || typeof navigator.mediaDevices.getUserMedia !== "function") {
      dom.statusText.textContent = "このブラウザ環境ではマイク録音 API（getUserMedia）を利用できません。";
      return;
    }

    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false },
      });
      const AudioCtx = window.AudioContext || window.webkitAudioContext;
      const audioCtx = new AudioCtx();
      const source = audioCtx.createMediaStreamSource(stream);
      const processor = audioCtx.createScriptProcessor(4096, 1, 1);

      recState.chunks = [];
      processor.onaudioprocess = (event) => {
        const input = event.inputBuffer.getChannelData(0);
        // 入力バッファは使い回されるため、新しい配列へ複製して安全に記録する
        recState.chunks.push(new Float32Array(input));
      };

      source.connect(processor);
      processor.connect(audioCtx.destination);

      recState.audioCtx = audioCtx;
      recState.mediaStream = stream;
      recState.sourceNode = source;
      recState.processorNode = processor;
      recState.activeId = wordId;

      dom.statusText.textContent = `語 #${wordId} を録音中... 読み終えたら「■ 停止」を押してください。`;
      renderWordGrid();
    } catch (err) {
      dom.statusText.textContent = `マイク起動をキャンセルまたは拒否されました（${err.message || err}）`;
    }
  }

  /**
   * 録音済み Float32Array から WAV ファイルをローカル保存（ダウンロード）する。
   * word: 語オブジェクト → 戻り値: なし
   */
  function downloadWordWav(word) {
    const entry = recState.entries.get(word.id);
    if (!entry || !entry.pcm) {
      return;
    }
    const wavBuffer = encodeWav16BitMono(entry.pcm, entry.sampleRate);
    const blob = new Blob([wavBuffer], { type: "audio/wav" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${word.id}_${word.reading_hiragana}.wav`;
    document.body.appendChild(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);

    entry.saved = true;
    dom.statusText.textContent = `${word.id}_${word.reading_hiragana}.wav を保存しました。不要になったら「🧹 ゼロ破棄」でメモリを消去できます。`;
    renderWordGrid();
    updateProgress();
  }

  /**
   * 20語のカード一覧を安全な DOM API（createElement + replaceChildren）で描画する。
   * 引数なし → 戻り値: なし
   */
  function renderWordGrid() {
    const frag = document.createDocumentFragment();

    for (const word of recState.words) {
      const entry = recState.entries.get(word.id) || {
        pcm: null,
        blobUrl: null,
        saved: false,
        wiped: false,
      };
      const isRecording = recState.activeId === word.id;

      const card = document.createElement("article");
      card.className = "word-card";

      const head = document.createElement("div");
      head.className = "word-card-head";

      const titleWrap = document.createElement("div");
      const surf = document.createElement("span");
      surf.className = "word-surface";
      surf.textContent = `${word.id}. ${word.surface}`;
      const reading = document.createElement("div");
      reading.className = "word-reading";
      reading.textContent = `${word.reading_hiragana}（${word.word_moras}拍＋が）`;
      titleWrap.append(surf, reading);

      const catPill = document.createElement("span");
      catPill.className = "pill";
      catPill.textContent = formatCategoryLabel(word.category);
      head.append(titleWrap, catPill);

      const note = document.createElement("p");
      note.className = "word-note";
      note.textContent = word.contrast_note;

      const status = document.createElement("div");
      status.className = "word-status";
      if (isRecording) {
        status.textContent = "● 録音中...";
      } else if (entry.pcm) {
        const sec = (entry.pcm.length / entry.sampleRate).toFixed(2);
        status.textContent = entry.saved
          ? `✅ WAV保存済（${sec}秒・メモリ保持中）`
          : `🎙 録音済（${sec}秒・未保存）`;
      } else if (entry.wiped) {
        status.textContent = entry.saved
          ? "🧹 保存済・メモリゼロ破棄完了"
          : "🧹 バッファをゼロ破棄済";
      } else {
        status.textContent = "未録音";
      }

      const actions = document.createElement("div");
      actions.className = "word-actions";

      const recBtn = document.createElement("button");
      recBtn.type = "button";
      recBtn.className = isRecording ? "btn btn-danger btn-sm" : "btn btn-primary btn-sm";
      recBtn.textContent = isRecording ? "■ 停止" : "● 録音";
      recBtn.addEventListener("click", () => {
        if (isRecording) {
          stopActiveRecording();
        } else {
          startRecording(word.id);
        }
      });
      actions.appendChild(recBtn);

      if (entry.blobUrl) {
        const playBtn = document.createElement("button");
        playBtn.type = "button";
        playBtn.className = "btn btn-sm";
        playBtn.textContent = "▶ 確認";
        playBtn.addEventListener("click", () => {
          const audio = new Audio(entry.blobUrl);
          audio.play().catch(() => {});
        });
        actions.appendChild(playBtn);
      }

      if (entry.pcm) {
        const dlBtn = document.createElement("button");
        dlBtn.type = "button";
        dlBtn.className = "btn btn-ok btn-sm";
        dlBtn.textContent = "⬇ WAV保存";
        dlBtn.addEventListener("click", () => downloadWordWav(word));
        actions.appendChild(dlBtn);

        const wipeBtn = document.createElement("button");
        wipeBtn.type = "button";
        wipeBtn.className = "btn btn-danger btn-sm";
        wipeBtn.textContent = "🧹 ゼロ破棄";
        wipeBtn.addEventListener("click", () => {
          wipeWordBuffer(word.id);
          dom.statusText.textContent = `語 #${word.id} の Float32 バッファを 0.0 で上書き破棄しました。`;
        });
        actions.appendChild(wipeBtn);
      }

      card.append(head, note, status, actions);
      frag.appendChild(card);
    }

    dom.wordGrid.replaceChildren(frag);
  }

  // 「全録音バッファを即時ゼロ破棄」ボタンの処理を登録する
  dom.btnWipeAll.addEventListener("click", async () => {
    if (recState.activeId) {
      await stopActiveRecording();
    }
    for (const word of recState.words) {
      wipeWordBuffer(word.id);
    }
    dom.statusText.textContent = "すべての録音 Float32 バッファを 0.0 でゼロ埋め破棄しました。";
  });

  // 同一オリジン（connect-src 'self'）から 20語定義 JSON を読み込む
  try {
    const resp = await fetch("./assets/s0-3_word_list_20.json");
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status}`);
    }
    recState.words = await resp.json();
    renderWordGrid();
    updateProgress();
  } catch (err) {
    dom.statusText.textContent = `20語リストの読み込みに失敗しました: ${err.message || err}`;
  }
}
