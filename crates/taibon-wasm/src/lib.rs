// lib.rs — Phase 1 Web 版（web/pkg/taibon_wasm.js）へ公開する統合 WebAssembly エントリポイント（2階層辞書 load_tier2 対応版）
// 台本の読み・アクセント解析エンジン（Tier 1 常用 ＋ Tier 2 SudachiDict 長尾）とローカル PDF 抽出エンジンを1つに束ねます。

pub use taibon_analyzer::{recompute_accent_phrase_json, TaibonAnalyzer};
pub use taibon_pdf::extract_from_bytes;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

// PDF ファイルの生バイト列から横書きテキスト抽出＋縦書き/スキャン崩れ判定を行い、結果を JSON 文字列で返す純関数。pdf_bytes: PDFバイト列 → 戻り値: JSON文字列
pub fn extract_pdf_integrated_json(pdf_bytes: &[u8]) -> Result<String, String> {
    // 渡された PDF をメモリ内だけで読み取り、画面側が扱いやすい JSON テキストに梱包して返す工程
    let result = taibon_pdf::extract_from_bytes(pdf_bytes);
    serde_json::to_string(&result).map_err(|e| format!("PDF抽出結果のJSON変換に失敗: {e}"))
}

/// Web UI（JavaScript）から直接インスタンス化して使う統合版の台本読み・アクセント解析クラス
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub struct WasmTaibonAnalyzer {
    inner: TaibonAnalyzer,
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl WasmTaibonAnalyzer {
    // Tier 1 バイナリ辞書（Uint8Array）を受け取って解析エンジンを初期化するコンストラクタ。dict_bytes: 辞書データ → 戻り値: WasmTaibonAnalyzer
    #[wasm_bindgen(constructor)]
    pub fn new(dict_bytes: &[u8]) -> Result<WasmTaibonAnalyzer, JsValue> {
        let inner =
            TaibonAnalyzer::from_dict_bytes(dict_bytes).map_err(|e| JsValue::from_str(&e))?;
        Ok(Self { inner })
    }

    // バックグラウンド取得した Tier 2 長尾辞書（SudachiDict 統合データ）を追加ロードし、Tier 1+2 合計語数を返す。tier2_bytes: Tier 2 辞書データ → 戻り値: 合計語数
    pub fn load_tier2(&mut self, tier2_bytes: &[u8]) -> Result<u32, JsValue> {
        self.inner
            .load_tier2(tier2_bytes)
            .map(|n| n as u32)
            .map_err(|e| JsValue::from_str(&e))
    }

    // 台本テキスト全文を解析し、話者分離・インラインルビ反映済みの ScriptAnalysis JSON を返す。text: 台本テキスト → 戻り値: JSON文字列
    pub fn analyze_json(&self, text: &str) -> Result<String, JsValue> {
        self.inner
            .analyze_script_json(text)
            .map_err(|e| JsValue::from_str(&e))
    }

    // 現在ロードされている辞書の合計トークン件数を返す。引数なし → 戻り値: トークン件数
    pub fn dict_token_count(&self) -> u32 {
        self.inner.dict_token_count() as u32
    }

    // 明示的な Tier 1 + Tier 2 合計トークン件数取得メソッド。引数なし → 戻り値: トークン件数
    pub fn total_dict_token_count(&self) -> u32 {
        self.inner.total_dict_token_count() as u32
    }
}

// ユーザーが読みかなやアクセント核位置を手動で変更した際、即座にモーラ配列と H/L パターンを再計算して JSON で返す Wasm 純関数
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn recompute_phrase_wasm(reading_kana: &str, accent_nucleus: u8) -> Result<String, JsValue> {
    recompute_accent_phrase_json(reading_kana, accent_nucleus).map_err(|e| JsValue::from_str(&e))
}

// ドロップまたは選択された PDF のバイト列（Uint8Array）をローカル解析し、PdfExtractionResult を JSON 文字列で返す Wasm 関数
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn extract_pdf_wasm(pdf_bytes: &[u8]) -> Result<String, JsValue> {
    extract_pdf_integrated_json(pdf_bytes).map_err(|e| JsValue::from_str(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Dictionary, Document, Object, Stream, StringFormat};
    use std::fs;
    use std::path::PathBuf;
    use taibon_pdf::{LayoutStatus, PdfExtractionResult};

    // 合成日本語 PDF（横書き／縦書き切替対応）をメモリ上で組み立てるテスト補助関数
    fn make_mini_japanese_pdf(text: &str, vertical: bool) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();

        let chars: Vec<char> = text.chars().collect();
        let mut cmap = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        cmap.push_str(&format!("{} beginbfchar\n", chars.len()));
        let mut encoded = Vec::with_capacity(chars.len() * 2);
        for (idx, ch) in chars.iter().enumerate() {
            let cid = (idx as u16) + 1;
            encoded.extend_from_slice(&cid.to_be_bytes());
            cmap.push_str(&format!("<{:04X}> <{:04X}>\n", cid, *ch as u32));
        }
        cmap.push_str("endbfchar\nendcmap\nend\nend\n");
        let cmap_id = doc.add_object(Stream::new(Dictionary::new(), cmap.into_bytes()));

        let mut font_dict = dictionary! {
            "Type" => "Font",
            "Subtype" => "Type0",
            "BaseFont" => "TestJP",
            "Encoding" => if vertical { "Identity-V" } else { "Identity-H" },
            "ToUnicode" => cmap_id,
        };
        if vertical {
            font_dict.set("WMode", 1);
        }
        let font_id = doc.add_object(font_dict);
        let res_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        });

        let ops = vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
            Operation::new(
                "Tm",
                vec![1.into(), 0.into(), 0.into(), 1.into(), 72.into(), 720.into()],
            ),
            Operation::new(
                "Tj",
                vec![Object::String(encoded, StringFormat::Hexadecimal)],
            ),
            Operation::new("ET", vec![]),
        ];
        let content_bytes = Content { operations: ops }.encode().unwrap();
        let content_id = doc.add_object(Stream::new(Dictionary::new(), content_bytes));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => res_id,
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let cat_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", cat_id);

        let mut buf = Vec::new();
        doc.save_to(&mut buf).unwrap();
        buf
    }

    // 統合クレート経由で PDF 抽出 → 2階層辞書＋話者分離＋ルビ解析 → 手動修正再計算が一気通貫で動くことを検証するテスト
    #[test]
    fn test_integrated_pdf_to_analyzer_and_vertical_warning() {
        let horiz_pdf = make_mini_japanese_pdf("ナレーター：早急に橋を渡る。", false);
        let horiz_json = extract_pdf_integrated_json(&horiz_pdf).unwrap();
        let horiz_parsed: PdfExtractionResult = serde_json::from_str(&horiz_json).unwrap();
        assert_eq!(horiz_parsed.status, LayoutStatus::HorizontalOk);

        let vert_pdf = make_mini_japanese_pdf("縦書き台本の警告確認。", true);
        let vert_json = extract_pdf_integrated_json(&vert_pdf).unwrap();
        let vert_parsed: PdfExtractionResult = serde_json::from_str(&vert_json).unwrap();
        assert_eq!(vert_parsed.status, LayoutStatus::VerticalDetected);
        assert!(vert_parsed.manual_paste_recommended);

        let dict_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/s0-2_wasm/tier1_naist_jdic.bin");
        let dict_bytes = fs::read(dict_path).unwrap();
        let mut analyzer = TaibonAnalyzer::from_dict_bytes(&dict_bytes).unwrap();

        let tier2_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/s0-2_wasm/tier2_sudachi_longtail.bin");
        if tier2_path.exists() {
            let t2_bytes = fs::read(tier2_path).unwrap();
            let total = analyzer.load_tier2(&t2_bytes).unwrap();
            assert!(total > 500_000);
        }

        let analysis = analyzer.analyze_script(&horiz_parsed.full_text);
        assert_eq!(analysis.sentences.len(), 1);
        assert_eq!(
            analysis.sentences[0].speaker_label.as_deref(),
            Some("ナレーター")
        );
        assert!(
            !analysis.sentences[0].spoken_hiragana.contains("なれーたー"),
            "話者ラベルが spoken_hiragana に混入してはいけません"
        );
        assert!(analysis.summary.multiple_or_rare_reading_count >= 1);
        assert!(analysis.summary.confusable_accent_count >= 1);

        let recomp_json = recompute_accent_phrase_json("はしが", 2).unwrap();
        assert!(recomp_json.contains("\"pitch_string\":\"LHL\""));
    }
}
