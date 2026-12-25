// phonology.rs — 日本語のモーラ（拍：手拍子1回分の音の単位）分割、高低ピッチ配列（H/L）、手動修正時の即時再計算を担う純関数モジュール
// 楽譜のアレンジャーのように、ひらがな・カタカナとアクセント核の位置から「どの拍を高く・低く読むか」を一瞬で描き直します。

use serde::{Deserialize, Serialize};

/// 1拍ごとの声の高さ（High＝高い音、Low＝低い音）を表す列挙型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PitchLevel {
    H,
    L,
}

/// 東京式アクセントの4分類（平板・頭高・中高・尾高）を表す列挙型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentCategory {
    /// 平板型（核＝0：1拍目から上がり、助詞が付いても下がらない）
    Heiban,
    /// 頭高型（核＝1：1拍目が高く、2拍目からすぐ下がる）
    Atamadaka,
    /// 中高型（核＝2..M-1：語中のある拍の直後で下がる）
    Nakadaka,
    /// 尾高型（核＝M：語末の拍まで高く、後ろに助詞「が」等が付くと助詞で下がる）
    Odaka,
}

/// かな文字列とアクセント核位置から計算された韻律（リズムと高低）の完全な結果データ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecomputedPhrase {
    pub reading_hiragana: String,
    pub reading_katakana: String,
    pub accent_nucleus: u8,
    pub mora_count: usize,
    pub moras: Vec<String>,
    pub pitch_pattern: Vec<PitchLevel>,
    pub pitch_string: String,
    pub accented_kana: String,
    pub accent_category: AccentCategory,
}

// カタカナをひらがなへ変換する純関数。s: 入力文字列 → 戻り値: ひらがな文字列
pub fn kata_to_hira(s: &str) -> String {
    // カタカナの文字札を、同じ音のひらがなの文字札に1枚ずつ裏返す工程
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

// ひらがなをカタカナへ変換する純関数。s: 入力文字列 → 戻り値: カタカナ文字列
pub fn hira_to_kata(s: &str) -> String {
    // ひらがなの文字札を、辞書照合しやすいカタカナの文字札へ揃える工程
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

// 前の文字と合体して1モーラ（拗音・外来語合拗音）を作る小書き文字かどうかを判定する。c: 文字 → 戻り値: 結合用小書きかななら true
fn is_combining_small_kana(c: char) -> bool {
    // 「き＋ゃ＝きゃ」「ふ＋ぁ＝ふぁ」のように、前の音におんぶして1拍になる小さい文字（っ以外）を見分けるチェック
    matches!(
        c,
        'ゃ' | 'ゅ' | 'ょ' | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'ゎ' | 'ゕ' | 'ゖ'
    )
}

// 読みとして数える有効なかな文字（ひらがな・長音記号）かどうかを判定する。c: 文字 → 戻り値: 発音対象の文字なら true
fn is_phonological_kana(c: char) -> bool {
    let u = c as u32;
    (0x3041..=0x3096).contains(&u) || u == 0x30FC
}

// かな文字列（ひらがな・カタカナ両対応）を日本語のモーラ（拍）単位の配列に分割する。kana: 読み文字列 → 戻り値: ひらがな正規化済みモーラ配列
pub fn split_moras(kana: &str) -> Vec<String> {
    // 文字列を手拍子1回分ずつのブロック（「し・みゅ・れ・ー・しょ・ん」など）に切り分ける料理の包丁工程
    let hira = kata_to_hira(kana);
    let mut moras: Vec<String> = Vec::new();

    for c in hira.chars() {
        if !is_phonological_kana(c) {
            continue;
        }
        if is_combining_small_kana(c) {
            if let Some(last) = moras.last_mut() {
                // 促音「っ」・撥音「ん」・長音「ー」の直後でなければ、前の音と合体して1モーラにする
                if !matches!(last.as_str(), "っ" | "ん" | "ー") {
                    last.push(c);
                    continue;
                }
            }
        }
        moras.push(c.to_string());
    }
    moras
}

// モーラ数とアクセント核の位置から、東京式アクセントの高低配列（H/L）を計算する。mora_count: 拍数, accent_nucleus: 核位置（0は平板） → 戻り値: H/L の配列
pub fn compute_pitch_pattern(mora_count: usize, accent_nucleus: u8) -> Vec<PitchLevel> {
    if mora_count == 0 {
        return Vec::new();
    }
    let nuc = accent_nucleus as usize;

    // 東京式アクセントの基本ルール：「1拍目と2拍目は必ず高さが変わり、一度下がったら二度と上がらない」階段を描く工程
    let mut out = Vec::with_capacity(mora_count);
    if nuc == 1 {
        // 頭高型：1拍目だけ高く（H）、2拍目以降はすべて低い（L）
        out.push(PitchLevel::H);
        for _ in 1..mora_count {
            out.push(PitchLevel::L);
        }
    } else if nuc == 0 {
        // 平板型：1拍目が低く（L）、2拍目以降は最後まで高いまま（H）
        out.push(PitchLevel::L);
        for _ in 1..mora_count {
            out.push(PitchLevel::H);
        }
    } else {
        // 中高型・尾高型：1拍目が低く（L）、2拍目から核の拍まで高く（H）、その直後から低く（L）落ちる
        let peak_end = nuc.min(mora_count);
        out.push(PitchLevel::L);
        for idx in 1..mora_count {
            if idx < peak_end {
                out.push(PitchLevel::H);
            } else {
                out.push(PitchLevel::L);
            }
        }
    }
    out
}

// モーラ数とアクセント核位置から東京式アクセントの型（平板・頭高・中高・尾高）を分類する。mora_count: 拍数, accent_nucleus: 核位置 → 戻り値: AccentCategory
pub fn classify_accent(mora_count: usize, accent_nucleus: u8) -> AccentCategory {
    let nuc = accent_nucleus as usize;
    // 声の下がり目が単語の「先頭・途中・お尻・なし」のどこにあるかで4種類のラベルを貼る工程
    if nuc == 0 {
        AccentCategory::Heiban
    } else if nuc == 1 {
        AccentCategory::Atamadaka
    } else if mora_count >= 2 && nuc >= mora_count {
        AccentCategory::Odaka
    } else {
        AccentCategory::Nakadaka
    }
}

// モーラ配列とアクセント核位置から、声優用アクセント辞典でおなじみの下がり目記号「＼」入り文字列を作る。moras: モーラ配列, accent_nucleus: 核位置 → 戻り値: 表示文字列
pub fn format_accented_kana(moras: &[String], accent_nucleus: u8) -> String {
    let nuc = accent_nucleus as usize;
    // 声の高さがガクッと下がる境目に「＼」の目印を差し込む工程（例：「はし＼が」）
    let mut out = String::new();
    for (idx, m) in moras.iter().enumerate() {
        out.push_str(m);
        if nuc > 0 && idx + 1 == nuc && nuc <= moras.len() {
            out.push('＼');
        }
    }
    out
}

// 助詞「は・へ・を」が付属語として使われる場合の発音かな（わ・え・お）へ整える補助関数。reading_hira: ふりがな, is_particle: 助詞かどうか → 戻り値: 発音用ひらがな
pub fn particle_spoken_hiragana(reading_hira: &str, is_particle: bool) -> String {
    // 助詞の「は」「へ」「を」だけを、耳で聴こえる通りの「わ」「え」「お」へ読み替える工程
    if !is_particle {
        return reading_hira.to_string();
    }
    match reading_hira {
        "は" => "わ".to_string(),
        "へ" => "え".to_string(),
        "を" => "お".to_string(),
        other => other.to_string(),
    }
}

// ユーザーが手動で「読みかな」や「アクセント核位置」を書き換えた際、即座にモーラ・H/L配列・型を再計算する純関数。reading_kana: 修正後かな, accent_nucleus: 指定核位置 → 戻り値: RecomputedPhrase
pub fn recompute_accent_phrase(reading_kana: &str, accent_nucleus: u8) -> RecomputedPhrase {
    // 画面上でかなや核の数字を1つ直した瞬間に、新しい高低グラフ用データを丸ごと作り直す工程
    let moras = split_moras(reading_kana);
    let mora_count = moras.len();
    let clamped_nuc = if mora_count == 0 {
        0
    } else {
        accent_nucleus.min(mora_count as u8)
    };
    let reading_hiragana: String = moras.concat();
    let reading_katakana = hira_to_kata(&reading_hiragana);
    let pitch_pattern = compute_pitch_pattern(mora_count, clamped_nuc);
    let pitch_string: String = pitch_pattern
        .iter()
        .map(|p| match p {
            PitchLevel::H => 'H',
            PitchLevel::L => 'L',
        })
        .collect();
    let accented_kana = format_accented_kana(&moras, clamped_nuc);
    let accent_category = classify_accent(mora_count, clamped_nuc);

    RecomputedPhrase {
        reading_hiragana,
        reading_katakana,
        accent_nucleus: clamped_nuc,
        mora_count,
        moras,
        pitch_pattern,
        pitch_string,
        accented_kana,
        accent_category,
    }
}

// 手動修正時の再計算結果を JSON（データ交換用の標準テキスト形式）で返す純関数。reading_kana: かな, accent_nucleus: 核位置 → 戻り値: JSON文字列
pub fn recompute_accent_phrase_json(reading_kana: &str, accent_nucleus: u8) -> Result<String, String> {
    let res = recompute_accent_phrase(reading_kana, accent_nucleus);
    serde_json::to_string(&res).map_err(|e| format!("JSONシリアライズ失敗: {e}"))
}
