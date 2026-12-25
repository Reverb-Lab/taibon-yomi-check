// lib.rs — NAIST-JDIC（BSD-3-Clause）と SudachiDict（Apache-2.0）から 2階層（Tier 1 常用軽量 ＋ Tier 2 長尾・専門）バイナリ辞書をコンパイルするコア実装
// ポケットサイズの「毎日使う常用手帳（Tier 1）」と、書庫から後から差し込める「難読・熟字訓・専門語の大辞典（Tier 2）」の2冊を製本する工場です。

pub mod hazards;

use hazards::{
    curated_voice_actor_hazards, supplemental_calendar_entries, HazardCandidateSpec, HazardSpec,
    FLAG_CONFUSABLE_ACCENT, FLAG_MULTIPLE_OR_RARE_READING,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Tier 1 バイナリ辞書ファイルの先頭に刻印する4バイトの識別マーク（マジックナンバー）
pub const TBDC_MAGIC: &[u8; 4] = b"TBDC";
/// Tier 2 長尾追加バイナリ辞書ファイルの先頭マジックナンバー
pub const TBD2_MAGIC: &[u8; 4] = b"TBD2";
/// バイナリ辞書フォーマットのバージョン番号
pub const TBDC_VERSION: u16 = 1;
/// 連接コスト・単語コストを1バイト整数（i8: -128〜127）に丸めるための量子化（目盛り縮小）スケール
pub const QUANT_SCALE: i32 = 110;

/// ビルド結果の統計データ（Tier 1 と Tier 2 の両方の件数・サイズ内訳を記録する集計表）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildStats {
    pub total_csv_rows: usize,
    pub separated_proper_noun_rows: usize,
    pub tier1_token_count: usize,
    pub tier1_unique_surfaces: usize,
    pub tier2_token_count: usize,
    pub tier2_unique_surfaces: usize,
    pub tier2_from_naist_overflow: usize,
    pub tier2_from_sudachi_new: usize,
    pub active_context_ids: usize,
    pub unique_pos_tuples: usize,
    pub unique_chain_rules: usize,
    pub proper_noun_hash_count: usize,
    pub hazard_entry_count: usize,
    pub tier2_hazard_entry_count: usize,
    pub auto_extracted_homograph_count: usize,
    pub auto_extracted_accent_conflict_count: usize,
    pub raw_binary_bytes: usize,
    pub tier2_raw_binary_bytes: usize,
    pub section_bytes: SectionBytes,
}

/// Tier 1 バイナリ辞書内の各セクションが何バイト使っているかの内訳表
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionBytes {
    pub header_and_tables: usize,
    pub matrix_delta: usize,
    pub front_coded_surfaces: usize,
    pub token_columns: usize,
    pub reading_stream: usize,
    pub proper_noun_hashes: usize,
    pub hazard_overlay: usize,
}

/// 内部整理用の単語1件分のデータ行
#[derive(Debug, Clone)]
struct RawTokenRow {
    surface: String,
    ctx_id: u16,
    wcost: i32,
    pos1: String,
    pos2: String,
    pos3: String,
    is_renyou: bool,
    keep_literal_vowels: bool,
    reading_kata: String,
    accent_nucleus: u8,
    chain_rule: String,
}

/// NAIST-JDIC の代表文脈IDテーブル（SudachiDict の品詞・五段各行活用形を同じ連接行列へ正確に橋渡しする変換表）
struct CanonicalCtxMap {
    noun_general: u16,
    noun_sahen: u16,
    noun_keiyodoshi: u16,
    noun_adv: u16,
    noun_num: u16,
    noun_pron: u16,
    suffix_noun: u16,
    suffix_counter: u16,
    suffix_keiyodoshi: u16,
    suffix_verb: u16,
    suffix_adj: u16,
    adverb: u16,
    rentaishi: u16,
    conjunction: u16,
    interjection: u16,
    prefix_noun: u16,
    prefix_num: u16,
    adj_kihon: u16,
    adj_renyou_te: u16,
    adj_renyou_ta: u16,
    adj_katei: u16,
    verb_ichidan_kihon: u16,
    verb_ichidan_renyou: u16,
    verb_ichidan_mizen: u16,
    verb_ichidan_katei: u16,
    verb_sahen_kihon: u16,
    verb_sahen_renyou: u16,
    verb_sahen_mizen: u16,
    verb_godan_kihon: u16,
    verb_godan_renyou: u16,
    verb_godan_ta_voiceless: u16,
    verb_godan_ta_voiced: u16,
    verb_godan_mizen: u16,
    verb_godan_katei: u16,
}

// 文字列に対する決定論的 32ビット FNV-1a ハッシュ（高速な指紋番号計算）を求める。s: 対象文字列 → 戻り値: 32ビットハッシュ値
pub fn fnv1a_u32(s: &str) -> u32 {
    // 単語の文字列から4バイトの固有の指紋番号を作る工程（図書館のバーコード番号のようなもの）
    let mut h: u32 = 0x811c_9dc5;
    for &b in s.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

// ひらがなをカタカナへ揃える補助関数。s: 入力文字列 → 戻り値: カタカナ変換後文字列
pub fn hira_to_kata(s: &str) -> String {
    // ひらがなとカタカナの表記ゆれを同じカタカナの棚に揃える工程
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x3041..=0x3096).contains(&u) {
                char::from_u32(u + 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

// カタカナをひらがなへ揃える補助関数。s: 入力文字列 → 戻り値: ひらがな変換後文字列
pub fn kata_to_hira(s: &str) -> String {
    // 辞書のカタカナ読みを、ユーザーに読みやすいひらがな表記へ戻す工程
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x30A1..=0x30F6).contains(&u) {
                char::from_u32(u - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

// 文字列の中に漢字（CJK統合漢字・々・〇・〆・ヶ・ヵ）が含まれるか判定する。s: 文字列 → 戻り値: 漢字を含むなら true
fn contains_kanji(s: &str) -> bool {
    s.chars().any(|c| {
        let u = c as u32;
        u == 0x3005
            || u == 0x3006
            || u == 0x3007
            || (0x3400..=0x4DBF).contains(&u)
            || (0x4E00..=0x9FFF).contains(&u)
    })
}

// 文字列の中に日本語文字（かな・漢字）が1文字以上含まれるかを判定する。s: 文字列 → 戻り値: 日本語を含むなら true
fn contains_japanese_char(s: &str) -> bool {
    s.chars().any(|c| {
        let u = c as u32;
        (0x3040..=0x30FF).contains(&u)
            || (0x3400..=0x4DBF).contains(&u)
            || (0x4E00..=0x9FFF).contains(&u)
            || matches!(u, 0x3005 | 0x3006 | 0x3007)
    })
}

// 全ての文字が漢字で構成されているかを判定する。s: 文字列 → 戻り値: 全て漢字なら true
fn is_all_kanji(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            let u = c as u32;
            u == 0x3005
                || u == 0x3007
                || (0x3400..=0x4DBF).contains(&u)
                || (0x4E00..=0x9FFF).contains(&u)
        })
}

// 1行の CSV 文字列をカンマ区切りで分割する軽量パーサー。line: 1行文字列 → 戻り値: フィールド配列
fn split_csv_row(line: &str) -> Vec<&str> {
    // カンマで区切られた辞書台帳の1行をマス目ごとに切り分ける工程
    let mut out = Vec::with_capacity(20);
    let bytes = line.as_bytes();
    let mut i = 0;
    while i <= bytes.len() {
        if i == bytes.len() {
            if line.ends_with(',') {
                out.push("");
            }
            break;
        }
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b'"' {
                end += 1;
            }
            out.push(&line[start..end]);
            i = (end + 1).min(bytes.len());
            if i < bytes.len() && bytes[i] == b',' {
                i += 1;
            } else {
                break;
            }
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            out.push(&line[start..i]);
            i += 1;
        }
    }
    out
}

// OpenJTalk の「1/2」形式アクセント文字列から先頭の核位置を取り出す。acc_field: 文字列 → 戻り値: 核位置（不明時は 255）
fn parse_accent_nucleus(acc_field: &str) -> u8 {
    let first = acc_field.split(':').next().unwrap_or("*/*");
    if first == "*/*" || !first.contains('/') {
        return 255;
    }
    let nuc_str = first.split('/').next().unwrap_or("*");
    nuc_str.parse::<u16>().map(|v| v.min(254) as u8).unwrap_or(255)
}

// 大きな整数コストを量子化スケール（110）で割って i8（-128〜127）に丸める。cost: 元のコスト → 戻り値: 1バイト符号付き整数
pub fn quantize_cost(cost: i32) -> i8 {
    let q = (cost as f64 / QUANT_SCALE as f64).round() as i32;
    q.clamp(-128, 127) as i8
}

// 表記末尾の送り仮名と一致する読み末尾を切り離し、漢字語幹の読みと一致文字数を返す。surface: 表記, yomi_kata: カタカナ読み → 戻り値: (語幹読み, 末尾一致文字数)
fn strip_matching_kana_suffix<'a>(surface: &str, yomi_kata: &'a str) -> (&'a str, usize) {
    let surf_chars: Vec<char> = surface.chars().collect();
    let yomi_chars: Vec<(usize, char)> = yomi_kata.char_indices().collect();
    let mut k = 0usize;
    let lim = surf_chars.len().min(yomi_chars.len());
    while k < lim {
        let sc = surf_chars[surf_chars.len() - 1 - k];
        let su = sc as u32;
        let is_kana =
            (0x3041..=0x3096).contains(&su) || (0x30A1..=0x30FA).contains(&su) || su == 0x30FC;
        if !is_kana {
            break;
        }
        let sc_kata = if (0x3041..=0x3096).contains(&su) {
            char::from_u32(su + 0x60).unwrap_or(sc)
        } else {
            sc
        };
        let (_, yc) = yomi_chars[yomi_chars.len() - 1 - k];
        if sc_kata != yc {
            break;
        }
        k += 1;
    }
    if k == 0 {
        (yomi_kata, 0)
    } else if k == yomi_chars.len() {
        ("", k)
    } else {
        let cut_byte = yomi_chars[yomi_chars.len() - k].0;
        (&yomi_kata[..cut_byte], k)
    }
}

// カタカナ文字列を1文字1バイト（1..=91）の専用コンパクト符号へ変換する。s: カタカナ文字列 → 戻り値: 変換成功時はバイト列
fn encode_1byte_katakana(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.chars().count());
    for c in s.chars() {
        let u = c as u32;
        if (0x30A1..=0x30FA).contains(&u) {
            out.push((u - 0x30A0) as u8);
        } else if u == 0x30FC {
            out.push(91);
        } else {
            return None;
        }
    }
    Some(out)
}

// 符号なし32ビット整数を LEB128（可変長バイト列）で書き込む。buf: 出力先, val: 整数
fn push_varint_u32(buf: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if val == 0 {
            break;
        }
    }
}

// 短い文字列（最大255バイト）を「1バイトの長さ＋UTF-8本体」としてバッファへ書き込む。buf: 出力先, s: 文字列
fn push_short_str(buf: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let len = b.len().min(255);
    buf.push(len as u8);
    buf.extend_from_slice(&b[..len]);
}

// トークン配列を「前方圧縮見出し語 ＋ 列指向トークン配列 ＋ 送り仮名分離読みストリーム」のバイナリ塊へエンコードする共通関数
fn encode_lexicon_columns(
    rows: &mut [RawTokenRow],
    id_map: &BTreeMap<u16, u16>,
    pos_map: &BTreeMap<(String, String, String), u8>,
    chain_map: &BTreeMap<String, u8>,
) -> (u32, u32, Vec<u8>, Vec<u8>, Vec<u8>) {
    // 辞書の見出し語を UTF-8 順・低コスト順に整列して、高速二分探索と高圧縮を両立させる工程
    rows.sort_by(|a, b| {
        a.surface
            .as_bytes()
            .cmp(b.surface.as_bytes())
            .then_with(|| a.wcost.cmp(&b.wcost))
            .then_with(|| a.ctx_id.cmp(&b.ctx_id))
    });

    let mut surf_stream = Vec::with_capacity(rows.len() * 5);
    let mut kept_indices: Vec<usize> = Vec::with_capacity(rows.len());
    let mut num_surfaces = 0u32;
    let mut prev_surf: &[u8] = b"";

    let mut idx = 0usize;
    while idx < rows.len() {
        let mut end = idx + 1;
        while end < rows.len() && rows[end].surface == rows[idx].surface {
            end += 1;
        }
        // 同一表記・同一文脈ID・同一読みの完全重複エントリは先頭（最小コスト）だけを残す
        let mut dedup_group: Vec<usize> = Vec::with_capacity(end - idx);
        for k in idx..end {
            let dup = dedup_group.iter().any(|&prev_k| {
                rows[prev_k].ctx_id == rows[k].ctx_id
                    && rows[prev_k].reading_kata == rows[k].reading_kata
            });
            if !dup && dedup_group.len() < 255 {
                dedup_group.push(k);
            }
        }

        let sb = rows[idx].surface.as_bytes();
        let mut lcp = 0usize;
        let lim = prev_surf.len().min(sb.len()).min(255);
        while lcp < lim && prev_surf[lcp] == sb[lcp] {
            lcp += 1;
        }
        let rem = &sb[lcp..];
        surf_stream.push(lcp as u8);
        surf_stream.push(rem.len() as u8);
        surf_stream.extend_from_slice(rem);
        surf_stream.push(dedup_group.len() as u8);

        kept_indices.extend(dedup_group);
        prev_surf = sb;
        num_surfaces += 1;
        idx = end;
    }

    let n_tokens = kept_indices.len();
    let mut ctx_hi = Vec::with_capacity(n_tokens);
    let mut ctx_lo = Vec::with_capacity(n_tokens);
    let mut wcost_col = Vec::with_capacity(n_tokens);
    let mut pos_col = Vec::with_capacity(n_tokens);
    let mut nuc_col = Vec::with_capacity(n_tokens);
    let mut chain_col = Vec::with_capacity(n_tokens);
    let mut reading_stream = Vec::with_capacity(n_tokens * 3);
    let mut prev_stem: Vec<u8> = Vec::new();

    for &r_idx in &kept_indices {
        let row = &rows[r_idx];
        let mapped_ctx = *id_map.get(&row.ctx_id).unwrap_or(&0);
        ctx_hi.push((mapped_ctx >> 8) as u8);
        ctx_lo.push((mapped_ctx & 0xFF) as u8);
        wcost_col.push(quantize_cost(row.wcost) as u8);
        let p_idx = *pos_map
            .get(&(row.pos1.clone(), row.pos2.clone(), row.pos3.clone()))
            .unwrap_or(&0);
        let packed_pos = (p_idx & 0x3F)
            | if row.keep_literal_vowels { 0x40 } else { 0x00 }
            | if row.is_renyou { 0x80 } else { 0x00 };
        pos_col.push(packed_pos);
        nuc_col.push(row.accent_nucleus);
        chain_col.push(*chain_map.get(&row.chain_rule).unwrap_or(&0));

        if hira_to_kata(&row.surface) == row.reading_kata {
            reading_stream.push(0xFF);
        } else {
            let (stem, k_suf) = strip_matching_kana_suffix(&row.surface, &row.reading_kata);
            if let (true, Some(ek)) = (k_suf <= 0x3F, encode_1byte_katakana(stem)) {
                if ek.len() <= 255 {
                    let mut lcp = 0usize;
                    let lim = prev_stem.len().min(ek.len()).min(255);
                    while lcp < lim && prev_stem[lcp] == ek[lcp] {
                        lcp += 1;
                    }
                    let rem = &ek[lcp..];
                    reading_stream.push(k_suf as u8);
                    reading_stream.push(lcp as u8);
                    reading_stream.push(rem.len() as u8);
                    reading_stream.extend_from_slice(rem);
                    prev_stem = ek;
                    continue;
                }
            }
            let rb = row.reading_kata.as_bytes();
            let rlen = rb.len().min(255);
            reading_stream.push(0xFE);
            reading_stream.push(rlen as u8);
            reading_stream.extend_from_slice(&rb[..rlen]);
        }
    }

    let mut cols_blob = Vec::with_capacity(n_tokens * 6);
    cols_blob.extend_from_slice(&ctx_hi);
    cols_blob.extend_from_slice(&ctx_lo);
    cols_blob.extend_from_slice(&wcost_col);
    cols_blob.extend_from_slice(&pos_col);
    cols_blob.extend_from_slice(&nuc_col);
    cols_blob.extend_from_slice(&chain_col);

    (
        num_surfaces,
        n_tokens as u32,
        surf_stream,
        cols_blob,
        reading_stream,
    )
}

// 要注意語リストをバイナリ列へシリアライズする補助関数。hazard_list: 整列済み要注意語配列 → 戻り値: バイト配列
fn encode_hazard_stream(hazard_list: &[HazardSpec]) -> Vec<u8> {
    let mut hazard_stream = Vec::with_capacity(hazard_list.len() * 64);
    for hz in hazard_list {
        push_short_str(&mut hazard_stream, &hz.surface);
        hazard_stream.push(hz.flags_mask);
        push_short_str(&mut hazard_stream, &hz.note);
        let ccount = hz.candidates.len().min(8);
        hazard_stream.push(ccount as u8);
        for c in &hz.candidates[..ccount] {
            push_short_str(&mut hazard_stream, &c.reading_hiragana);
            hazard_stream.push(c.accent_nucleus);
            push_short_str(&mut hazard_stream, &c.label);
        }
    }
    hazard_stream
}

// SudachiDict の品詞・活用情報を NAIST-JDIC の連接行列ID・品詞タプル・コストへ変換する。cols: Sudachi CSV行, cmap: 代表文脈表, tier1_min_cost_map: Tier1既知(表記,品詞)の最小コスト表, tier1_any_min_map: Tier1既知表記の全品詞最小コスト表, dict_tier_rank: 0=small,1=core,2=notcore → 戻り値: Option<RawTokenRow>
fn convert_sudachi_row(
    cols: &[&str],
    cmap: &CanonicalCtxMap,
    tier1_min_cost_map: &BTreeMap<(String, &'static str), i32>,
    tier1_any_min_map: &BTreeMap<String, i32>,
    dict_tier_rank: u8,
) -> Option<RawTokenRow> {
    if cols.len() < 12 || cols[3] == "Cost" {
        return None;
    }
    // SudachiDict CSV で left_id == -1 または right_id == -1（cost=0）の行は分割参照専用の非ラティス語（例：含ん=グン、降る=オリル等）なので必ず除外する
    let sud_lid: i32 = cols[1].parse().ok()?;
    let sud_rid: i32 = cols[2].parse().ok()?;
    if sud_lid < 0 || sud_rid < 0 {
        return None;
    }
    let p1 = cols[5];
    let p2 = cols[6];
    let p3 = cols[7];
    let ctype = cols[9];
    let cform = cols[10];
    let yomi_raw = cols[11];

    // 固有名詞は引き続き Tier 1/2 の推測読み辞書に入れず、🔴 ProperNounOrUnknown 分離原則を厳守する
    if p1 == "名詞" && p2 == "固有名詞" {
        return None;
    }
    if matches!(p1, "空白" | "補助記号" | "記号") {
        return None;
    }

    // 口語縮約の大量派生は除外し、標準形と文語形（已然形・ウ音便・ク語法等）は保持する
    if p1 == "動詞"
        && matches!(
            cform,
            "仮定形-融合" | "終止形-撥音便" | "連体形-撥音便" | "連用形-融合" | "未然形-撥音便"
        )
    {
        return None;
    }

    let surface = if !cols[4].is_empty() { cols[4] } else { cols[0] };
    if surface.is_empty()
        || yomi_raw.is_empty()
        || surface.as_bytes().len() > 120
        || yomi_raw.as_bytes().len() > 180
        || !contains_japanese_char(surface)
    {
        return None;
    }
    if surface.chars().any(|c| c.is_whitespace()) {
        return None;
    }

    let sud_cost: i32 = cols[3].parse().ok()?;
    let reading_kata = hira_to_kata(yomi_raw);
    let char_len = surface.chars().count();

    // Sudachi の UniDic 系品詞を NAIST-JDIC の品詞・文脈ID（動詞的/形容詞的接尾辞および有声音便区別含む）へ橋渡しする工程
    let (ctx_id, naist_p1, naist_p2, naist_p3, is_renyou, chain_rule) = match (p1, p2, p3) {
        ("名詞", "普通名詞", "サ変可能") | ("名詞", "普通名詞", "サ変形状詞可能") => {
            (cmap.noun_sahen, "名詞", "サ変接続", "*", false, "C2")
        }
        ("名詞", "普通名詞", "形状詞可能") | ("形状詞", _, _) => {
            (cmap.noun_keiyodoshi, "名詞", "形容動詞語幹", "*", false, "C2")
        }
        ("名詞", "普通名詞", "副詞可能") => {
            (cmap.noun_adv, "名詞", "副詞可能", "*", false, "C2")
        }
        ("名詞", "普通名詞", "助数詞可能") | ("接尾辞", "名詞的", "助数詞") => {
            (cmap.suffix_counter, "名詞", "接尾", "助数詞", false, "C3")
        }
        ("名詞", "数詞", _) => (cmap.noun_num, "名詞", "数", "*", false, "*"),
        ("名詞", _, _) => (cmap.noun_general, "名詞", "一般", "*", false, "C2"),
        ("代名詞", _, _) => (cmap.noun_pron, "名詞", "代名詞", "一般", false, "C2"),
        ("接尾辞", "動詞的", _) => (cmap.suffix_verb, "動詞", "接尾", "*", false, "*"),
        ("接尾辞", "形容詞的", _) => (cmap.suffix_adj, "形容詞", "接尾", "*", false, "*"),
        ("接尾辞", "形状詞的", _) => (
            cmap.suffix_keiyodoshi,
            "名詞",
            "接尾",
            "形容動詞語幹",
            false,
            "C3",
        ),
        ("接尾辞", _, _) => (cmap.suffix_noun, "名詞", "接尾", "一般", false, "C3"),
        ("接頭辞", _, _) => {
            let cid = if p2 == "数詞接続" {
                cmap.prefix_num
            } else {
                cmap.prefix_noun
            };
            (cid, "接頭詞", "名詞接続", "*", false, "P1")
        }
        ("副詞", _, _) => (cmap.adverb, "副詞", "一般", "*", false, "*"),
        ("連体詞", _, _) => (cmap.rentaishi, "連体詞", "*", "*", false, "*"),
        ("接続詞", _, _) => (cmap.conjunction, "接続詞", "*", "*", false, "*"),
        ("感動詞", _, _) => (cmap.interjection, "感動詞", "*", "*", false, "*"),
        ("形容詞", _, _) => {
            if cform.starts_with("連用形-促音便") {
                (cmap.adj_renyou_ta, "形容詞", "自立", "*", true, "*")
            } else if cform.starts_with("連用形") {
                (cmap.adj_renyou_te, "形容詞", "自立", "*", true, "*")
            } else if cform.starts_with("仮定形") || cform.starts_with("已然形") {
                (cmap.adj_katei, "形容詞", "自立", "*", false, "*")
            } else {
                (cmap.adj_kihon, "形容詞", "自立", "*", false, "*")
            }
        }
        ("動詞", _, _) => {
            let is_ichidan = ctype.contains("一段");
            let is_sahen = ctype.contains("サ行変格");
            let is_voiced_onbin = ctype.contains("ガ行")
                || ctype.contains("ナ行")
                || ctype.contains("バ行")
                || ctype.contains("マ行");

            if is_sahen {
                if cform.starts_with("連用形") {
                    (cmap.verb_sahen_renyou, "動詞", "自立", "*", true, "*")
                } else if cform.starts_with("未然形") || cform.starts_with("意志推量形") {
                    (cmap.verb_sahen_mizen, "動詞", "自立", "*", false, "*")
                } else {
                    (cmap.verb_sahen_kihon, "動詞", "自立", "*", false, "*")
                }
            } else if cform.starts_with("連用形-促音便")
                || cform.starts_with("連用形-撥音便")
                || cform.starts_with("連用形-イ音便")
                || cform.starts_with("連用形-ウ音便")
            {
                let cid = if is_voiced_onbin {
                    cmap.verb_godan_ta_voiced
                } else {
                    cmap.verb_godan_ta_voiceless
                };
                (cid, "動詞", "自立", "*", true, "*")
            } else if cform.starts_with("連用形") {
                let cid = if is_ichidan {
                    cmap.verb_ichidan_renyou
                } else {
                    cmap.verb_godan_renyou
                };
                (cid, "動詞", "自立", "*", true, "*")
            } else if cform.starts_with("未然形") || cform.starts_with("意志推量形") {
                let cid = if is_ichidan {
                    cmap.verb_ichidan_mizen
                } else {
                    cmap.verb_godan_mizen
                };
                (cid, "動詞", "自立", "*", false, "*")
            } else if cform.starts_with("仮定形") || cform.starts_with("已然形") {
                let cid = if is_ichidan {
                    cmap.verb_ichidan_katei
                } else {
                    cmap.verb_godan_katei
                };
                (cid, "動詞", "自立", "*", false, "*")
            } else {
                let cid = if is_ichidan {
                    cmap.verb_ichidan_kihon
                } else {
                    cmap.verb_godan_kihon
                };
                (cid, "動詞", "自立", "*", false, "*")
            }
        }
        _ => return None,
    };

    let tier1_same_pos_min = tier1_min_cost_map.get(&(surface.to_string(), naist_p1)).copied();
    if tier1_same_pos_min.is_some() && (dict_tier_rank >= 2 || sud_cost > 10_500) {
        return None;
    }

    // 単調増加の区分線形スケーリング：Tier 1 に同一表記がある場合は必ず Tier 1 の標準読みより高コスト（+1320以上）にして常用語の誤上書きを防ぐ
    let mut calibrated_wcost = if let Some(t1_min) = tier1_same_pos_min {
        let base_alt = (6800 + ((sud_cost - 5000).max(0) * 35 / 100)).clamp(6800, 10400);
        base_alt.max(t1_min + 1320).min(10800)
    } else if char_len == 1 {
        (6600 + ((sud_cost - 5000).max(0) * 35 / 100)).clamp(6600, 10200)
    } else {
        let base = if sud_cost <= 9000 {
            3900 + ((sud_cost - 3000).max(0) * 35 / 100)
        } else {
            6000 + ((sud_cost - 9000) * 16 / 100)
        };
        let len_bonus = if char_len >= 4 {
            350
        } else if char_len == 3 {
            200
        } else {
            0
        };
        (base - len_bonus).clamp(3800, 8200)
    };
    if let Some(&t1_any_min) = tier1_any_min_map.get(surface) {
        calibrated_wcost = calibrated_wcost.max((t1_any_min + 990).min(10800));
    }

    Some(RawTokenRow {
        surface: surface.to_string(),
        ctx_id,
        wcost: calibrated_wcost,
        pos1: naist_p1.to_string(),
        pos2: naist_p2.to_string(),
        pos3: naist_p3.to_string(),
        is_renyou,
        keep_literal_vowels: false,
        reading_kata,
        accent_nucleus: 255,
        chain_rule: chain_rule.to_string(),
    })
}

// 後方互換の Tier 1 単体ビルド関数。input_dir: mecab-naist-jdic フォルダ → 戻り値: (Tier1バイナリ, 統計)
pub fn compile_tier1_dictionary(input_dir: &Path) -> Result<(Vec<u8>, BuildStats), String> {
    let (t1, _t2, stats) = compile_tiered_dictionaries(input_dir, None)?;
    Ok((t1, stats))
}

// NAIST-JDIC（必須）と SudachiDict CSV 群（任意）から Tier 1 常用辞書と Tier 2 長尾辞書を同時にビルドする。input_dir: NAIST-JDIC, sudachi_dir: Sudachi CSVフォルダ → 戻り値: (Tier1バイト列, Option<Tier2バイト列>, 統計)
pub fn compile_tiered_dictionaries(
    input_dir: &Path,
    sudachi_dir: Option<&Path>,
) -> Result<(Vec<u8>, Option<Vec<u8>>, BuildStats), String> {
    let csv_path = input_dir.join("naist-jdic.csv");
    let matrix_path = input_dir.join("matrix.def");
    let unk_path = input_dir.join("unk.def");

    // 原料となる NAIST-JDIC の3ファイルを読み込む工程
    let csv_text = fs::read_to_string(&csv_path)
        .map_err(|e| format!("naist-jdic.csv の読み込みに失敗: {e}"))?;
    let matrix_text = fs::read_to_string(&matrix_path)
        .map_err(|e| format!("matrix.def の読み込みに失敗: {e}"))?;
    let unk_text =
        fs::read_to_string(&unk_path).map_err(|e| format!("unk.def の読み込みに失敗: {e}"))?;

    let curated_hazards = curated_voice_actor_hazards();

    let mut total_csv_rows = 0usize;
    let mut separated_proper_noun_rows = 0usize;
    let mut used_ids: BTreeSet<u16> = BTreeSet::new();
    used_ids.insert(0);

    let mut tier1_rows: Vec<RawTokenRow> = Vec::with_capacity(275_000);
    let mut tier2_rows: Vec<RawTokenRow> = Vec::with_capacity(420_000);
    let mut tier1_low_cost_surfaces: BTreeSet<String> = BTreeSet::new();
    let mut proper_kanji_candidates: BTreeMap<String, i32> = BTreeMap::new();
    let mut homograph_collector: BTreeMap<String, Vec<(i32, String, u8)>> = BTreeMap::new();

    // 品詞ごとの最頻文脈IDを自動学習するための集計カウンタ
    let mut modal_ctx: BTreeMap<(&str, &str, &str, &str), u16> = BTreeMap::new();

    // Tier 2 が併用される場合は、口語縮約形や高コスト希少活用を Tier 2 側へ移して Tier 1 初期配信を軽量化する
    let split_overflow_to_tier2 = sudachi_dir.is_some();

    for line in csv_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols = split_csv_row(trimmed);
        if cols.len() < 15 {
            continue;
        }
        total_csv_rows += 1;

        let surface = cols[0];
        let lid: u16 = cols[1].parse().unwrap_or(0);
        let rid: u16 = cols[2].parse().unwrap_or(0);
        let wcost: i32 = cols[3].parse().unwrap_or(10_000);
        let pos1 = cols[4];
        let is_standard_era_or_prefecture = matches!(
            surface,
            "日本"
                | "明治"
                | "大正"
                | "昭和"
                | "平成"
                | "令和"
                | "北海道"
                | "青森"
                | "岩手"
                | "宮城"
                | "秋田"
                | "山形"
                | "福島"
                | "茨城"
                | "栃木"
                | "群馬"
                | "埼玉"
                | "千葉"
                | "東京"
                | "神奈川"
                | "新潟"
                | "富山"
                | "石川"
                | "福井"
                | "山梨"
                | "長野"
                | "岐阜"
                | "静岡"
                | "愛知"
                | "三重"
                | "滋賀"
                | "京都"
                | "大阪"
                | "兵庫"
                | "奈良"
                | "和歌山"
                | "鳥取"
                | "島根"
                | "岡山"
                | "広島"
                | "山口"
                | "徳島"
                | "香川"
                | "愛媛"
                | "高知"
                | "福岡"
                | "佐賀"
                | "長崎"
                | "熊本"
                | "大分"
                | "宮崎"
                | "鹿児島"
                | "沖縄"
        );
        let pos2 = if is_standard_era_or_prefecture {
            "一般"
        } else {
            cols[5]
        };
        let pos3 = if is_standard_era_or_prefecture {
            "*"
        } else {
            cols[6]
        };
        let ctype = cols[8];
        let cform = cols[9];
        let yomi = cols[11];
        let pron = cols[12];
        let acc_str = cols[13];
        let chain_rule = cols[14];

        // 内閣告示・常用漢字表の基礎単位である47都道府県・日本・現代元号のみ標準語彙に残し、それ以外の全固有名詞（15.2万件）は🔴分離する
        if pos1 == "名詞" && cols[5] == "固有名詞" && !is_standard_era_or_prefecture {
            separated_proper_noun_rows += 1;
            let char_len = surface.chars().count();
            if (2..=6).contains(&char_len) && is_all_kanji(surface) && wcost <= 9200 {
                proper_kanji_candidates
                    .entry(surface.to_string())
                    .and_modify(|c| {
                        if wcost < *c {
                            *c = wcost;
                        }
                    })
                    .or_insert(wcost);
            }
            continue;
        }

        if lid != rid || surface.as_bytes().len() > 250 {
            continue;
        }

        used_ids.insert(lid);
        modal_ctx.entry((pos1, pos2, ctype, cform)).or_insert(lid);
        modal_ctx.entry((pos1, pos2, "*", "*")).or_insert(lid);

        if wcost <= 7800 {
            tier1_low_cost_surfaces.insert(surface.to_string());
        }

        let nuc = parse_accent_nucleus(acc_str);
        let is_renyou = cform.starts_with("連用");

        if matches!(pos1, "名詞" | "副詞" | "連体詞" | "感動詞" | "接続詞")
            && !matches!(pos2, "接尾" | "非自立" | "数" | "代名詞")
            && wcost <= 8200
            && surface.chars().count() >= 2
            && contains_kanji(surface)
        {
            homograph_collector
                .entry(surface.to_string())
                .or_default()
                .push((wcost, kata_to_hira(yomi), if nuc == 255 { 0 } else { nuc }));
        }

        // NAIST-JDIC の発音列（cols[12]）に長音「ー」が含まれず、読み通りに母音を区切って発音する語（「場合」「湖」「出入り」「毛糸」等）は bit6 に記録
        let pron_clean = pron.replace('’', "");
        let keep_literal_vowels = !pron_clean.is_empty() && !pron_clean.contains('ー') && pron_clean == yomi;

        let row = RawTokenRow {
            surface: surface.to_string(),
            ctx_id: lid,
            wcost,
            pos1: pos1.to_string(),
            pos2: pos2.to_string(),
            pos3: pos3.to_string(),
            is_renyou,
            keep_literal_vowels,
            reading_kata: yomi.to_string(),
            accent_nucleus: nuc,
            chain_rule: chain_rule.to_string(),
        };

        let is_rare_cform = matches!(
            cform,
            "仮定縮約１"
                | "仮定縮約２"
                | "体言接続特殊"
                | "体言接続特殊２"
                | "基本形-促音便"
                | "命令ｙｏ"
                | "未然特殊"
                | "文語基本形"
        );
        let move_to_t2 = split_overflow_to_tier2
            && !curated_hazards.contains_key(surface)
            && !ctype.starts_with("サ変")
            && !ctype.starts_with("カ変")
            && !ctype.starts_with("特殊")
            && ((pos1 == "動詞"
                && pos2 == "自立"
                && (is_rare_cform || (wcost > 7400 && surface.chars().count() >= 3)))
                || (pos1 == "形容詞" && pos2 == "自立" && (is_rare_cform || wcost > 7400))
                || (pos1 == "名詞" && pos2 == "一般" && wcost > 7200)
                || (pos1 == "名詞" && pos2 == "サ変接続" && wcost > 7500)
                || (pos1 == "副詞" && pos2 == "一般" && wcost > 7600));

        if move_to_t2 {
            tier2_rows.push(row);
        } else {
            tier1_rows.push(row);
        }
    }

    // 熟字訓カレンダー語彙・〆切・ヶ/ヵ助数詞を Tier 1 に補完する工程
    for sup in supplemental_calendar_entries() {
        used_ids.insert(sup.left_id);
        tier1_low_cost_surfaces.insert(sup.surface.to_string());
        tier1_rows.push(RawTokenRow {
            surface: sup.surface.to_string(),
            ctx_id: sup.left_id,
            wcost: sup.wcost,
            pos1: sup.pos1.to_string(),
            pos2: sup.pos2.to_string(),
            pos3: sup.pos3.to_string(),
            is_renyou: sup.cform.starts_with("連用"),
            keep_literal_vowels: false,
            reading_kata: sup.reading_katakana.to_string(),
            accent_nucleus: sup.accent_nucleus,
            chain_rule: sup.chain_rule.to_string(),
        });
    }

    let tier2_from_naist_overflow = tier2_rows.len();

    // SudachiDict（Apache-2.0: small_lex, core_lex, notcore_lex）が指定されている場合、長尾一般語を Tier 2 に統合する工程
    let mut tier2_from_sudachi_new = 0usize;
    let mut tier2_homographs: BTreeMap<String, Vec<(i32, String, u8)>> = BTreeMap::new();

    if let Some(s_dir) = sudachi_dir {
        let fallback_noun = *modal_ctx.get(&("名詞", "一般", "*", "*")).unwrap_or(&0);
        let cmap = CanonicalCtxMap {
            noun_general: fallback_noun,
            noun_sahen: *modal_ctx
                .get(&("名詞", "サ変接続", "*", "*"))
                .unwrap_or(&fallback_noun),
            noun_keiyodoshi: *modal_ctx
                .get(&("名詞", "形容動詞語幹", "*", "*"))
                .unwrap_or(&fallback_noun),
            noun_adv: *modal_ctx
                .get(&("名詞", "副詞可能", "*", "*"))
                .unwrap_or(&fallback_noun),
            noun_num: *modal_ctx
                .get(&("名詞", "数", "*", "*"))
                .unwrap_or(&fallback_noun),
            noun_pron: *modal_ctx
                .get(&("名詞", "代名詞", "*", "*"))
                .unwrap_or(&fallback_noun),
            suffix_noun: *modal_ctx
                .get(&("名詞", "接尾", "*", "*"))
                .unwrap_or(&fallback_noun),
            suffix_counter: 1360u16,
            suffix_keiyodoshi: 1359u16,
            suffix_verb: *modal_ctx
                .get(&("動詞", "接尾", "*", "*"))
                .unwrap_or(&fallback_noun),
            suffix_adj: *modal_ctx
                .get(&("形容詞", "接尾", "*", "*"))
                .unwrap_or(&fallback_noun),
            adverb: *modal_ctx
                .get(&("副詞", "一般", "*", "*"))
                .unwrap_or(&fallback_noun),
            rentaishi: *modal_ctx
                .get(&("連体詞", "*", "*", "*"))
                .unwrap_or(&fallback_noun),
            conjunction: *modal_ctx
                .get(&("接続詞", "*", "*", "*"))
                .unwrap_or(&fallback_noun),
            interjection: *modal_ctx
                .get(&("感動詞", "*", "*", "*"))
                .unwrap_or(&fallback_noun),
            prefix_noun: *modal_ctx
                .get(&("接頭詞", "名詞接続", "*", "*"))
                .unwrap_or(&fallback_noun),
            prefix_num: *modal_ctx
                .get(&("接頭詞", "数接続", "*", "*"))
                .unwrap_or(&fallback_noun),
            adj_kihon: *modal_ctx
                .get(&("形容詞", "自立", "形容詞・アウオ段", "基本形"))
                .unwrap_or(&fallback_noun),
            adj_renyou_te: *modal_ctx
                .get(&("形容詞", "自立", "形容詞・アウオ段", "連用テ接続"))
                .unwrap_or(&fallback_noun),
            adj_renyou_ta: *modal_ctx
                .get(&("形容詞", "自立", "形容詞・アウオ段", "連用タ接続"))
                .unwrap_or(&fallback_noun),
            adj_katei: *modal_ctx
                .get(&("形容詞", "自立", "形容詞・アウオ段", "仮定形"))
                .unwrap_or(&fallback_noun),
            verb_ichidan_kihon: *modal_ctx
                .get(&("動詞", "自立", "一段", "基本形"))
                .unwrap_or(&fallback_noun),
            verb_ichidan_renyou: *modal_ctx
                .get(&("動詞", "自立", "一段", "連用形"))
                .unwrap_or(&fallback_noun),
            verb_ichidan_mizen: *modal_ctx
                .get(&("動詞", "自立", "一段", "未然形"))
                .unwrap_or(&fallback_noun),
            verb_ichidan_katei: *modal_ctx
                .get(&("動詞", "自立", "一段", "仮定形"))
                .unwrap_or(&fallback_noun),
            verb_sahen_kihon: *modal_ctx
                .get(&("動詞", "自立", "サ変・スル", "基本形"))
                .unwrap_or(&fallback_noun),
            verb_sahen_renyou: *modal_ctx
                .get(&("動詞", "自立", "サ変・スル", "連用形"))
                .unwrap_or(&fallback_noun),
            verb_sahen_mizen: *modal_ctx
                .get(&("動詞", "自立", "サ変・スル", "未然形"))
                .unwrap_or(&fallback_noun),
            verb_godan_kihon: *modal_ctx
                .get(&("動詞", "自立", "五段・ラ行", "基本形"))
                .unwrap_or(&fallback_noun),
            verb_godan_renyou: *modal_ctx
                .get(&("動詞", "自立", "五段・ラ行", "連用形"))
                .unwrap_or(&fallback_noun),
            verb_godan_ta_voiceless: *modal_ctx
                .get(&("動詞", "自立", "五段・ラ行", "連用タ接続"))
                .unwrap_or(&fallback_noun),
            verb_godan_ta_voiced: *modal_ctx
                .get(&("動詞", "自立", "五段・マ行", "連用タ接続"))
                .or_else(|| modal_ctx.get(&("動詞", "自立", "五段・ガ行", "連用タ接続")))
                .unwrap_or(&fallback_noun),
            verb_godan_mizen: *modal_ctx
                .get(&("動詞", "自立", "五段・ラ行", "未然形"))
                .unwrap_or(&fallback_noun),
            verb_godan_katei: *modal_ctx
                .get(&("動詞", "自立", "五段・ラ行", "仮定形"))
                .unwrap_or(&fallback_noun),
        };

        // Tier 1 常用辞書の既知 (表記, 品詞大分類) 最小コストと、全既存 (表記, カタカナ読み, 品詞大分類) を記録
        let mut tier1_min_cost_map: BTreeMap<(String, &'static str), i32> = BTreeMap::new();
        let mut tier1_any_min_map: BTreeMap<String, i32> = BTreeMap::new();
        let mut existing_triples: BTreeSet<(String, String, String)> = BTreeSet::new();
        for r in &tier1_rows {
            let static_p1: &'static str = match r.pos1.as_str() {
                "名詞" => "名詞",
                "動詞" => "動詞",
                "形容詞" => "形容詞",
                "副詞" => "副詞",
                "連体詞" => "連体詞",
                "接続詞" => "接続詞",
                "感動詞" => "感動詞",
                "接頭詞" => "接頭詞",
                "助詞" => "助詞",
                "助動詞" => "助動詞",
                _ => "*",
            };
            tier1_min_cost_map
                .entry((r.surface.clone(), static_p1))
                .and_modify(|c| {
                    if r.wcost < *c {
                        *c = r.wcost;
                    }
                })
                .or_insert(r.wcost);
            tier1_any_min_map
                .entry(r.surface.clone())
                .and_modify(|c| {
                    if r.wcost < *c {
                        *c = r.wcost;
                    }
                })
                .or_insert(r.wcost);
            existing_triples.insert((r.surface.clone(), r.reading_kata.clone(), r.pos1.clone()));
        }
        for r in &tier2_rows {
            existing_triples.insert((r.surface.clone(), r.reading_kata.clone(), r.pos1.clone()));
        }

        for (rank, csv_name) in ["small_lex.csv", "core_lex.csv", "notcore_lex.csv"]
            .iter()
            .enumerate()
        {
            let p = s_dir.join(csv_name);
            if !p.exists() {
                continue;
            }
            let content = fs::read_to_string(&p)
                .map_err(|e| format!("{csv_name} の読み込みに失敗: {e}"))?;
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let cols = split_csv_row(trimmed);
                if let Some(mut row) = convert_sudachi_row(
                    &cols,
                    &cmap,
                    &tier1_min_cost_map,
                    &tier1_any_min_map,
                    rank as u8,
                ) {
                    if !used_ids.contains(&row.ctx_id) {
                        row.ctx_id = cmap.noun_general;
                    }
                    let key = (
                        row.surface.clone(),
                        row.reading_kata.clone(),
                        row.pos1.clone(),
                    );
                    if existing_triples.contains(&key) {
                        continue;
                    }
                    existing_triples.insert(key);

                    if matches!(row.pos1.as_str(), "名詞" | "副詞")
                        && row.surface.chars().count() >= 2
                        && contains_kanji(&row.surface)
                    {
                        tier2_homographs
                            .entry(row.surface.clone())
                            .or_default()
                            .push((row.wcost, kata_to_hira(&row.reading_kata), 0));
                    }

                    tier2_rows.push(row);
                    tier2_from_sudachi_new += 1;
                }
            }
        }
    }

    // unk.def から未知語カテゴリルールを抽出する工程
    let unk_categories = [
        ("DEFAULT", 0u8, false),
        ("SPACE", 1u8, true),
        ("KANJI", 2u8, false),
        ("SYMBOL", 3u8, true),
        ("NUMERIC", 4u8, true),
        ("ALPHA", 5u8, true),
        ("HIRAGANA", 6u8, true),
        ("KATAKANA", 7u8, true),
    ];
    let mut unk_best: BTreeMap<u8, (u16, i32, String, String, String, bool)> = BTreeMap::new();
    for line in unk_text.lines() {
        let cols = split_csv_row(line.trim());
        if cols.len() < 7 {
            continue;
        }
        let cat_name = cols[0];
        if let Some(&(_, cat_id, group_contig)) =
            unk_categories.iter().find(|&&(name, _, _)| name == cat_name)
        {
            let lid: u16 = cols[1].parse().unwrap_or(0);
            let rid: u16 = cols[2].parse().unwrap_or(0);
            if lid != rid {
                continue;
            }
            let wc: i32 = cols[3].parse().unwrap_or(12_000);
            used_ids.insert(lid);
            let replace = match unk_best.get(&cat_id) {
                None => true,
                Some(prev) => wc < prev.1,
            };
            if replace {
                unk_best.insert(
                    cat_id,
                    (
                        lid,
                        wc,
                        cols[4].to_string(),
                        cols[5].to_string(),
                        cols[6].to_string(),
                        group_contig,
                    ),
                );
            }
        }
    }

    // Tier 1 と Tier 2 の両方から品詞表・アクセント結合規則表を作る工程
    let mut pos_set: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut chain_set: BTreeSet<String> = BTreeSet::new();
    for r in tier1_rows.iter().chain(tier2_rows.iter()) {
        pos_set.insert((r.pos1.clone(), r.pos2.clone(), r.pos3.clone()));
        chain_set.insert(r.chain_rule.clone());
    }
    for (_, (_, _, p1, p2, p3, _)) in &unk_best {
        pos_set.insert((p1.clone(), p2.clone(), p3.clone()));
    }
    let pos_list: Vec<(String, String, String)> = pos_set.into_iter().collect();
    if pos_list.len() > 63 {
        return Err(format!("品詞タプル数が6ビット上限を超過: {}", pos_list.len()));
    }
    let pos_map: BTreeMap<(String, String, String), u8> = pos_list
        .iter()
        .enumerate()
        .map(|(i, p)| (p.clone(), i as u8))
        .collect();

    let chain_list: Vec<String> = chain_set.into_iter().collect();
    let chain_map: BTreeMap<String, u8> = chain_list
        .iter()
        .enumerate()
        .map(|(i, c)| (c.clone(), i as u8))
        .collect();

    let sorted_ids: Vec<u16> = used_ids.into_iter().collect();
    let id_map: BTreeMap<u16, u16> = sorted_ids
        .iter()
        .enumerate()
        .map(|(idx, &orig)| (orig, idx as u16))
        .collect();
    let u_len = sorted_ids.len();

    // matrix.def を量子化し 1D 行デルタに変換する工程
    let mut mat_lines = matrix_text.lines();
    let hdr = mat_lines
        .next()
        .ok_or_else(|| "matrix.def が空です".to_string())?;
    let mut hdr_parts = hdr.split_whitespace();
    let nl: usize = hdr_parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "matrix.def ヘッダ不正".to_string())?;
    let nr: usize = hdr_parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "matrix.def ヘッダ不正".to_string())?;
    let mut full_mat = vec![0i8; nl * nr];
    for line in mat_lines {
        let mut p = line.split_whitespace();
        if let (Some(rs), Some(ls), Some(cs)) = (p.next(), p.next(), p.next()) {
            if let (Ok(r), Ok(l), Ok(c)) =
                (rs.parse::<usize>(), ls.parse::<usize>(), cs.parse::<i32>())
            {
                if r < nl && l < nr {
                    full_mat[r * nr + l] = quantize_cost(c);
                }
            }
        }
    }

    // 汎用文法制約の補正：ナイ形容詞語幹（ctx=1344: おとなげ・なにげ・心許 等）は「ない/なく/なかっ」直結を優遇し格助詞直結を抑止、
    // 逆に形容動詞語幹（ctx=1347: だいにんき・静か・綺麗 等）は「で/じゃ」無しの裸の「ない」直結（非文）を抑止する
    if 1347 < nl {
        for l_nai in (14usize..=45).chain(498usize..=508) {
            if l_nai < nr {
                full_mat[1344 * nr + l_nai] = full_mat[1344 * nr + l_nai].saturating_sub(25);
                full_mat[1347 * nr + l_nai] = full_mat[1347 * nr + l_nai].saturating_add(25);
            }
        }
    }

    let mut matrix_delta = Vec::with_capacity(u_len * u_len);
    for (ri, &orig_r) in sorted_ids.iter().enumerate() {
        let prev_orig_r = if ri > 0 {
            Some(sorted_ids[ri - 1])
        } else {
            None
        };
        for &orig_l in &sorted_ids {
            let cur = full_mat[(orig_r as usize) * nr + (orig_l as usize)];
            let prv = prev_orig_r
                .map(|pr| full_mat[(pr as usize) * nr + (orig_l as usize)])
                .unwrap_or(0);
            matrix_delta.push((cur as u8).wrapping_sub(prv as u8));
        }
    }

    // Tier 1 の見出し語・列データ・読みストリームをエンコード
    let (num_surfaces, n_tokens, surf_stream, cols_blob, reading_stream) =
        encode_lexicon_columns(&mut tier1_rows, &id_map, &pos_map, &chain_map);

    // Tier 1 一般語と衝突しない漢字固有名詞ハッシュ表を構築する工程
    let mut pure_proper_vec: Vec<(i32, String)> = proper_kanji_candidates
        .into_iter()
        .filter(|(s, _)| !tier1_low_cost_surfaces.contains(s))
        .map(|(s, c)| (c, s))
        .collect();
    pure_proper_vec.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    pure_proper_vec.truncate(55_000);

    let mut proper_hashes: Vec<u32> = pure_proper_vec
        .iter()
        .map(|(_, s)| fnv1a_u32(s))
        .collect();
    proper_hashes.sort_unstable();
    proper_hashes.dedup();

    let mut proper_stream = Vec::with_capacity(proper_hashes.len() * 3);
    let mut prev_h = 0u32;
    for &h in &proper_hashes {
        push_varint_u32(&mut proper_stream, h - prev_h);
        prev_h = h;
    }

    // Tier 1 の要注意語オーバーレイ表を構築する工程
    let mut hazard_map = curated_hazards;
    let mut auto_homographs = 0usize;
    let mut auto_accent_conflicts = 0usize;

    for (surf, mut entries) in homograph_collector {
        if hazard_map.contains_key(&surf) || surf.as_bytes().len() > 120 {
            continue;
        }
        entries.sort_by_key(|x| x.0);
        let mut distinct_yomi: Vec<(String, u8)> = Vec::new();
        let mut distinct_acc_for_top_yomi: Vec<u8> = Vec::new();
        let top_yomi = entries[0].1.clone();

        for (_, yomi_hira, nuc) in &entries {
            if !distinct_yomi.iter().any(|(y, _)| y == yomi_hira) && distinct_yomi.len() < 4 {
                distinct_yomi.push((yomi_hira.clone(), *nuc));
            }
            if *yomi_hira == top_yomi && !distinct_acc_for_top_yomi.contains(nuc) {
                distinct_acc_for_top_yomi.push(*nuc);
            }
        }

        if distinct_yomi.len() >= 2 {
            auto_homographs += 1;
            let cands = distinct_yomi
                .into_iter()
                .enumerate()
                .map(|(i, (yh, nuc))| HazardCandidateSpec {
                    reading_hiragana: yh,
                    accent_nucleus: nuc,
                    label: if i == 0 {
                        "辞書第1候補".to_string()
                    } else {
                        "別読み候補".to_string()
                    },
                })
                .collect();
            hazard_map.insert(
                surf.clone(),
                HazardSpec {
                    surface: surf,
                    flags_mask: FLAG_MULTIPLE_OR_RARE_READING,
                    note: "複数読みが存在する同形異音語（文脈確認）".to_string(),
                    candidates: cands,
                },
            );
        } else if distinct_acc_for_top_yomi.len() >= 2 {
            auto_accent_conflicts += 1;
            let cands = distinct_acc_for_top_yomi
                .into_iter()
                .map(|nuc| HazardCandidateSpec {
                    reading_hiragana: top_yomi.clone(),
                    accent_nucleus: nuc,
                    label: format!("核[{nuc}]候補"),
                })
                .collect();
            hazard_map.insert(
                surf.clone(),
                HazardSpec {
                    surface: surf,
                    flags_mask: FLAG_CONFUSABLE_ACCENT,
                    note: "同一読みで複数のアクセント型が登録されている語".to_string(),
                    candidates: cands,
                },
            );
        }
    }

    let mut hazard_list: Vec<HazardSpec> = hazard_map.values().cloned().collect();
    hazard_list.sort_by(|a, b| a.surface.as_bytes().cmp(b.surface.as_bytes()));
    let hazard_stream = encode_hazard_stream(&hazard_list);

    // Tier 1 バイナリ（TBDC v1）を製本する工程
    let mut out = Vec::with_capacity(5_500_000);
    out.extend_from_slice(TBDC_MAGIC);
    out.extend_from_slice(&TBDC_VERSION.to_le_bytes());
    out.extend_from_slice(&(QUANT_SCALE as u16).to_le_bytes());
    out.extend_from_slice(&(u_len as u32).to_le_bytes());
    out.extend_from_slice(&num_surfaces.to_le_bytes());
    out.extend_from_slice(&n_tokens.to_le_bytes());
    out.extend_from_slice(&(proper_hashes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(hazard_list.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    out.push(pos_list.len() as u8);
    for (p1, p2, p3) in &pos_list {
        push_short_str(&mut out, p1);
        push_short_str(&mut out, p2);
        push_short_str(&mut out, p3);
    }

    out.push(chain_list.len() as u8);
    for cr in &chain_list {
        push_short_str(&mut out, cr);
    }

    out.push(unk_best.len() as u8);
    for (&cat_id, (orig_lid, wc, p1, p2, p3, group_contig)) in &unk_best {
        let mapped = id_map[orig_lid];
        let p_idx = pos_map[&(p1.clone(), p2.clone(), p3.clone())];
        out.push(cat_id);
        out.extend_from_slice(&mapped.to_le_bytes());
        out.push(quantize_cost(*wc) as u8);
        out.push(p_idx);
        out.push(if *group_contig { 1 } else { 0 });
    }
    let header_and_tables_bytes = out.len();

    out.extend_from_slice(&matrix_delta);
    out.extend_from_slice(&(surf_stream.len() as u32).to_le_bytes());
    out.extend_from_slice(&surf_stream);

    let token_columns_bytes = cols_blob.len();
    out.extend_from_slice(&cols_blob);

    out.extend_from_slice(&(reading_stream.len() as u32).to_le_bytes());
    out.extend_from_slice(&reading_stream);

    out.extend_from_slice(&(proper_stream.len() as u32).to_le_bytes());
    out.extend_from_slice(&proper_stream);

    out.extend_from_slice(&(hazard_stream.len() as u32).to_le_bytes());
    out.extend_from_slice(&hazard_stream);

    // Tier 2 長尾辞書（TBD2 v1）を製本する工程（連接行列を共有するため語彙列と追加同形異音表のみ格納）
    let mut tier2_unique_surfaces = 0usize;
    let mut tier2_token_count = 0usize;
    let mut tier2_hazard_count = 0usize;
    let mut tier2_raw_bytes = 0usize;

    let tier2_bin = if !tier2_rows.is_empty() {
        let (t2_surfs, t2_toks, t2_surf_stream, t2_cols_blob, t2_read_stream) =
            encode_lexicon_columns(&mut tier2_rows, &id_map, &pos_map, &chain_map);

        let mut t2_hazard_list: Vec<HazardSpec> = Vec::new();
        for (surf, mut entries) in tier2_homographs {
            if hazard_map.contains_key(&surf) || surf.as_bytes().len() > 120 {
                continue;
            }
            entries.sort_by_key(|x| x.0);
            let mut distinct_yomi: Vec<(String, u8)> = Vec::new();
            for (_, yh, nuc) in entries {
                if !distinct_yomi.iter().any(|(y, _)| y == &yh) && distinct_yomi.len() < 4 {
                    distinct_yomi.push((yh, nuc));
                }
            }
            if distinct_yomi.len() >= 2 {
                let cands = distinct_yomi
                    .into_iter()
                    .enumerate()
                    .map(|(i, (yh, nuc))| HazardCandidateSpec {
                        reading_hiragana: yh,
                        accent_nucleus: nuc,
                        label: if i == 0 {
                            "Sudachi第1候補".to_string()
                        } else {
                            "Sudachi別読み".to_string()
                        },
                    })
                    .collect();
                t2_hazard_list.push(HazardSpec {
                    surface: surf,
                    flags_mask: FLAG_MULTIPLE_OR_RARE_READING,
                    note: "複数読みが存在する同形異音語（SudachiDict長尾抽出）".to_string(),
                    candidates: cands,
                });
            }
        }
        t2_hazard_list.sort_by(|a, b| a.surface.as_bytes().cmp(b.surface.as_bytes()));
        let t2_hazard_stream = encode_hazard_stream(&t2_hazard_list);

        let mut out2 = Vec::with_capacity(
            24 + t2_surf_stream.len() + t2_cols_blob.len() + t2_read_stream.len() + t2_hazard_stream.len(),
        );
        out2.extend_from_slice(TBD2_MAGIC);
        out2.extend_from_slice(&TBDC_VERSION.to_le_bytes());
        out2.extend_from_slice(&(u_len as u16).to_le_bytes());
        out2.extend_from_slice(&t2_surfs.to_le_bytes());
        out2.extend_from_slice(&t2_toks.to_le_bytes());
        out2.extend_from_slice(&(t2_hazard_list.len() as u32).to_le_bytes());
        out2.extend_from_slice(&0u32.to_le_bytes());

        out2.extend_from_slice(&(t2_surf_stream.len() as u32).to_le_bytes());
        out2.extend_from_slice(&t2_surf_stream);
        out2.extend_from_slice(&t2_cols_blob);
        out2.extend_from_slice(&(t2_read_stream.len() as u32).to_le_bytes());
        out2.extend_from_slice(&t2_read_stream);
        out2.extend_from_slice(&(t2_hazard_stream.len() as u32).to_le_bytes());
        out2.extend_from_slice(&t2_hazard_stream);

        tier2_unique_surfaces = t2_surfs as usize;
        tier2_token_count = t2_toks as usize;
        tier2_hazard_count = t2_hazard_list.len();
        tier2_raw_bytes = out2.len();
        Some(out2)
    } else {
        None
    };

    let stats = BuildStats {
        total_csv_rows,
        separated_proper_noun_rows,
        tier1_token_count: n_tokens as usize,
        tier1_unique_surfaces: num_surfaces as usize,
        tier2_token_count,
        tier2_unique_surfaces,
        tier2_from_naist_overflow,
        tier2_from_sudachi_new,
        active_context_ids: u_len,
        unique_pos_tuples: pos_list.len(),
        unique_chain_rules: chain_list.len(),
        proper_noun_hash_count: proper_hashes.len(),
        hazard_entry_count: hazard_list.len(),
        tier2_hazard_entry_count: tier2_hazard_count,
        auto_extracted_homograph_count: auto_homographs,
        auto_extracted_accent_conflict_count: auto_accent_conflicts,
        raw_binary_bytes: out.len(),
        tier2_raw_binary_bytes: tier2_raw_bytes,
        section_bytes: SectionBytes {
            header_and_tables: header_and_tables_bytes,
            matrix_delta: matrix_delta.len(),
            front_coded_surfaces: surf_stream.len() + 4,
            token_columns: token_columns_bytes,
            reading_stream: reading_stream.len() + 4,
            proper_noun_hashes: proper_stream.len() + 4,
            hazard_overlay: hazard_stream.len() + 4,
        },
    };

    Ok((out, tier2_bin, stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    // ミニチュア NAIST-JDIC ＋ Sudachi CSV から Tier 1（TBDC）と Tier 2（TBD2）が両方正しくビルドされるか検証するテスト
    #[test]
    fn test_compile_two_tier_dictionary_separates_proper_and_merges_sudachi() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("taibon_dict_t2_test_{stamp}"));
        let sud_dir = tmp_dir.join("sudachi");
        fs::create_dir_all(&sud_dir).unwrap();

        let csv_sample = "\
橋,10,10,5651,名詞,一般,*,*,*,*,橋,ハシ,ハシ,2/2,C3
端,10,10,3702,名詞,一般,*,*,*,*,端,ハシ,ハシ,0/2,C1
箸,10,10,5211,名詞,一般,*,*,*,*,箸,ハシ,ハシ,1/2,C3
市場,10,10,4100,名詞,一般,*,*,*,*,市場,シジョウ,シジョー,1/3,C2
市場,10,10,4500,名詞,一般,*,*,*,*,市場,イチバ,イチバ,1/3,C3
青葉山,11,11,7200,名詞,固有名詞,地域,一般,*,*,青葉山,アオバヤマ,アオバヤマ,3/5,C2
が,5,5,3127,助詞,格助詞,一般,*,*,*,が,ガ,ガ,0/1,名詞%F1
";
        let mat_sample = "\
1400 1400
0 10 -220
10 5 -330
5 0 -110
";
        let unk_sample = "\
DEFAULT,1,1,4190,記号,一般,*,*,*,*,*
SPACE,2,2,8094,記号,空白,*,*,*,*,*
KANJI,10,10,10654,名詞,一般,*,*,*,*,*
KATAKANA,10,10,8360,名詞,一般,*,*,*,*,*
";
        let sudachi_sample = "\
獣道,5146,5146,7824,獣道,名詞,普通名詞,一般,*,*,*,ケモノミチ,獣道,*,A,*,*,*,*
東雲駅,5146,5146,8000,東雲駅,名詞,固有名詞,一般,*,*,*,シノノメエキ,東雲駅,*,A,*,*,*,*
";
        fs::write(tmp_dir.join("naist-jdic.csv"), csv_sample).unwrap();
        fs::write(tmp_dir.join("matrix.def"), mat_sample).unwrap();
        fs::write(tmp_dir.join("unk.def"), unk_sample).unwrap();
        fs::write(sud_dir.join("small_lex.csv"), sudachi_sample).unwrap();

        let (t1, t2_opt, stats) =
            compile_tiered_dictionaries(&tmp_dir, Some(&sud_dir)).expect("compile must succeed");
        let _ = fs::remove_dir_all(&tmp_dir);

        assert_eq!(&t1[0..4], TBDC_MAGIC);
        let t2 = t2_opt.expect("tier2 binary must be emitted");
        assert_eq!(&t2[0..4], TBD2_MAGIC);
        assert_eq!(stats.tier2_from_sudachi_new, 1);
        assert_eq!(stats.separated_proper_noun_rows, 1);
    }

    // 送り仮名分離と量子化が期待通りに動作することを確認する単体テスト
    #[test]
    fn test_okurigana_strip_and_quantization() {
        let (stem, k) = strip_matching_kana_suffix("確かめて", "タシカメテ");
        assert_eq!(stem, "タシ");
        assert_eq!(k, 3);
        assert_eq!(quantize_cost(-13817), -126);
        assert_eq!(quantize_cost(4839), 44);
    }
}
