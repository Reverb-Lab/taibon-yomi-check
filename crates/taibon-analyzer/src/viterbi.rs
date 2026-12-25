// viterbi.rs — Tier 1 + Tier 2 統合ラティス（単語候補網）構築と Viterbi 最短経路探索、インラインルビ固定、数詞助数詞音便、要注意語付与モジュール
// 2冊の辞書と台本の指定ルビを一枚の路線図に重ね、一番自然な読みルートを選びつつ固有名詞は推測せず赤信号へ切り分けます。

use crate::dict::{
    HazardRecord, LexiconStore, Tier1Dictionary, FLAG_CONFUSABLE_ACCENT,
    FLAG_MULTIPLE_OR_RARE_READING, FLAG_OVERRIDE_DEFAULT,
};
use crate::phonology::{hira_to_kata, kata_to_hira, recompute_accent_phrase, split_moras};
use crate::script_parser::{
    compute_counter_euphony, parse_numeral_value, resolve_orthographic_special,
    verbalize_arabic_number, ForcedRubySpan,
};
use crate::{AnalyzedToken, ReadingAccentCandidate, ReviewFlag, UserDictOverlay};

/// 文字の種類（未知語生成ルールを決めるための8分類）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharCat {
    Space = 1,
    Kanji = 2,
    Symbol = 3,
    Numeric = 4,
    Alpha = 5,
    Hiragana = 6,
    Katakana = 7,
}

// 1文字の Unicode コードポイントから文字種別を判定する。c: 文字 → 戻り値: CharCat
fn classify_char(c: char) -> CharCat {
    let u = c as u32;
    if c.is_whitespace() {
        CharCat::Space
    } else if (0x3041..=0x309F).contains(&u) {
        CharCat::Hiragana
    } else if ((0x30A1..=0x30FF).contains(&u) && !matches!(c, 'ヶ' | 'ヵ'))
        || (0x31F0..=0x31FF).contains(&u)
        || (0xFF66..=0xFF9F).contains(&u)
    {
        CharCat::Katakana
    } else if matches!(c, '々' | '〆' | 'ヶ' | 'ヵ' | '〇')
        || (0x2E80..=0x2FD5).contains(&u)
        || (0x3400..=0x4DBF).contains(&u)
        || (0x4E00..=0x9FFF).contains(&u)
        || (0xF900..=0xFA6A).contains(&u)
    {
        CharCat::Kanji
    } else if c.is_ascii_digit() || (0xFF10..=0xFF19).contains(&u) {
        CharCat::Numeric
    } else if c.is_ascii_alphabetic()
        || (0xFF21..=0xFF3A).contains(&u)
        || (0xFF41..=0xFF5A).contains(&u)
        || (0x00C0..=0x024F).contains(&u)
    {
        CharCat::Alpha
    } else {
        CharCat::Symbol
    }
}

/// 既知語がどちらの辞書階層から来たかを表す区分
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DictTier {
    Tier1,
    Tier2,
}

/// ラティス（候補網）上の1つの単語候補ノードの種類
#[derive(Debug, Clone, Copy)]
enum NodeKind {
    /// Tier 1 または Tier 2 辞書に登録されている一般語
    Known { tier: DictTier, token_idx: u32 },
    /// 台本インラインルビ（`漢字《よみ》`等）で指定された100%優先区間
    ForcedRuby { ruby_idx: usize },
    /// 4階層ユーザー辞書オーバーレイで確定された語彙区間
    UserOverlay { overlay_span_idx: usize },
    /// 分離済み固有名詞ハッシュ表にヒットした漢字固有名詞
    ProperHash,
    /// 辞書に存在しない未知語（OOV）
    Unknown { cat: CharCat },
}

/// ラティス内の1ノード
#[derive(Debug, Clone, Copy)]
struct LatticeNode {
    start_char: usize,
    end_char: usize,
    ctx_id: u16,
    wcost: i32,
    kind: NodeKind,
    best_cost: i32,
    best_prev: usize,
}

/// 文中でユーザー辞書オーバーレイが最長一致した文字位置区間
#[derive(Debug, Clone)]
struct MatchedOverlaySpan<'a> {
    char_start: usize,
    char_end: usize,
    overlay: &'a UserDictOverlay,
}

// テキスト内からインラインルビ区間と重ならない位置にユーザー辞書オーバーレイを最長一致で検索する。text: 文本文, ruby_spans: インラインルビ区間, overlays: オーバーレイ配列 → 戻り値: 重複なし一致区間一覧
fn find_user_overlay_spans<'a>(
    text: &str,
    ruby_spans: &[ForcedRubySpan],
    overlays: &'a [UserDictOverlay],
) -> Vec<MatchedOverlaySpan<'a>> {
    if overlays.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let char_offsets: Vec<(usize, char)> = text.char_indices().collect();
    let n_chars = char_offsets.len();

    // 長い表記を先に試すことで複合固有名詞（例：「蒼月凪」より「蒼月凪様」など）の取りこぼしを防ぐ
    let mut sorted_ov: Vec<(&'a UserDictOverlay, usize)> = overlays
        .iter()
        .filter(|o| !o.surface.is_empty())
        .map(|o| (o, o.surface.chars().count()))
        .collect();
    sorted_ov.sort_by(|a, b| b.1.cmp(&a.1));

    let mut occupied = vec![false; n_chars];
    for rb in ruby_spans {
        for flag in occupied
            .iter_mut()
            .take(rb.char_end.min(n_chars))
            .skip(rb.char_start.min(n_chars))
        {
            *flag = true;
        }
    }

    let mut matched = Vec::new();
    let mut pos = 0usize;
    while pos < n_chars {
        if occupied[pos] {
            pos += 1;
            continue;
        }
        let slice = &text[char_offsets[pos].0..];
        let mut found: Option<(&'a UserDictOverlay, usize)> = None;
        for &(ov, clen) in &sorted_ov {
            if pos + clen <= n_chars && slice.starts_with(&ov.surface) {
                if !occupied[pos..pos + clen].iter().any(|&b| b) {
                    found = Some((ov, clen));
                    break;
                }
            }
        }
        if let Some((ov, clen)) = found {
            for flag in occupied.iter_mut().take(pos + clen).skip(pos) {
                *flag = true;
            }
            matched.push(MatchedOverlaySpan {
                char_start: pos,
                char_end: pos + clen,
                overlay: ov,
            });
            pos += clen;
        } else {
            pos += 1;
        }
    }
    matched
}

// 後方互換のプレーン文トークナイズ関数。dict: 辞書, text: 1文 → 戻り値: トークン配列
pub fn tokenize_and_classify(dict: &Tier1Dictionary, text: &str) -> Vec<AnalyzedToken> {
    tokenize_and_classify_with_ruby_and_overlays(dict, text, &[], &[])
}

// インラインルビ固定区間と Tier 1 + Tier 2 辞書を統合して1文を Viterbi 解析する。dict: 辞書, text: ルビ除去後テキスト, ruby_spans: 固定ルビ配列 → 戻り値: トークン配列
pub fn tokenize_and_classify_with_ruby(
    dict: &Tier1Dictionary,
    text: &str,
    ruby_spans: &[ForcedRubySpan],
) -> Vec<AnalyzedToken> {
    tokenize_and_classify_with_ruby_and_overlays(dict, text, ruby_spans, &[])
}

// インラインルビ・ユーザー辞書オーバーレイ・Tier 1 + Tier 2 辞書を統合して1文を Viterbi 解析する。dict: 辞書, text: 本文, ruby_spans: 固定ルビ, overlays: ユーザー辞書 → 戻り値: トークン配列
pub fn tokenize_and_classify_with_ruby_and_overlays(
    dict: &Tier1Dictionary,
    text: &str,
    ruby_spans: &[ForcedRubySpan],
    overlays: &[UserDictOverlay],
) -> Vec<AnalyzedToken> {
    if text.is_empty() {
        return Vec::new();
    }

    let overlay_spans = find_user_overlay_spans(text, ruby_spans, overlays);
    let char_offsets: Vec<(usize, char)> = text.char_indices().collect();
    let n_chars = char_offsets.len();
    let cats: Vec<CharCat> = char_offsets.iter().map(|&(_, c)| classify_char(c)).collect();

    let mut ends_at: Vec<Vec<usize>> = vec![Vec::new(); n_chars + 1];
    let mut nodes: Vec<LatticeNode> = Vec::with_capacity(n_chars * 10 + 2);

    // 0番ノードは文頭（BOS）の出発駅
    nodes.push(LatticeNode {
        start_char: 0,
        end_char: 0,
        ctx_id: 0,
        wcost: 0,
        kind: NodeKind::Unknown {
            cat: CharCat::Space,
        },
        best_cost: 0,
        best_prev: 0,
    });
    ends_at[0].push(0);

    let kan_unk = dict.unk_rules[CharCat::Kanji as usize].unwrap_or(crate::dict::UnkRule {
        ctx_idx: 0,
        wcost_q: 96,
        pos_idx: 0,
        group_contiguous: false,
    });

    // 指定区間 [st..en] がインラインルビまたはユーザー辞書オーバーレイの固定区間を横切って壊していないか確認するガード
    let conflicts_with_ruby = |st: usize, en: usize| -> bool {
        ruby_spans
            .iter()
            .any(|rb| st < rb.char_end && en > rb.char_start)
            || overlay_spans
                .iter()
                .any(|ov| st < ov.char_end && en > ov.char_start)
    };

    for pos in 0..n_chars {
        if ends_at[pos].is_empty() {
            continue;
        }

        // 0. この位置から始まるインラインルビ指定があれば、その固定ノードだけを張り他の分割を禁止する
        if let Some((r_idx, rb)) = ruby_spans
            .iter()
            .enumerate()
            .find(|(_, rb)| rb.char_start == pos)
        {
            if rb.char_end <= n_chars {
                let node_idx = nodes.len();
                nodes.push(LatticeNode {
                    start_char: pos,
                    end_char: rb.char_end,
                    ctx_id: kan_unk.ctx_idx,
                    wcost: -500,
                    kind: NodeKind::ForcedRuby { ruby_idx: r_idx },
                    best_cost: i32::MAX / 2,
                    best_prev: 0,
                });
                ends_at[rb.char_end].push(node_idx);
                evaluate_outgoing_nodes(dict, pos, &ends_at[pos], &mut nodes);
                continue;
            }
        }

        // 0.5. この位置から始まるユーザー辞書オーバーレイ区間があれば、指定読み・核の固定ノードを張る
        if let Some((o_idx, ovs)) = overlay_spans
            .iter()
            .enumerate()
            .find(|(_, ovs)| ovs.char_start == pos)
        {
            if ovs.char_end <= n_chars {
                let node_idx = nodes.len();
                nodes.push(LatticeNode {
                    start_char: pos,
                    end_char: ovs.char_end,
                    ctx_id: kan_unk.ctx_idx,
                    wcost: -400,
                    kind: NodeKind::UserOverlay {
                        overlay_span_idx: o_idx,
                    },
                    best_cost: i32::MAX / 2,
                    best_prev: 0,
                });
                ends_at[ovs.char_end].push(node_idx);
                evaluate_outgoing_nodes(dict, pos, &ends_at[pos], &mut nodes);
                continue;
            }
        }

        let byte_start = char_offsets[pos].0;
        let slice_from_pos = &text[byte_start..];

        let mut has_known_match = false;
        let mut matched_lengths = [false; 12];

        // 1. Tier 1 常用辞書からの前方一致候補を追加
        dict.tier1
            .for_each_prefix_match(slice_from_pos, |char_len, t_start, t_end| {
                let end_pos = pos + char_len;
                if conflicts_with_ruby(pos, end_pos) {
                    return;
                }
                has_known_match = true;
                if char_len < matched_lengths.len() {
                    matched_lengths[char_len] = true;
                }
                for tid in t_start..t_end {
                    let node_idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_char: pos,
                        end_char: end_pos,
                        ctx_id: dict.tier1.token_ctx_id(tid),
                        wcost: dict.tier1.token_wcost(tid),
                        kind: NodeKind::Known {
                            tier: DictTier::Tier1,
                            token_idx: tid,
                        },
                        best_cost: i32::MAX / 2,
                        best_prev: 0,
                    });
                    ends_at[end_pos].push(node_idx);
                }
            });

        // 2. Tier 2 長尾辞書（SudachiDict 統合データ）がロード済みなら同様に前方一致候補を追加
        if let Some(ref t2) = dict.tier2 {
            t2.for_each_prefix_match(slice_from_pos, |char_len, t_start, t_end| {
                let end_pos = pos + char_len;
                if conflicts_with_ruby(pos, end_pos) {
                    return;
                }
                has_known_match = true;
                if char_len < matched_lengths.len() {
                    matched_lengths[char_len] = true;
                }
                for tid in t_start..t_end {
                    let node_idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_char: pos,
                        end_char: end_pos,
                        ctx_id: t2.token_ctx_id(tid),
                        wcost: t2.token_wcost(tid),
                        kind: NodeKind::Known {
                            tier: DictTier::Tier2,
                            token_idx: tid,
                        },
                        best_cost: i32::MAX / 2,
                        best_prev: 0,
                    });
                    ends_at[end_pos].push(node_idx);
                }
            });
        }

        // 3. 一般語辞書（Tier 1 + Tier 2）に単一語として存在しない2〜6文字漢字列が固有名詞ハッシュ表にあるか照合
        if cats[pos] == CharCat::Kanji {
            let mut k_len = 1usize;
            while pos + k_len < n_chars && k_len < 6 && cats[pos + k_len] == CharCat::Kanji {
                k_len += 1;
                let end_pos = pos + k_len;
                if conflicts_with_ruby(pos, end_pos) {
                    break;
                }
                let already_matched = k_len < matched_lengths.len() && matched_lengths[k_len];
                if !already_matched {
                    let b_end = if end_pos < n_chars {
                        char_offsets[end_pos].0
                    } else {
                        text.len()
                    };
                    let span = &text[byte_start..b_end];
                    if dict.is_proper_noun_hash(span) {
                        let node_idx = nodes.len();
                        nodes.push(LatticeNode {
                            start_char: pos,
                            end_char: end_pos,
                            ctx_id: kan_unk.ctx_idx,
                            wcost: 56,
                            kind: NodeKind::ProperHash,
                            best_cost: i32::MAX / 2,
                            best_prev: 0,
                        });
                        ends_at[end_pos].push(node_idx);
                    }
                }
            }
        }

        // 4. 未知語（OOV）および連続数字・カタカナ・英字候補を生成
        let cat = cats[pos];
        let unk = dict
            .unk_rules[cat as usize]
            .or(dict.unk_rules[0])
            .unwrap_or(kan_unk);

        let is_run_start = pos == 0 || cats[pos - 1] != cat;
        if matches!(
            cat,
            CharCat::Katakana | CharCat::Alpha | CharCat::Numeric | CharCat::Space
        ) && is_run_start
        {
            let mut run_end = pos + 1;
            while run_end < n_chars && cats[run_end] == cat && (run_end - pos) < 32 {
                // カンマや小数点を挟む数値（1,200 / 3.5）も1つの数値トークンにまとめる
                run_end += 1;
            }
            if cat == CharCat::Numeric {
                while run_end + 1 < n_chars
                    && matches!(char_offsets[run_end].1, ',' | '，' | '.' | '．')
                    && cats[run_end + 1] == CharCat::Numeric
                {
                    run_end += 2;
                    while run_end < n_chars && cats[run_end] == CharCat::Numeric {
                        run_end += 1;
                    }
                }
            }
            if !conflicts_with_ruby(pos, run_end) {
                let run_len = run_end - pos;
                let exact_known = run_len < matched_lengths.len() && matched_lengths[run_len];
                if !exact_known || cat == CharCat::Numeric {
                    let wcost = if cat == CharCat::Numeric && run_len >= 2 {
                        // 複数桁のアラビア数字（2026、100等）は1桁ずつのバラバラ分割より1塊の数詞を優先する
                        36
                    } else {
                        unk.wcost_q as i32
                    };
                    let node_idx = nodes.len();
                    nodes.push(LatticeNode {
                        start_char: pos,
                        end_char: run_end,
                        ctx_id: unk.ctx_idx,
                        wcost,
                        kind: NodeKind::Unknown { cat },
                        best_cost: i32::MAX / 2,
                        best_prev: 0,
                    });
                    ends_at[run_end].push(node_idx);
                }
            }
        }

        if !has_known_match {
            let mut max_u = 1usize;
            if cat == CharCat::Kanji {
                while pos + max_u < n_chars
                    && max_u < 4
                    && cats[pos + max_u] == CharCat::Kanji
                    && !conflicts_with_ruby(pos, pos + max_u + 1)
                {
                    max_u += 1;
                }
            }
            for u_len in 1..=max_u {
                if conflicts_with_ruby(pos, pos + u_len) {
                    break;
                }
                let node_idx = nodes.len();
                nodes.push(LatticeNode {
                    start_char: pos,
                    end_char: pos + u_len,
                    ctx_id: unk.ctx_idx,
                    wcost: (unk.wcost_q as i32) + ((u_len as i32 - 1) * 8),
                    kind: NodeKind::Unknown { cat },
                    best_cost: i32::MAX / 2,
                    best_prev: 0,
                });
                ends_at[pos + u_len].push(node_idx);
            }
        }

        evaluate_outgoing_nodes(dict, pos, &ends_at[pos], &mut nodes);
    }

    // 文末（EOS, ctx_id = 0）へ最小コストで到達する経路を選択して逆追跡する工程
    let mut best_final_cost = i32::MAX / 2;
    let mut best_last_node = 0usize;
    for &pi in &ends_at[n_chars] {
        let total = nodes[pi].best_cost + dict.conn_cost(nodes[pi].ctx_id, 0);
        if total < best_final_cost {
            best_final_cost = total;
            best_last_node = pi;
        }
    }

    let mut path_nodes: Vec<LatticeNode> = Vec::new();
    let mut cur = best_last_node;
    while cur != 0 {
        path_nodes.push(nodes[cur]);
        cur = nodes[cur].best_prev;
    }
    path_nodes.reverse();

    // 最短経路の各ノードを AnalyzedToken へ実体化し、同時にルビ固定フラグも追跡する工程
    let mut raw_tokens: Vec<(AnalyzedToken, bool)> = Vec::with_capacity(path_nodes.len());

    for (p_idx, ln) in path_nodes.iter().enumerate() {
        let b_start = char_offsets[ln.start_char].0;
        let b_end = if ln.end_char < n_chars {
            char_offsets[ln.end_char].0
        } else {
            text.len()
        };
        let surface = text[b_start..b_end].to_string();
        let next_surface = path_nodes.get(p_idx + 1).map(|nln| {
            let nb_s = char_offsets[nln.start_char].0;
            let nb_e = if nln.end_char < n_chars {
                char_offsets[nln.end_char].0
            } else {
                text.len()
            };
            &text[nb_s..nb_e]
        });

        match ln.kind {
            NodeKind::ForcedRuby { ruby_idx } => {
                let rb = &ruby_spans[ruby_idx];
                let yomi_hira = rb.reading_hiragana.clone();
                let yomi_kata = hira_to_kata(&yomi_hira);
                let moras = split_moras(&yomi_hira);
                let mora_count = moras.len();
                raw_tokens.push((
                    AnalyzedToken {
                        surface: rb.surface.clone(),
                        pos1: "名詞".to_string(),
                        pos2: "一般".to_string(),
                        pos3: "*".to_string(),
                        is_renyou: false,
                        keep_literal_vowels: false,
                        reading_hiragana: Some(yomi_hira),
                        reading_katakana: Some(yomi_kata),
                        accent_nucleus: Some(0),
                        mora_count,
                        moras,
                        chain_rule: "C2".to_string(),
                        is_unknown_or_proper: false,
                        wcost_q: ln.wcost,
                        review_flag: None,
                        review_flags: Vec::new(),
                        review_note: Some("台本インラインルビ指定（100%優先適用）".to_string()),
                        candidates: Vec::new(),
                        user_dict_scope: None,
                    },
                    true,
                ));
            }
            NodeKind::UserOverlay { overlay_span_idx } => {
                let ov = overlay_spans[overlay_span_idx].overlay;
                let yomi_hira = ov.reading_hiragana.clone();
                let yomi_kata = hira_to_kata(&yomi_hira);
                let moras = split_moras(&yomi_hira);
                let mora_count = moras.len();
                raw_tokens.push((
                    AnalyzedToken {
                        surface: ov.surface.clone(),
                        pos1: "名詞".to_string(),
                        pos2: if ov.is_proper_noun {
                            "固有名詞".to_string()
                        } else {
                            "一般".to_string()
                        },
                        pos3: "*".to_string(),
                        is_renyou: false,
                        keep_literal_vowels: false,
                        reading_hiragana: Some(yomi_hira),
                        reading_katakana: Some(yomi_kata),
                        accent_nucleus: Some(ov.accent_nucleus),
                        mora_count,
                        moras,
                        chain_rule: "C1".to_string(),
                        is_unknown_or_proper: false,
                        wcost_q: ln.wcost,
                        review_flag: None,
                        review_flags: Vec::new(),
                        review_note: Some(format!(
                            "確認済み（ユーザー辞書: {}）",
                            ov.scope_label
                        )),
                        candidates: Vec::new(),
                        user_dict_scope: Some(ov.scope_label.clone()),
                    },
                    true,
                ));
            }
            NodeKind::Known { tier, token_idx } => {
                let store: &LexiconStore = match tier {
                    DictTier::Tier1 => &dict.tier1,
                    DictTier::Tier2 => dict.tier2.as_ref().unwrap_or(&dict.tier1),
                };
                let pos_t = &dict.pos_table[store.token_pos_idx(token_idx)];
                if pos_t.pos2 == "空白" || surface.chars().all(|c| c.is_whitespace()) {
                    continue;
                }
                let yomi_kata = store.token_reading_katakana(token_idx, &surface);
                let mut yomi_hira = kata_to_hira(&yomi_kata);

                // 「ヶ」「ヵ」が単独トークンになった場合の文脈補正（「霞ヶ関→が」「一ヶ月→か」）
                if matches!(surface.as_str(), "ヶ" | "ヵ") {
                    if let Some(sp_hira) = resolve_orthographic_special(
                        &surface,
                        None,
                        next_surface,
                        |c| dict.lookup_single_kanji_hiragana(c),
                    ) {
                        yomi_hira = sp_hira;
                    }
                }

                let final_kata = hira_to_kata(&yomi_hira);
                let moras = split_moras(&yomi_hira);
                let mora_count = moras.len();
                let nuc = store.token_accent_nucleus(token_idx);
                let chain_str = dict
                    .chain_rule_str(store.token_chain_rule_id(token_idx))
                    .to_string();

                raw_tokens.push((
                    AnalyzedToken {
                        surface,
                        pos1: pos_t.pos1.clone(),
                        pos2: pos_t.pos2.clone(),
                        pos3: pos_t.pos3.clone(),
                        is_renyou: store.token_is_renyou(token_idx),
                        keep_literal_vowels: store.token_keep_literal_vowels(token_idx),
                        reading_hiragana: Some(yomi_hira),
                        reading_katakana: Some(final_kata),
                        accent_nucleus: nuc,
                        mora_count,
                        moras,
                        chain_rule: chain_str,
                        is_unknown_or_proper: false,
                        wcost_q: ln.wcost,
                        review_flag: None,
                        review_flags: Vec::new(),
                        review_note: None,
                        candidates: Vec::new(),
                        user_dict_scope: None,
                    },
                    false,
                ));
            }
            NodeKind::ProperHash => {
                raw_tokens.push((
                    make_proper_or_unknown_token(
                        surface,
                        "名詞",
                        "固有名詞",
                        None,
                        "固有名詞候補（推測せず台本・発注元へ読みとアクセントを確認）",
                    ),
                    false,
                ));
            }
            NodeKind::Unknown { cat } => {
                if cat == CharCat::Space {
                    continue;
                }
                if cat == CharCat::Symbol {
                    // かな踊り字（ゝ・ゞ・ヽ・ヾ）が記号扱いになった場合も直前モーラから復元する
                    let prev_hira = raw_tokens
                        .last()
                        .and_then(|(t, _)| t.reading_hiragana.as_deref());
                    if let Some(sp_hira) = resolve_orthographic_special(
                        &surface,
                        prev_hira,
                        next_surface,
                        |c| dict.lookup_single_kanji_hiragana(c),
                    ) {
                        let sp_kata = hira_to_kata(&sp_hira);
                        let moras = split_moras(&sp_hira);
                        let mc = moras.len();
                        raw_tokens.push((
                            AnalyzedToken {
                                surface,
                                pos1: "名詞".to_string(),
                                pos2: "一般".to_string(),
                                pos3: "*".to_string(),
                                is_renyou: false,
                                keep_literal_vowels: false,
                                reading_hiragana: Some(sp_hira),
                                reading_katakana: Some(sp_kata),
                                accent_nucleus: Some(0),
                                mora_count: mc,
                                moras,
                                chain_rule: "C3".to_string(),
                                is_unknown_or_proper: false,
                                wcost_q: ln.wcost,
                                review_flag: None,
                                review_flags: Vec::new(),
                                review_note: None,
                                candidates: Vec::new(),
                                user_dict_scope: None,
                            },
                            false,
                        ));
                    } else {
                        raw_tokens.push((
                            AnalyzedToken {
                                surface: surface.clone(),
                                pos1: "記号".to_string(),
                                pos2: "一般".to_string(),
                                pos3: "*".to_string(),
                                is_renyou: false,
                                keep_literal_vowels: false,
                                reading_hiragana: Some(surface.clone()),
                                reading_katakana: Some(surface),
                                accent_nucleus: None,
                                mora_count: 0,
                                moras: Vec::new(),
                                chain_rule: "*".to_string(),
                                is_unknown_or_proper: false,
                                wcost_q: ln.wcost,
                                review_flag: None,
                                review_flags: Vec::new(),
                                review_note: None,
                                candidates: Vec::new(),
                                user_dict_scope: None,
                            },
                            false,
                        ));
                    }
                } else if cat == CharCat::Numeric {
                    if let Some((num_hira, _)) = verbalize_arabic_number(&surface) {
                        let num_kata = hira_to_kata(&num_hira);
                        let moras = split_moras(&num_hira);
                        let mc = moras.len();
                        raw_tokens.push((
                            AnalyzedToken {
                                surface,
                                pos1: "名詞".to_string(),
                                pos2: "数".to_string(),
                                pos3: "*".to_string(),
                                is_renyou: false,
                                keep_literal_vowels: false,
                                reading_hiragana: Some(num_hira),
                                reading_katakana: Some(num_kata),
                                accent_nucleus: Some(1),
                                mora_count: mc,
                                moras,
                                chain_rule: "*".to_string(),
                                is_unknown_or_proper: false,
                                wcost_q: ln.wcost,
                                review_flag: None,
                                review_flags: Vec::new(),
                                review_note: None,
                                candidates: Vec::new(),
                                user_dict_scope: None,
                            },
                            false,
                        ));
                    } else {
                        raw_tokens.push((
                            make_proper_or_unknown_token(
                                surface,
                                "名詞",
                                "数",
                                None,
                                "特殊数値表記（桁読みを確認）",
                            ),
                            false,
                        ));
                    }
                } else if cat == CharCat::Katakana {
                    let hira = kata_to_hira(&surface);
                    raw_tokens.push((
                        make_proper_or_unknown_token(
                            surface,
                            "名詞",
                            "固有名詞",
                            Some(hira),
                            "辞書外カタカナ語（固有名詞・外来語アクセント位置を要確認）",
                        ),
                        false,
                    ));
                } else {
                    // 未知漢字列のうち「〆」「ヶ」「ヵ」「X々」「ゝ」「ゞ」は汎用正書法ルールで解決する
                    let prev_hira = raw_tokens
                        .last()
                        .and_then(|(t, _)| t.reading_hiragana.as_deref());
                    if let Some(sp_hira) = resolve_orthographic_special(
                        &surface,
                        prev_hira,
                        next_surface,
                        |c| dict.lookup_single_kanji_hiragana(c),
                    ) {
                        let sp_kata = hira_to_kata(&sp_hira);
                        let moras = split_moras(&sp_hira);
                        let mc = moras.len();
                        raw_tokens.push((
                            AnalyzedToken {
                                surface,
                                pos1: "名詞".to_string(),
                                pos2: "一般".to_string(),
                                pos3: "*".to_string(),
                                is_renyou: false,
                                keep_literal_vowels: false,
                                reading_hiragana: Some(sp_hira),
                                reading_katakana: Some(sp_kata),
                                accent_nucleus: Some(0),
                                mora_count: mc,
                                moras,
                                chain_rule: "C2".to_string(),
                                is_unknown_or_proper: false,
                                wcost_q: ln.wcost,
                                review_flag: None,
                                review_flags: Vec::new(),
                                review_note: None,
                                candidates: Vec::new(),
                                user_dict_scope: None,
                            },
                            false,
                        ));
                    } else {
                        raw_tokens.push((
                            make_proper_or_unknown_token(
                                surface,
                                "名詞",
                                "固有名詞",
                                None,
                                "辞書外の未知語・固有名詞（推測読みを行わず要確認へ分離）",
                            ),
                            false,
                        ));
                    }
                }
            }
        }
    }

    // 後処理1：数詞＋助数詞の音便（「1＋本→いっぽん」「3＋本→さんぼん」「2＋人→ふたり」等）を適用
    apply_numeral_counter_sandhi(&mut raw_tokens);

    // 後処理2：固有名詞・敬称付き人名の結合保護（インラインルビ指定語は絶対に上書きしない）
    let merged = merge_and_guard_proper_nouns(raw_tokens);

    // 後処理3：要注意語オーバーレイ付与（文脈で選ばれた読みを壊さず候補と🟡🔵フラグを付与）
    apply_hazard_overlay(dict, merged)
}

// 位置 pos から出発する追加済みノードに対して、直前ノード群からの最小遷移コストを一括計算する補助関数
fn evaluate_outgoing_nodes(
    dict: &Tier1Dictionary,
    pos: usize,
    prev_indices: &[usize],
    nodes: &mut [LatticeNode],
) {
    let mut cur_idx = nodes.len();
    while cur_idx > 1 && nodes[cur_idx - 1].start_char == pos {
        cur_idx -= 1;
    }
    for ni in cur_idx..nodes.len() {
        let l_ctx = nodes[ni].ctx_id;
        let wc = nodes[ni].wcost;
        let mut best_c = i32::MAX / 2;
        let mut best_p = 0usize;
        for &pi in prev_indices {
            let p_cost = nodes[pi].best_cost;
            let r_ctx = nodes[pi].ctx_id;
            let total = p_cost + dict.conn_cost(r_ctx, l_ctx) + wc;
            if total < best_c {
                best_c = total;
                best_p = pi;
            }
        }
        nodes[ni].best_cost = best_c;
        nodes[ni].best_prev = best_p;
    }
}

// 隣接する「数詞トークン ＋ 助数詞トークン」に対して日本語の音便変化を適用する。tokens: (トークン, ルビ固定フラグ)配列
fn apply_numeral_counter_sandhi(tokens: &mut [(AnalyzedToken, bool)]) {
    if tokens.len() < 2 {
        return;
    }
    for i in 0..tokens.len() - 1 {
        if tokens[i].1 || tokens[i + 1].1 {
            continue;
        }
        let is_num_pos = tokens[i].0.pos2 == "数" || parse_numeral_value(&tokens[i].0.surface).is_some();
        if !is_num_pos {
            continue;
        }
        let Some(val) = parse_numeral_value(&tokens[i].0.surface) else {
            continue;
        };
        let is_counter = tokens[i + 1].0.pos3 == "助数詞"
            || tokens[i + 1].0.pos2 == "接尾"
            || matches!(
                tokens[i + 1].0.surface.as_str(),
                "人" | "つ"
                    | "日"
                    | "時"
                    | "月"
                    | "歳"
                    | "才"
                    | "羽"
                    | "本"
                    | "杯"
                    | "匹"
                    | "泊"
                    | "発"
                    | "分"
                    | "回"
                    | "階"
                    | "個"
                    | "冊"
                    | "足"
                    | "着"
                    | "通"
                    | "軒"
                    | "件"
                    | "ヶ月"
                    | "ヵ月"
                    | "ヶ所"
                    | "ヵ所"
            );
        if !is_counter {
            continue;
        }
        let Some(cnt_hira) = tokens[i + 1].0.reading_hiragana.clone() else {
            continue;
        };
        if let Some((new_num_hira, new_cnt_hira)) =
            compute_counter_euphony(val, &tokens[i + 1].0.surface, &cnt_hira)
        {
            let nk = hira_to_kata(&new_num_hira);
            let nm = split_moras(&new_num_hira);
            tokens[i].0.reading_hiragana = Some(new_num_hira);
            tokens[i].0.reading_katakana = Some(nk);
            tokens[i].0.mora_count = nm.len();
            tokens[i].0.moras = nm;

            let ck = hira_to_kata(&new_cnt_hira);
            let cm = split_moras(&new_cnt_hira);
            tokens[i + 1].0.reading_hiragana = Some(new_cnt_hira);
            tokens[i + 1].0.reading_katakana = Some(ck);
            tokens[i + 1].0.mora_count = cm.len();
            tokens[i + 1].0.moras = cm;
        }
    }
}

// 固有名詞・未知語用のトークンを組み立てる補助関数
fn make_proper_or_unknown_token(
    surface: String,
    pos1: &str,
    pos2: &str,
    known_kana_hira: Option<String>,
    note: &str,
) -> AnalyzedToken {
    let (rh, rk, moras, mcount) = if let Some(h) = known_kana_hira {
        let k = hira_to_kata(&h);
        let m = split_moras(&h);
        let mc = m.len();
        (Some(h), Some(k), m, mc)
    } else {
        (None, None, Vec::new(), 0)
    };

    AnalyzedToken {
        surface,
        pos1: pos1.to_string(),
        pos2: pos2.to_string(),
        pos3: "*".to_string(),
        is_renyou: false,
        keep_literal_vowels: false,
        reading_hiragana: rh,
        reading_katakana: rk,
        accent_nucleus: None,
        mora_count: mcount,
        moras,
        chain_rule: "*".to_string(),
        is_unknown_or_proper: true,
        wcost_q: 80,
        review_flag: Some(ReviewFlag::ProperNounOrUnknown),
        review_flags: vec![ReviewFlag::ProperNounOrUnknown],
        review_note: Some(note.to_string()),
        candidates: Vec::new(),
        user_dict_scope: None,
    }
}

// 全ての文字が純粋な漢字（「々」を含む、「ヶ/ヵ」は除く）かを判定する。s: 文字列 → 戻り値: 漢字列なら true
fn is_pure_kanji_name_span(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            classify_char(c) == CharCat::Kanji && !matches!(c, 'ヶ' | 'ヵ' | '〆')
        })
}

// 人名敬称（「さん」「様」「君」「ちゃん」「氏」「殿」）かどうかを判定する。t: トークン → 戻り値: 敬称なら true
fn is_person_honorific(t: &AnalyzedToken) -> bool {
    matches!(
        t.surface.as_str(),
        "さん" | "様" | "さま" | "君" | "くん" | "ちゃん" | "氏" | "殿"
    )
}

// 「皆さん」「お客様」「神様」など敬称が付いても一般名詞である定番語かどうかを判定する。s: 表記 → 戻り値: 一般語なら true
fn is_common_non_proper_before_honorific(s: &str) -> bool {
    matches!(
        s,
        "皆" | "みな"
            | "お客"
            | "客"
            | "奥"
            | "王"
            | "女王"
            | "王子"
            | "姫"
            | "神"
            | "仏"
            | "お母"
            | "お父"
            | "お兄"
            | "お姉"
            | "おじ"
            | "おば"
            | "お嬢"
            | "坊"
            | "ご主人"
            | "旦那"
            | "先生"
            | "患者"
            | "視聴者"
            | "担当者"
            | "関係者"
            | "出演者"
            | "皆さま"
            | "皆様"
    )
}

// 固有名詞・未知語漢字連続および敬称（「〜さん」「〜くん」等）直前の漢字人名を束ねて🔴要確認（ProperNounOrUnknown）へ保護する
fn merge_and_guard_proper_nouns(tokens: Vec<(AnalyzedToken, bool)>) -> Vec<(AnalyzedToken, bool)> {
    let mut out: Vec<(AnalyzedToken, bool)> = Vec::with_capacity(tokens.len());
    let mut i = 0usize;

    while i < tokens.len() {
        let (ref cur, is_ruby) = tokens[i];
        if is_ruby {
            out.push(tokens[i].clone());
            i += 1;
            continue;
        }

        // ケース1：人名敬称（さん・様・君・くん・ちゃん・氏・殿）の直前に並ぶ漢字名詞・未知漢字列（最大5文字、例：「蒼月＋凪＋くん」「佐藤＋健太＋さん」）を1つの人名として保護
        if is_pure_kanji_name_span(&cur.surface)
            && (cur.pos1 == "名詞" || cur.is_unknown_or_proper)
            && !matches!(cur.pos2.as_str(), "数" | "非自立" | "副詞可能")
        {
            let mut j = i + 1;
            let mut total_chars = cur.surface.chars().count();
            while j < tokens.len()
                && !tokens[j].1
                && is_pure_kanji_name_span(&tokens[j].0.surface)
                && (tokens[j].0.pos1 == "名詞" || tokens[j].0.is_unknown_or_proper)
                && total_chars + tokens[j].0.surface.chars().count() <= 6
            {
                total_chars += tokens[j].0.surface.chars().count();
                j += 1;
            }
            if j < tokens.len() && is_person_honorific(&tokens[j].0) {
                let combined: String = tokens[i..j]
                    .iter()
                    .map(|(t, _)| t.surface.as_str())
                    .collect();
                if !is_common_non_proper_before_honorific(&combined) {
                    out.push((
                        make_proper_or_unknown_token(
                            combined,
                            "名詞",
                            "固有名詞",
                            None,
                            "敬称を伴う人名候補（推測読みを行わず要確認へ分離）",
                        ),
                        false,
                    ));
                    i = j;
                    continue;
                }
            }
        }

        // ケース2：すでに固有名詞ハッシュまたは未知漢字と判定された連続トークン同士を結合
        if cur.is_unknown_or_proper && is_pure_kanji_name_span(&cur.surface) {
            let mut merged_surf = cur.surface.clone();
            let mut j = i + 1;
            while j < tokens.len()
                && !tokens[j].1
                && tokens[j].0.is_unknown_or_proper
                && is_pure_kanji_name_span(&tokens[j].0.surface)
            {
                merged_surf.push_str(&tokens[j].0.surface);
                j += 1;
            }
            out.push((
                make_proper_or_unknown_token(
                    merged_surf,
                    "名詞",
                    "固有名詞",
                    None,
                    "固有名詞・未知語（推測読みを行わず要確認へ分離）",
                ),
                false,
            ));
            i = j;
            continue;
        }

        out.push(tokens[i].clone());
        i += 1;
    }

    out
}

// 各トークンに要注意語オーバーレイ（🟡複数読み・難読 ／ 🔵アクセント迷い）を付与する。インラインルビ指定語は保護する
fn apply_hazard_overlay(
    dict: &Tier1Dictionary,
    tokens: Vec<(AnalyzedToken, bool)>,
) -> Vec<AnalyzedToken> {
    let mut result = Vec::with_capacity(tokens.len());
    for (mut tok, is_ruby) in tokens {
        if is_ruby || tok.is_unknown_or_proper {
            result.push(tok);
            continue;
        }

        let direct = dict.lookup_hazard(&tok.surface);
        let fallback_verb = if direct.is_none() && tok.pos1 == "動詞" {
            if tok.surface.starts_with('貼') {
                dict.lookup_hazard("貼る")
            } else if tok.surface.starts_with('張') {
                dict.lookup_hazard("張る")
            } else {
                None
            }
        } else {
            None
        };

        if let Some(hz) = direct.or(fallback_verb) {
            let allow_override =
                direct.is_some() && (hz.flags_mask & FLAG_OVERRIDE_DEFAULT) != 0;
            attach_hazard_to_token(&mut tok, hz, allow_override);
        }
        result.push(tok);
    }
    result
}

// HazardRecord のフラグと候補リストをトークンへ付与する。Viterbi が文脈選択した読みは原則維持し、放送優先強制フラグ時のみ第1候補へ揃える
fn attach_hazard_to_token(tok: &mut AnalyzedToken, hz: &HazardRecord, force_override: bool) {
    let mut flags = Vec::new();
    if (hz.flags_mask & FLAG_MULTIPLE_OR_RARE_READING) != 0 {
        flags.push(ReviewFlag::MultipleOrRareReading);
    }
    if (hz.flags_mask & FLAG_CONFUSABLE_ACCENT) != 0 {
        flags.push(ReviewFlag::ConfusableAccent);
    }
    tok.review_flag = flags.first().copied();
    tok.review_flags = flags;
    tok.review_note = Some(hz.note.clone());

    let mut built_candidates = Vec::with_capacity(hz.candidates.len());
    for c in &hz.candidates {
        let rc = recompute_accent_phrase(&c.reading_hiragana, c.accent_nucleus);
        built_candidates.push(ReadingAccentCandidate {
            reading_hiragana: rc.reading_hiragana,
            reading_katakana: rc.reading_katakana,
            accent_nucleus: rc.accent_nucleus,
            mora_count: rc.mora_count,
            moras: rc.moras,
            pitch_pattern: rc.pitch_pattern,
            pitch_string: rc.pitch_string,
            accented_kana: rc.accented_kana,
            label: c.label.clone(),
        });
    }

    if force_override {
        if let Some(first) = built_candidates.first() {
            tok.reading_hiragana = Some(first.reading_hiragana.clone());
            tok.reading_katakana = Some(first.reading_katakana.clone());
            tok.accent_nucleus = Some(first.accent_nucleus);
            tok.mora_count = first.mora_count;
            tok.moras = first.moras.clone();
        }
    }

    tok.candidates = built_candidates;
}
