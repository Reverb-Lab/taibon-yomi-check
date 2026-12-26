// script_parser.rs — 台本特有のインラインルビ（漢字《よみ》等）、話者ラベル・ト書き分離、踊り字（々/ゝ/ゞ）・〆・ヶ/ヵ、数詞＋助数詞音便を処理するモジュール
// 声優が台本を読む前の「下読み整理係」として、役名ラベルとセリフ本文を切り分け、指定ルビを100%守り、数字や踊り字を自然な読みへ整えます。

use crate::phonology::{kata_to_hira, split_moras};

/// 1行（または1文）から話者ラベル・ト書き判定を切り出した構造体
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedScriptSentence {
    pub original_text: String,
    pub body_text: String,
    pub speaker_label: Option<String>,
    pub is_stage_direction: bool,
}

/// 台本中に明示されたインラインルビ指定（例：`時鳥《ほととぎす》`）の固定区間情報
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForcedRubySpan {
    pub char_start: usize,
    pub char_end: usize,
    pub surface: String,
    pub reading_hiragana: String,
}

// 台本全文を改行および文末句点（「。」「！」「？」）で切り分けつつ、行頭の話者ラベルや無音ト書き行を分離する。text: 台本全文 → 戻り値: ParsedScriptSentence の配列
pub fn parse_script_sentences(text: &str) -> Vec<ParsedScriptSentence> {
    // 台本の1行ごとに「誰のセリフか」「声に出さないト書きか」を見分けて文カードに整理する工程
    let mut out = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // 行全体が括弧で囲まれている場合や「SE：」「BGM：」「ト書き：」で始まる場合は無音ト書き行と判定する
        if is_whole_line_stage_direction(trimmed) {
            out.push(ParsedScriptSentence {
                original_text: trimmed.to_string(),
                body_text: trimmed.to_string(),
                speaker_label: None,
                is_stage_direction: true,
            });
            continue;
        }

        // 行頭の「ナレーター：」「担当：」「少年A: 」などの話者ラベルを検出してセリフ本文から分離する
        let (line_speaker, dialogue_rest) = split_leading_speaker_label(trimmed);
        if dialogue_rest.is_empty() {
            out.push(ParsedScriptSentence {
                original_text: trimmed.to_string(),
                body_text: String::new(),
                speaker_label: line_speaker,
                is_stage_direction: true,
            });
            continue;
        }

        // セリフ本文を文末記号（。！？）で1文ずつに分割し、最初の文に話者ラベルを紐づける
        let sub_sentences = split_dialogue_by_punctuation(dialogue_rest);
        for (idx, sub) in sub_sentences.into_iter().enumerate() {
            let spk = if idx == 0 {
                line_speaker.clone()
            } else {
                None
            };
            let orig = if idx == 0 {
                if let Some(ref lbl) = spk {
                    format!("{lbl}：{sub}")
                } else {
                    sub.clone()
                }
            } else {
                sub.clone()
            };
            let sub_is_stage = is_whole_line_stage_direction(&sub);
            out.push(ParsedScriptSentence {
                original_text: orig,
                body_text: sub,
                speaker_label: spk,
                is_stage_direction: sub_is_stage,
            });
        }
    }

    out
}

// 行全体がト書き（括弧書きの演出指示や SE/BGM 指定）かどうかを判定する。line: トリム済み1行 → 戻り値: ト書きなら true
fn is_whole_line_stage_direction(line: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    if upper.starts_with("SE：")
        || upper.starts_with("SE:")
        || upper.starts_with("BGM：")
        || upper.starts_with("BGM:")
        || line.starts_with("ＳＥ：")
        || line.starts_with("ＢＧＭ：")
        || line.starts_with("Ｍ：")
        || line.starts_with("ト書き：")
    {
        return true;
    }

    // 開き括弧で始まり対応する閉じ括弧で行が終わっており、途中で一度も閉じていない場合のみ全体ト書きとみなす
    let pairs = [('（', '）'), ('(', ')'), ('【', '】'), ('〔', '〕')];
    for (open_c, close_c) in pairs {
        if line.starts_with(open_c) && line.ends_with(close_c) {
            let chars: Vec<char> = line.chars().collect();
            if chars.len() >= 2 {
                let mut depth = 0i32;
                let mut closed_early = false;
                for (i, &c) in chars.iter().enumerate() {
                    if c == open_c {
                        depth += 1;
                    } else if c == close_c {
                        depth -= 1;
                        if depth == 0 && i + 1 < chars.len() {
                            closed_early = true;
                            break;
                        }
                    }
                }
                if !closed_early && depth == 0 {
                    return true;
                }
            }
        }
    }
    false
}

// 行頭から「話者名：セリフ」を切り離す。URL（「https://...」）や時刻（「10:30」）は誤分離しない。line: 1行 → 戻り値: (話者名, 残り本文)
fn split_leading_speaker_label(line: &str) -> (Option<String>, &str) {
    // 全角コロン「：」または半角コロン＋空白「: 」を探す工程
    let colon_match = line
        .find('：')
        .map(|pos| (pos, '：'.len_utf8()))
        .or_else(|| line.find(": ").map(|pos| (pos, 2)));

    let Some((pos, sep_len)) = colon_match else {
        return (None, line);
    };

    let candidate = line[..pos].trim();
    let rest = line[pos + sep_len..].trim();
    let char_count = candidate.chars().count();

    if char_count == 0 || char_count > 14 || rest.is_empty() {
        return (None, line);
    }

    // URLスキーム・見出し語（例・注・第N条等）・純数字・句読点やカギ括弧を含む文字列は話者名ではないので除外する
    let lower = candidate.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "http" | "https" | "mailto" | "tel" | "note" | "注" | "例" | "参考" | "日時" | "場所" | "結果" | "目的" | "対象" | "理由" | "条件"
    ) || (candidate.starts_with('第')
        && (candidate.ends_with('条') || candidate.ends_with('章') || candidate.ends_with('項')))
    {
        return (None, line);
    }
    if candidate
        .chars()
        .all(|c| c.is_ascii_digit() || ('０'..='９').contains(&c))
    {
        return (None, line);
    }
    if candidate.chars().any(|c| {
        matches!(
            c,
            '。' | '、' | '！' | '？' | '!' | '?' | '「' | '」' | '『' | '』' | '/' | '／'
        )
    }) {
        return (None, line);
    }

    (Some(candidate.to_string()), rest)
}

// セリフ文字列を句点・感嘆符・疑問符で文リストへ切り分ける（カギ括弧閉じ「」が直後に続く場合は一緒に含める）。text: 本文 → 戻り値: 文配列
fn split_dialogue_by_punctuation(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut sentences = Vec::new();
    let mut buf = String::new();
    let mut ruby_depth = 0usize;

    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        buf.push(ch);
        if matches!(ch, '《' | '［') {
            ruby_depth += 1;
        } else if matches!(ch, '》' | '］') {
            ruby_depth = ruby_depth.saturating_sub(1);
        }

        if ruby_depth == 0 && matches!(ch, '。' | '！' | '？' | '!' | '?') {
            while i + 1 < chars.len() && matches!(chars[i + 1], '」' | '』' | '）' | ')') {
                i += 1;
                buf.push(chars[i]);
            }
            let s = buf.trim().to_string();
            if !s.is_empty() {
                sentences.push(s);
            }
            buf.clear();
        }
        i += 1;
    }

    if !buf.trim().is_empty() {
        sentences.push(buf.trim().to_string());
    }
    sentences
}

// ルビ括弧内の文字列が「純粋な日本語よみがな（ひらがな・カタカナ・長音）」のみで構成されているか判定する。s: 括弧内文字列 → 戻り値: 純かななら true
fn is_pure_ruby_kana(s: &str) -> bool {
    !s.is_empty()
        && s.chars().count() <= 32
        && s.chars().all(|c| {
            let u = c as u32;
            (0x3041..=0x3096).contains(&u)
                || (0x30A1..=0x30FA).contains(&u)
                || u == 0x30FC
        })
}

// 未知語分類とルビ親字の検出で同じ漢字範囲を使う。
pub(crate) fn is_kanji_like(c: char) -> bool {
    let u = c as u32;
    matches!(c, '々' | '〆' | 'ヶ' | 'ヵ' | '〇')
        || (0x2E80..=0x2FD5).contains(&u)
        || (0x3400..=0x4DBF).contains(&u)
        || (0x4E00..=0x9FFF).contains(&u)
        || (0xF900..=0xFA6A).contains(&u)
        || matches!(
            u,
            0x20000..=0x2A6DF | 0x2A700..=0x2EE5F | 0x2F800..=0x2FA1F | 0x30000..=0x3347F
        )
}

// 文中のインラインルビ（`漢字《よみ》`, `｜漢字の句《よみ》`, `漢字［よみ］`, `漢字[よみ]`）を抽出し、ルビ除去済み文字列と固定ルビ区間配列を返す。text: 文 → 戻り値: (プレーン文, 固定ルビ配列)
pub fn extract_inline_ruby(text: &str) -> (String, Vec<ForcedRubySpan>) {
    // 台本に書かれた《よみ》や［よみ］の指定を見つけ、AIの推測より100%優先するロック付き区間へ変換する工程
    let chars: Vec<char> = text.chars().collect();
    let mut out_chars: Vec<char> = Vec::with_capacity(chars.len());
    let mut spans: Vec<ForcedRubySpan> = Vec::new();
    let mut pipe_anchor: Option<usize> = None;

    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if matches!(ch, '｜' | '|') {
            // 直後にルビ閉じが来るか先読みし、ルビ用パイプなら親字開始マークとして記録する
            if has_upcoming_ruby_bracket(&chars[i + 1..]) {
                pipe_anchor = Some(out_chars.len());
                i += 1;
                continue;
            }
        }

        let close_opt = match ch {
            '《' => Some('》'),
            '［' => Some('］'),
            '[' => Some(']'),
            _ => None,
        };

        if let Some(close_ch) = close_opt {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == close_ch) {
                let ruby_raw: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                if is_pure_ruby_kana(&ruby_raw) && !out_chars.is_empty() {
                    let base_end = out_chars.len();
                    let base_start = if let Some(anchor) = pipe_anchor.take() {
                        anchor.min(base_end)
                    } else {
                        find_implicit_ruby_base_start(&out_chars)
                    };
                    if base_start < base_end {
                        let surface: String = out_chars[base_start..base_end].iter().collect();
                        let reading_hiragana = kata_to_hira(&ruby_raw);
                        spans.push(ForcedRubySpan {
                            char_start: base_start,
                            char_end: base_end,
                            surface,
                            reading_hiragana,
                        });
                        i += rel_end + 2;
                        continue;
                    }
                }
            }
        }

        out_chars.push(ch);
        i += 1;
    }

    (out_chars.into_iter().collect(), spans)
}

// パイプ記号の後ろ近い範囲に有効なルビ括弧があるか先読み確認する補助関数。slice: 残り文字スライス → 戻り値: あれば true
fn has_upcoming_ruby_bracket(slice: &[char]) -> bool {
    for (idx, &c) in slice.iter().take(24).enumerate() {
        let close_opt = match c {
            '《' => Some('》'),
            '［' => Some('］'),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(cl) = close_opt {
            if idx > 0 {
                if let Some(rel) = slice[idx + 1..].iter().position(|&x| x == cl) {
                    let inside: String = slice[idx + 1..idx + 1 + rel].iter().collect();
                    return is_pure_ruby_kana(&inside);
                }
            }
            return false;
        }
        if matches!(c, '。' | '、' | '\n') {
            return false;
        }
    }
    false
}

// パイプ記号が無い場合に、ルビ括弧の直前にある連続漢字（または連続英数字/カタカナ語）の開始位置を逆向きに探す。out_chars: 出力済み文字配列 → 戻り値: 開始インデックス
fn find_implicit_ruby_base_start(out_chars: &[char]) -> usize {
    let n = out_chars.len();
    if n == 0 {
        return 0;
    }
    let last = out_chars[n - 1];
    let mut k = n - 1;
    if is_kanji_like(last) {
        while k > 0 && is_kanji_like(out_chars[k - 1]) {
            k -= 1;
        }
    } else if last.is_ascii_alphanumeric() || ('Ａ'..='ｚ').contains(&last) {
        while k > 0
            && (out_chars[k - 1].is_ascii_alphanumeric()
                || ('Ａ'..='ｚ').contains(&out_chars[k - 1]))
        {
            k -= 1;
        }
    } else {
        let u = last as u32;
        if (0x30A1..=0x30FF).contains(&u) {
            while k > 0 && (0x30A1..=0x30FF).contains(&(out_chars[k - 1] as u32)) {
                k -= 1;
            }
        }
    }
    k
}

// アラビア数字文字列（全角・半角・カンマ・小数対応）を自然な日本語の読みひらがなと整数値（整数の場合）へ変換する。s: 数字表記 → 戻り値: Option<(ひらがな読み, Option<u64>)>
pub fn verbalize_arabic_number(s: &str) -> Option<(String, Option<u64>)> {
    // 「1,200」や「3.5」などの数字を、日本語のアナウンサーが読む通りのかな（「せんにひゃく」「さんてんご」）へ変換する工程
    let mut normalized = String::with_capacity(s.len());
    for c in s.chars() {
        if c == ',' || c == '，' {
            continue;
        } else if ('０'..='９').contains(&c) {
            let d = (c as u32) - ('０' as u32);
            normalized.push(char::from_u32(('0' as u32) + d).unwrap());
        } else if c == '．' {
            normalized.push('.');
        } else if c.is_ascii_digit() || c == '.' {
            normalized.push(c);
        } else {
            return None;
        }
    }
    if normalized.is_empty() || normalized == "." {
        return None;
    }

    if let Some((int_part, frac_part)) = normalized.split_once('.') {
        if frac_part.contains('.') || int_part.is_empty() || frac_part.is_empty() {
            return None;
        }
        let int_val: u64 = int_part.parse().ok()?;
        let mut out = integer_to_hiragana(int_val);
        out.push_str("てん");
        for fc in frac_part.chars() {
            out.push_str(match fc {
                '0' => "れい",
                '1' => "いち",
                '2' => "に",
                '3' => "さん",
                '4' => "よん",
                '5' => "ご",
                '6' => "ろく",
                '7' => "なな",
                '8' => "はち",
                '9' => "きゅう",
                _ => return None,
            });
        }
        return Some((out, None));
    }

    // 先頭が '0' で複数桁（例：「0120」）なら桁読みにする
    if normalized.len() > 1 && normalized.starts_with('0') {
        let mut out = String::new();
        for dc in normalized.chars() {
            out.push_str(match dc {
                '0' => "ぜろ",
                '1' => "いち",
                '2' => "に",
                '3' => "さん",
                '4' => "よん",
                '5' => "ご",
                '6' => "ろく",
                '7' => "なな",
                '8' => "はち",
                '9' => "きゅう",
                _ => return None,
            });
        }
        return Some((out, None));
    }

    let val: u64 = normalized.parse().ok()?;
    Some((integer_to_hiragana(val), Some(val)))
}

// 0〜9999兆までの非負整数を日本語の音便（「さんびゃく」「はっぴゃく」「はっせん」「いっちょう」等）通りにひらがな化する。val: 整数 → 戻り値: ひらがな文字列
pub fn integer_to_hiragana(val: u64) -> String {
    if val == 0 {
        return "ぜろ".to_string();
    }
    let units = [
        (1_000_000_000_000u64, "ちょう"),
        (100_000_000u64, "おく"),
        (10_000u64, "まん"),
        (1u64, ""),
    ];
    let mut rem = val;
    let mut out = String::new();

    for (unit_val, unit_name) in units {
        if rem >= unit_val {
            let chunk = (rem / unit_val) as u16;
            rem %= unit_val;
            if unit_val == 1_000_000_000_000 && chunk % 10 == 1 && chunk % 100 != 11 {
                let prefix = four_digit_to_hiragana(chunk / 10 * 10);
                out.push_str(&prefix);
                out.push_str("いっちょう");
                continue;
            }
            if unit_val == 1_000_000_000_000 && chunk == 10 {
                out.push_str("じゅっちょう");
                continue;
            }
            out.push_str(&four_digit_to_hiragana(chunk));
            out.push_str(unit_name);
        }
    }
    out
}

// 1〜9999 の4桁ブロックを日本語の音便通りにひらがな化する補助関数。n: 0..=9999 → 戻り値: ひらがな
fn four_digit_to_hiragana(n: u16) -> String {
    let mut out = String::new();
    let sen = n / 1000;
    let hyaku = (n % 1000) / 100;
    let juu = (n % 100) / 10;
    let ichi = n % 10;

    match sen {
        0 => {}
        1 => out.push_str("せん"),
        3 => out.push_str("さんぜん"),
        8 => out.push_str("はっせん"),
        d => {
            out.push_str(digit_hira(d));
            out.push_str("せん");
        }
    }
    match hyaku {
        0 => {}
        1 => out.push_str("ひゃく"),
        3 => out.push_str("さんびゃく"),
        6 => out.push_str("ろっぴゃく"),
        8 => out.push_str("はっぴゃく"),
        d => {
            out.push_str(digit_hira(d));
            out.push_str("ひゃく");
        }
    }
    match juu {
        0 => {}
        1 => out.push_str("じゅう"),
        d => {
            out.push_str(digit_hira(d));
            out.push_str("じゅう");
        }
    }
    if ichi > 0 {
        out.push_str(digit_hira(ichi));
    }
    out
}

// 1〜9 の基本1桁数字のひらがな読みを返す。d: 1..=9 → 戻り値: ひらがなスライス
fn digit_hira(d: u16) -> &'static str {
    match d {
        1 => "いち",
        2 => "に",
        3 => "さん",
        4 => "よん",
        5 => "ご",
        6 => "ろく",
        7 => "なな",
        8 => "はち",
        9 => "きゅう",
        _ => "",
    }
}

// 漢数字またはアラビア数字の表層から整数値を解釈する（数詞＋助数詞の音便適用用）。s: 数詞表記 → 戻り値: Option<u64>
pub fn parse_numeral_value(s: &str) -> Option<u64> {
    if let Some((_, Some(v))) = verbalize_arabic_number(s) {
        return Some(v);
    }
    // 漢数字（一〜九、十、百、千）の合成計算
    let mut total = 0u64;
    let mut cur = 0u64;
    for c in s.chars() {
        match c {
            '零' | '〇' => {}
            '一' => cur = 1,
            '二' => cur = 2,
            '三' => cur = 3,
            '四' => cur = 4,
            '五' => cur = 5,
            '六' => cur = 6,
            '七' => cur = 7,
            '八' => cur = 8,
            '九' => cur = 9,
            '十' => {
                total += cur.max(1) * 10;
                cur = 0;
            }
            '百' => {
                total += cur.max(1) * 100;
                cur = 0;
            }
            '千' => {
                total += cur.max(1) * 1000;
                cur = 0;
            }
            '万' => {
                total = (total + cur.max(1)) * 10_000;
                cur = 0;
            }
            _ => return None,
        }
    }
    let res = total + cur;
    if res > 0 || s == "零" || s == "〇" {
        Some(res)
    } else {
        None
    }
}

// 数詞（整数値）と直後の助数詞の組み合わせから、日本語の音便変化（「いっぽん」「さんぼん」「ふたり」「はたち」等）を適用した (数詞読み, 助数詞読み) を返す。val: 数値, counter_surf: 助数詞表記, counter_hira: 元の助数詞読み → 戻り値: Option<(新しい数詞読み, 新しい助数詞読み)>
pub fn compute_counter_euphony(
    val: u64,
    counter_surf: &str,
    counter_hira: &str,
) -> Option<(String, String)> {
    // 「1＋本＝いっぽん」「3＋本＝さんぼん」「2＋人＝ふたり」など、数字と単位がぶつかって音が変わる日本語ルールを処理する工程
    match counter_surf {
        "人" => match val {
            1 => return Some(("ひと".to_string(), "り".to_string())),
            2 => return Some(("ふた".to_string(), "り".to_string())),
            4 => return Some(("よ".to_string(), "にん".to_string())),
            v if v % 10 == 4 && v % 100 != 14 => {
                let base = integer_to_hiragana(v - 4);
                return Some((format!("{base}よ"), "にん".to_string()));
            }
            _ => return Some((integer_to_hiragana(val), "にん".to_string())),
        },
        "つ" => match val {
            1 => return Some(("ひと".to_string(), "つ".to_string())),
            2 => return Some(("ふた".to_string(), "つ".to_string())),
            3 => return Some(("みっ".to_string(), "つ".to_string())),
            4 => return Some(("よっ".to_string(), "つ".to_string())),
            5 => return Some(("いつ".to_string(), "つ".to_string())),
            6 => return Some(("むっ".to_string(), "つ".to_string())),
            7 => return Some(("なな".to_string(), "つ".to_string())),
            8 => return Some(("やっ".to_string(), "つ".to_string())),
            9 => return Some(("ここの".to_string(), "つ".to_string())),
            10 => return Some(("とお".to_string(), String::new())),
            _ => {}
        },
        "日" => match val {
            2 => return Some(("ふつ".to_string(), "か".to_string())),
            3 => return Some(("みっ".to_string(), "か".to_string())),
            4 => return Some(("よっ".to_string(), "か".to_string())),
            5 => return Some(("いつ".to_string(), "か".to_string())),
            6 => return Some(("むい".to_string(), "か".to_string())),
            7 => return Some(("なの".to_string(), "か".to_string())),
            8 => return Some(("よう".to_string(), "か".to_string())),
            9 => return Some(("ここの".to_string(), "か".to_string())),
            10 => return Some(("とお".to_string(), "か".to_string())),
            14 => return Some(("じゅうよっ".to_string(), "か".to_string())),
            20 => return Some(("はつ".to_string(), "か".to_string())),
            24 => return Some(("にじゅうよっ".to_string(), "か".to_string())),
            _ => {}
        },
        "時" => {
            if val % 10 == 4 {
                let pre = if val > 4 { integer_to_hiragana(val - 4) } else { String::new() };
                return Some((format!("{pre}よ"), "じ".to_string()));
            } else if val % 10 == 9 {
                let pre = if val > 9 { integer_to_hiragana(val - 9) } else { String::new() };
                return Some((format!("{pre}く"), "じ".to_string()));
            } else if val % 10 == 7 {
                let pre = if val > 7 { integer_to_hiragana(val - 7) } else { String::new() };
                return Some((format!("{pre}しち"), "じ".to_string()));
            }
        }
        "月" if counter_hira == "がつ" => match val {
            4 => return Some(("し".to_string(), "がつ".to_string())),
            7 => return Some(("しち".to_string(), "がつ".to_string())),
            9 => return Some(("く".to_string(), "がつ".to_string())),
            _ => {}
        },
        "歳" | "才" if val == 20 => {
            return Some(("はた".to_string(), "ち".to_string()));
        }
        "羽" => {
            return Some((integer_to_hiragana(val), "わ".to_string()));
        }
        _ => {}
    }

    if val == 0 || counter_hira.is_empty() {
        return None;
    }

    let last_digit = (val % 10) as u8;
    let is_exact_10 = val % 10 == 0 && (val / 10) % 10 > 0;
    let is_exact_100 = val % 100 == 0 && (val / 100) % 10 > 0;
    let is_exact_1000 = val % 1000 == 0 && (val / 1000) % 10 > 0;

    // 末尾数値の促音化ベース（1->いっ, 6->ろっ, 8->はっ, 10->じゅっ, 100->ひゃっ）を作る補助クロージャ
    let geminate_num = |allow_6_100: bool| -> Option<String> {
        if last_digit == 1 {
            let pre = if val > 1 { integer_to_hiragana(val - 1) } else { String::new() };
            Some(format!("{pre}いっ"))
        } else if last_digit == 8 {
            let pre = if val > 8 { integer_to_hiragana(val - 8) } else { String::new() };
            Some(format!("{pre}はっ"))
        } else if is_exact_10 {
            let pre = if val > 10 {
                let tens = (val / 10) % 10;
                let higher = val - tens * 10;
                let h_str = if higher > 0 { integer_to_hiragana(higher) } else { String::new() };
                let t_str = if tens > 1 { digit_hira(tens as u16) } else { "" };
                format!("{h_str}{t_str}")
            } else {
                String::new()
            };
            Some(format!("{pre}じゅっ"))
        } else if allow_6_100 && last_digit == 6 {
            let pre = if val > 6 { integer_to_hiragana(val - 6) } else { String::new() };
            Some(format!("{pre}ろっ"))
        } else if allow_6_100 && is_exact_100 && (val / 100) % 10 == 1 {
            let pre = if val > 100 { integer_to_hiragana(val - 100) } else { String::new() };
            Some(format!("{pre}ひゃっ"))
        } else {
            None
        }
    };

    let first_ch = counter_hira.chars().next()?;
    let rest_hira: String = counter_hira.chars().skip(1).collect();

    // は行助数詞（本・杯・匹・泊・発・分・編・歩・敗・拍 等）：半濁音(p) と 濁音(b) の変化
    if matches!(first_ch, 'は' | 'ひ' | 'ふ' | 'へ' | 'ほ') {
        let p_ch = match first_ch {
            'は' => 'ぱ',
            'ひ' => 'ぴ',
            'ふ' => 'ぷ',
            'へ' => 'ぺ',
            'ほ' => 'ぽ',
            _ => first_ch,
        };
        let b_ch = match first_ch {
            'は' => 'ば',
            'ひ' => 'び',
            'ふ' => 'ぶ',
            'へ' => 'べ',
            'ほ' => 'ぼ',
            _ => first_ch,
        };
        // 「分（ふん）」は 3・4・何 で「ぷん」（さんぷん・よんぷん）になる特別ルール
        if counter_surf == "分" && counter_hira == "ふん" {
            if let Some(g) = geminate_num(true) {
                return Some((g, format!("ぷ{rest_hira}")));
            }
            if matches!(last_digit, 3 | 4) || is_exact_1000 {
                return Some((integer_to_hiragana(val), format!("ぷ{rest_hira}")));
            }
            return Some((integer_to_hiragana(val), counter_hira.to_string()));
        }

        if let Some(g) = geminate_num(true) {
            return Some((g, format!("{p_ch}{rest_hira}")));
        }
        if last_digit == 3 || is_exact_1000 {
            return Some((integer_to_hiragana(val), format!("{b_ch}{rest_hira}")));
        }
    }

    // か行助数詞（回・階・個・箇所・ヶ月・巻・軒・件・脚・曲・課・区）：1, 6, 8, 10, 100 で促音化
    if matches!(first_ch, 'か' | 'き' | 'く' | 'け' | 'こ') {
        if let Some(g) = geminate_num(true) {
            return Some((g, counter_hira.to_string()));
        }
        if (last_digit == 3 || is_exact_1000) && matches!(counter_surf, "軒" | "階") {
            let voiced = if first_ch == 'か' { 'が' } else { 'げ' };
            return Some((integer_to_hiragana(val), format!("{voiced}{rest_hira}")));
        }
    }

    // さ行助数詞（冊・足・室・歳・才・勝・章・周・週・世紀）：1, 8, 10 で促音化
    if matches!(first_ch, 'さ' | 'し' | 'す' | 'せ' | 'そ') {
        if let Some(g) = geminate_num(false) {
            return Some((g, counter_hira.to_string()));
        }
        if (last_digit == 3 || is_exact_1000) && counter_surf == "足" {
            return Some((integer_to_hiragana(val), format!("ぞ{rest_hira}")));
        }
    }

    // た行・ち行助数詞（着・丁・町・通・対・頭・体・点・棟）：1, 8, 10 で促音化
    if matches!(first_ch, 'た' | 'ち' | 'つ' | 'て' | 'と') {
        if let Some(g) = geminate_num(false) {
            return Some((g, counter_hira.to_string()));
        }
    }

    None
}

// ひらがな1モーラを連濁（清音→濁音）へ変換する補助関数。mora: 1モーラ → 戻り値: 濁音化モーラ
pub fn voice_hiragana_mora(mora: &str) -> String {
    let mut chars = mora.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let voiced = match first {
        'か' => 'が',
        'き' => 'ぎ',
        'く' => 'ぐ',
        'け' => 'げ',
        'こ' => 'ご',
        'さ' => 'ざ',
        'し' => 'じ',
        'す' => 'ず',
        'せ' => 'ぜ',
        'そ' => 'ぞ',
        'た' => 'だ',
        'ち' => 'ぢ',
        'つ' => 'づ',
        'て' => 'で',
        'と' => 'ど',
        'は' => 'ば',
        'ひ' => 'び',
        'ふ' => 'ぶ',
        'へ' => 'べ',
        'ほ' => 'ぼ',
        other => other,
    };
    let mut out = String::new();
    out.push(voiced);
    for c in chars {
        out.push(c);
    }
    out
}

// かな踊り字（ゝ・ゞ・ヽ・ヾ）や「〆」「ヶ／ヵ」および未知の「X々」の汎用読み解決を行う。surface: 表記, prev_hira: 直前トークン読み, next_surf: 直後トークン表記, single_kanji_lookup: 1漢字読み検索関数 → 戻り値: Option<ひらがな読み>
pub fn resolve_orthographic_special<F>(
    surface: &str,
    prev_hira: Option<&str>,
    next_surf: Option<&str>,
    single_kanji_lookup: F,
) -> Option<String>
where
    F: Fn(char) -> Option<String>,
{
    match surface {
        "〆" => return Some("しめ".to_string()),
        "ヶ" | "ヵ" => {
            if let Some(ns) = next_surf {
                if ns.starts_with('関')
                    || ns.starts_with('丘')
                    || ns.starts_with('谷')
                    || ns.starts_with('崎')
                    || ns.starts_with('島')
                    || ns.starts_with('原')
                    || ns.starts_with('浜')
                    || ns.starts_with('浦')
                    || ns.starts_with('淵')
                {
                    return Some("が".to_string());
                }
            }
            return Some("か".to_string());
        }
        "ゝ" | "ヽ" => {
            if let Some(ph) = prev_hira {
                if let Some(last_m) = split_moras(ph).last() {
                    return Some(last_m.clone());
                }
            }
        }
        "ゞ" | "ヾ" => {
            if let Some(ph) = prev_hira {
                if let Some(last_m) = split_moras(ph).last() {
                    return Some(voice_hiragana_mora(last_m));
                }
            }
        }
        _ => {}
    }

    // 辞書未登録の「X々」（2文字の漢字畳語）が来た場合は、親字 X の読みを繰り返す汎用フォールバック
    let chars: Vec<char> = surface.chars().collect();
    if chars.len() == 2 && chars[1] == '々' {
        if let Some(base_hira) = single_kanji_lookup(chars[0]) {
            return Some(format!("{base_hira}{base_hira}"));
        }
    }
    if chars.len() == 1 && chars[0] == '々' {
        if let Some(ph) = prev_hira {
            if !ph.is_empty() {
                return Some(ph.to_string());
            }
        }
    }

    None
}

// 単語のカタカナ読みと品詞情報から、実際の発話カナ（長音「ー」化・四つ仮名統合・助詞「ワ/エ/オ」変換済みカタカナ）を生成する。surface: 表記, reading_kata: カタカナ読み, pos1: 品詞大分類, is_renyou: 連用形か, keep_literal_vowels: 形態素境界で長音化しない語か → 戻り値: 発音カタカナ
pub fn to_spoken_pron_katakana(
    surface: &str,
    reading_kata: &str,
    pos1: &str,
    is_renyou: bool,
    keep_literal_vowels: bool,
) -> String {
    if pos1 == "助詞" {
        match reading_kata {
            "ハ" => return "ワ".to_string(),
            "ヘ" => return "エ".to_string(),
            "ヲ" => return "オ".to_string(),
            _ => {}
        }
    }
    // 現代標準語で「言う（いう）」は「ユー」と発音される音声学規則
    if surface == "言う" && reading_kata == "イウ" {
        return "ユー".to_string();
    }

    let chars: Vec<char> = reading_kata
        .chars()
        .map(|c| match c {
            'ヂ' => 'ジ',
            'ヅ' => 'ズ',
            other => other,
        })
        .collect();
    let n = chars.len();
    let mut out = String::with_capacity(reading_kata.len());

    // 単語内部の母音連続（おう→オー、えい→エー、ちいさい→チーサイ等）を音声学ルールに沿って長音「ー」へ変換する工程
    for (i, &ch) in chars.iter().enumerate() {
        if i > 0 && !out.ends_with('ー') {
            let prev = chars[i - 1];
            let is_last = i + 1 == n;
            let prev_a = matches!(
                prev,
                'ア' | 'カ' | 'ガ' | 'サ' | 'ザ' | 'タ' | 'ダ' | 'ナ' | 'ハ' | 'バ' | 'パ' | 'マ' | 'ヤ' | 'ラ' | 'ワ' | 'ャ' | 'ヮ'
            );
            let prev_i = matches!(
                prev,
                'イ' | 'キ' | 'ギ' | 'シ' | 'ジ' | 'チ' | 'ニ' | 'ヒ' | 'ビ' | 'ピ' | 'ミ' | 'リ' | 'ィ'
            );
            let prev_u = matches!(
                prev,
                'ウ' | 'ク' | 'グ' | 'ス' | 'ズ' | 'ツ' | 'ヌ' | 'フ' | 'ブ' | 'プ' | 'ム' | 'ユ' | 'ル' | 'ヴ' | 'ゥ' | 'ュ'
            );
            let prev_e = matches!(
                prev,
                'エ' | 'ケ' | 'ゲ' | 'セ' | 'ゼ' | 'テ' | 'デ' | 'ネ' | 'ヘ' | 'ベ' | 'ペ' | 'メ' | 'レ' | 'ェ'
            );
            let prev_o = matches!(
                prev,
                'オ' | 'コ' | 'ゴ' | 'ソ' | 'ゾ' | 'ト' | 'ド' | 'ノ' | 'ホ' | 'ボ' | 'ポ' | 'モ' | 'ヨ' | 'ロ' | 'ォ' | 'ョ'
            );

            if ch == 'ア' && prev_a && !keep_literal_vowels {
                out.push('ー');
                continue;
            }
            // 動詞語尾の「イ」（例：言い＝イイの活用末）や名詞の複合境界（委員＝イイン、地位＝チイ）は長音化せず、形容詞（「美しい→ウツクシー」等）は発話長音化する
            if ch == 'イ'
                && prev_i
                && !(pos1 == "動詞" && is_last)
                && !(keep_literal_vowels && pos1 != "形容詞")
            {
                out.push('ー');
                continue;
            }
            if ch == 'ウ' && prev_u && !(pos1 == "動詞" && is_last) && !keep_literal_vowels {
                out.push('ー');
                continue;
            }
            if ((ch == 'エ' && !keep_literal_vowels) || (ch == 'イ' && pos1 != "動詞")) && prev_e {
                out.push('ー');
                continue;
            }
            if ch == 'オ' && prev_o && !keep_literal_vowels {
                out.push('ー');
                continue;
            }
            if ch == 'ウ' && prev_o {
                // 「思う（オモウ）」「追う（オウ）」など動詞終止形の語尾ウは長音化しない
                if !(pos1 == "動詞" && is_last && !is_renyou) {
                    out.push('ー');
                    continue;
                }
            }
        }
        out.push(ch);
    }

    out
}
