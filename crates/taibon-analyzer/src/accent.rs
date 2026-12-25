// accent.rs — Open JTalk（NJD規則）準拠のアクセント句境界判定と、複合語・付属語のアクセント核移動ルールを実行するモジュール
// 単語の列車を「ひと息で読む車両グループ（アクセント句）」に連結し、助詞や複合名詞が繋がったときの声の下がり目を自動調整します。

use crate::phonology::{
    classify_accent, compute_pitch_pattern, format_accented_kana, particle_spoken_hiragana,
    split_moras, AccentCategory, PitchLevel,
};
use crate::{AnalyzedToken, ReviewFlag};
use serde::{Deserialize, Serialize};

/// ひとまとまりのアクセント句（例：「橋を」「渡る」「前に」）を表す構造体
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccentPhrase {
    pub surface: String,
    pub reading_hiragana: String,
    pub spoken_hiragana: String,
    pub accent_nucleus: u8,
    pub mora_count: usize,
    pub moras: Vec<String>,
    pub pitch_pattern: Vec<PitchLevel>,
    pub pitch_string: String,
    pub accented_kana: String,
    pub accent_category: AccentCategory,
    pub has_unknown_reading: bool,
    pub review_flags: Vec<ReviewFlag>,
    pub token_indices: Vec<usize>,
}

// 前のトークンと今のトークンを同じアクセント句に繋げるべきか（Open JTalk njd_set_accent_phrase 規則 01〜18 準拠）を判定する。prev: 前のトークン, cur: 今のトークン → 戻り値: 連結するなら true
fn should_chain_accent_phrase(prev: &AnalyzedToken, cur: &AnalyzedToken) -> bool {
    // 記号や空白はアクセント句を必ず区切る（楽譜の休符にあたる）
    if prev.pos1 == "記号" || cur.pos1 == "記号" {
        return false;
    }

    // Rule 01: 基本は連結（true）からスタートし、独立語同士の境目で切り離していく方式
    let mut chain = true;

    // Rule 02: 名詞 ＋ 名詞 は複合名詞として連結
    if prev.pos1 == "名詞" && cur.pos1 == "名詞" {
        chain = true;
    }
    // Rule 03: 形容詞 ＋ 名詞 は別々の句に分ける（例：「冷たい｜雨」）
    if prev.pos1 == "形容詞" && cur.pos1 == "名詞" {
        chain = false;
    }
    // Rule 04: 形容動詞語幹の名詞 ＋ 名詞 は分ける
    if prev.pos1 == "名詞" && prev.pos2 == "形容動詞語幹" && cur.pos1 == "名詞" {
        chain = false;
    }
    // Rule 05: 動詞 ＋ 形容詞／名詞 は分ける（例：「渡る｜前に」）
    if prev.pos1 == "動詞" && (cur.pos1 == "形容詞" || cur.pos1 == "名詞") {
        chain = false;
    }
    // Rule 06: 副詞・接続詞・連体詞・感動詞・フィラーの前後ではアクセント句を区切る
    if matches!(
        cur.pos1.as_str(),
        "副詞" | "接続詞" | "連体詞" | "感動詞" | "フィラー"
    ) || matches!(
        prev.pos1.as_str(),
        "副詞" | "接続詞" | "連体詞" | "感動詞" | "フィラー"
    ) {
        chain = false;
    }
    // Rule 07: 副詞可能名詞（「明日」「今日」など）の前後では独立した句にする
    if (prev.pos1 == "名詞" && prev.pos2 == "副詞可能")
        || (cur.pos1 == "名詞" && cur.pos2 == "副詞可能")
    {
        chain = false;
    }
    // Rule 08: 助詞・助動詞は必ず直前の語にくっついて1つのアクセント句を作る
    if cur.pos1 == "助動詞" || cur.pos1 == "助詞" {
        chain = true;
    }
    // Rule 09: 助詞・助動詞の後ろに自立語（助詞・助動詞以外）が来たら新しいアクセント句を開始する
    if (prev.pos1 == "助動詞" || prev.pos1 == "助詞")
        && cur.pos1 != "助動詞"
        && cur.pos1 != "助詞"
    {
        chain = false;
    }
    // Rule 10: 接尾語の後ろに新しい名詞が来たら分ける
    if prev.pos2 == "接尾" && cur.pos1 == "名詞" {
        chain = false;
    }
    // Rule 11: 非自立形容詞（「〜てほしい」「〜くない」等）は連用形や「て・で」の直後なら連結する
    if cur.pos1 == "形容詞" && cur.pos2 == "非自立" {
        if (prev.pos1 == "動詞" || prev.pos1 == "形容詞") && prev.is_renyou {
            chain = true;
        } else if prev.pos1 == "助詞"
            && prev.pos2 == "接続助詞"
            && (prev.surface == "て" || prev.surface == "で")
        {
            chain = true;
        }
    }
    // Rule 12: 非自立動詞（「〜てみる」「〜ている」等）も連用形・接続助詞「て/で」・サ変名詞の直後なら連結
    if cur.pos1 == "動詞" && cur.pos2 == "非自立" {
        if prev.pos1 == "動詞" && prev.is_renyou {
            chain = true;
        } else if prev.pos1 == "名詞" && prev.pos2 == "サ変接続" {
            chain = true;
        } else if prev.pos1 == "助詞"
            && prev.pos2 == "接続助詞"
            && (prev.surface == "て" || prev.surface == "で")
        {
            chain = true;
        }
    }
    // Rule 13: 名詞の後ろに動詞・形容詞が来たら分ける（ただしサ変＋非自立は上で考慮、一般動詞は分離）
    if prev.pos1 == "名詞"
        && (cur.pos1 == "動詞" || cur.pos1 == "形容詞" || cur.pos2 == "形容動詞語幹")
    {
        chain = false;
    }
    // Rule 15: 接頭詞（「お」「ご」「第」など）自体は新しい句の先頭になり、次の語を巻き込む
    if cur.pos1 == "接頭詞" {
        chain = false;
    }
    // Rule 18: 接尾語（「〜案」「〜的」「〜さん」など）は直前の語に連結する
    if cur.pos2 == "接尾" {
        chain = true;
    }

    chain
}

// 「名詞%F2@1/動詞%F1/形容詞%F2@0」のような結合規則文字列から、直前の品詞に対応する規則名（F1..F5, C1..C5 等）とオフセット値を取り出す。rule_spec: 規則文字列, prev_pos1: 直前の品詞 → 戻り値: (規則名, 加算オフセット)
fn extract_chain_rule<'a>(rule_spec: &'a str, prev_pos1: &str) -> (&'a str, i32) {
    if rule_spec.is_empty() || rule_spec == "*" || rule_spec == "-1" {
        return ("*", 0);
    }
    // スラッシュ区切りの条件リストを順番に見て、直前の品詞に合うルールを引き当てる仕分け工程
    for part in rule_spec.split('/') {
        if let Some((pos_cond, rest)) = part.split_once('%') {
            if prev_pos1.contains(pos_cond) || pos_cond.contains(prev_pos1) {
                if let Some((rname, add_str)) = rest.split_once('@') {
                    let add = add_str.parse::<i32>().unwrap_or(0);
                    return (rname, add);
                } else {
                    return (rest, 0);
                }
            }
        } else if let Some((rname, add_str)) = part.split_once('@') {
            let add = add_str.parse::<i32>().unwrap_or(0);
            return (rname, add);
        } else {
            return (part, 0);
        }
    }
    ("*", 0)
}

// 1つのアクセント句にまとめられたトークン列から、Open JTalk の核移動ルール（F1〜F5, C1〜C5, P1〜P14）を適用して句全体のアクセント核を決定する。phrase_tokens: 句内トークン参照配列 → 戻り値: 句全体の核位置
fn compute_chained_nucleus(phrase_tokens: &[&AnalyzedToken]) -> u8 {
    if phrase_tokens.is_empty() {
        return 0;
    }
    // 先頭トークンの核位置とモーラ数から出発し、後ろに単語や助詞が繋がるたびに核の位置を更新する工程
    let mut top_acc = phrase_tokens[0].accent_nucleus.unwrap_or(0) as i32;
    let mut mora_size = phrase_tokens[0].mora_count as i32;

    for win in phrase_tokens.windows(2) {
        let prev = win[0];
        let cur = win[1];
        let cur_acc = cur.accent_nucleus.unwrap_or(0) as i32;
        let cur_moras = cur.mora_count as i32;

        // 直前が接頭詞（「お菓子」の「お」など）の場合は、接頭詞が持つ P1/P2 規則を優先適用する
        if prev.pos1 == "接頭詞" && prev.chain_rule.starts_with('P') {
            match prev.chain_rule.as_str() {
                "P1" => {
                    top_acc = if cur_acc == 0 { 0 } else { mora_size + cur_acc };
                }
                "P2" => {
                    top_acc = if cur_acc == 0 {
                        mora_size + 1
                    } else {
                        mora_size + cur_acc
                    };
                }
                "P6" => {
                    top_acc = 0;
                }
                "P14" => {
                    if cur_acc != 0 {
                        top_acc = mora_size + cur_acc;
                    }
                }
                _ => {}
            }
            mora_size += cur_moras;
            continue;
        }

        let (rule, add_type) = extract_chain_rule(&cur.chain_rule, &prev.pos1);
        match rule {
            "*" | "F1" | "C5" => {
                // 元の核位置をそのまま維持する（「橋[2]＋が(F1) → 2」「端[0]＋が(F1) → 0」）
            }
            "F2" => {
                if top_acc == 0 {
                    top_acc = (mora_size + add_type).max(0);
                }
            }
            "F3" => {
                if top_acc != 0 {
                    top_acc = (mora_size + add_type).max(0);
                }
            }
            "F4" => {
                top_acc = (mora_size + add_type).max(0);
            }
            "F5" | "C4" | "P6" => {
                top_acc = 0;
            }
            "C1" => {
                top_acc = (mora_size + cur_acc).max(0);
            }
            "C2" => {
                top_acc = mora_size + 1;
            }
            "C3" => {
                top_acc = mora_size;
            }
            "P1" => {
                top_acc = if cur_acc == 0 { 0 } else { mora_size + cur_acc };
            }
            "P2" => {
                top_acc = if cur_acc == 0 {
                    mora_size + 1
                } else {
                    mora_size + cur_acc
                };
            }
            "P14" => {
                if cur_acc != 0 {
                    top_acc = mora_size + cur_acc;
                }
            }
            _ => {}
        }

        mora_size += cur_moras;
    }

    top_acc.clamp(0, mora_size.max(0)) as u8
}

// 解析済みトークン列をアクセント句の配列へ組み立てる。tokens: 文内または台本全体のトークン配列 → 戻り値: アクセント句の配列
pub fn build_accent_phrases(tokens: &[AnalyzedToken]) -> Vec<AccentPhrase> {
    let mut phrases: Vec<AccentPhrase> = Vec::new();
    let mut current_indices: Vec<usize> = Vec::new();

    // 1単語ずつ順番に見て、休符（記号）が来たら句を閉じ、繋がる単語同士は同じ車両に乗せる工程
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.pos1 == "記号" {
            if !current_indices.is_empty() {
                phrases.push(finalize_phrase(tokens, &current_indices));
                current_indices.clear();
            }
            continue;
        }

        if let Some(&prev_idx) = current_indices.last() {
            if should_chain_accent_phrase(&tokens[prev_idx], tok) {
                current_indices.push(idx);
            } else {
                phrases.push(finalize_phrase(tokens, &current_indices));
                current_indices.clear();
                current_indices.push(idx);
            }
        } else {
            current_indices.push(idx);
        }
    }

    if !current_indices.is_empty() {
        phrases.push(finalize_phrase(tokens, &current_indices));
    }

    phrases
}

// 1つのアクセント句に属するトークン番号リストから、最終的なモーラ・H/L配列・要注意フラグを集約して AccentPhrase を完成させる。tokens: 全トークン, indices: 句内のインデックス列 → 戻り値: AccentPhrase
fn finalize_phrase(tokens: &[AnalyzedToken], indices: &[usize]) -> AccentPhrase {
    let refs: Vec<&AnalyzedToken> = indices.iter().map(|&i| &tokens[i]).collect();
    let mut surface = String::new();
    let mut reading_hiragana = String::new();
    let mut spoken_hiragana = String::new();
    let mut has_unknown_reading = false;
    let mut flags: Vec<ReviewFlag> = Vec::new();

    // 句の中の各トークンの表記・読み・注意フラグを1枚のまとめカードへ合体させる工程
    for t in &refs {
        surface.push_str(&t.surface);
        if let Some(ref rh) = t.reading_hiragana {
            reading_hiragana.push_str(rh);
            let is_particle = t.pos1 == "助詞";
            spoken_hiragana.push_str(&particle_spoken_hiragana(rh, is_particle));
        } else {
            has_unknown_reading = true;
            reading_hiragana.push('？');
            spoken_hiragana.push('？');
        }
        for &fl in &t.review_flags {
            if !flags.contains(&fl) {
                flags.push(fl);
            }
        }
    }

    let moras = split_moras(&reading_hiragana);
    let mora_count = moras.len();
    let raw_nuc = if has_unknown_reading {
        0
    } else {
        compute_chained_nucleus(&refs)
    };
    let accent_nucleus = raw_nuc.min(mora_count as u8);
    let pitch_pattern = compute_pitch_pattern(mora_count, accent_nucleus);
    let pitch_string: String = pitch_pattern
        .iter()
        .map(|p| match p {
            PitchLevel::H => 'H',
            PitchLevel::L => 'L',
        })
        .collect();
    let accented_kana = if has_unknown_reading {
        reading_hiragana.clone()
    } else {
        format_accented_kana(&moras, accent_nucleus)
    };
    let accent_category = classify_accent(mora_count, accent_nucleus);

    AccentPhrase {
        surface,
        reading_hiragana,
        spoken_hiragana,
        accent_nucleus,
        mora_count,
        moras,
        pitch_pattern,
        pitch_string,
        accented_kana,
        accent_category,
        has_unknown_reading,
        review_flags: flags,
        token_indices: indices.to_vec(),
    }
}
