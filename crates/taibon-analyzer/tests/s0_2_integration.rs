// s0_2_integration.rs — 実コンパイル済み Tier 1 辞書（tier1_naist_jdic.bin）を用いた S0-2 全要件の統合検証テスト
// 固有名詞の赤信号切り分け、43種以上の難読・同形異音・アクセント迷い語検出、句結合、1000字解析速度を実測します。

use std::fs;
use std::path::PathBuf;
use std::time::Instant;
use taibon_analyzer::{recompute_accent_phrase, ReviewFlag, TaibonAnalyzer, UserDictOverlay};

// リポジトリ内の実コンパイル済み Tier 1 辞書ファイルのパスを取得する補助関数。引数なし → 戻り値: PathBuf
fn tier1_dict_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../web/pkg/tier1_naist_jdic.bin")
}

// テスト用に実バイナリ辞書から TaibonAnalyzer を初期化する補助関数。引数なし → 戻り値: TaibonAnalyzer
fn load_real_analyzer() -> TaibonAnalyzer {
    let bytes = fs::read(tier1_dict_path())
        .expect("web/pkg/tier1_naist_jdic.bin が見つかりません");
    TaibonAnalyzer::from_dict_bytes(&bytes).expect("Tier 1 辞書のロードに失敗")
}

// 固有名詞・未知語（実在名ハッシュ・創作漢字名・辞書外カタカナ名）が推測読みされず🔴要確認になることを検証するテスト
#[test]
fn test_proper_nouns_and_unknown_words_are_isolated_without_guessing() {
    let analyzer = load_real_analyzer();
    let res = analyzer.analyze_script(
        "佐藤健太さんと蒼月凪くんは新宿からアルカディア号で青葉山へ向かった。",
    );
    let toks = &res.sentences[0].tokens;

    // 漢字の固有名詞は reading_hiragana が None（推測しない）かつ ProperNounOrUnknown であることを確認
    for expected_kanji_proper in ["佐藤健太", "蒼月凪", "新宿", "青葉山"] {
        let tok = toks
            .iter()
            .find(|t| t.surface.contains(expected_kanji_proper) || expected_kanji_proper.contains(&t.surface) && t.is_unknown_or_proper)
            .unwrap_or_else(|| panic!("{expected_kanji_proper} がトークン列から見つかりません: {toks:?}"));
        assert!(
            tok.review_flags.contains(&ReviewFlag::ProperNounOrUnknown),
            "{expected_kanji_proper} が ProperNounOrUnknown になっていません: {tok:?}"
        );
        assert!(
            tok.reading_hiragana.is_none(),
            "{expected_kanji_proper} に推測読みが入ってしまっています: {tok:?}"
        );
    }

    // 辞書外のカタカナ固有名詞も ProperNounOrUnknown として切り分けられることを確認
    let kata_tok = toks
        .iter()
        .find(|t| t.surface == "アルカディア")
        .expect("アルカディアが単一未知カタカナ語として抽出されるべきです");
    assert!(
        kata_tok
            .review_flags
            .contains(&ReviewFlag::ProperNounOrUnknown)
    );
}

#[test]
fn test_supplementary_kanji_requires_review_unless_ruby_is_given() {
    let analyzer = load_real_analyzer();
    let analysis = analyzer.analyze_script("合図の紋は𠮷龘靐です。\n合図の紋は𠮷《よし》です。");
    let unmarked = &analysis.sentences[0];
    let token = unmarked
        .tokens
        .iter()
        .find(|token| token.surface.contains('𠮷'))
        .expect("補助漢字を含むトークン");
    assert!(token.review_flags.contains(&ReviewFlag::ProperNounOrUnknown));
    assert_eq!(token.reading_hiragana, None);
    assert!(unmarked.spoken_hiragana.contains("［要確認］"));
    assert!(!unmarked.spoken_hiragana.contains('𠮷'));
    assert_eq!(
        analysis.sentences[1].spoken_hiragana,
        "あいずのもんわよしです。"
    );
}

// 声優・ナレーター実務で重要な43語すべての要注意フラグ（🟡複数読み・難読／🔵アクセント迷い）と候補リストを検証するテスト
#[test]
fn test_all_voice_actor_critical_words_flagged_with_candidates() {
    let analyzer = load_real_analyzer();

    // 仕様で指定された全43語を含むテスト文群を解析し、漏れなく要注意フラグと候補が付くか検査する工程
    let test_corpus = "\
早急に代替案を精査し、重複した記述を割愛します。\
橋を渡る前に、端の席で箸を置いた。\
冷たい雨が降る午後に、甘い飴をひとつ口に含んだ。\
貼付と建立と相殺と踏襲と一段落と依存と間髪と出納と暫定と頒布を確認する。\
案内を貼る人と幕を張る人が汎用性と固執と世論を議論した。\
御意と答え、殊更に声を抑えて何卒よろしくと頭を下げ、悉く恰も頗る順調に生業を強かに守る。\
流石に時雨や五月雨や紅葉の季節は、明日も昨日も今日も一日や二十日の雰囲気でシミュレーションとコラボレーションが進む。";

    let analysis = analyzer.analyze_script(test_corpus);
    let all_tokens: Vec<_> = analysis
        .sentences
        .iter()
        .flat_map(|s| s.tokens.iter())
        .collect();

    let required_words = [
        "早急",
        "重複",
        "代替",
        "割愛",
        "橋",
        "端",
        "箸",
        "雨",
        "飴",
        "貼付",
        "建立",
        "相殺",
        "踏襲",
        "一段落",
        "依存",
        "間髪",
        "出納",
        "暫定",
        "頒布",
        "貼る",
        "張る",
        "汎用",
        "固執",
        "世論",
        "御意",
        "殊更",
        "何卒",
        "悉く",
        "恰も",
        "頗る",
        "生業",
        "強か",
        "流石",
        "時雨",
        "五月雨",
        "紅葉",
        "明日",
        "昨日",
        "今日",
        "一日",
        "二十日",
        "雰囲気",
        "シミュレーション",
        "コラボレーション",
    ];

    for word in required_words {
        let tok = all_tokens
            .iter()
            .find(|t| t.surface == word)
            .unwrap_or_else(|| panic!("要注意語「{word}」が単一トークンとして認識されませんでした"));
        let has_yellow_or_blue = tok
            .review_flags
            .contains(&ReviewFlag::MultipleOrRareReading)
            || tok.review_flags.contains(&ReviewFlag::ConfusableAccent);
        assert!(
            has_yellow_or_blue,
            "要注意語「{word}」に MultipleOrRareReading / ConfusableAccent が付いていません: {tok:?}"
        );
        assert!(
            !tok.candidates.is_empty(),
            "要注意語「{word}」の候補リストが空です"
        );
    }

    // NAIST-JDIC から自動抽出された同形異音語（例：「市場＝しじょう／いちば」）も検出されることを確認
    let auto_res = analyzer.analyze_script("市場の動向を調べる。");
    let shijou = auto_res.sentences[0]
        .tokens
        .iter()
        .find(|t| t.surface == "市場")
        .expect("市場トークンが存在すること");
    assert!(
        shijou
            .review_flags
            .contains(&ReviewFlag::MultipleOrRareReading)
    );
    assert!(shijou.candidates.len() >= 2);
}

// 助詞付き3対立（箸が[1]=HLL、橋が[2]=LHL、端が[0]=LHH）および接頭詞「お菓子が[2]=LHLL」の句結合とピッチ配列を検証するテスト
#[test]
fn test_accent_phrase_chaining_and_manual_recompute() {
    let analyzer = load_real_analyzer();
    let res = analyzer.analyze_script("箸が落ち、橋が揺れ、端が見え、お菓子が並んだ。");
    let phrases = &res.sentences[0].accent_phrases;

    let find_phrase = |surf: &str| {
        phrases
            .iter()
            .find(|p| p.surface == surf)
            .unwrap_or_else(|| panic!("アクセント句「{surf}」が見つかりません: {phrases:?}"))
    };

    let hashi_chopstick = find_phrase("箸が");
    assert_eq!(hashi_chopstick.accent_nucleus, 1);
    assert_eq!(hashi_chopstick.pitch_string, "HLL");

    let hashi_bridge = find_phrase("橋が");
    assert_eq!(hashi_bridge.accent_nucleus, 2);
    assert_eq!(hashi_bridge.pitch_string, "LHL");

    let hashi_edge = find_phrase("端が");
    assert_eq!(hashi_edge.accent_nucleus, 0);
    assert_eq!(hashi_edge.pitch_string, "LHH");

    let okashi = find_phrase("お菓子が");
    assert_eq!(okashi.accent_nucleus, 2);
    assert_eq!(okashi.pitch_string, "LHLL");

    // ユーザーが「そうきゅう[0]」→「さっきゅう[0]」や核変更を手動で行った際の即時再計算チェック
    let edited = recompute_accent_phrase("さっきゅうに", 0);
    assert_eq!(edited.mora_count, 5);
    assert_eq!(edited.pitch_string, "LHHHH");
}

// 1,000字以上の台本を5回連続で解析し、中央値・最大値ともに合格ゲート（2,000ms以下、目標100ms未満）を満たすか検証するテスト
#[test]
fn test_1000_char_script_benchmark_under_gate() {
    let analyzer = load_real_analyzer();
    let script = "案内役：静かな岸辺を歩くと、白い小舟が見えます。\n（灯りを落とす）\n".repeat(34);
    let char_count = script.chars().count();
    assert!(
        char_count >= 1000,
        "ベンチマーク台本の文字数が1000字未満です: {char_count}"
    );

    let mut elapsed_ms = Vec::with_capacity(5);
    for _ in 0..5 {
        let t0 = Instant::now();
        let json = analyzer
            .analyze_script_json(&script)
            .expect("JSON解析出力に成功すること");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(json.len() > 1000);
        elapsed_ms.push(ms);
    }

    elapsed_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median_ms = elapsed_ms[2];
    let max_ms = elapsed_ms[4];
    println!(
        "Native 1000-char ({char_count} chars) 5 runs (ms): {elapsed_ms:.3?}, median={median_ms:.3}ms, max={max_ms:.3}ms"
    );
    assert!(
        max_ms <= 2000.0,
        "解析時間が2,000msゲートを超過しました: max={max_ms:.3}ms"
    );
}

// Wave 3 追加検証：Tier 2（SudachiDict 長尾辞書）ロード、同形異音文脈分離、インラインルビ3種、話者/ト書き分離、数詞助数詞音便を検証するテスト
#[test]
fn test_wave3_tier2_longtail_inline_ruby_speaker_and_counter_euphony() {
    let mut analyzer = load_real_analyzer();
    let tier2_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../web/pkg/tier2_sudachi_longtail.bin");
    let tier2_bytes = fs::read(&tier2_path)
        .expect("web/pkg/tier2_sudachi_longtail.bin が見つかりません");
    let total_tokens = analyzer
        .load_tier2(&tier2_bytes)
        .expect("Tier 2 長尾辞書のロードに失敗");
    assert!(
        total_tokens > 600_000,
        "Tier 1+2 合計トークン数が想定より少ないです: {total_tokens}"
    );

    // 1. Sakana LongTail-TTS 象徴文4本：文脈同形異音（おとなげない vs だいにんき）と熟字訓・難読語の両立検証
    let s1 = analyzer.analyze_script("大人気ない二人が、大人気の菓子を奪い合う。");
    let h1 = &s1.sentences[0].spoken_hiragana;
    assert!(
        h1.contains("おとなげない") && h1.contains("だいにんき"),
        "大人気ない/大人気 の文脈読み分けに失敗: {h1}"
    );

    let s2 = analyzer
        .analyze_script("四面楚歌の武将は、甲冑のまま獣道を抜け、蹄の轟きを背に聞いた。");
    let h2 = &s2.sentences[0].spoken_hiragana;
    for expected in ["しめんそか", "かっちゅう", "けものみち", "ひづめ", "とどろき"] {
        assert!(
            h2.contains(expected),
            "長尾語彙「{expected}」が再現されていません: {h2}"
        );
    }

    let s3 = analyzer
        .analyze_script("村社の境内で通詞が書留を受け取り、時鳥と山茶花の絵を眺めた。");
    let h3 = &s3.sentences[0].spoken_hiragana;
    for expected in ["そんしゃ", "けいだい", "つうじ", "かきとめ", "ほととぎす", "さざんか"] {
        assert!(
            h3.contains(expected),
            "熟字訓・難読語「{expected}」が再現されていません: {h3}"
        );
    }

    let s4 = analyzer
        .analyze_script("牡丹と菊の模様が綴織され、金具には二羽の蝶がデザインされている。");
    let h4 = &s4.sentences[0].spoken_hiragana;
    for expected in ["ぼたん", "つづれおり", "かなぐ", "にわ"] {
        assert!(
            h4.contains(expected),
            "難読・助数詞「{expected}」が再現されていません: {h4}"
        );
    }

    // 2. インラインルビ3形式（《》、［］、[]）100%尊重 ＆ 話者ラベル発話除外 ＆ ト書き無音化 ＆ 数詞音便・〆切
    let script = "\
（静かな編集室）
ナレーター：蒼月院《そうげついん》の〆切［しめきり］まで1ヶ月と3本、20歳の担当が記録[きろく]を確認する。
SE：ページをめくる音";
    let parsed = analyzer.analyze_script(script);
    assert_eq!(parsed.sentences.len(), 3);
    assert!(parsed.sentences[0].is_stage_direction);
    assert_eq!(parsed.sentences[0].spoken_hiragana, "");

    let line2 = &parsed.sentences[1];
    assert_eq!(line2.speaker_label.as_deref(), Some("ナレーター"));
    assert!(!line2.spoken_hiragana.contains("なれーたー"));
    assert!(line2.spoken_hiragana.contains("そうげついん"));
    assert!(line2.spoken_hiragana.contains("しめきり"));
    assert!(line2.spoken_hiragana.contains("いっかげつ"));
    assert!(line2.spoken_hiragana.contains("さんぼん"));
    assert!(line2.spoken_hiragana.contains("はたち"));
    assert!(line2.spoken_hiragana.contains("きろく"));

    assert!(parsed.sentences[2].is_stage_direction);
    assert_eq!(parsed.sentences[2].spoken_hiragana, "");

    // 3. 回帰テスト：Tier 2 ロード後も常用動詞（降る＝ふる、降りる＝おりる、含んだ＝ふくんだ、含んでいる＝ふくんでいる）が Sudachi 非ラティス別読みで汚染されないこと
    let reg_cases = [
        ("雨が降る。", "あめがふる"),
        ("雪が降る夜。", "ゆきがふるよる"),
        ("口に含んだ。", "くちにふくんだ"),
        ("水を含んでいる。", "みずをふくんでいる"),
        ("バスを降りる。", "ばすをおりる"),
        (
            "冷たい雨が降る午後に、甘い飴をひとつ口に含んだ。",
            "つめたいあめがふるごごに、あまいあめをひとつくちにふくんだ",
        ),
    ];
    for (input, expected_sub) in reg_cases {
        let out = analyzer.analyze_script(input);
        let got = &out.sentences[0].reading_hiragana;
        assert!(
            got.contains(expected_sub),
            "Tier 1+2 常用動詞回帰失敗: input={input}, expected_sub={expected_sub}, got={got}"
        );
    }
}

// Phase 4A 追加検証：4階層ユーザー辞書オーバーレイ（固有名詞の🔴解除・指定核のアクセント句反映・インラインルビ最優先）を検証するテスト
#[test]
fn test_phase4a_user_dict_overlay_overrides_reading_accent_and_clears_proper_flag() {
    let analyzer = load_real_analyzer();
    let overlays = vec![
        UserDictOverlay {
            surface: "蒼月凪".to_string(),
            reading_hiragana: "そうげつなぎ".to_string(),
            accent_nucleus: 4,
            scope_label: "project".to_string(),
            is_proper_noun: true,
        },
        UserDictOverlay {
            surface: "早急".to_string(),
            reading_hiragana: "さっきゅう".to_string(),
            accent_nucleus: 0,
            scope_label: "client".to_string(),
            is_proper_noun: false,
        },
    ];

    // 1. ユーザー辞書オーバーレイ適用：固有名詞「蒼月凪」の🔴が解除され、指定読み・核4が spoken_hiragana と accent_phrases に反映される
    let res = analyzer.analyze_script_with_user_dict("蒼月凪が早急に連絡する。", &overlays);
    assert_eq!(res.summary.proper_or_unknown_count, 0);
    let sent = &res.sentences[0];
    assert!(sent.spoken_hiragana.contains("そうげつなぎが"));
    assert!(sent.spoken_hiragana.contains("さっきゅうに"));

    let proper_tok = sent
        .tokens
        .iter()
        .find(|t| t.surface == "蒼月凪")
        .expect("蒼月凪トークンが存在すること");
    assert_eq!(proper_tok.user_dict_scope.as_deref(), Some("project"));
    assert_eq!(proper_tok.reading_hiragana.as_deref(), Some("そうげつなぎ"));
    assert_eq!(proper_tok.accent_nucleus, Some(4));
    assert!(proper_tok.review_flags.is_empty());

    let proper_phrase = sent
        .accent_phrases
        .iter()
        .find(|p| p.surface == "蒼月凪が")
        .expect("蒼月凪がアクセント句が存在すること");
    assert_eq!(proper_phrase.accent_nucleus, 4);

    // 2. 台本インラインルビが書かれている場合はユーザー辞書よりインラインルビが100%優先される
    let ruby_res = analyzer.analyze_script_with_user_dict("蒼月凪《べつよみ》が登場する。", &overlays);
    assert!(ruby_res.sentences[0].spoken_hiragana.contains("べつよみが"));
}
