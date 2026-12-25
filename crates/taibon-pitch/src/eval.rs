// eval.rs — S0-3 20語録音リストの読み込み・一括精度検証・尾高↔平板混同行列および合格ゲート判定モジュール
// ※ユーザーの発音を採点する機能ではなく、「アルゴリズムが既知の20語から正しく核位置を抽出できるか」を検証する実験評価器。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::nucleus::{analyze_and_wipe, AccentCategory, AnalysisConfig, NucleusEstimate};
use crate::wav::load_wav_file;

/// `experiments/s0-3_word_list_20.json` の1語分の定義データ。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordEntry {
    /// 語ID（例: "01"〜"20"）
    pub id: String,
    /// 漢字かな交じり表記（例: "端が", "橋が", "箸が"）
    pub surface: String,
    /// ひらがな読み（例: "はしが"）
    pub reading_hiragana: String,
    /// 助詞「が」を除いた語のモーラ数 N
    pub word_moras: usize,
    /// 助詞「が」を含めた総モーラ数 N+1
    pub total_moras_with_ga: usize,
    /// 東京式アクセントの正解核位置（0=平板, 1=頭高, 2..N-1=中高, N=尾高）
    pub expected_nucleus: usize,
    /// アクセント類型（heiban / odaka / atamadaka / nakadaka）
    pub category: AccentCategory,
    /// 対立ペアや音響的特徴のメモ
    pub contrast_note: String,
}

/// JSON配列形式 `[...]` とオブジェクトラップ形式 `{"words": [...]}` の両方を受け付ける柔軟なデシリアライザ。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum WordListFile {
    Array(Vec<WordEntry>),
    Wrapped { words: Vec<WordEntry> },
}

/// 1語ごとのアルゴリズム検証結果レコード。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordEvalRecord {
    /// 語ID
    pub id: String,
    /// 表記
    pub surface: String,
    /// ひらがな読み
    pub reading_hiragana: String,
    /// 語のモーラ数 N
    pub word_moras: usize,
    /// 期待される類型
    pub expected_category: AccentCategory,
    /// 期待される核位置
    pub expected_nucleus: usize,
    /// アルゴリズムが推定した核位置
    pub estimated_nucleus: usize,
    /// アルゴリズムが推定した類型
    pub estimated_category: AccentCategory,
    /// 確信度（0.0〜1.0）
    pub confidence: f64,
    /// 語末拍→助詞「が」の半音落差 Δ_N
    pub particle_drop_st: f64,
    /// 語全体の最大隣接落差（半音）
    pub max_drop_st: f64,
    /// 正解核と一致したか
    pub is_correct: bool,
    /// PCMバッファが完全ゼロ消去されたことを確認済みか
    pub pcm_wiped: bool,
    /// 1語の解析処理時間（ミリ秒）
    pub elapsed_ms: f64,
}

/// 平板(0)と尾高(N)の混同行列（どっちをどっちと間違えたかの集計表）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OdakaHeibanConfusion {
    /// 平板の語数（S0-3標準では6）
    pub heiban_total: usize,
    /// 平板を正しく平板(0)と判定した数
    pub heiban_as_heiban: usize,
    /// 平板を誤って尾高(N)と判定した数
    pub heiban_as_odaka: usize,
    /// 平板を頭高または中高と誤判定した数
    pub heiban_as_other: usize,
    /// 尾高の語数（S0-3標準では6）
    pub odaka_total: usize,
    /// 尾高を正しく尾高(N)と判定した数
    pub odaka_as_odaka: usize,
    /// 尾高を誤って平板(0)と判定した数
    pub odaka_as_heiban: usize,
    /// 尾高を頭高または中高と誤判定した数
    pub odaka_as_other: usize,
    /// 尾高↔平板の相互誤判別率（% = (heiban_as_odaka + odaka_as_heiban) / (heiban_total + odaka_total) * 100）
    pub mutual_misclassification_rate_pct: f64,
    /// 平板・尾高12語における全誤判別率（% = 全誤答 / 12 * 100）
    pub all_error_rate_pct: f64,
}

/// 20語ベンチマーク全体の集計サマリーと S0-3 合格ゲート判定。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalSummary {
    /// ベンチマーク名（例: "selftest-synth-mixed" や録音ディレクトリ名）
    pub benchmark_name: String,
    /// リスト内の総語数（20）
    pub total_words: usize,
    /// 実際に評価できた語数
    pub evaluated_words: usize,
    /// 録音ファイル未検出などでスキップされた語ID一覧
    pub missing_words: Vec<String>,
    /// 正答数
    pub correct_words: usize,
    /// 正答率（%）
    pub accuracy_pct: f64,
    /// 尾高↔平板の混同行列
    pub confusion: OdakaHeibanConfusion,
    /// 全評価語で PCM ゼロ消去が 100% 確認されたか
    pub all_pcm_wiped: bool,
    /// 合計処理時間（ミリ秒）
    pub total_elapsed_ms: f64,
    /// S0-3 合格ゲート（20語中14語以上 かつ 尾高↔平板誤判別率 20.0% 以下）を満たしたか
    pub gate_passed: bool,
    /// 各語の詳細結果
    pub records: Vec<WordEvalRecord>,
}

// JSONファイルから20語リストを読み込む。
// list_path: JSONファイルパス → 戻り値: WordEntry のベクタまたはエラー文字列
pub fn load_word_list(list_path: &Path) -> Result<Vec<WordEntry>, String> {
    let text = fs::read_to_string(list_path)
        .map_err(|e| format!("単語リスト読み込み失敗 ({}): {e}", list_path.display()))?;
    parse_word_list_json(&text)
}

// JSON文字列から20語リストをパースし、拍数とカテゴリ整合性を検証する。
// json_str: JSONテキスト → 戻り値: WordEntry のベクタまたはエラー文字列
pub fn parse_word_list_json(json_str: &str) -> Result<Vec<WordEntry>, String> {
    let parsed: WordListFile =
        serde_json::from_str(json_str).map_err(|e| format!("JSONパースエラー: {e}"))?;
    let entries = match parsed {
        WordListFile::Array(v) => v,
        WordListFile::Wrapped { words } => words,
    };
    for w in &entries {
        if w.total_moras_with_ga != w.word_moras + 1 {
            return Err(format!(
                "語 {} ({}) の total_moras_with_ga={} が word_moras+1={} と不一致です",
                w.id,
                w.surface,
                w.total_moras_with_ga,
                w.word_moras + 1
            ));
        }
        let derived = AccentCategory::from_nucleus(w.expected_nucleus, w.word_moras);
        if derived != w.category {
            return Err(format!(
                "語 {} ({}) の category={:?} が expected_nucleus={} ({:?}) と不一致です",
                w.id, w.surface, w.category, w.expected_nucleus, derived
            ));
        }
    }
    Ok(entries)
}

// S0-3 標準の20語リスト（平板6・尾高6・頭高4・中高4）を内蔵定数から返す（単体テストおよびCLIフォールバック用）。
pub fn builtin_s03_word_list() -> Vec<WordEntry> {
    // s0-3_word_list_20.json と完全に同一の20語定義を内蔵し、ディスクI/Oなしでもテスト可能にする。
    const EMBEDDED_JSON: &str = r#"[
      {"id":"01","surface":"端が","reading_hiragana":"はしが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":0,"category":"heiban","contrast_note":"はしが平板"},
      {"id":"02","surface":"飴が","reading_hiragana":"あめが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":0,"category":"heiban","contrast_note":"あめが平板"},
      {"id":"03","surface":"桜が","reading_hiragana":"さくらが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":0,"category":"heiban","contrast_note":"3拍平板・無声子音"},
      {"id":"04","surface":"鼻が","reading_hiragana":"はなが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":0,"category":"heiban","contrast_note":"はなが平板"},
      {"id":"05","surface":"車が","reading_hiragana":"くるまが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":0,"category":"heiban","contrast_note":"3拍平板"},
      {"id":"06","surface":"仕事が","reading_hiragana":"しごとが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":0,"category":"heiban","contrast_note":"3拍平板・無声子音"},
      {"id":"07","surface":"橋が","reading_hiragana":"はしが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":2,"category":"odaka","contrast_note":"はしが尾高"},
      {"id":"08","surface":"花が","reading_hiragana":"はなが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":2,"category":"odaka","contrast_note":"はなが尾高"},
      {"id":"09","surface":"山が","reading_hiragana":"やまが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":2,"category":"odaka","contrast_note":"2拍尾高・全有声"},
      {"id":"10","surface":"男が","reading_hiragana":"おとこが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":3,"category":"odaka","contrast_note":"3拍尾高"},
      {"id":"11","surface":"妹が","reading_hiragana":"いもうとが","word_moras":4,"total_moras_with_ga":5,"expected_nucleus":4,"category":"odaka","contrast_note":"4拍尾高・長音"},
      {"id":"12","surface":"光が","reading_hiragana":"ひかりが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":3,"category":"odaka","contrast_note":"3拍尾高"},
      {"id":"13","surface":"箸が","reading_hiragana":"はしが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":1,"category":"atamadaka","contrast_note":"はしが頭高"},
      {"id":"14","surface":"雨が","reading_hiragana":"あめが","word_moras":2,"total_moras_with_ga":3,"expected_nucleus":1,"category":"atamadaka","contrast_note":"あめが頭高"},
      {"id":"15","surface":"命が","reading_hiragana":"いのちが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":1,"category":"atamadaka","contrast_note":"3拍頭高"},
      {"id":"16","surface":"カラスが","reading_hiragana":"からすが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":1,"category":"atamadaka","contrast_note":"3拍頭高・無声子音"},
      {"id":"17","surface":"心が","reading_hiragana":"こころが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":2,"category":"nakadaka","contrast_note":"3拍中高(2)"},
      {"id":"18","surface":"卵が","reading_hiragana":"たまごが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":2,"category":"nakadaka","contrast_note":"3拍中高(2)"},
      {"id":"19","surface":"お菓子が","reading_hiragana":"おかしが","word_moras":3,"total_moras_with_ga":4,"expected_nucleus":2,"category":"nakadaka","contrast_note":"3拍中高(2)・無声子音"},
      {"id":"20","surface":"湖が","reading_hiragana":"みずうみが","word_moras":4,"total_moras_with_ga":5,"expected_nucleus":3,"category":"nakadaka","contrast_note":"4拍中高(3)・長音"}
    ]"#;
    parse_word_list_json(EMBEDDED_JSON).expect("embedded S0-3 20-word list must be valid")
}

// 録音ディレクトリ内のWAVファイル群を20語リストと照合して一括評価し、各PCMをその場でゼロ消去する。
// recordings_dir: WAVフォルダ, words: 20語リスト → 戻り値: EvalSummary またはエラー文字列
pub fn evaluate_recordings_dir(
    recordings_dir: &Path,
    words: &[WordEntry],
) -> Result<EvalSummary, String> {
    if !recordings_dir.exists() {
        return Err(format!(
            "録音ディレクトリが存在しません: {}",
            recordings_dir.display()
        ));
    }

    let started = Instant::now();
    let mut records = Vec::with_capacity(words.len());
    let mut missing_words = Vec::new();

    // フォルダの中から「01.wav」「01_端が.wav」「端が.wav」のいずれかの命名規則で録音ファイルを探して解析する工程。
    for entry in words {
        let Some(wav_path) = resolve_recording_path(recordings_dir, entry) else {
            missing_words.push(format!("{}:{}", entry.id, entry.surface));
            continue;
        };

        let word_timer = Instant::now();
        let mut decoded = load_wav_file(&wav_path)
            .map_err(|e| format!("{} ({}) のデコード失敗: {e}", entry.id, wav_path.display()))?;
        let cfg = AnalysisConfig::new(entry.word_moras, true);
        let est = analyze_and_wipe(&mut decoded.samples, decoded.sample_rate, &cfg)
            .map_err(|e| format!("{} ({}) の解析失敗: {e}", entry.id, entry.surface))?;
        let elapsed_ms = word_timer.elapsed().as_secs_f64() * 1000.0;

        records.push(build_eval_record(entry, &est, elapsed_ms));
    }

    let total_elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(summarize_eval_records(
        recordings_dir.display().to_string(),
        words.len(),
        missing_words,
        records,
        total_elapsed_ms,
    ))
}

// 1語分の WordEntry と NucleusEstimate から評価レコードを組み立てる。
pub fn build_eval_record(
    entry: &WordEntry,
    est: &NucleusEstimate,
    elapsed_ms: f64,
) -> WordEvalRecord {
    WordEvalRecord {
        id: entry.id.clone(),
        surface: entry.surface.clone(),
        reading_hiragana: entry.reading_hiragana.clone(),
        word_moras: entry.word_moras,
        expected_category: entry.category,
        expected_nucleus: entry.expected_nucleus,
        estimated_nucleus: est.estimated_nucleus,
        estimated_category: est.estimated_category,
        confidence: est.confidence,
        particle_drop_st: est.particle_drop_st.unwrap_or(0.0),
        max_drop_st: est.max_drop_st,
        is_correct: est.estimated_nucleus == entry.expected_nucleus,
        pcm_wiped: est.pcm_wiped,
        elapsed_ms,
    }
}

// 個別レコード群から正答率・尾高↔平板混同行列・S0-3ゲート合否を集計する。
pub fn summarize_eval_records(
    benchmark_name: String,
    total_words: usize,
    missing_words: Vec<String>,
    records: Vec<WordEvalRecord>,
    total_elapsed_ms: f64,
) -> EvalSummary {
    let evaluated_words = records.len();
    let correct_words = records.iter().filter(|r| r.is_correct).count();
    let accuracy_pct = if total_words > 0 {
        (correct_words as f64) * 100.0 / (total_words as f64)
    } else {
        0.0
    };

    // 平板(6語)と尾高(6語)が互いにどれだけ混同されたかを集計表（混同行列）に仕分ける工程。
    let mut conf = OdakaHeibanConfusion::default();
    for r in &records {
        match r.expected_category {
            AccentCategory::Heiban => {
                conf.heiban_total += 1;
                match r.estimated_category {
                    AccentCategory::Heiban => conf.heiban_as_heiban += 1,
                    AccentCategory::Odaka => conf.heiban_as_odaka += 1,
                    _ => conf.heiban_as_other += 1,
                }
            }
            AccentCategory::Odaka => {
                conf.odaka_total += 1;
                match r.estimated_category {
                    AccentCategory::Odaka => conf.odaka_as_odaka += 1,
                    AccentCategory::Heiban => conf.odaka_as_heiban += 1,
                    _ => conf.odaka_as_other += 1,
                }
            }
            _ => {}
        }
    }

    let pair_denom = conf.heiban_total + conf.odaka_total;
    if pair_denom > 0 {
        let mutual_err = conf.heiban_as_odaka + conf.odaka_as_heiban;
        let total_err =
            mutual_err + conf.heiban_as_other + conf.odaka_as_other;
        conf.mutual_misclassification_rate_pct = (mutual_err as f64) * 100.0 / (pair_denom as f64);
        conf.all_error_rate_pct = (total_err as f64) * 100.0 / (pair_denom as f64);
    }

    let all_pcm_wiped = !records.is_empty() && records.iter().all(|r| r.pcm_wiped);
    // S0-3 合格基準：全20語が揃っており、14/20以上正答 かつ 尾高↔平板誤判別率 20.0% 以下 かつ PCM全消去済み
    let gate_passed = missing_words.is_empty()
        && total_words >= 20
        && correct_words >= 14
        && conf.mutual_misclassification_rate_pct <= 20.0
        && conf.all_error_rate_pct <= 20.0
        && all_pcm_wiped;

    EvalSummary {
        benchmark_name,
        total_words,
        evaluated_words,
        missing_words,
        correct_words,
        accuracy_pct,
        confusion: conf,
        all_pcm_wiped,
        total_elapsed_ms,
        gate_passed,
        records,
    }
}

// 録音フォルダ内から該当エントリのWAVパス（`<id>.wav`, `<id>_*.wav`, `<surface>.wav`）を探索する。
fn resolve_recording_path(dir: &Path, entry: &WordEntry) -> Option<PathBuf> {
    let exact_id = dir.join(format!("{}.wav", entry.id));
    if exact_id.is_file() {
        return Some(exact_id);
    }
    let exact_surface = dir.join(format!("{}.wav", entry.surface));
    if exact_surface.is_file() {
        return Some(exact_surface);
    }
    let prefix = format!("{}_", entry.id);
    if let Ok(read_dir) = fs::read_dir(dir) {
        for item in read_dir.flatten() {
            let p = item.path();
            if p.extension().and_then(|s| s.to_str()) == Some("wav") {
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.starts_with(&prefix) {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

// EvalSummary を人間が読みやすい日本語テキストレポート表へ整形する。
pub fn format_eval_report_text(summary: &EvalSummary) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "=== S0-3 アルゴリズム核抽出ベンチマーク: {} ===\n",
        summary.benchmark_name
    ));
    out.push_str("※注：本出力はユーザーの発音採点ではなく、アルゴリズムの核位置抽出精度検証です。\n\n");
    out.push_str("ID | 語彙(読み)         | 類型     | 正解核 | 推定核 | 確信度 | 助詞Δst | 最大Δst | ゼロ消去 | 判定\n");
    out.push_str("---+--------------------+----------+--------+--------+--------+---------+---------+----------+------\n");

    for r in &summary.records {
        let verdict = if r.is_correct { "OK" } else { "NG" };
        let wiped = if r.pcm_wiped { "済" } else { "未!" };
        let word_col = format!("{}({})", r.surface, r.reading_hiragana);
        out.push_str(&format!(
            "{:<2} | {:<18} | {:<8} | {:>6} | {:>6} | {:>6.3} | {:>+7.2} | {:>+7.2} | {:<8} | {}\n",
            r.id,
            word_col,
            r.expected_category.label_ja(),
            r.expected_nucleus,
            r.estimated_nucleus,
            r.confidence,
            r.particle_drop_st,
            r.max_drop_st,
            wiped,
            verdict
        ));
    }

    if !summary.missing_words.is_empty() {
        out.push_str(&format!(
            "\n[未検出WAV]: {} 件 ({})\n",
            summary.missing_words.len(),
            summary.missing_words.join(", ")
        ));
    }

    let c = &summary.confusion;
    out.push_str("\n--- 尾高(N) ↔ 平板(0) 混同行列（計12語） ---\n");
    out.push_str(&format!(
        "  正解=平板 ({}語) -> 推定: 平板={} / 尾高={} / 他={}\n",
        c.heiban_total, c.heiban_as_heiban, c.heiban_as_odaka, c.heiban_as_other
    ));
    out.push_str(&format!(
        "  正解=尾高 ({}語) -> 推定: 尾高={} / 平板={} / 他={}\n",
        c.odaka_total, c.odaka_as_odaka, c.odaka_as_heiban, c.odaka_as_other
    ));
    out.push_str(&format!(
        "  尾高↔平板 相互誤判別率: {:.2}% (全誤判別率: {:.2}%, 合格上限 <= 20.00%)\n",
        c.mutual_misclassification_rate_pct, c.all_error_rate_pct
    ));
    out.push_str(&format!(
        "\n--- 総合結果 ---\n  正答数: {}/{} ({:.1}%, 合格基準 >= 14/20)\n  PCM即時ゼロ消去確認: {}\n  処理時間合計: {:.2} ms\n  S0-3 ゲート自動判定: {}\n",
        summary.correct_words,
        summary.total_words,
        summary.accuracy_pct,
        if summary.all_pcm_wiped { "全件PASS (100% zeroed)" } else { "NG" },
        summary.total_elapsed_ms,
        if summary.gate_passed { "PASS (合格)" } else { "FAIL (未達または未録音)" }
    ));
    out
}
