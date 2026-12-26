// web-e2e.test.mjs — Phase 1 Web 版 OSS の自動 E2E テスト（Node.js 標準 test ランナー＋実 Google Chrome）
// 静的セキュリティ監査・実 Wasm 読み込み・サンプル解析・タップ修正・Web Speech 遅延・PDF 抽出警告・レスポンシブを検証する

import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(__dirname, "..");
const CHROME_BIN = process.env.TAIBON_CHROME_BIN || {
  darwin: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  win32: path.join(process.env.PROGRAMFILES || "C:\\Program Files", "Google", "Chrome", "Application", "chrome.exe"),
}[process.platform] || "google-chrome";
const REAL_SPEECH = process.env.TAIBON_TEST_REAL_SPEECH === "1";

// 拡張子ごとの MIME タイプ（Wasm を正しく読み込むため .wasm は application/wasm が必須）
const MIME_TYPES = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".wasm": "application/wasm",
  ".bin": "application/octet-stream",
};

/**
 * `web/_headers` からテスト配信サーバーへ適用するセキュリティヘッダを抽出する。
 * 引数なし → 戻り値: ヘッダ名 -> 値のマップ
 */
function parseSecurityHeaders() {
  const raw = fs.readFileSync(path.join(WEB_ROOT, "_headers"), "utf8");
  const headers = {};
  for (const line of raw.split(/\r?\n/)) {
    const m = line.match(/^\s{2}([A-Za-z0-9-]+):\s*(.+)$/);
    if (m) {
      headers[m[1]] = m[2].trim();
    }
  }
  return headers;
}

/**
 * `web/` 配下を `127.0.0.1` のみで静的配信するローカル HTTP サーバーを起動する。
 * 引数なし → 戻り値: `{ server, port, requests }`
 */
async function startLocalStaticServer() {
  const secHeaders = parseSecurityHeaders();
  const requests = [];

  const server = http.createServer((req, res) => {
    const cleanPath = (req.url || "/").split("?")[0];
    requests.push(cleanPath);
    const rel = cleanPath === "/" ? "index.html" : cleanPath.replace(/^\/+/, "");
    const target = path.resolve(WEB_ROOT, rel);

    // ディレクトリトラバーサル（親フォルダへの不正アクセス）を遮断する
    if (!target.startsWith(WEB_ROOT) || !fs.existsSync(target) || fs.statSync(target).isDirectory()) {
      res.writeHead(404, secHeaders);
      res.end("Not Found");
      return;
    }

    const ext = path.extname(target).toLowerCase();
    res.writeHead(200, {
      ...secHeaders,
      "Content-Type": MIME_TYPES[ext] || "application/octet-stream",
    });
    fs.createReadStream(target).pipe(res);
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { server, port: server.address().port, requests };
}

/**
 * 隔離プロファイルでヘッドレス Google Chrome を起動し、CDP（Chrome DevTools Protocol）接続を確立する。
 * url: 初期表示 URL → 戻り値: `{ chrome, ws, send, evalJs, close, consoleErrors, externalUrls }`
 */
async function launchHeadlessChrome(url) {
  const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "taibon-p1-chrome-"));
  const debugPort = 9400 + Math.floor(Math.random() * 400);

  const chrome = spawn(
    CHROME_BIN,
    [
      "--headless=new",
      "--no-first-run",
      "--no-default-browser-check",
      "--autoplay-policy=no-user-gesture-required",
      "--window-size=1280,800",
      `--user-data-dir=${userDataDir}`,
      `--remote-debugging-port=${debugPort}`,
      url,
    ],
    { stdio: ["ignore", "pipe", "pipe"] }
  );

  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  let launchError;
  chrome.on("error", (error) => { launchError = error; });
  let target = null;
  for (let i = 0; i < 50; i += 1) {
    await sleep(150);
    if (launchError || chrome.exitCode !== null) break;
    try {
      const resp = await fetch(`http://127.0.0.1:${debugPort}/json/list`);
      const list = await resp.json();
      const page = list.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
      if (page) {
        target = page;
        break;
      }
    } catch {
      // 起動待ちリトライ
    }
  }
  if (!target) {
    chrome.kill();
    fs.rmSync(userDataDir, { recursive: true, force: true });
    assert.fail(`Chrome を起動できませんでした (${CHROME_BIN}): ${launchError?.message || "CDP 接続先なし"}。TAIBON_CHROME_BIN で実行ファイルを指定できます。`);
  }

  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = reject;
  });

  let seq = 0;
  const pending = new Map();
  const consoleErrors = [];
  const externalUrls = [];

  ws.onmessage = (ev) => {
    const data = JSON.parse(ev.data);
    if (data.id && pending.has(data.id)) {
      pending.get(data.id)(data);
      pending.delete(data.id);
      return;
    }
    if (data.method === "Runtime.exceptionThrown") {
      consoleErrors.push(JSON.stringify(data.params.exceptionDetails));
    } else if (data.method === "Runtime.consoleAPICalled" && data.params.type === "error") {
      consoleErrors.push(JSON.stringify(data.params.args));
    } else if (data.method === "Network.requestWillBeSent") {
      const reqUrl = data.params.request && data.params.request.url ? data.params.request.url : "";
      if (
        reqUrl &&
        !reqUrl.startsWith("http://127.0.0.1:") &&
        !reqUrl.startsWith("data:") &&
        !reqUrl.startsWith("blob:")
      ) {
        externalUrls.push(reqUrl);
      }
    }
  };

  const send = (method, params = {}) =>
    new Promise((resolve) => {
      const id = ++seq;
      pending.set(id, resolve);
      ws.send(JSON.stringify({ id, method, params }));
    });

  await send("Runtime.enable");
  await send("Network.enable");
  await send("Page.enable");

  const evalJs = async (expression) => {
    const res = await send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
      userGesture: true,
    });
    if (res.result && res.result.exceptionDetails) {
      throw new Error(`Browser JS exception: ${JSON.stringify(res.result.exceptionDetails)}`);
    }
    return res.result && res.result.result ? res.result.result.value : undefined;
  };

  const close = async () => {
    try {
      ws.close();
    } catch {}
    chrome.kill("SIGKILL");
    await sleep(150);
    fs.rmSync(userDataDir, { recursive: true, force: true });
  };

  return { chrome, ws, send, evalJs, close, consoleErrors, externalUrls };
}

/**
 * テスト用の最小合成 PDF バイト配列（ASCII 横書き ／ 縦書き Identity-V ／ 画像のみスキャン）を純 JS で組み立てる。
 * kind: "horizontal" | "vertical" | "image" → 戻り値: バイト配列（number[]）
 */
function buildMinimalPdfBytes(kind) {
  let objects = [];
  if (kind === "horizontal") {
    const stream = "BT /F1 12 Tf 1 0 0 1 72 760 Tm (Hello Horizontal Script) Tj ET";
    objects = [
      "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
      "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
      "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
      "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n",
      `5 0 obj\n<< /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream\nendobj\n`,
    ];
  } else if (kind === "vertical") {
    const stream = "BT /F1 12 Tf 1 0 0 1 500 760 Tm (A) Tj 0 -16 Td (B) Tj 0 -16 Td (C) Tj 0 -16 Td (D) Tj 0 -16 Td (E) Tj ET";
    objects = [
      "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
      "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
      "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
      "4 0 obj\n<< /Type /Font /Subtype /Type0 /BaseFont /VerticalSim /Encoding /Identity-V /WMode 1 >>\nendobj\n",
      `5 0 obj\n<< /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream\nendobj\n`,
    ];
  } else {
    const stream = "q 595 0 0 842 0 0 cm /Im1 Do Q";
    objects = [
      "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
      "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
      "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
      "4 0 obj\n<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n\xFF\nendstream\nendobj\n",
      `5 0 obj\n<< /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream\nendobj\n`,
    ];
  }

  let pdf = "%PDF-1.4\n";
  const offsets = [0];
  for (const obj of objects) {
    offsets.push(Buffer.byteLength(pdf, "latin1"));
    pdf += obj;
  }
  const xrefPos = Buffer.byteLength(pdf, "latin1");
  pdf += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (let i = 1; i < offsets.length; i += 1) {
    pdf += `${String(offsets[i]).padStart(10, "0")} 00000 n \n`;
  }
  pdf += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefPos}\n%%EOF\n`;
  return Array.from(Buffer.from(pdf, "latin1"));
}

test("1. 静的セキュリティ＆CSP整合監査（危険API・許可外外部URL・インラインスタイル0件）", () => {
  const targets = [
    path.join(WEB_ROOT, "index.html"),
    path.join(WEB_ROOT, "css/design-tokens.css"),
    path.join(WEB_ROOT, "css/app.css"),
    path.join(WEB_ROOT, "js/app.js"),
    path.join(WEB_ROOT, "js/sample-data.js"),
    path.join(WEB_ROOT, "js/recorder.js"),
    path.join(WEB_ROOT, "js/tauri-client.js"),
  ];

  const forbidden = [
    /\binnerHTML\b/,
    /\bouterHTML\b/,
    /\bdocument\.write\b/,
    /\beval\s*\(/,
    /\bnew\s+Function\b/,
    /\blocalStorage\b/,
    /\bsessionStorage\b/,
  ];

  // 許可されたローカル接続先（127.0.0.1 の2ポートのみ）以外の外部 URL を一切禁止する
  const allowedUrls = new Set(["http://127.0.0.1:50080", "http://127.0.0.1:50021"]);

  for (const file of targets) {
    const content = fs.readFileSync(file, "utf8");
    for (const pat of forbidden) {
      assert.equal(
        pat.test(content),
        false,
        `${path.relative(WEB_ROOT, file)} に禁止パターン ${pat} が含まれています`
      );
    }
    const foundUrls = content.match(/https?:\/\/[^\s"'`<>);]+/gi) || [];
    for (const u of foundUrls) {
      assert.ok(
        allowedUrls.has(u),
        `${path.relative(WEB_ROOT, file)} に許可外の URL が含まれています: ${u}`
      );
    }
  }

  // index.html にインライン <script>（src なし）および style= 属性が無いことを検証する
  const html = fs.readFileSync(path.join(WEB_ROOT, "index.html"), "utf8");
  assert.equal(/<script(?![^>]*\bsrc=)[^>]*>/i.test(html), false, "インライン script 禁止");
  assert.equal(/\sstyle\s*=/i.test(html), false, "インライン style 属性禁止");

  // _headers と index.html の CSP 重要ディレクティブが整合していることを確認する
  const secHeaders = parseSecurityHeaders();
  const cspHeader = secHeaders["Content-Security-Policy"] || "";
  assert.ok(cspHeader.includes("default-src 'none'"));
  assert.ok(cspHeader.includes("script-src 'self' 'wasm-unsafe-eval'"));
  assert.ok(cspHeader.includes("connect-src 'self' http://127.0.0.1:50080 http://127.0.0.1:50021"));
  assert.ok(cspHeader.includes("frame-ancestors 'none'"));
  assert.ok(
    html.includes(
      "connect-src 'self' http://127.0.0.1:50080 http://127.0.0.1:50021"
    )
  );
});

test("2. 実 Chrome E2E（実Wasm解析・タップ修正・再生制御・PDF抽出警告・20語補助・レスポンシブ）", async () => {
  assert.ok(
    fs.existsSync(path.join(WEB_ROOT, "pkg/taibon_wasm.js")),
    "web/pkg/taibon_wasm.js が未生成です"
  );
  assert.ok(
    fs.existsSync(path.join(WEB_ROOT, "pkg/tier1_naist_jdic.bin")),
    "web/pkg/tier1_naist_jdic.bin が未生成です"
  );

  const { server, port } = await startLocalStaticServer();
  const screenshotDir = process.env.TAIBON_SCREENSHOT_DIR || "";
  let browser;

  try {
    browser = await launchHeadlessChrome("about:blank");
    if (!REAL_SPEECH) {
      await browser.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `
          class TestUtterance {
            constructor(text) { this.text = text; }
          }
          window.SpeechSynthesisUtterance = TestUtterance;
          speechSynthesis.getVoices = () => [{ name: "Test Local", lang: "ja-JP", localService: true }];
          speechSynthesis.speak = utterance => utterance.onstart();
        `,
      });
    }
    await browser.send("Page.navigate", { url: `http://127.0.0.1:${port}/?demo=1` });
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

    // Wasm 初期化と ?demo=1 自動サンプル解析の完了を待つ（Tier 2 が配置済みならバックグラウンド読込も待つ）
    const hasTier2Bin = fs.existsSync(path.join(WEB_ROOT, "pkg/tier2_sudachi_longtail.bin"));
    let ready = false;
    for (let i = 0; i < 80; i += 1) {
      ready = await browser.evalJs(
        `Boolean(window.__TAIBON_APP__?.state?.wasmReady && window.__TAIBON_APP__?.state?.analysis && (${!hasTier2Bin} || window.__TAIBON_APP__?.state?.tier2Ready))`
      );
      if (ready) {
        break;
      }
      await sleep(150);
    }
    assert.equal(ready, true, "Wasm 初期化または Tier 2 読込・サンプル解析がタイムアウトしました");

    // 1) 解析結果・要確認3種ハイライト・Tier 1+2 辞書ロード・話者分離を検証
    const initMetrics = await browser.evalJs(`({
      dictCount: window.__TAIBON_APP__.state.dictTokenCount,
      totalDictCount: window.__TAIBON_APP__.state.totalDictTokenCount,
      tier2Ready: window.__TAIBON_APP__.state.tier2Ready,
      wasmPillText: document.getElementById("wasm-status-pill").textContent,
      sentences: window.__TAIBON_APP__.state.analysis.sentences.length,
      firstSpeakerLabel: window.__TAIBON_APP__.state.analysis.sentences[0]?.speaker_label || null,
      firstSpokenInit: window.__TAIBON_APP__.state.analysis.sentences[0]?.spoken_hiragana || "",
      rainSpokenInit: (window.__TAIBON_APP__.state.analysis.sentences.find(s => (s.original_text || "").includes("雨が降る"))?.spoken_hiragana) || "",
      speakerBadgeCount: document.querySelectorAll(".speaker-badge").length,
      properCount: Number(document.getElementById("count-proper").textContent),
      readingCount: Number(document.getElementById("count-reading").textContent),
      accentCount: Number(document.getElementById("count-accent").textContent),
      initialRate: document.getElementById("speech-rate").value,
      initialRateLabel: document.getElementById("speech-rate-value").textContent,
      auditPauseChecked: document.getElementById("accent-audit-pause-toggle").checked,
      twoPassChecked: document.getElementById("two-pass-mode-toggle").checked,
      desktopOverflow: document.documentElement.scrollWidth > document.documentElement.clientWidth,
      scrollWidth: document.documentElement.scrollWidth,
      clientWidth: document.documentElement.clientWidth
    })`);

    assert.equal(initMetrics.initialRate, "0.65", `初期話速が 0.65 ではありません: ${initMetrics.initialRate}`);
    assert.equal(initMetrics.initialRateLabel, "0.65");
    assert.equal(initMetrics.auditPauseChecked, true);
    assert.equal(initMetrics.twoPassChecked, true);

    // 1b) 1タップ速度プリセット（0.75x → 1.00x → 0.65x）の同期切替を検証する
    const presetCheck = await browser.evalJs(`(() => {
      document.querySelector('[data-rate-preset="0.75"]').click();
      const v75 = document.getElementById("speech-rate").value;
      const a75 = document.querySelector('[data-rate-preset="0.75"]').classList.contains("is-active");
      document.querySelector('[data-rate-preset="1.00"]').click();
      const v100 = Number(document.getElementById("speech-rate").value);
      const l100 = document.getElementById("speech-rate-value").textContent;
      document.querySelector('[data-rate-preset="0.65"]').click();
      const v65 = document.getElementById("speech-rate").value;
      return { v75, a75, v100, l100, v65 };
    })()`);
    assert.equal(presetCheck.v75, "0.75");
    assert.equal(presetCheck.a75, true);
    assert.equal(presetCheck.v100, 1.0);
    assert.equal(presetCheck.l100, "1.00");
    assert.equal(presetCheck.v65, "0.65");

    assert.ok(initMetrics.dictCount > 100000, `辞書語数が不足: ${initMetrics.dictCount}`);
    if (hasTier2Bin) {
      assert.equal(initMetrics.tier2Ready, true, "Tier 2 長尾辞書がバックグラウンド読込されていません");
      assert.ok(
        initMetrics.totalDictCount > initMetrics.dictCount,
        `Tier 2 追加後の総語数が増えていません: ${initMetrics.totalDictCount} <= ${initMetrics.dictCount}`
      );
      assert.ok(
        initMetrics.wasmPillText.includes("Tier 1+2 長尾辞書"),
        `Tier 1+2 バッジ表記が不正: ${initMetrics.wasmPillText}`
      );
    }
    assert.ok(initMetrics.sentences >= 4, `サンプル文数が不足: ${initMetrics.sentences}`);
    assert.ok(initMetrics.properCount >= 1, "🔴固有名詞・未知語が検出されていません");
    assert.ok(initMetrics.readingCount >= 1, "🟡難読・複数読みが検出されていません");
    assert.ok(initMetrics.accentCount >= 1, "🔵アクセント迷い語が検出されていません");
    assert.equal(
      initMetrics.desktopOverflow,
      false,
      `デスクトップ1280pxで横はみ出し: ${initMetrics.scrollWidth} > ${initMetrics.clientWidth}`
    );
    // 話者ラベル分離（nlp-wasm Wave 3 対応時に発話かなから「なれーたー」が除外されていることを厳格確認）
    if (initMetrics.firstSpeakerLabel) {
      assert.ok(initMetrics.speakerBadgeCount >= 1, "話者バッジが表示されていません");
      assert.equal(
        initMetrics.firstSpokenInit.includes("なれーたー"),
        false,
        `話者名「なれーたー」が発話かなに混入しています: ${initMetrics.firstSpokenInit}`
      );
    }
    // Tier 2 統合時の一般動詞サイレント誤読回帰ガード（「雨が降る→ふる」「口に含んだ→ふくんだ」）
    assert.ok(
      initMetrics.rainSpokenInit.includes("ふる") && initMetrics.rainSpokenInit.includes("ふくんだ"),
      `デモ台本 #3 行の読みが崩れています（期待: ふる & ふくんだ）: ${initMetrics.rainSpokenInit}`
    );

    // 必要ならライト（デスクトップ 1280×800 上部＆解析結果ビュー）のスクショを撮影する
    if (screenshotDir) {
      fs.mkdirSync(screenshotDir, { recursive: true });
      const shotTop = await browser.send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(
        path.join(screenshotDir, "p1_desktop_light_1280x800.png"),
        Buffer.from(shotTop.result.data, "base64")
      );
      await browser.evalJs(`document.getElementById("result-heading").scrollIntoView({ behavior: "instant", block: "start" })`);
      await sleep(120);
      const shotResults = await browser.send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(
        path.join(screenshotDir, "p1_results_ruby_pitch_light.png"),
        Buffer.from(shotResults.result.data, "base64")
      );
    }

    // 2) 単語タップ修正モーダル → かな変更＋核位置タップ（recompute_phrase_wasm）→ 反映＆行再生検証
    const editStep1 = await browser.evalJs(`(() => {
      const chip = document.querySelector(".phrase-chip.flag-reading") || document.querySelector(".phrase-chip");
      chip.click();
      const modalOpen = !document.getElementById("edit-modal-backdrop").classList.contains("is-hidden");
      const input = document.getElementById("edit-kana-input");
      input.value = "そうきゅうに";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      const nucBtn = document.querySelector('.mora-pick-btn[data-nucleus="2"]');
      if (nucBtn) nucBtn.click();
      const preview = document.getElementById("edit-accent-summary").textContent;
      document.getElementById("edit-confirmed-checkbox").checked = true;
      return { modalOpen, preview };
    })()`);

    if (screenshotDir) {
      await sleep(100);
      const shotModal = await browser.send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(
        path.join(screenshotDir, "p1_edit_modal_light.png"),
        Buffer.from(shotModal.result.data, "base64")
      );
    }

    const editResult = await browser.evalJs(`(() => {
      document.getElementById("btn-save-modal").click();
      const firstSpoken = window.__TAIBON_APP__.state.analysis.sentences[0].spoken_hiragana;
      return { firstSpoken };
    })()`);

    assert.equal(editStep1.modalOpen, true, "タップ修正モーダルが開きませんでした");
    assert.ok(editStep1.preview.includes("＼"), `下がり目＼が再計算表示されていません: ${editStep1.preview}`);
    assert.ok(
      editResult.firstSpoken.includes("そうきゅうに"),
      `修正後かなが行の spoken_hiragana に反映されていません: ${editResult.firstSpoken}`
    );

    // 3) Web Speech API 再生（cancel() 即リセット・修正後かな実送信・click→onstart < 500ms）
    await sleep(400); // voiceschanged ウォームアップ猶予
    await browser.evalJs(`document.querySelector('[data-play-sentence="0"]').click()`);
    await sleep(700);
    await browser.evalJs(`document.getElementById("btn-stop-speech").click()`);

    const speechResult = await browser.evalJs(`({
      lastUtteranceText: window.__TAIBON_APP__.state.speech.lastUtteranceText,
      lastLatencyMs: window.__TAIBON_APP__.state.speech.lastLatencyMs,
      twoPassTimerCleared: window.__TAIBON_APP__.state.speech.twoPassTimerId === null,
      voiceLabel: document.getElementById("voice-select").selectedOptions[0]?.textContent || ""
    })`);

    assert.ok(
      speechResult.lastUtteranceText.includes("そうきゅうに"),
      `修正後かなが utterance.text に渡っていません: ${speechResult.lastUtteranceText}`
    );
    assert.equal(
      speechResult.lastUtteranceText.includes("、。"),
      false,
      `句点直前に不要な読点「、。」が混入しています: ${speechResult.lastUtteranceText}`
    );
    assert.equal(
      speechResult.twoPassTimerCleared,
      true,
      "停止ボタン押下後に2回読みタイマーが残存しています"
    );
    if (initMetrics.firstSpeakerLabel) {
      assert.equal(
        speechResult.lastUtteranceText.includes("なれーたー"),
        false,
        `Web Speech 再生テキストに話者名が混入しています: ${speechResult.lastUtteranceText}`
      );
    }
    assert.equal(typeof speechResult.lastLatencyMs, "number", "Web Speech の onstart が記録されていません");
    if (REAL_SPEECH) {
      assert.ok(
        speechResult.lastLatencyMs < 500,
        `Web Speech 応答遅延が 500ms 未満ではありません: ${speechResult.lastLatencyMs}`
      );
    }

    // 3b) 難読・同形異音テスト台本ボタン（大人気ない/大人気・熟字訓・ト書き・インラインルビ《ほしよみ》）
    const longtailChecks = await browser.evalJs(`(() => {
      document.getElementById("btn-longtail-demo").click();
      const sents = window.__TAIBON_APP__.state.analysis.sentences;
      const allSpoken = sents.map(s => s.spoken_hiragana).join(" / ");
      const hasStageDirection = sents.some(s => (s.spoken_hiragana || "").trim() === "");
      const hasRubyHoshiyomi = allSpoken.includes("ほしよみ");
      const hasOtonagenai = allSpoken.includes("おとなげない");
      const hasDaininki = allSpoken.includes("だいにんき");
      const speakerBadges = Array.from(document.querySelectorAll(".speaker-badge")).map(el => el.textContent);
      // 後続テストのため元のサンプル台本へ戻さず、ここでスクショ用途にも検証値を返す
      return {
        sentenceCount: sents.length,
        hasStageDirection,
        hasRubyHoshiyomi,
        hasOtonagenai,
        hasDaininki,
        speakerBadges,
        allSpoken
      };
    })()`);

    assert.ok(longtailChecks.sentenceCount >= 4, "難読テスト台本が解析されていません");
    assert.ok(
      longtailChecks.hasRubyHoshiyomi,
      `インラインルビ《ほしよみ》が反映されていません: ${longtailChecks.allSpoken}`
    );
    if (hasTier2Bin) {
      assert.ok(
        longtailChecks.hasOtonagenai && longtailChecks.hasDaininki,
        `同形異音「大人気ない/大人気」が識別されていません: ${longtailChecks.allSpoken}`
      );
      assert.equal(
        longtailChecks.hasStageDirection,
        true,
        `無音ト書き行が発声スキップされていません: ${longtailChecks.allSpoken}`
      );
    }

    const extendedKanji = await browser.evalJs(`(() => {
      document.getElementById("script-input").value = "合図の紋は𠮷龘靐です。\\n合図の紋は𠮷《よし》です。";
      document.getElementById("btn-analyze").click();
      const [unmarked, marked] = window.__TAIBON_APP__.state.analysis.sentences;
      return {
        review: [...document.querySelectorAll(".flag-proper ruby")].some(el =>
          el.textContent.includes("𠮷龘靐") && el.querySelector("rt").textContent === "？要確認"),
        unmarked: unmarked.spoken_hiragana,
        markedRuby: [...document.querySelectorAll('[data-sentence-idx="1"] ruby')].some(el =>
          el.firstChild.textContent.includes("𠮷") && el.querySelector("rt").textContent.includes("よし")),
        marked: marked.spoken_hiragana,
      };
    })()`);
    assert.equal(extendedKanji.review, true, "補助漢字の未知語が要確認になっていません");
    assert.ok(!extendedKanji.unmarked.includes("𠮷") && extendedKanji.unmarked.includes("［要確認］"));
    assert.equal(extendedKanji.markedRuby, true, "指定ルビが表示されていません");
    assert.equal(extendedKanji.marked, "あいずのもんわよしです。");
    await browser.evalJs('document.getElementById("btn-longtail-demo").click()');

    // 4) 要確認一覧コピー
    const copiedText = await browser.evalJs(`(async () => {
      document.getElementById("btn-copy-review").click();
      await new Promise(r => setTimeout(r, 100));
      return window.__TAIBON_APP__.state.lastCopiedReviewText;
    })()`);
    assert.ok(copiedText.includes("収録前 読み・アクセント要確認一覧"));
    assert.ok(copiedText.includes("種別:"));

    // 5) 統合 Wasm PDF 抽出（横書きOK / 縦書き警告 / スキャン画像警告）
    const horizPdf = buildMinimalPdfBytes("horizontal");
    const vertPdf = buildMinimalPdfBytes("vertical");
    const imgPdf = buildMinimalPdfBytes("image");

    const pdfChecks = await browser.evalJs(`(async () => {
      const h = await window.__TAIBON_APP__.handlePdfBytes(new Uint8Array(${JSON.stringify(horizPdf)}), "horiz.pdf");
      const v = await window.__TAIBON_APP__.handlePdfBytes(new Uint8Array(${JSON.stringify(vertPdf)}), "vert.pdf");
      const vBannerVisible = !document.getElementById("pdf-warning-banner").classList.contains("is-hidden");
      const im = await window.__TAIBON_APP__.handlePdfBytes(new Uint8Array(${JSON.stringify(imgPdf)}), "scan.pdf");
      const imBannerText = document.getElementById("pdf-warning-message").textContent;
      const desktopBarHiddenInPhase1 = document.getElementById("desktop-dict-bar").classList.contains("is-hidden");
      // 次のスクショ用にサンプル台本を再表示しておく
      document.getElementById("btn-sample-demo").click();
      return {
        hStatus: h.status,
        hText: h.full_text,
        vStatus: v.status,
        vBannerVisible,
        imStatus: im.status,
        imBannerText,
        desktopBarHiddenInPhase1
      };
    })()`);

    assert.equal(pdfChecks.desktopBarHiddenInPhase1, true, "Phase 1 Web 版ではデスクトップ4階層辞書バーは非表示である必要があります");

    assert.equal(pdfChecks.hStatus, "HorizontalOk");
    assert.ok(pdfChecks.hText.includes("Hello Horizontal Script"));
    assert.equal(pdfChecks.vStatus, "VerticalDetected");
    assert.equal(pdfChecks.vBannerVisible, true);
    assert.equal(pdfChecks.imStatus, "ImageOnlyWarning");
    assert.ok(pdfChecks.imBannerText.includes("OCR"));

    // 6) 20語録音補助タブ＆WAV生成＋Float32ゼロ埋め破棄検証
    const recChecks = await browser.evalJs(`(() => {
      document.getElementById("tab-recorder-btn").click();
      const cardCount = document.querySelectorAll("#recorder-word-grid .word-card").length;
      const pcm = new Float32Array([0.5, -0.5, 0.25, -0.25]);
      const wav = window.__TAIBON_APP__.encodeWav16BitMono(pcm, 24000);
      const riff = String.fromCharCode(...new Uint8Array(wav.slice(0, 4)));
      const wipedCount = window.__TAIBON_APP__.wipeFloat32Buffer(pcm);
      const allZero = pcm.every(v => v === 0);
      document.getElementById("tab-script-btn").click();
      return { cardCount, riff, wavBytes: wav.byteLength, wipedCount, allZero };
    })()`);

    assert.equal(recChecks.cardCount, 20, "20語録音リストの件数が 20 件ではありません");
    assert.equal(recChecks.riff, "RIFF");
    assert.equal(recChecks.wavBytes, 44 + 8);
    assert.equal(recChecks.wipedCount, 4);
    assert.equal(recChecks.allZero, true, "Float32 バッファがゼロ埋めされていません");

    // 7) ダークテーマ（1280×800・解析結果ビュー）確認＆スクショ
    await browser.evalJs(`document.getElementById("btn-theme-toggle").click()`);
    await browser.evalJs(`document.getElementById("result-heading").scrollIntoView({ behavior: "instant", block: "start" })`);
    await sleep(150);
    const darkTheme = await browser.evalJs(`document.documentElement.getAttribute("data-theme")`);
    assert.equal(darkTheme, "dark");
    if (screenshotDir) {
      const shot = await browser.send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(
        path.join(screenshotDir, "p1_desktop_dark_1280x800.png"),
        Buffer.from(shot.result.data, "base64")
      );
    }

    // 8) スマホ 390×844（ライト）レスポンシブ横はみ出しゼロ確認＆スクショ
    await browser.evalJs(`document.getElementById("btn-theme-toggle").click()`);
    await browser.evalJs(`window.scrollTo(0, 0)`);
    await browser.send("Emulation.setDeviceMetricsOverride", {
      width: 390,
      height: 844,
      deviceScaleFactor: 2,
      mobile: true,
    });
    await sleep(200);
    const mobileMetrics = await browser.evalJs(`({
      scrollWidth: document.documentElement.scrollWidth,
      clientWidth: document.documentElement.clientWidth,
      overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth
    })`);
    assert.equal(
      mobileMetrics.overflow,
      false,
      `スマホ390pxで横はみ出し: ${mobileMetrics.scrollWidth} > ${mobileMetrics.clientWidth}`
    );
    if (screenshotDir) {
      const shot = await browser.send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(
        path.join(screenshotDir, "p1_mobile_light_390x844.png"),
        Buffer.from(shot.result.data, "base64")
      );
    }

    // 9) コンソールエラー0件＆外部通信0件を最終確定し、実測値をログ出力する
    const summaryTiming = await browser.evalJs(`({
      wasmPill: document.getElementById("wasm-status-pill").textContent,
      analyzeTiming: document.getElementById("analyze-timing-label").textContent
    })`);
    console.log(
      "[P1-2 E2E METRICS]",
      JSON.stringify({
        initMetrics,
        speechResult,
        longtailChecks: {
          sentences: longtailChecks.sentenceCount,
          hasRubyHoshiyomi: longtailChecks.hasRubyHoshiyomi,
          hasOtonagenai: longtailChecks.hasOtonagenai,
          hasDaininki: longtailChecks.hasDaininki,
          hasStageDirection: longtailChecks.hasStageDirection,
          speakerBadges: longtailChecks.speakerBadges,
        },
        pdfChecks: { h: pdfChecks.hStatus, v: pdfChecks.vStatus, im: pdfChecks.imStatus },
        recChecks,
        mobileMetrics,
        summaryTiming,
        consoleErrors: browser.consoleErrors.length,
        externalUrls: browser.externalUrls.length,
      })
    );
    assert.deepEqual(browser.consoleErrors, [], `ブラウザエラー発生: ${browser.consoleErrors.join("; ")}`);
    assert.deepEqual(browser.externalUrls, [], `外部通信発生: ${browser.externalUrls.join(", ")}`);
  } finally {
    await browser?.close();
    server.close();
  }
});

test("Web Speech にはローカルと確認できる音声でのみ台本を渡す", async () => {
  const { server, port } = await startLocalStaticServer();
  let browser;
  try {
    browser = await launchHeadlessChrome("about:blank");
    await browser.send("Page.addScriptToEvaluateOnNewDocument", {
      source: `
        window.testVoices = [];
        window.testSpeechCalls = [];
        window.SpeechSynthesisUtterance = class {
          constructor(text) { this.text = text; }
        };
        speechSynthesis.getVoices = () => window.testVoices;
        speechSynthesis.speak = utterance => {
          window.testSpeechCalls.push(utterance.voice?.localService ?? null);
          utterance.onstart();
          utterance.onend();
        };
      `,
    });
    await browser.send("Page.navigate", { url: `http://127.0.0.1:${port}/?demo=1` });
    for (let i = 0; i < 80; i += 1) {
      if (await browser.evalJs('Boolean(document.querySelector(\'[data-play-sentence="0"]\'))')) break;
      await new Promise(r => setTimeout(r, 150));
    }
    const result = await browser.evalJs(`(async () => {
      const play = document.querySelector('[data-play-sentence="0"]');
      const select = document.getElementById("voice-select");
      const remote = { name: "Test Remote", lang: "ja-JP", localService: false };
      const local = { name: "Test Local", lang: "ja-JP", localService: true };
      const setVoices = voices => {
        window.testVoices = voices;
        speechSynthesis.dispatchEvent(new Event("voiceschanged"));
      };
      setVoices([remote]);
      const offeredRemote = [...select.options].some(o => o.textContent.includes(remote.name));
      play.click();
      setVoices([]);
      play.click();
      document.getElementById("btn-play-all").click();
      const unverifiedCalls = window.testSpeechCalls.splice(0);
      const unavailableStatus = document.getElementById("speech-state-label").textContent;
      const playingAll = window.__TAIBON_APP__.state.speech.playingAll;
      setVoices([local, remote]);
      play.click();
      await new Promise(r => setTimeout(r, 600));
      return { offeredRemote, unverifiedCalls, unavailableStatus, playingAll, localCalls: window.testSpeechCalls };
    })()`);
    assert.deepEqual(result.unverifiedCalls, [], "ローカルと確認できない音声へ台本を渡しました");
    assert.equal(result.offeredRemote, false, "ネットワーク音声が選択肢に表示されています");
    assert.match(result.unavailableStatus, /ローカル音声/);
    assert.equal(result.playingAll, false, "ローカル音声がない状態で連続再生中になっています");
    assert.deepEqual(result.localCalls, [true, true], "ローカル音声が2回読みの両方で指定されていません");
  } finally {
    await browser?.close();
    server.close();
  }
});

test("3. Phase 2 Tauri モック IPC E2E（4階層辞書・固有名詞保護・声登録ゼロ消去・縦書き復元・内蔵TTS）", async () => {
  const { server, port } = await startLocalStaticServer();
  const screenshotDir = process.env.TAIBON_SCREENSHOT_DIR || "";
  let browser;

  try {
    browser = await launchHeadlessChrome("about:blank");
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

    // ページ読込前にモック Tauri IPC（window.__TAURI__.core.invoke）を注入し、Phase 2 デスクトップモードを起動する
    await browser.send("Page.addScriptToEvaluateOnNewDocument", {
      source: `(() => {
        const mockStore = {
          clients: [{ id: "cli_1", name: "架空スタジオA" }],
          projects: [{ id: "prj_1", client_id: "cli_1", name: "架空アニメ案件01" }],
          entries: [
            {
              id: "ent_1",
              scope: "project",
              client_id: "cli_1",
              project_id: "prj_1",
              surface: "霧峰スタジオ",
              reading_hiragana: "きりみねすたじお",
              accent_nucleus: 5,
              is_proper_noun: true,
              note: "案件確定読み"
            }
          ],
          calls: []
        };
        window.__MOCK_TAURI_STORE__ = mockStore;
        window.__TAURI__ = {
          core: {
            invoke: async (cmd, args = {}) => {
              mockStore.calls.push({ cmd, args });
              if (cmd === "get_desktop_status") {
                return {
                  available_engines: ["VOICEVOX Core (四国めたん)", "Irodori-TTS v5 Core ML", "piper-plus (length_scale=1.55)"],
                  voicevox_http_online: false,
                  active_default_engine: "VOICEVOX Core (四国めたん)",
                  dict_total_tokens: 696407
                };
              }
              if (cmd === "list_dict_contexts") {
                return { clients: mockStore.clients, projects: mockStore.projects };
              }
              if (cmd === "create_dict_context") {
                const id = args.kind === "client" ? "cli_2" : "prj_2";
                if (args.kind === "client") mockStore.clients.push({ id, name: args.name });
                else mockStore.projects.push({ id, client_id: args.client_id || "cli_1", name: args.name });
                return { id, name: args.name };
              }
              if (cmd === "purge_project_dict") {
                mockStore.entries = mockStore.entries.filter(e => e.project_id !== args.project_id);
                mockStore.projects = mockStore.projects.filter(p => p.id !== args.project_id);
                return { purged_project_id: args.project_id };
              }
              if (cmd === "list_user_dict_entries") {
                return mockStore.entries;
              }
              if (cmd === "upsert_user_dict_entry") {
                if (args.is_proper_noun && args.scope === "global_user" && !args.allow_global_for_proper) {
                  throw new Error("ProperNounGlobalForbidden");
                }
                const item = { id: "ent_" + (mockStore.entries.length + 1), ...args };
                mockStore.entries.push(item);
                return item;
              }
              if (cmd === "delete_user_dict_entry") {
                mockStore.entries = mockStore.entries.filter(e => e.id !== args.id);
                return { deleted: args.id };
              }
              if (cmd === "analyze_script_desktop") {
                const hasOverlay = mockStore.entries.some(e => e.surface === "霧峰スタジオ");
                return {
                  char_count: 24,
                  summary: { total_tokens: 4, total_accent_phrases: 3, proper_or_unknown_count: hasOverlay ? 1 : 2, multiple_or_rare_reading_count: 0, confusable_accent_count: 1 },
                  sentences: [{
                    sentence_index: 0,
                    speaker_label: "担当",
                    is_stage_direction: false,
                    original_text: "霧峰スタジオと黒瀬凪が橋を渡る。",
                    reading_hiragana: "きりみねすたじおとくろせなぎがはしをわたる。",
                    spoken_hiragana: "きりみねすたじお と くろせなぎ が はし お わたる。",
                    tokens: [
                      { surface: "霧峰スタジオ", pos1: "名詞", pos2: "固有名詞", pos3: "*", is_renyou: false, reading_hiragana: "きりみねすたじお", reading_katakana: "キリミネスタジオ", accent_nucleus: 5, mora_count: 8, moras: ["き","り","み","ね","す","た","じ","お"], chain_rule: "", is_unknown_or_proper: !hasOverlay, wcost_q: 0, review_flag: hasOverlay ? null : "proper_noun_or_unknown", review_flags: hasOverlay ? [] : ["proper_noun_or_unknown"], review_note: hasOverlay ? "案件辞書適用済" : null, candidates: [], user_dict_scope: hasOverlay ? "案件辞書" : null },
                      { surface: "黒瀬凪", pos1: "名詞", pos2: "固有名詞", pos3: "*", is_renyou: false, reading_hiragana: null, reading_katakana: null, accent_nucleus: null, mora_count: 0, moras: [], chain_rule: "", is_unknown_or_proper: true, wcost_q: 0, review_flag: "proper_noun_or_unknown", review_flags: ["proper_noun_or_unknown"], review_note: "固有名詞・未知語のため要確認", candidates: [] },
                      { surface: "橋を", pos1: "名詞", pos2: "一般", pos3: "*", is_renyou: false, reading_hiragana: "はしを", reading_katakana: "ハシオ", accent_nucleus: 2, mora_count: 3, moras: ["は","し","を"], chain_rule: "", is_unknown_or_proper: false, wcost_q: 0, review_flag: "confusable_accent", review_flags: ["confusable_accent"], review_note: "橋[2]/端[0]/箸[1]", candidates: [] }
                    ],
                    accent_phrases: [
                      { surface: "霧峰スタジオ", reading_hiragana: "きりみねすたじお", spoken_hiragana: "きりみねすたじお", accent_nucleus: 5, mora_count: 8, moras: ["き","り","み","ね","す","た","じ","お"], pitch_pattern: ["L","H","H","H","H","L","L","L"], pitch_string: "LHHHHLLL", accented_kana: "きりみねす＼たじお", accent_category: "nakadaka", has_unknown_reading: false, review_flags: hasOverlay ? [] : ["proper_noun_or_unknown"], token_indices: [0] },
                      { surface: "黒瀬凪", reading_hiragana: "", spoken_hiragana: "", accent_nucleus: 0, mora_count: 0, moras: [], pitch_pattern: [], pitch_string: "", accented_kana: "", accent_category: "heiban", has_unknown_reading: true, review_flags: ["proper_noun_or_unknown"], token_indices: [1] },
                      { surface: "橋を", reading_hiragana: "はしを", spoken_hiragana: "はしお", accent_nucleus: 2, mora_count: 3, moras: ["は","し","を"], pitch_pattern: ["L","H","L"], pitch_string: "LHL", accented_kana: "はし＼を", accent_category: "nakadaka", has_unknown_reading: false, review_flags: ["confusable_accent"], token_indices: [2] }
                    ]
                  }]
                };
              }
              if (cmd === "extract_pdf_desktop") {
                if (args.reconstruct_vertical) {
                  return {
                    status: "VerticalDetected",
                    warning_message: "縦書き列順復元モードで抽出済・順序を目視確認してください。",
                    manual_paste_recommended: false,
                    full_text: "担当：縦書き右列から左列へ復元した台本です。",
                    pages: [],
                    metrics: { total_chars: 22, total_lines: 1, page_count: 1, has_vertical_font: true, vertical_font_names: ["F1"], vertical_step_count: 10, total_step_count: 10, vertical_step_ratio: 1.0, single_char_line_count: 0, single_char_line_ratio: 0, image_xobject_count: 0, is_image_only: false }
                  };
                }
                return {
                  status: "VerticalDetected",
                  warning_message: "縦書き構造の PDF を検知しました。手動貼付を推奨します。",
                  manual_paste_recommended: true,
                  full_text: "",
                  pages: [],
                  metrics: { total_chars: 10, total_lines: 10, page_count: 1, has_vertical_font: true, vertical_font_names: ["F1"], vertical_step_count: 9, total_step_count: 9, vertical_step_ratio: 1.0, single_char_line_count: 10, single_char_line_ratio: 1.0, image_xobject_count: 0, is_image_only: false }
                };
              }
              if (cmd === "register_accent_by_voice") {
                return {
                  estimated_nucleus: 2,
                  mora_count: 2,
                  moras: ["は", "し"],
                  accent_category: "odaka",
                  accented_kana: "はし＼",
                  confidence: 0.82,
                  pcm_zero_verified: true
                };
              }
              if (cmd === "synthesize_speech_desktop") {
                // 最小の無音 44+4 バイト WAV を返却する
                const wav = new Uint8Array(48);
                wav.set([82,73,70,70,40,0,0,0,87,65,86,69,102,109,116,32,16,0,0,0,1,0,1,0,192,93,0,0,128,187,0,0,2,0,16,0,100,97,116,97,4,0,0,0,0,0,0,0]);
                return { wav_bytes: Array.from(wav), engine_name: "VOICEVOX Core (四国めたん)", fallback_used: false };
              }
              throw new Error("Unknown mock IPC: " + cmd);
            }
          }
        };
      })();`,
    });

    await browser.send("Page.navigate", { url: `http://127.0.0.1:${port}/?demo=1` });

    // Phase 2 デスクトップモード初期化完了を待つ
    let desktopReady = false;
    for (let i = 0; i < 60; i += 1) {
      desktopReady = await browser.evalJs(
        `Boolean(window.__TAIBON_APP__?.state?.desktop?.enabled && window.__TAIBON_APP__?.state?.analysis)`
      );
      if (desktopReady) {
        break;
      }
      await sleep(150);
    }
    assert.equal(desktopReady, true, "Phase 2 Tauri デスクトップモード初期化がタイムアウトしました");

    // 1) 4階層辞書バー表示・案件辞書オーバーレイ名札表示・デスクトップ横はみ出し0を確認
    const p2Init = await browser.evalJs(`({
      modePill: document.getElementById("app-mode-pill").textContent,
      dictBarVisible: !document.getElementById("desktop-dict-bar").classList.contains("is-hidden"),
      verticalToggleVisible: !document.getElementById("vertical-pdf-toggle-wrap").classList.contains("is-hidden"),
      scopeTags: Array.from(document.querySelectorAll(".dict-scope-tag")).map(el => el.textContent),
      desktopOverflow: document.documentElement.scrollWidth > document.documentElement.clientWidth
    })`);

    assert.ok(p2Init.modePill.includes("Phase 2 Desktop"));
    assert.equal(p2Init.dictBarVisible, true);
    assert.equal(p2Init.verticalToggleVisible, true);
    assert.ok(p2Init.scopeTags.includes("案件辞書"), `4階層オーバーレイ名札が表示されていません: ${p2Init.scopeTags}`);
    assert.equal(p2Init.desktopOverflow, false);

    // Phase 2 デスクトップ画面スクショ撮影
    if (screenshotDir) {
      fs.mkdirSync(screenshotDir, { recursive: true });
      const shotP2 = await browser.send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(
        path.join(screenshotDir, "p2_desktop_tauri_mode_1280x800.png"),
        Buffer.from(shotP2.result.data, "base64")
      );
    }

    // 2) 固有名詞デフォルトスコープ強制ガード（初期=project、global_user選択時は承認チェック必須）＋声登録PCM即時ゼロ消去
    const guardAndVoice = await browser.evalJs(`(async () => {
      const properChip = document.querySelector(".phrase-chip.flag-proper");
      properChip.click();
      const defaultScope = document.getElementById("edit-scope-select").value;
      // 共通辞書へ切り替えると承認チェックが出るまで保存ボタンが無効化されることを検証
      const sel = document.getElementById("edit-scope-select");
      sel.value = "global_user";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
      const saveDisabledBeforeConfirm = document.getElementById("btn-save-modal").disabled;
      const confirmWrapVisible = !document.getElementById("proper-global-confirm-wrap").classList.contains("is-hidden");
      document.getElementById("proper-global-confirm-checkbox").checked = true;
      document.getElementById("proper-global-confirm-checkbox").dispatchEvent(new Event("change", { bubbles: true }));
      const saveDisabledAfterConfirm = document.getElementById("btn-save-modal").disabled;

      // 声でアクセント登録: JS 側 Float32Array が .fill(0) でゼロ消去され、発音採点スコアが出ないことを検証
      const kanaInput = document.getElementById("edit-kana-input");
      kanaInput.value = "はし";
      kanaInput.dispatchEvent(new Event("input", { bubbles: true }));
      const samplePcm = new Float32Array([0.4, -0.3, 0.8, -0.6]);
      const voiceRes = await window.__TAIBON_APP__.runVoiceAccentRegistration(samplePcm, 24000);
      const jsPcmAllZero = samplePcm.every(v => v === 0);
      const voiceStatusText = document.getElementById("voice-register-status").textContent;
      // 「〜が」付き単語精査ボタン（0.68x + accent_overrides + 末尾「が」自動付与）の IPC 呼び出しを検証する
      document.getElementById("btn-modal-audition-ga").click();
      await new Promise(r => setTimeout(r, 150));
      const gaSynthCall = [...window.__MOCK_TAURI_STORE__.calls].reverse().find(c => c.cmd === "synthesize_speech_desktop");
      document.getElementById("btn-cancel-modal").click();
      return {
        defaultScope,
        saveDisabledBeforeConfirm,
        confirmWrapVisible,
        saveDisabledAfterConfirm,
        estimatedNucleus: voiceRes?.estimated_nucleus,
        jsPcmAllZero,
        voiceStatusText,
        gaSynthArgs: gaSynthCall?.args || null
      };
    })()`);

    assert.equal(guardAndVoice.defaultScope, "project", "固有名詞の初期スコープは project である必要があります");
    assert.equal(guardAndVoice.saveDisabledBeforeConfirm, true, "未承認での固有名詞共通登録がブロックされていません");
    assert.equal(guardAndVoice.confirmWrapVisible, true);
    assert.equal(guardAndVoice.saveDisabledAfterConfirm, false);
    assert.equal(guardAndVoice.estimatedNucleus, 2);
    assert.equal(guardAndVoice.jsPcmAllZero, true, "JS 側 Float32Array がゼロ消去されていません");
    assert.equal(/点|スコア|合格|不合格|採点|grade/i.test(guardAndVoice.voiceStatusText), false, "発音採点表現は禁止です");
    assert.ok(guardAndVoice.gaSynthArgs, "「〜が」付き単語精査の synthesize_speech_desktop が呼ばれていません");
    assert.equal(guardAndVoice.gaSynthArgs.text, "はしが");
    assert.equal(guardAndVoice.gaSynthArgs.speed_scale, 0.65);
    assert.equal(guardAndVoice.gaSynthArgs.accent_audit_mode, true);
    assert.equal(guardAndVoice.gaSynthArgs.two_pass_mode, false);
    assert.equal(guardAndVoice.gaSynthArgs.accent_overrides?.[0]?.accent_nucleus, 2);

    // 3) デスクトップ内蔵 TTS 再生（2回読み既定ON＋一文のみボタン）・縦書き PDF Stage 2B 列順復元トグル・NDA 案件辞書一括破棄
    const p2Actions = await browser.evalJs(`(async () => {
      document.querySelector('[data-play-sentence="0"]').click();
      await new Promise(r => setTimeout(r, 150));
      const latencyText = document.getElementById("speech-latency-badge").textContent;
      const lineSynthCall = [...window.__MOCK_TAURI_STORE__.calls].reverse().find(c => c.cmd === "synthesize_speech_desktop");

      // 補助ボタン「▶ 一文のみ」（1.00x / 句間ポーズなし / 2回読みOFF）を検証する
      document.querySelector('[data-play-connected="0"]').click();
      await new Promise(r => setTimeout(r, 150));
      const connectedSynthCall = [...window.__MOCK_TAURI_STORE__.calls].reverse().find(c => c.cmd === "synthesize_speech_desktop");

      // 縦書き PDF 列順復元トグル ON で extract_pdf_desktop を呼び出し
      document.getElementById("vertical-pdf-toggle").checked = true;
      const vRes = await window.__TAIBON_APP__.handlePdfBytes(new Uint8Array([37,80,68,70]), "vertical_script.pdf");
      const textareaVal = document.getElementById("script-input").value;

      // NDA 案件辞書一括破棄ボタン
      document.getElementById("btn-purge-project").click();
      await new Promise(r => setTimeout(r, 150));
      const remainingEntries = window.__TAIBON_APP__.state.desktop.entries.length;
      return {
        latencyText,
        lineSynthArgs: lineSynthCall?.args || null,
        connectedSynthArgs: connectedSynthCall?.args || null,
        vManualPaste: vRes.manual_paste_recommended,
        textareaVal,
        remainingEntries
      };
    })()`);

    assert.ok(p2Actions.latencyText.includes("VOICEVOX Core"), `デスクトップTTS応答が反映されていません: ${p2Actions.latencyText}`);
    assert.equal(p2Actions.lineSynthArgs?.speed_scale, 0.65);
    assert.equal(p2Actions.lineSynthArgs?.accent_audit_mode, true);
    assert.equal(p2Actions.lineSynthArgs?.two_pass_mode, true);
    assert.equal(p2Actions.connectedSynthArgs?.speed_scale, 1.0);
    assert.equal(p2Actions.connectedSynthArgs?.accent_audit_mode, false);
    assert.equal(p2Actions.connectedSynthArgs?.two_pass_mode, false);
    assert.equal(p2Actions.vManualPaste, false);
    assert.ok(p2Actions.textareaVal.includes("縦書き右列から左列へ復元"));
    assert.equal(p2Actions.remainingEntries, 0, "NDA 案件辞書一括破棄後にエントリが残っています");

    assert.deepEqual(browser.consoleErrors, [], `Phase 2 ブラウザエラー: ${browser.consoleErrors.join("; ")}`);
    assert.deepEqual(browser.externalUrls, [], `Phase 2 外部通信発生: ${browser.externalUrls.join(", ")}`);
  } finally {
    await browser?.close();
    server.close();
  }
});
