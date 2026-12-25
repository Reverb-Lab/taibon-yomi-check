// hazards.rs — 声優・ナレーター実務で誤読やアクセント迷いが起きやすい要注意語リストと、辞書からの自動抽出ルールを管理するモジュール
// 料理の下ごしらえで「小骨が残りやすい魚」にあらかじめ目印のシールを貼っておく役割を担います。

use std::collections::BTreeMap;

/// 注意フラグのビットマスク定数：複数読み・難読語（🟡）を表す1ビット目のスイッチ
pub const FLAG_MULTIPLE_OR_RARE_READING: u8 = 0b0000_0001;
/// 注意フラグのビットマスク定数：アクセント迷い語・同音異義対立語（🔵）を表す2ビット目のスイッチ
pub const FLAG_CONFUSABLE_ACCENT: u8 = 0b0000_0010;
/// 注意フラグのビットマスク定数：Viterbi の品詞選択によらず放送優先読み（第1候補）へ初期値を強制上書きするスイッチ
pub const FLAG_OVERRIDE_DEFAULT: u8 = 0b0000_0100;

/// 候補1件分の読み・アクセント核（声の高さが下がる位置）・補足ラベルを保持する構造体
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HazardCandidateSpec {
    pub reading_hiragana: String,
    pub accent_nucleus: u8,
    pub label: String,
}

/// 1つの要注意語に対するフラグ・解説メモ・候補一覧をまとめた設計図
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HazardSpec {
    pub surface: String,
    pub flags_mask: u8,
    pub note: String,
    pub candidates: Vec<HazardCandidateSpec>,
}

/// NAIST-JDIC 単体では「数字＋助数詞」に分割されてしまい熟字訓が落ちやすい暦日・人数語彙の補完レコード
#[derive(Debug, Clone)]
pub struct SupplementalLexEntry {
    pub surface: &'static str,
    pub left_id: u16,
    pub right_id: u16,
    pub wcost: i32,
    pub pos1: &'static str,
    pub pos2: &'static str,
    pub pos3: &'static str,
    pub cform: &'static str,
    pub reading_katakana: &'static str,
    pub accent_nucleus: u8,
    pub chain_rule: &'static str,
}

// 熟字訓の日付語（「一日＝ついたち」「二十日＝はつか」など）を辞書へ補う一覧を返す。引数なし → 戻り値: 補完エントリの配列
pub fn supplemental_calendar_entries() -> Vec<SupplementalLexEntry> {
    // カレンダーの特別な読み方を、バラバラの数字と助数詞に分解されないよう NAIST-JDIC の「二日(cost=49)」と同条件で登録する工程
    vec![
        SupplementalLexEntry {
            surface: "一日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ツイタチ",
            accent_nucleus: 4,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "一日",
            left_id: 1345,
            right_id: 1345,
            wcost: 150,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "イチニチ",
            accent_nucleus: 4,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "三日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ミッカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "四日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ヨッカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "五日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "イツカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "六日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ムイカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "七日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ナノカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "八日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ヨウカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "九日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ココノカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "十日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "トオカ",
            accent_nucleus: 0,
            chain_rule: "C1",
        },
        SupplementalLexEntry {
            surface: "十四日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ジュウヨッカ",
            accent_nucleus: 3,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "二十日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ハツカ",
            accent_nucleus: 0,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "二十四日",
            left_id: 1345,
            right_id: 1345,
            wcost: 49,
            pos1: "名詞",
            pos2: "副詞可能",
            pos3: "*",
            cform: "*",
            reading_katakana: "ニジュウヨッカ",
            accent_nucleus: 4,
            chain_rule: "C2",
        },
        SupplementalLexEntry {
            surface: "〆切",
            left_id: 1345,
            right_id: 1345,
            wcost: 3800,
            pos1: "名詞",
            pos2: "一般",
            pos3: "*",
            cform: "*",
            reading_katakana: "シメキリ",
            accent_nucleus: 0,
            chain_rule: "C3",
        },
        SupplementalLexEntry {
            surface: "〆切り",
            left_id: 1345,
            right_id: 1345,
            wcost: 3800,
            pos1: "名詞",
            pos2: "一般",
            pos3: "*",
            cform: "*",
            reading_katakana: "シメキリ",
            accent_nucleus: 0,
            chain_rule: "C3",
        },
        SupplementalLexEntry {
            surface: "ヶ月",
            left_id: 1360,
            right_id: 1360,
            wcost: 3200,
            pos1: "名詞",
            pos2: "接尾",
            pos3: "助数詞",
            cform: "*",
            reading_katakana: "カゲツ",
            accent_nucleus: 1,
            chain_rule: "C3",
        },
        SupplementalLexEntry {
            surface: "ヵ月",
            left_id: 1360,
            right_id: 1360,
            wcost: 3200,
            pos1: "名詞",
            pos2: "接尾",
            pos3: "助数詞",
            cform: "*",
            reading_katakana: "カゲツ",
            accent_nucleus: 1,
            chain_rule: "C3",
        },
        SupplementalLexEntry {
            surface: "ヶ所",
            left_id: 1360,
            right_id: 1360,
            wcost: 3400,
            pos1: "名詞",
            pos2: "接尾",
            pos3: "助数詞",
            cform: "*",
            reading_katakana: "カショ",
            accent_nucleus: 1,
            chain_rule: "C3",
        },
        SupplementalLexEntry {
            surface: "ヵ所",
            left_id: 1360,
            right_id: 1360,
            wcost: 3400,
            pos1: "名詞",
            pos2: "接尾",
            pos3: "助数詞",
            cform: "*",
            reading_katakana: "カショ",
            accent_nucleus: 1,
            chain_rule: "C3",
        },
    ]
}

// 短い記述から要注意エントリ1件を組み立てる補助関数。surface: 表記, flags: ビットフラグ, note: 注意メモ, cands: 候補タプル配列 → 戻り値: HazardSpec
fn entry(
    surface: &str,
    flags_mask: u8,
    note: &str,
    cands: &[(&str, u8, &str)],
) -> HazardSpec {
    // 収録現場の台本チェック表に1行分の付箋データを書き込む工程
    HazardSpec {
        surface: surface.to_string(),
        flags_mask,
        note: note.to_string(),
        candidates: cands
            .iter()
            .map(|(r, acc, lbl)| HazardCandidateSpec {
                reading_hiragana: (*r).to_string(),
                accent_nucleus: *acc,
                label: (*lbl).to_string(),
            })
            .collect(),
    }
}

// 声優・ナレーター実務で頻出する厳選要注意語リストを生成する。引数なし → 戻り値: 表記をキーにした BTreeMap（整列済み辞書マップ）
pub fn curated_voice_actor_hazards() -> BTreeMap<String, HazardSpec> {
    let r = FLAG_MULTIPLE_OR_RARE_READING;
    let ro = FLAG_MULTIPLE_OR_RARE_READING | FLAG_OVERRIDE_DEFAULT;
    let a = FLAG_CONFUSABLE_ACCENT;
    let ra = r | a;

    // 放送・ナレーション現場で実際にリテイク原因になりやすい語を厳選して並べる（ベテラン音響監督のチェックリストに相当）
    let specs = vec![
        entry("早急", ro, "伝統的放送読みは「さっきゅう」、現代慣用は「そうきゅう」", &[
            ("さっきゅう", 0, "伝統・放送優先"),
            ("そうきゅう", 0, "慣用許容"),
        ]),
        entry("重複", ro, "伝統的標準は「ちょうふく」、慣用「じゅうふく」", &[
            ("ちょうふく", 0, "伝統・放送標準"),
            ("じゅうふく", 0, "慣用"),
        ]),
        entry("代替", r, "標準は「だいたい」（「だいがえ」誤読に注意）", &[
            ("だいたい", 0, "標準"),
            ("だいがえ", 0, "俗用注意"),
        ]),
        entry("割愛", r, "「かつあい」（惜しみつつ省く意・難読注意）", &[
            ("かつあい", 0, "標準"),
        ]),
        entry("橋", a, "尾高型[2]（「橋が」＝低高・低）。端[0]・箸[1]と対立", &[
            ("はし", 2, "橋（尾高：はし＼が）"),
            ("はし", 0, "端（平板：はしが￣）対照"),
            ("はし", 1, "箸（頭高：は＼しが）対照"),
        ]),
        entry("端", ra, "平板型[0]（「端が」＝低高・高）。「はじ」「たん」別読みも注意", &[
            ("はし", 0, "端（平板：はしが￣）"),
            ("はじ", 0, "端（口語：はじ）"),
            ("たん", 1, "端（発端など）"),
        ]),
        entry("箸", a, "頭高型[1]（「箸が」＝高低・低）。橋[2]・端[0]と対立", &[
            ("はし", 1, "箸（頭高：は＼しが）"),
            ("はし", 2, "橋（尾高：はし＼が）対照"),
        ]),
        entry("雨", a, "頭高型[1]（「雨が」＝高低・低）。飴[0]と対立", &[
            ("あめ", 1, "雨（頭高：あ＼めが）"),
            ("あま", 1, "雨（複合語頭）"),
        ]),
        entry("飴", a, "平板型[0]（「飴が」＝低高・高）。雨[1]と対立", &[
            ("あめ", 0, "飴（平板：あめが￣）"),
        ]),
        entry("貼付", r, "伝統標準「ちょうふ」、和語「はりつけ」（添付＝てんぷ混同注意）", &[
            ("ちょうふ", 1, "伝統標準"),
            ("はりつけ", 0, "和語読み"),
        ]),
        entry("建立", r, "寺院建築等は「こんりゅう」、一般設立と区別", &[
            ("こんりゅう", 0, "仏教・寺院標準"),
            ("けんりつ", 0, "一般語読み"),
        ]),
        entry("相殺", r, "標準は「そうさい」（「そうさつ」誤読頻出）", &[
            ("そうさい", 0, "標準"),
        ]),
        entry("踏襲", r, "標準は「とうしゅう」（「ふしゅう」誤読注意）", &[
            ("とうしゅう", 0, "標準"),
        ]),
        entry("一段落", ro, "標準は「ひとだんらく」（「いちだんらく」誤読頻出）", &[
            ("ひとだんらく", 3, "標準"),
            ("いちだんらく", 3, "俗用注意"),
        ]),
        entry("依存", r, "伝統放送読み「いそん」、現代許容「いぞん」", &[
            ("いそん", 0, "伝統・放送優先"),
            ("いぞん", 0, "現代許容"),
        ]),
        entry("間髪", r, "「間髪を容れず」伝統は「かんはつ」、慣用「かんぱつ」", &[
            ("かんはつ", 1, "伝統標準"),
            ("かんぱつ", 1, "慣用"),
        ]),
        entry("出納", r, "「すいとう」（会計・実務難読語）", &[
            ("すいとう", 0, "標準"),
        ]),
        entry("暫定", r, "「ざんてい」（濁音・意味確認）", &[
            ("ざんてい", 0, "標準"),
        ]),
        entry("頒布", r, "標準は「はんぷ」（「ひんぷ」誤読注意）", &[
            ("はんぷ", 1, "頭高[1]"),
            ("はんぷ", 0, "平板許容[0]"),
        ]),
        entry("貼る", a, "平板型[0]。「張る」と同音・活用形（貼った[1]）の核移動に注意", &[
            ("はる", 0, "平板（はる￣）"),
        ]),
        entry("張る", a, "平板型[0]。「貼る」と同音・文脈アクセント確認", &[
            ("はる", 0, "平板（はる￣）"),
        ]),
        entry("汎用", r, "標準は「はんよう」（凡庸＝ぼんよう誤読頻出）", &[
            ("はんよう", 0, "標準"),
        ]),
        entry("固執", r, "現代標準「こしつ」、伝統読み「こしゅう」", &[
            ("こしつ", 0, "現代標準"),
            ("こしゅう", 0, "伝統読み"),
        ]),
        entry("世論", r, "「せろん」「よろん」両読み可（番組・作品内の統一確認）", &[
            ("せろん", 1, "せ＼ろん"),
            ("よろん", 1, "よ＼ろん"),
        ]),
        entry("御意", ra, "時代劇頻出語「ぎょい」（頭高[1]標準）", &[
            ("ぎょい", 1, "頭高（ぎょ＼い）"),
            ("ぎょい", 0, "平板"),
        ]),
        entry("殊更", ra, "難読副詞「ことさら」（平板[0]／中高[2]揺れ）", &[
            ("ことさら", 0, "平板"),
            ("ことさら", 2, "中高（こと＼さら）"),
        ]),
        entry("何卒", ra, "難読副詞「なにとぞ」（平板[0]／頭高[1]揺れ）", &[
            ("なにとぞ", 0, "平板"),
            ("なにとぞ", 1, "頭高（な＼にとぞ）"),
        ]),
        entry("悉く", r, "難読副詞「ことごとく」[3]", &[
            ("ことごとく", 3, "中高（ことご＼とく）"),
        ]),
        entry("恰も", ra, "難読副詞「あたかも」（[2]／[1]揺れ）", &[
            ("あたかも", 2, "あた＼かも"),
            ("あたかも", 1, "あ＼たかも"),
        ]),
        entry("頗る", ra, "難読副詞「すこぶる」（[3]／[0]揺れ）", &[
            ("すこぶる", 3, "すこぶ＼る"),
            ("すこぶる", 0, "平板"),
        ]),
        entry("生業", r, "和語「なりわい」、漢語「せいぎょう」文脈確認", &[
            ("なりわい", 0, "和語標準"),
            ("せいぎょう", 0, "漢語平板"),
            ("せいぎょう", 1, "漢語頭高"),
        ]),
        entry("強か", r, "難読語「したたか」[2]（「きょうか」誤読注意）", &[
            ("したたか", 2, "した＼たか"),
        ]),
        entry("流石", r, "熟字訓「さすが」[0]", &[
            ("さすが", 0, "平板"),
        ]),
        entry("時雨", r, "熟字訓「しぐれ」[0]（漢語「じう」と区別）", &[
            ("しぐれ", 0, "標準（熟字訓）"),
            ("じう", 1, "漢語読み"),
        ]),
        entry("五月雨", r, "熟字訓「さみだれ」[0]（「さつきあめ」と区別）", &[
            ("さみだれ", 0, "標準（熟字訓）"),
            ("さつきあめ", 4, "字義読み"),
        ]),
        entry("紅葉", r, "現象・色づきは「こうよう」[0]、植物カエデは「もみじ」[1]", &[
            ("こうよう", 0, "紅葉する現象（平板）"),
            ("もみじ", 1, "植物（頭高：も＼みじ）"),
        ]),
        entry("明日", r, "口語「あした」[3]、改まり「あす」[2]/[0]、文書「みょうにち」[4]", &[
            ("あした", 3, "尾高（あした＼）"),
            ("あす", 2, "尾高（あす＼）"),
            ("みょうにち", 4, "改まり語"),
        ]),
        entry("昨日", ra, "口語「きのう」（[2]／[0]）、改まり「さくじつ」[0]", &[
            ("きのう", 2, "尾高寄り（きの＼う）"),
            ("きのう", 0, "平板"),
            ("さくじつ", 0, "改まり語"),
        ]),
        entry("今日", r, "「きょう」[1]と挨拶・現代意「こんにち」[1]の文脈切り分け", &[
            ("きょう", 1, "本日（きょ＼う）"),
            ("こんにち", 1, "現代・挨拶（こ＼んにち）"),
        ]),
        entry("一日", r, "月の第1日は「ついたち」[4]、時間量・丸1日は「いちにち」[4]", &[
            ("ついたち", 4, "暦日1日"),
            ("いちにち", 4, "1日間・終日"),
        ]),
        entry("二十日", r, "熟字訓「はつか」[0]（「にじゅうにち」との使い分け確認）", &[
            ("はつか", 0, "標準（平板）"),
            ("にじゅうにち", 4, "数値強調時"),
        ]),
        entry("雰囲気", ra, "「ふんいき」[3]（「ふいんき」発音転倒に注意）", &[
            ("ふんいき", 3, "中高（ふんい＼き）"),
        ]),
        entry("シミュレーション", a, "外来語核位置[4]または[3]（「シュミレーション」言い間違い注意）", &[
            ("しみゅれーしょん", 4, "標準（しみゅれー＼しょん）"),
            ("しみゅれーしょん", 3, "許容（しみゅれ＼ーしょん）"),
        ]),
        entry("コラボレーション", a, "外来語核位置[5]または[4]", &[
            ("こらぼれーしょん", 5, "標準（こらぼれー＼しょん）"),
            ("こらぼれーしょん", 4, "許容（こらぼれ＼ーしょん）"),
        ]),
        entry("施行", r, "一般法律は「しこう」、仏事・旧慣用は「せこう」", &[
            ("しこう", 0, "標準"),
            ("せこう", 0, "慣用（施工と同音注意）"),
        ]),
        entry("花", a, "尾高型[2]（「花が」＝低高・低）。鼻[0]と対立", &[
            ("はな", 2, "花（尾高：はな＼が）"),
            ("はな", 0, "鼻（平板：はなが￣）対照"),
        ]),
        entry("鼻", a, "平板型[0]（「鼻が」＝低高・高）。花[2]と対立", &[
            ("はな", 0, "鼻（平板：はなが￣）"),
        ]),
    ];

    // 検索しやすいように五十音・UTF-8順の整列マップへ詰め替える工程
    let mut map = BTreeMap::new();
    for s in specs {
        map.insert(s.surface.clone(), s);
    }
    map
}
