// lib.rs — taibon-pdf クレートの公開窓口（PDF バイト列から横書き日本語テキストを抽出し、縦書き・スキャン崩れを判定する）
// 純 Rust 構成のためネイティブ CLI と WebAssembly（wasm32-unknown-unknown）の両方でそのまま動作する

pub mod cmap;
pub mod font;
pub mod layout;

use std::collections::BTreeSet;

use lopdf::Document;
use serde::{Deserialize, Serialize};

use crate::layout::{analyze_page, reconstruct_vertical_columns};

/// PDF 抽出処理の動作オプション（Stage 2B 縦書き列順復元モードの切替）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfExtractOptions {
    /// `VerticalDetected` 時に X 降順（右→左）＋ Y 降順（上→下）で列順復元＆小フォント右隣ルビ分離を行うか
    pub reconstruct_vertical: bool,
}

/// PDF のレイアウト判定結果（正常な横書きか、手動貼付へ誘導すべき要注意パターンか）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutStatus {
    /// 横書きデータ PDF として安全に抽出できた状態
    HorizontalOk,
    /// 縦書きフォントまたは縦方向グリフ進行を検知（文字順崩れ防止のため手動貼付を誘導）
    VerticalDetected,
    /// 1文字細切れ行が多発しており段組・縦書き崩れの疑い（手動貼付を誘導）
    FragmentedWarning,
    /// 抽出可能テキストが 0 文字（スキャン画像 PDF・OCR 非対応のため手動貼付を誘導）
    ImageOnlyWarning,
    /// 暗号化（パスワード保護）または破損ファイルで安全に解析できなかった状態
    EncryptedOrCorrupt,
}

/// 縦書き・崩れ・画像専用を判定した根拠となる定量メトリクス（決定論的な指標群）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LayoutMetrics {
    /// 全ページの抽出文字数合計（空白・改行除く）
    pub total_chars: usize,
    /// 全ページの抽出行数合計
    pub total_lines: usize,
    /// PDF の総ページ数
    pub page_count: usize,
    /// 縦書きフォント（`-V` 終了または `/WMode 1`）が検知されたか
    pub has_vertical_font: bool,
    /// 検知された縦書きフォント参照名の一覧
    pub vertical_font_names: Vec<String>,
    /// 連続断片移動のうち、1〜2文字単位の縦進行（`|Δy| > |Δx|`）だった回数
    pub vertical_step_count: usize,
    /// 連続断片移動の総回数
    pub total_step_count: usize,
    /// `vertical_step_count / total_step_count` の割合（0.0〜1.0）
    pub vertical_step_ratio: f64,
    /// 1文字だけの細切れ行の数
    pub single_char_line_count: usize,
    /// `single_char_line_count / total_lines` の割合（0.0〜1.0）
    pub single_char_line_ratio: f64,
    /// ページ内で見つかった画像 XObject（埋め込み画像）の合計数
    pub image_xobject_count: usize,
    /// 全ページ抽出文字数が 0 文字（スキャン画像またはテキストなし）か
    pub is_image_only: bool,
}

/// 1ページ単位の抽出結果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageExtraction {
    /// ページ番号（1始まり）
    pub page_number: u32,
    /// ページから復元した横書きテキスト
    pub text: String,
    /// 行ごとのテキスト配列
    pub lines: Vec<String>,
    /// ページ内の文字数（空白除外）
    pub char_count: usize,
    /// ページ内で検知された画像 XObject 数
    pub image_count: usize,
}

/// PDF 抽出処理の最終レスポンス構造体（JSON シリアライズ対応）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfExtractionResult {
    /// レイアウト判定ステータス
    pub status: LayoutStatus,
    /// ユーザーへ表示する日本語の警告・案内メッセージ（正常時は None）
    pub warning_message: Option<String>,
    /// テキストエリアへの手動コピー＆ペーストを推奨するかどうか
    pub manual_paste_recommended: bool,
    /// 全ページを結合した抽出テキスト
    pub full_text: String,
    /// ページごとの抽出詳細
    pub pages: Vec<PageExtraction>,
    /// 判定の根拠となった各種実測メトリクス
    pub metrics: LayoutMetrics,
}

/// PDF ファイルの生バイト列をローカルメモリ上で解析し、テキスト抽出と縦書き・崩れ判定を行う（後方互換 API：縦書き列順復元 OFF）。
/// bytes: PDF ファイルのバイト列 → 戻り値: 抽出結果と警告情報を含む PdfExtractionResult
pub fn extract_from_bytes(bytes: &[u8]) -> PdfExtractionResult {
    extract_from_bytes_with_options(bytes, PdfExtractOptions::default())
}

/// 抽出オプション（Stage 2B 縦書き列順復元 ON/OFF）を指定して PDF バイト列を解析する。
/// bytes: PDF ファイルのバイト列, opts: 抽出オプション → 戻り値: PdfExtractionResult
pub fn extract_from_bytes_with_options(
    bytes: &[u8],
    opts: PdfExtractOptions,
) -> PdfExtractionResult {
    // まず最低限の入力チェックを行い、空データや明らかに壊れたバイト列を安全に弾く
    if bytes.is_empty() {
        return corrupt_result("PDF データが空のため読み込めませんでした。台本テキストを手動でコピー＆ペーストしてください。");
    }

    // lopdf で PDF 構造を読み込む（不正バイト列でもパニックせず Err で受け止める）
    let doc = match Document::load_mem(bytes) {
        Ok(d) => d,
        Err(err) => {
            return corrupt_result(&format!(
                "PDF の解析に失敗しました（破損または非対応形式: {err}）。台本テキストを手動でコピー＆ペーストしてください。"
            ));
        }
    };

    // 暗号化（パスワード保護）PDF は復号せず安全にエラー判定へ切り分ける
    if doc.is_encrypted() || doc.trailer.has(b"Encrypt") {
        return corrupt_result(
            "暗号化（パスワード保護）された PDF のため直接抽出できません。ビューアで開いてテキストを手動でコピー＆ペーストしてください。",
        );
    }

    // ページ番号順に全ページを巡回し、料理の下ごしらえのように1ページずつ文字と座標を集める
    let page_map = doc.get_pages();
    let mut raw_pages = Vec::with_capacity(page_map.len());
    let mut all_vertical_fonts = BTreeSet::new();
    let mut total_chars = 0usize;
    let mut total_lines = 0usize;
    let mut vertical_step_count = 0usize;
    let mut total_step_count = 0usize;
    let mut single_char_line_count = 0usize;
    let mut image_xobject_count = 0usize;

    for (page_num, page_id) in page_map {
        let page_data = analyze_page(&doc, page_num, page_id);
        total_chars += page_data.char_count;
        total_lines += page_data.lines.len();
        vertical_step_count += page_data.vertical_step_count;
        total_step_count += page_data.total_step_count;
        single_char_line_count += page_data.single_char_line_count;
        image_xobject_count += page_data.image_count;
        for name in &page_data.vertical_font_names {
            all_vertical_fonts.insert(name.clone());
        }
        raw_pages.push(page_data);
    }

    // 集めた数値から縦書き進行率や1文字細切れ行率を計算し、決定論的にステータスを分類する
    let vertical_step_ratio = if total_step_count > 0 {
        vertical_step_count as f64 / total_step_count as f64
    } else {
        0.0
    };
    let single_char_line_ratio = if total_lines > 0 {
        single_char_line_count as f64 / total_lines as f64
    } else {
        0.0
    };
    let has_vertical_font = !all_vertical_fonts.is_empty();
    let is_image_only = total_chars == 0;

    let metrics = LayoutMetrics {
        total_chars,
        total_lines,
        page_count: raw_pages.len(),
        has_vertical_font,
        vertical_font_names: all_vertical_fonts.into_iter().collect(),
        vertical_step_count,
        total_step_count,
        vertical_step_ratio,
        single_char_line_count,
        single_char_line_ratio,
        image_xobject_count,
        is_image_only,
    };

    let (status, mut warning_message, mut manual_paste_recommended) = classify_layout(&metrics);

    // Stage 2B: VerticalDetected かつ reconstruct_vertical == true の場合、右列→左列・上→下で列順復元し小フォント右隣ルビを分離する
    let mut total_ruby_separated = 0usize;
    let pages: Vec<PageExtraction> = raw_pages
        .into_iter()
        .map(|pd| {
            if status == LayoutStatus::VerticalDetected && opts.reconstruct_vertical {
                let (v_lines, ruby_cnt) = reconstruct_vertical_columns(&pd.fragments);
                total_ruby_separated += ruby_cnt;
                let v_text = v_lines.join("\n");
                let v_chars = v_text.chars().filter(|c| !c.is_whitespace()).count();
                PageExtraction {
                    page_number: pd.page_number,
                    text: v_text,
                    lines: v_lines,
                    char_count: v_chars,
                    image_count: pd.image_count,
                }
            } else {
                PageExtraction {
                    page_number: pd.page_number,
                    text: pd.text,
                    lines: pd.lines,
                    char_count: pd.char_count,
                    image_count: pd.image_count,
                }
            }
        })
        .collect();

    if status == LayoutStatus::VerticalDetected && opts.reconstruct_vertical {
        warning_message = Some(if total_ruby_separated > 0 {
            format!(
                "縦書き列順復元モードで抽出済（PDF埋め込みルビ {} 件を分離）・順序を目視確認してください。",
                total_ruby_separated
            )
        } else {
            "縦書き列順復元モードで抽出済・順序を目視確認してください。".to_string()
        });
        manual_paste_recommended = false;
    }

    let full_text = pages
        .iter()
        .map(|p| p.text.as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");

    PdfExtractionResult {
        status,
        warning_message,
        manual_paste_recommended,
        full_text,
        pages,
        metrics,
    }
}

/// オプション指定の抽出結果を JSON 文字列で返す。bytes: PDF バイト列, opts: オプション → 戻り値: JSON 文字列
pub fn extract_from_bytes_with_options_json(bytes: &[u8], opts: PdfExtractOptions) -> String {
    let result = extract_from_bytes_with_options(bytes, opts);
    serde_json::to_string_pretty(&result)
        .unwrap_or_else(|_| "{\"status\":\"EncryptedOrCorrupt\",\"manual_paste_recommended\":true}".to_string())
}

/// PDF バイト列を解析し、結果を JSON（JavaScript や Wasm と受け渡しやすい共通テキスト形式）文字列で返す。
/// bytes: PDF の生バイト列 → 戻り値: JSON 文字列
pub fn extract_from_bytes_json(bytes: &[u8]) -> String {
    let result = extract_from_bytes(bytes);
    serde_json::to_string_pretty(&result)
        .unwrap_or_else(|_| "{\"status\":\"EncryptedOrCorrupt\",\"manual_paste_recommended\":true}".to_string())
}

/// 集計済みメトリクスから `LayoutStatus` とユーザー向け案内文を決定論的に判定する。
/// metrics: レイアウト集計値 → 戻り値: `(ステータス, 警告メッセージ, 手動貼付推奨フラグ)`
pub fn classify_layout(metrics: &LayoutMetrics) -> (LayoutStatus, Option<String>, bool) {
    // 判定1: 抽出可能テキストが 0 文字ならスキャン画像 PDF（または空白 PDF）として OCR 非対応を明示する
    if metrics.is_image_only {
        let msg = if metrics.image_xobject_count > 0 {
            format!(
                "画像のみのスキャン PDF（埋め込み画像 {} 件・テキストデータ 0 文字）を検知しました。本ツールは OCR（画像文字認識）非対応のため、元原稿やテキストを手動でコピー＆ペーストしてください。",
                metrics.image_xobject_count
            )
        } else {
            "抽出可能なテキストデータが見つかりませんでした（0 文字）。元原稿からテキストを手動でコピー＆ペーストしてください。"
                .to_string()
        };
        return (LayoutStatus::ImageOnlyWarning, Some(msg), true);
    }

    // 判定2: 縦書きフォント（-V / WMode 1）または 1〜2文字単位の縦進行が 45% 以上（かつ4ステップ以上）なら縦書き検知
    if metrics.has_vertical_font
        || (metrics.total_step_count >= 4 && metrics.vertical_step_ratio >= 0.45)
    {
        let msg = "縦書き構造の PDF を検知しました。縦書き PDF は行順・文字順が崩れやすいため、自動抽出結果をそのまま使わず、テキストを手動でコピー＆ペーストして確認してください。"
            .to_string();
        return (LayoutStatus::VerticalDetected, Some(msg), true);
    }

    // 判定3: 6行以上あり、その半分以上が1文字だけの細切れ行なら段組・縦書き崩れの疑いとして警告する
    if metrics.total_lines >= 6 && metrics.single_char_line_ratio >= 0.50 {
        let msg = "1文字だけの細切れ行が多発しているため、段組や縦書き崩れの疑いがあります。誤読を防ぐため、テキストを手動でコピー＆ペーストしてご利用ください。"
            .to_string();
        return (LayoutStatus::FragmentedWarning, Some(msg), true);
    }

    // 判定4: 上記のいずれにも該当しない場合は正常な横書きデータ PDF と判定する
    (LayoutStatus::HorizontalOk, None, false)
}

/// 暗号化・破損時の安全なエラーレスポンスを生成する。
/// message: 利用者向けの説明文 → 戻り値: `EncryptedOrCorrupt` 状態の PdfExtractionResult
fn corrupt_result(message: &str) -> PdfExtractionResult {
    PdfExtractionResult {
        status: LayoutStatus::EncryptedOrCorrupt,
        warning_message: Some(message.to_string()),
        manual_paste_recommended: true,
        full_text: String::new(),
        pages: Vec::new(),
        metrics: LayoutMetrics::default(),
    }
}
