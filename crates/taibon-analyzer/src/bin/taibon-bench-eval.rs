// taibon-bench-eval.rs — SpeechFreq-Yomi（15,150文）と Joyo Kanji Yomi Benchmark（13,095文）を読み取り専用で採点する評価専用CLI
// 辞書や本体コードへベンチマークデータを一切逆流させず、公式 scoring.py / kana_cer 基準で正答率とサイレント誤読率を計測します。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;
use taibon_analyzer::{hira_to_kata, kata_to_hira, ReviewFlag, TaibonAnalyzer};

/// SpeechFreq-Yomi の benchmark.jsonl 1行分の入力スキーマ
#[derive(Debug, Deserialize)]
struct SpeechFreqRow {
    id: String,
    text: String,
    target_start: usize,
    target_end: usize,
    surface: String,
    reading: String,
    bin: i32,
    prefix_kana: String,
    suffix_kana: String,
}

/// Joyo Kanji Yomi Benchmark の common_kanji_source.jsonl 1行分の入力スキーマ
#[derive(Debug, Deserialize)]
struct JoyoRow {
    key: String,
    normalized_text: String,
    normalized_pron: String,
}

/// サブグループごとの採点集計構造体
#[derive(Debug, Clone, Default, Serialize)]
struct GroupMetrics {
    total: usize,
    correct_official_norm: usize,
    accuracy_official_norm_pct: f64,
    correct_strict_kana: usize,
    accuracy_strict_kana_pct: f64,
    err_proper_red_flag: usize,
    err_homograph_yellow_flag: usize,
    flagged_on_error: usize,
    silent_misreadings: usize,
    silent_misreading_rate_pct: f64,
}

impl GroupMetrics {
    // 1サンプル分の採点結果を集計カウンタへ加算する
    fn record(&mut self, norm_ok: bool, strict_ok: bool, has_red: bool, has_yellow: bool) {
        self.total += 1;
        let flagged = has_red || has_yellow;
        if norm_ok {
            self.correct_official_norm += 1;
        } else {
            if has_red {
                self.err_proper_red_flag += 1;
            } else if has_yellow {
                self.err_homograph_yellow_flag += 1;
            }
            if flagged {
                self.flagged_on_error += 1;
            } else {
                self.silent_misreadings += 1;
            }
        }
        if strict_ok {
            self.correct_strict_kana += 1;
        }
    }

    // 百分率（%）を確定計算する。引数なし → 戻り値: なし
    fn finalize(&mut self) {
        if self.total > 0 {
            let t = self.total as f64;
            self.accuracy_official_norm_pct =
                ((self.correct_official_norm as f64 / t) * 10000.0).round() / 100.0;
            self.accuracy_strict_kana_pct =
                ((self.correct_strict_kana as f64 / t) * 10000.0).round() / 100.0;
            self.silent_misreading_rate_pct =
                ((self.silent_misreadings as f64 / t) * 10000.0).round() / 100.0;
        }
    }
}

/// Joyo Kanji Yomi 全体の採点レポート構造体
#[derive(Debug, Clone, Serialize)]
struct JoyoReport {
    total_sentences: usize,
    elapsed_sec: f64,
    target_accuracy_strict_pron_pct: f64,
    target_accuracy_long_vowel_norm_pct: f64,
    mean_kana_cer_strict: f64,
    mean_kana_cer_norm: f64,
    mean_sent_kana_cer_strict: f64,
    flagged_on_error_count: usize,
    silent_misreadings_strict: usize,
    silent_misreading_rate_strict_pct: f64,
    silent_misreadings_norm: usize,
    silent_misreading_rate_norm_pct: f64,
}

/// SpeechFreq-Yomi 全体の採点レポート構造体
#[derive(Debug, Clone, Serialize)]
struct SpeechFreqReport {
    total_sentences: usize,
    elapsed_sec: f64,
    overall: GroupMetrics,
    absent_bin100: GroupMetrics,
    rarest_bins0_9: GroupMetrics,
    targeted: GroupMetrics,
    non_targeted: GroupMetrics,
    regular: GroupMetrics,
    minority_reading: GroupMetrics,
    proper: GroupMetrics,
}

/// 2ベンチマーク統合出力 JSON
#[derive(Debug, Clone, Serialize)]
struct CombinedEvalReport {
    tier1_path: String,
    tier2_path: Option<String>,
    total_loaded_tokens: usize,
    speechfreq_yomi: Option<SpeechFreqReport>,
    joyo_kanji_yomi: Option<JoyoReport>,
}

// 全角英数・半角カナ等を含む文字列からカタカナをひらがなへ揃え、[ぁ-ゖー] のみを抽出する（公式 scoring.py `_kana` 準拠）
fn extract_clean_hiragana(s: &str) -> String {
    let hira = kata_to_hira(s);
    hira.chars()
        .filter(|&c| {
            let u = c as u32;
            (0x3041..=0x3096).contains(&u) || u == 0x30FC
        })
        .collect()
}

// Sakana AI 公式 `longtail_tts/scoring.py` の `_normalize` と完全同一の長音・四つ仮名正規化を行う（文字長を1対1に保つ）
fn sakana_normalize_hiragana(kana: &str) -> Vec<char> {
    // 「ぢ→じ」「づ→ず」を統一し、母音連続や「ー」を前の段に応じた代表母音1文字へ揃える公式アルゴリズム
    let mut result: Vec<char> = Vec::with_capacity(kana.len());
    let mut endings: &[char] = &[];

    const A_END: &[char] = &['あ', 'ー'];
    const I_END: &[char] = &['い', 'ー'];
    const U_END: &[char] = &['う', 'ー'];
    const E_END: &[char] = &['い', 'え', 'ー'];
    const O_END: &[char] = &['う', 'お', 'ー'];

    for raw_c in kana.chars() {
        let ch = match raw_c {
            'ぢ' => 'じ',
            'づ' => 'ず',
            other => other,
        };
        if !endings.is_empty() && endings.contains(&ch) {
            result.push(endings[0]);
            endings = &[];
        } else {
            result.push(ch);
            endings = match ch {
                'あ' | 'か' | 'が' | 'さ' | 'ざ' | 'た' | 'だ' | 'な' | 'は' | 'ば' | 'ぱ'
                | 'ま' | 'や' | 'ら' | 'わ' | 'ぁ' | 'ゃ' | 'ゎ' => A_END,
                'い' | 'き' | 'ぎ' | 'し' | 'じ' | 'ち' | 'に' | 'ひ' | 'び' | 'ぴ' | 'み'
                | 'り' | 'ゐ' | 'ぃ' => I_END,
                'う' | 'く' | 'ぐ' | 'す' | 'ず' | 'つ' | 'ぬ' | 'ふ' | 'ぶ' | 'ぷ' | 'む'
                | 'ゆ' | 'る' | 'ぅ' | 'ゅ' | 'ゔ' => U_END,
                'え' | 'け' | 'げ' | 'せ' | 'ぜ' | 'て' | 'で' | 'ね' | 'へ' | 'べ' | 'ぺ'
                | 'め' | 'れ' | 'ゑ' | 'ぇ' => E_END,
                'お' | 'こ' | 'ご' | 'そ' | 'ぞ' | 'と' | 'ど' | 'の' | 'ほ' | 'ぼ' | 'ぽ'
                | 'も' | 'よ' | 'ろ' | 'を' | 'ぉ' | 'ょ' => O_END,
                _ => &[],
            };
        }
    }
    result
}

// 公式 `scoring.py` の `_align(ref, hyp, start, end)` と完全同一の優先順位（対角→削除→挿入）でターゲット区間を抽出し、文全体の編集距離も返す
fn align_and_extract_span(
    ref_chars: &[char],
    hyp_chars: &[char],
    start: usize,
    end: usize,
) -> (Vec<char>, usize) {
    let n = ref_chars.len();
    let m = hyp_chars.len();
    let stride = m + 1;
    let mut costs = vec![0u16; (n + 1) * stride];

    for j in 0..=m {
        costs[j] = j as u16;
    }
    for i in 1..=n {
        costs[i * stride] = i as u16;
        let r_ch = ref_chars[i - 1];
        let prev_row = (i - 1) * stride;
        let cur_row = i * stride;
        for j in 1..=m {
            let sub = costs[prev_row + j - 1] + u16::from(r_ch != hyp_chars[j - 1]);
            let del = costs[prev_row + j] + 1;
            let ins = costs[cur_row + j - 1] + 1;
            costs[cur_row + j] = sub.min(del).min(ins);
        }
    }

    let total_dist = costs[n * stride + m] as usize;
    let mut i = n;
    let mut j = m;
    let mut span_rev: Vec<char> = Vec::new();

    while i > start && j > 0 {
        let cur_c = costs[i * stride + j];
        let diag_c =
            costs[(i - 1) * stride + (j - 1)] + u16::from(ref_chars[i - 1] != hyp_chars[j - 1]);
        if cur_c == diag_c {
            i -= 1;
            j -= 1;
            if i < end {
                span_rev.push(hyp_chars[j]);
            }
        } else if cur_c == costs[(i - 1) * stride + j] + 1 {
            i -= 1;
        } else {
            j -= 1;
            if i < end {
                span_rev.push(hyp_chars[j]);
            }
        }
    }
    span_rev.reverse();
    (span_rev, total_dist)
}

// 2つの文字スライス間のレーベンシュタイン編集距離（省メモリ1次元版）を計算する
fn edit_distance_chars(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            let del = prev[j + 1] + 1;
            let ins = cur[j] + 1;
            cur[j + 1] = sub.min(del).min(ins);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

// 解析結果の文群から、元テキストの文字区間 [target_start..target_end] に重なるトークンに 🔴 または 🟡 フラグが付いているか検査する
fn check_target_span_flagged_and_reading(
    analyzer: &TaibonAnalyzer,
    text: &str,
    target_start: usize,
    target_end: usize,
) -> (String, String, bool, bool) {
    let analysis = analyzer.analyze_script(text);
    let full_spoken_hira: String = analysis
        .sentences
        .iter()
        .map(|s| s.spoken_hiragana.as_str())
        .collect();
    let full_spoken_pron_kata: String = analysis
        .sentences
        .iter()
        .map(|s| s.spoken_pron_katakana.as_str())
        .collect();

    let mut cursor = 0usize;
    let mut has_red = false;
    let mut has_yellow = false;
    let text_chars: Vec<char> = text.chars().collect();

    for sent in &analysis.sentences {
        for tok in &sent.tokens {
            let t_chars: Vec<char> = tok.surface.chars().collect();
            let t_len = t_chars.len();
            while cursor < text_chars.len() && text_chars[cursor].is_whitespace() {
                cursor += 1;
            }
            let st = cursor;
            let en = cursor + t_len;
            if st < target_end && en > target_start {
                if tok.review_flags.contains(&ReviewFlag::ProperNounOrUnknown) {
                    has_red = true;
                }
                if tok
                    .review_flags
                    .contains(&ReviewFlag::MultipleOrRareReading)
                {
                    has_yellow = true;
                }
            }
            cursor = en;
        }
    }

    (full_spoken_hira, full_spoken_pron_kata, has_red, has_yellow)
}

// SpeechFreq-Yomi（15,150文）の評価を実行する。analyzer: 解析器, dir: speechfreqフォルダ → 戻り値: SpeechFreqReport
fn evaluate_speechfreq(analyzer: &TaibonAnalyzer, dir: &PathBuf) -> Result<SpeechFreqReport, String> {
    let t0 = Instant::now();
    let items_csv = fs::read_to_string(dir.join("items.csv"))
        .map_err(|e| format!("items.csv 読込失敗: {e}"))?;
    let mut item_meta: HashMap<String, (bool, String)> = HashMap::with_capacity(5200);
    for (idx, line) in items_csv.lines().enumerate() {
        if idx == 0 || line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.trim().split(',').collect();
        if parts.len() >= 3 {
            let targeted = parts[1] == "1" || parts[1].eq_ignore_ascii_case("true");
            item_meta.insert(parts[0].to_string(), (targeted, parts[2].to_string()));
        }
    }

    let bench_text = fs::read_to_string(dir.join("benchmark.jsonl"))
        .map_err(|e| format!("benchmark.jsonl 読込失敗: {e}"))?;

    let mut overall = GroupMetrics::default();
    let mut absent = GroupMetrics::default();
    let mut rarest = GroupMetrics::default();
    let mut targeted_g = GroupMetrics::default();
    let mut non_targeted_g = GroupMetrics::default();
    let mut regular_g = GroupMetrics::default();
    let mut minority_g = GroupMetrics::default();
    let mut proper_g = GroupMetrics::default();

    for line in bench_text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let row: SpeechFreqRow =
            serde_json::from_str(line).map_err(|e| format!("JSONL パース失敗: {e}"))?;
        let _ = &row.surface;

        let item_id = row
            .id
            .rsplit_once('-')
            .map(|(prefix, _)| prefix)
            .unwrap_or(&row.id);
        let (is_targeted, stratum) = item_meta
            .get(item_id)
            .cloned()
            .unwrap_or((false, "regular".to_string()));

        let (spoken_hira, _pron_kata, has_red, has_yellow) = check_target_span_flagged_and_reading(
            analyzer,
            &row.text,
            row.target_start,
            row.target_end,
        );

        let target_clean = extract_clean_hiragana(&row.reading);
        let prefix_chars_len = row.prefix_kana.chars().count();
        let target_chars_len = target_clean.chars().count();
        let start = prefix_chars_len;
        let end = start + target_chars_len;

        let raw_ref_concat = format!("{}{}{}", row.prefix_kana, target_clean, row.suffix_kana);
        let hyp_clean = extract_clean_hiragana(&spoken_hira);

        // 1. 公式正規化採点（scoring.py 完全準拠）
        let ref_norm = sakana_normalize_hiragana(&raw_ref_concat);
        let hyp_norm = sakana_normalize_hiragana(&hyp_clean);
        let (heard_norm, _) = align_and_extract_span(&ref_norm, &hyp_norm, start, end);
        let expected_norm = &ref_norm[start..end];
        let norm_ok = heard_norm.as_slice() == expected_norm;

        // 2. 長音吸収なしの厳密ひらがな一致採点
        let ref_strict: Vec<char> = raw_ref_concat.chars().collect();
        let hyp_strict: Vec<char> = hyp_clean.chars().collect();
        let (heard_strict, _) = align_and_extract_span(&ref_strict, &hyp_strict, start, end);
        let expected_strict = &ref_strict[start..end];
        let strict_ok = heard_strict.as_slice() == expected_strict;

        overall.record(norm_ok, strict_ok, has_red, has_yellow);
        if row.bin == 100 {
            absent.record(norm_ok, strict_ok, has_red, has_yellow);
        }
        if (0..10).contains(&row.bin) {
            rarest.record(norm_ok, strict_ok, has_red, has_yellow);
        }
        if is_targeted {
            targeted_g.record(norm_ok, strict_ok, has_red, has_yellow);
        } else {
            non_targeted_g.record(norm_ok, strict_ok, has_red, has_yellow);
        }
        match stratum.as_str() {
            "proper" => proper_g.record(norm_ok, strict_ok, has_red, has_yellow),
            "minority_reading" => minority_g.record(norm_ok, strict_ok, has_red, has_yellow),
            _ => regular_g.record(norm_ok, strict_ok, has_red, has_yellow),
        }
    }

    overall.finalize();
    absent.finalize();
    rarest.finalize();
    targeted_g.finalize();
    non_targeted_g.finalize();
    regular_g.finalize();
    minority_g.finalize();
    proper_g.finalize();

    Ok(SpeechFreqReport {
        total_sentences: overall.total,
        elapsed_sec: (t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
        overall,
        absent_bin100: absent,
        rarest_bins0_9: rarest,
        targeted: targeted_g,
        non_targeted: non_targeted_g,
        regular: regular_g,
        minority_reading: minority_g,
        proper: proper_g,
    })
}

// Joyo 用に句読点・記号・空白を除去した純粋な発音文字配列を取り出す（Joyo utils/cer.py 準拠）
fn clean_joyo_pron_chars(s: &str) -> Vec<char> {
    let kata = hira_to_kata(s);
    kata.chars()
        .filter(|&c| {
            let u = c as u32;
            (0x30A1..=0x30FA).contains(&u)
                || u == 0x30FC
                || c.is_ascii_alphanumeric()
                || ('Ａ'..='Ｚ').contains(&c)
                || ('ａ'..='ｚ').contains(&c)
                || ('０'..='９').contains(&c)
        })
        .collect()
}

// Joyo Kanji Yomi Benchmark（13,095文）の評価を実行する。analyzer: 解析器, jsonl_path: データパス → 戻り値: JoyoReport
fn evaluate_joyo(analyzer: &TaibonAnalyzer, jsonl_path: &PathBuf) -> Result<JoyoReport, String> {
    let t0 = Instant::now();
    let content = fs::read_to_string(jsonl_path)
        .map_err(|e| format!("common_kanji_source.jsonl 読込失敗: {e}"))?;

    let mut total = 0usize;
    let mut strict_ok_count = 0usize;
    let mut norm_ok_count = 0usize;
    let mut sum_kana_cer_strict = 0.0f64;
    let mut sum_kana_cer_norm = 0.0f64;
    let mut sum_sent_cer = 0.0f64;
    let mut flagged_on_err = 0usize;
    let mut silent_strict = 0usize;
    let mut silent_norm = 0usize;

    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let row: JoyoRow =
            serde_json::from_str(line).map_err(|e| format!("Joyo JSONL パース失敗: {e}"))?;
        let target_kanji = row.key.split('_').next().unwrap_or("");

        let open_pos = row
            .normalized_pron
            .find('<')
            .ok_or_else(|| format!("Joyo タグ '<' 無し: {}", row.key))?;
        let close_pos = row
            .normalized_pron
            .find('>')
            .ok_or_else(|| format!("Joyo タグ '>' 無し: {}", row.key))?;

        let prefix_raw = &row.normalized_pron[..open_pos];
        let target_raw = &row.normalized_pron[open_pos + 1..close_pos];
        let suffix_raw = &row.normalized_pron[close_pos + 1..];

        let pre_c = clean_joyo_pron_chars(prefix_raw);
        let tgt_c = clean_joyo_pron_chars(target_raw);
        let suf_c = clean_joyo_pron_chars(suffix_raw);
        if tgt_c.is_empty() {
            continue;
        }

        let start = pre_c.len();
        let end = start + tgt_c.len();
        let mut ref_full = Vec::with_capacity(pre_c.len() + tgt_c.len() + suf_c.len());
        ref_full.extend_from_slice(&pre_c);
        ref_full.extend_from_slice(&tgt_c);
        ref_full.extend_from_slice(&suf_c);

        // 文を解析し、対象漢字を含むトークンに要注意フラグが付いているかも同時にチェック
        let analysis = analyzer.analyze_script(&row.normalized_text);
        let hyp_pron_str: String = analysis
            .sentences
            .iter()
            .map(|s| s.spoken_pron_katakana.as_str())
            .collect();
        let hyp_full = clean_joyo_pron_chars(&hyp_pron_str);

        let mut flagged = false;
        for sent in &analysis.sentences {
            for tok in &sent.tokens {
                if !target_kanji.is_empty() && tok.surface.contains(target_kanji) {
                    if tok.review_flags.contains(&ReviewFlag::ProperNounOrUnknown)
                        || tok
                            .review_flags
                            .contains(&ReviewFlag::MultipleOrRareReading)
                    {
                        flagged = true;
                    }
                }
            }
        }

        // 1. 厳密発音カタカナ採点（<セー> == セー）
        let (heard_strict, sent_dist) = align_and_extract_span(&ref_full, &hyp_full, start, end);
        let tgt_dist_strict = edit_distance_chars(&tgt_c, &heard_strict);
        let kana_cer_strict = tgt_dist_strict as f64 / tgt_c.len() as f64;
        let sent_cer = sent_dist as f64 / ref_full.len().max(1) as f64;
        let is_strict_ok = tgt_dist_strict == 0;

        // 2. 長音表記ゆれ吸収採点（セイ ↔ セー、オウ ↔ オー）
        let ref_hira_str: String = ref_full.iter().collect();
        let hyp_hira_str: String = hyp_full.iter().collect();
        let ref_norm = sakana_normalize_hiragana(&kata_to_hira(&ref_hira_str));
        let hyp_norm = sakana_normalize_hiragana(&kata_to_hira(&hyp_hira_str));
        let (heard_norm, _) = align_and_extract_span(&ref_norm, &hyp_norm, start, end);
        let exp_norm = &ref_norm[start..end];
        let tgt_dist_norm = edit_distance_chars(exp_norm, &heard_norm);
        let kana_cer_norm = tgt_dist_norm as f64 / exp_norm.len().max(1) as f64;
        let is_norm_ok = tgt_dist_norm == 0;

        total += 1;
        sum_kana_cer_strict += kana_cer_strict;
        sum_kana_cer_norm += kana_cer_norm;
        sum_sent_cer += sent_cer;

        if is_strict_ok {
            strict_ok_count += 1;
        } else if flagged {
            flagged_on_err += 1;
        } else {
            silent_strict += 1;
        }

        if is_norm_ok {
            norm_ok_count += 1;
        } else if !flagged {
            silent_norm += 1;
        }
    }

    let t = total.max(1) as f64;
    Ok(JoyoReport {
        total_sentences: total,
        elapsed_sec: (t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
        target_accuracy_strict_pron_pct: ((strict_ok_count as f64 / t) * 10000.0).round() / 100.0,
        target_accuracy_long_vowel_norm_pct: ((norm_ok_count as f64 / t) * 10000.0).round() / 100.0,
        mean_kana_cer_strict: ((sum_kana_cer_strict / t) * 10000.0).round() / 10000.0,
        mean_kana_cer_norm: ((sum_kana_cer_norm / t) * 10000.0).round() / 10000.0,
        mean_sent_kana_cer_strict: ((sum_sent_cer / t) * 10000.0).round() / 10000.0,
        flagged_on_error_count: flagged_on_err,
        silent_misreadings_strict: silent_strict,
        silent_misreading_rate_strict_pct: ((silent_strict as f64 / t) * 10000.0).round() / 100.0,
        silent_misreadings_norm: silent_norm,
        silent_misreading_rate_norm_pct: ((silent_norm as f64 / t) * 10000.0).round() / 100.0,
    })
}

// コマンドライン引数を解釈し、Tier 1 単体または Tier 1+2 でベンチマーク評価を実行して JSON 出力するメイン関数
fn main() {
    let args: Vec<String> = env::args().collect();
    let mut tier1_path: Option<PathBuf> = None;
    let mut tier2_path: Option<PathBuf> = None;
    let mut speechfreq_dir: Option<PathBuf> = None;
    let mut joyo_jsonl: Option<PathBuf> = None;
    let mut out_json: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--tier1" if i + 1 < args.len() => {
                tier1_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--tier2" if i + 1 < args.len() => {
                tier2_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--speechfreq-dir" if i + 1 < args.len() => {
                speechfreq_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--joyo-jsonl" if i + 1 < args.len() => {
                joyo_jsonl = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--out-json" if i + 1 < args.len() => {
                out_json = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other => {
                eprintln!("不明なオプション: {other}");
                std::process::exit(1);
            }
        }
    }

    let t1 = tier1_path.expect("--tier1 を指定してください");
    let t1_bytes = fs::read(&t1).expect("Tier 1 辞書の読み込みに失敗");
    let mut analyzer = TaibonAnalyzer::from_dict_bytes(&t1_bytes).expect("Tier 1 初期化失敗");

    if let Some(ref t2) = tier2_path {
        let t2_bytes = fs::read(t2).expect("Tier 2 辞書の読み込みに失敗");
        analyzer.load_tier2(&t2_bytes).expect("Tier 2 追加ロード失敗");
    }

    let sf_rep = speechfreq_dir.map(|d| evaluate_speechfreq(&analyzer, &d).expect("SpeechFreq評価失敗"));
    let joyo_rep = joyo_jsonl.map(|p| evaluate_joyo(&analyzer, &p).expect("Joyo評価失敗"));

    let combined = CombinedEvalReport {
        tier1_path: t1.display().to_string(),
        tier2_path: tier2_path.map(|p| p.display().to_string()),
        total_loaded_tokens: analyzer.total_dict_token_count(),
        speechfreq_yomi: sf_rep,
        joyo_kanji_yomi: joyo_rep,
    };

    let json_text = serde_json::to_string_pretty(&combined).unwrap();
    if let Some(out_p) = out_json {
        if let Some(parent) = out_p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&out_p, &json_text).unwrap();
    }
    println!("{json_text}");
}
