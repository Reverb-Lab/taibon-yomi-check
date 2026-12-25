// lib.rs — 2階層辞書（Tier 1 NAIST-JDIC ＋ Tier 2 SudachiDict）・台本インラインルビ・話者分離に対応した日本語台本読み＆東京式アクセント解析ライブラリ
// 台本原稿から役名ラベルとト書きを切り分け、指定ルビを100%尊重しながら「そのまま読める箇所」と「確認すべき箇所（🔴🟡🔵）」を見える化します。

pub mod accent;
pub mod dict;
pub mod phonology;
pub mod script_parser;
pub mod viterbi;
pub mod wasm;

pub use accent::{build_accent_phrases, AccentPhrase};
pub use dict::Tier1Dictionary;
pub use phonology::{
    classify_accent, compute_pitch_pattern, format_accented_kana, hira_to_kata, kata_to_hira,
    recompute_accent_phrase, recompute_accent_phrase_json, split_moras, AccentCategory,
    PitchLevel, RecomputedPhrase,
};
pub use script_parser::{
    extract_inline_ruby, parse_script_sentences, to_spoken_pron_katakana, ForcedRubySpan,
    ParsedScriptSentence,
};

use serde::{Deserialize, Serialize};
use viterbi::tokenize_and_classify_with_ruby_and_overlays;

/// 4階層ユーザー辞書（案件 > クライアント > 共通）から解決済みのオーバーレイ1件分
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDictOverlay {
    pub surface: String,
    pub reading_hiragana: String,
    pub accent_nucleus: u8,
    pub scope_label: String,
    pub is_proper_noun: bool,
}

/// 収録前の確認優先度を表す3種類の要注意フラグ
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFlag {
    /// 🔴 要確認：固有名詞・未知語（AIで当てずっぽうに読まず最初から確認対象に出す語）
    ProperNounOrUnknown,
    /// 🟡 複数読み・難読語・同形異音語（文脈や放送基準によって読みが変わる語）
    MultipleOrRareReading,
    /// 🔵 アクセント迷い語（平板・頭高・尾高などの揺れや同音異義アクセント対立語）
    ConfusableAccent,
}

/// 要注意語に添えられる読み・アクセント候補1件分のデータ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingAccentCandidate {
    pub reading_hiragana: String,
    pub reading_katakana: String,
    pub accent_nucleus: u8,
    pub mora_count: usize,
    pub moras: Vec<String>,
    pub pitch_pattern: Vec<PitchLevel>,
    pub pitch_string: String,
    pub accented_kana: String,
    pub label: String,
}

/// 形態素（意味を持つ最小の単語単位）1個分の解析結果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalyzedToken {
    pub surface: String,
    pub pos1: String,
    pub pos2: String,
    pub pos3: String,
    pub is_renyou: bool,
    #[serde(default, skip_serializing)]
    pub keep_literal_vowels: bool,
    pub reading_hiragana: Option<String>,
    pub reading_katakana: Option<String>,
    pub accent_nucleus: Option<u8>,
    pub mora_count: usize,
    pub moras: Vec<String>,
    pub chain_rule: String,
    pub is_unknown_or_proper: bool,
    pub wcost_q: i32,
    pub review_flag: Option<ReviewFlag>,
    pub review_flags: Vec<ReviewFlag>,
    pub review_note: Option<String>,
    pub candidates: Vec<ReadingAccentCandidate>,
    /// ユーザー4階層辞書オーバーレイが適用された場合のスコープ識別名（未適用時は JSON 出力省略で完全後方互換）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_dict_scope: Option<String>,
}

/// 台本内の1文（または改行区切り1行）ごとの解析結果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentenceAnalysis {
    pub sentence_index: usize,
    pub original_text: String,
    /// 分離された行頭の話者ラベル（例：`Some("ナレーター")`）。発話音声には含めない
    pub speaker_label: Option<String>,
    /// 行全体がト書き（`（…）` や `SE：` 等）であり音声読み上げ対象外かどうか
    pub is_stage_direction: bool,
    pub reading_hiragana: String,
    /// TTS / Web Speech API にそのまま渡すセリフ本文の発話用ひらがな（話者名・無音ト書き除外済み）
    pub spoken_hiragana: String,
    /// 長音「ー」化・助詞「ワ/エ/オ」変換済みの音声学カタカナ発音列
    pub spoken_pron_katakana: String,
    pub tokens: Vec<AnalyzedToken>,
    pub accent_phrases: Vec<AccentPhrase>,
}

/// 台本全体で検出された要注意箇所の件数サマリー
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSummary {
    pub total_tokens: usize,
    pub total_accent_phrases: usize,
    pub proper_or_unknown_count: usize,
    pub multiple_or_rare_reading_count: usize,
    pub confusable_accent_count: usize,
}

/// 台本全文の解析結果をまとめたトップレベル構造体（JSON 出力のルート）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptAnalysis {
    pub char_count: usize,
    pub sentences: Vec<SentenceAnalysis>,
    pub summary: ReviewSummary,
}

/// Tier 1 常用辞書 ＋ 任意 Tier 2 長尾辞書を保持して台本テキストを高速解析するメイン構造体
pub struct TaibonAnalyzer {
    dict: Tier1Dictionary,
}

impl TaibonAnalyzer {
    // TBDC v1（Tier 1 常用辞書）のバイトスライスから解析エンジンを初期化する。dict_bytes: Tier 1 データ → 戻り値: TaibonAnalyzer
    pub fn from_dict_bytes(dict_bytes: &[u8]) -> Result<Self, String> {
        let dict = Tier1Dictionary::from_bytes(dict_bytes)?;
        Ok(Self { dict })
    }

    // TBD2 v1（Tier 2 SudachiDict 長尾辞書）を追加ロードし、Tier 1 + Tier 2 の合計トークン数を返す。tier2_bytes: Tier 2 データ → 戻り値: 合計件数
    pub fn load_tier2(&mut self, tier2_bytes: &[u8]) -> Result<usize, String> {
        self.dict.load_tier2(tier2_bytes)
    }

    // 現在ロードされている全階層（Tier 1 + Tier 2）の合計トークン総数を返す。引数なし → 戻り値: 件数
    pub fn dict_token_count(&self) -> usize {
        self.dict.total_token_count()
    }

    // 明示的な合計トークン数取得メソッド（Tier 1 + Tier 2 合算）。引数なし → 戻り値: 件数
    pub fn total_dict_token_count(&self) -> usize {
        self.dict.total_token_count()
    }

    // 台本テキスト全文を解析し、話者分離・ルビ適用済みの ScriptAnalysis を返す。text: 台本文字列 → 戻り値: ScriptAnalysis
    pub fn analyze_script(&self, text: &str) -> ScriptAnalysis {
        self.analyze_script_with_user_dict(text, &[])
    }

    // 4階層ユーザー辞書オーバーレイを適用しながら台本テキスト全文を解析する（台本インラインルビが最優先、次点でユーザー辞書オーバーレイ）。text: 台本文字列, overlays: 優先解決済みオーバーレイ配列 → 戻り値: ScriptAnalysis
    pub fn analyze_script_with_user_dict(
        &self,
        text: &str,
        overlays: &[UserDictOverlay],
    ) -> ScriptAnalysis {
        let char_count = text.chars().count();
        let parsed_sentences = parse_script_sentences(text);
        let mut sentences = Vec::with_capacity(parsed_sentences.len());
        let mut summary = ReviewSummary::default();

        // 1文ごとにインラインルビ抽出→ユーザー辞書オーバーレイ統合形態素解析→アクセント句生成を実行し、ト書きや話者名を発話かなから除外する工程
        for (s_idx, ps) in parsed_sentences.into_iter().enumerate() {
            let (plain_body, ruby_spans) = extract_inline_ruby(&ps.body_text);
            let tokens = tokenize_and_classify_with_ruby_and_overlays(
                &self.dict,
                &plain_body,
                &ruby_spans,
                overlays,
            );
            let accent_phrases = if ps.is_stage_direction {
                Vec::new()
            } else {
                build_accent_phrases(&tokens)
            };

            let mut reading_hiragana = String::new();
            let mut spoken_hiragana = String::new();
            let mut spoken_pron_katakana = String::new();

            for tok in &tokens {
                if tok.pos1 != "記号" {
                    summary.total_tokens += 1;
                }
                if tok.review_flags.contains(&ReviewFlag::ProperNounOrUnknown) {
                    summary.proper_or_unknown_count += 1;
                }
                if tok
                    .review_flags
                    .contains(&ReviewFlag::MultipleOrRareReading)
                {
                    summary.multiple_or_rare_reading_count += 1;
                }
                if tok.review_flags.contains(&ReviewFlag::ConfusableAccent) {
                    summary.confusable_accent_count += 1;
                }

                if tok.pos1 == "記号" {
                    reading_hiragana.push_str(&tok.surface);
                    if !ps.is_stage_direction {
                        spoken_hiragana.push_str(&tok.surface);
                        spoken_pron_katakana.push_str(&tok.surface);
                    }
                } else if let Some(ref rh) = tok.reading_hiragana {
                    reading_hiragana.push_str(rh);
                    if !ps.is_stage_direction {
                        let is_particle = tok.pos1 == "助詞";
                        spoken_hiragana
                            .push_str(&phonology::particle_spoken_hiragana(rh, is_particle));
                        let rk = tok
                            .reading_katakana
                            .clone()
                            .unwrap_or_else(|| hira_to_kata(rh));
                        spoken_pron_katakana.push_str(&to_spoken_pron_katakana(
                            &tok.surface,
                            &rk,
                            &tok.pos1,
                            tok.is_renyou,
                            tok.keep_literal_vowels,
                        ));
                    }
                } else {
                    reading_hiragana.push_str("［要確認］");
                    if !ps.is_stage_direction {
                        spoken_hiragana.push_str("［要確認］");
                    }
                }
            }

            summary.total_accent_phrases += accent_phrases.len();
            sentences.push(SentenceAnalysis {
                sentence_index: s_idx,
                original_text: ps.original_text,
                speaker_label: ps.speaker_label,
                is_stage_direction: ps.is_stage_direction,
                reading_hiragana,
                spoken_hiragana,
                spoken_pron_katakana,
                tokens,
                accent_phrases,
            });
        }

        ScriptAnalysis {
            char_count,
            sentences,
            summary,
        }
    }

    // 台本テキスト全文を解析し、結果を JSON 文字列として返す。text: 台本文字列 → 戻り値: JSON文字列
    pub fn analyze_script_json(&self, text: &str) -> Result<String, String> {
        let res = self.analyze_script(text);
        serde_json::to_string(&res).map_err(|e| format!("JSON出力エラー: {e}"))
    }

    // 4階層ユーザー辞書オーバーレイを適用した解析結果を JSON 文字列として返す。text: 台本文字列, overlays: オーバーレイ配列 → 戻り値: JSON文字列
    pub fn analyze_script_with_user_dict_json(
        &self,
        text: &str,
        overlays: &[UserDictOverlay],
    ) -> Result<String, String> {
        let res = self.analyze_script_with_user_dict(text, overlays);
        serde_json::to_string(&res).map_err(|e| format!("JSON出力エラー: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // モーラ分割と東京式アクセント高低パターンおよび手動修正再計算APIを検証するテスト
    #[test]
    fn test_mora_splitting_and_recompute_pure_function() {
        assert_eq!(
            split_moras("シミュレーション"),
            vec!["し", "みゅ", "れ", "ー", "しょ", "ん"]
        );
        assert_eq!(split_moras("さっきゅう"), vec!["さ", "っ", "きゅ", "う"]);
        assert_eq!(split_moras("ふぁいる"), vec!["ふぁ", "い", "る"]);

        let hashi_heiban = recompute_accent_phrase("はしが", 0);
        assert_eq!(hashi_heiban.pitch_string, "LHH");
        assert_eq!(hashi_heiban.accent_category, AccentCategory::Heiban);
        assert_eq!(hashi_heiban.accented_kana, "はしが");

        let hashi_atama = recompute_accent_phrase("はしが", 1);
        assert_eq!(hashi_atama.pitch_string, "HLL");
        assert_eq!(hashi_atama.accent_category, AccentCategory::Atamadaka);
        assert_eq!(hashi_atama.accented_kana, "は＼しが");

        let hashi_odaka_with_ga = recompute_accent_phrase("はしが", 2);
        assert_eq!(hashi_odaka_with_ga.pitch_string, "LHL");
        assert_eq!(hashi_odaka_with_ga.accent_category, AccentCategory::Nakadaka);
        assert_eq!(hashi_odaka_with_ga.accented_kana, "はし＼が");

        let hashi_odaka_alone = recompute_accent_phrase("はし", 2);
        assert_eq!(hashi_odaka_alone.pitch_string, "LH");
        assert_eq!(hashi_odaka_alone.accent_category, AccentCategory::Odaka);
        assert_eq!(hashi_odaka_alone.accented_kana, "はし＼");
    }

    // インラインルビ（《》・［］・[]）と話者ラベル・ト書き分離が正確に動作することを検証する単体テスト
    #[test]
    fn test_inline_ruby_and_speaker_stage_direction_separation() {
        let script = "\
（静かな朝の室内）
ナレーター：時鳥《ほととぎす》の声が響く。
担当：｜蒼月院《そうげついん》へ向かい、資料[しりょう]を渡す。
SE：ドアが開く音";
        let parsed = parse_script_sentences(script);
        assert_eq!(parsed.len(), 4);
        assert!(parsed[0].is_stage_direction);
        assert_eq!(parsed[1].speaker_label.as_deref(), Some("ナレーター"));
        assert!(!parsed[1].is_stage_direction);
        assert_eq!(parsed[2].speaker_label.as_deref(), Some("担当"));
        assert!(parsed[3].is_stage_direction);

        let (plain1, rubies1) = extract_inline_ruby(&parsed[1].body_text);
        assert_eq!(plain1, "時鳥の声が響く。");
        assert_eq!(rubies1.len(), 1);
        assert_eq!(rubies1[0].surface, "時鳥");
        assert_eq!(rubies1[0].reading_hiragana, "ほととぎす");

        let (plain2, rubies2) = extract_inline_ruby(&parsed[2].body_text);
        assert_eq!(plain2, "蒼月院へ向かい、資料を渡す。");
        assert_eq!(rubies2.len(), 2);
        assert_eq!(rubies2[0].surface, "蒼月院");
        assert_eq!(rubies2[0].reading_hiragana, "そうげついん");
        assert_eq!(rubies2[1].surface, "資料");
        assert_eq!(rubies2[1].reading_hiragana, "しりょう");
    }
}
