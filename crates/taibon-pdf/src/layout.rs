// layout.rs — PDF ページの内容ストリームを解析し、テキスト座標追跡・横書き行復元・縦書き/画像専用判定を行うモジュール
// BT..ET ブロック内の Tm/Td/TD/T*/Tf/Tj/TJ/'/" と XObject 画像参照を純 Rust で安全に処理する

use std::collections::{HashMap, HashSet};

use lopdf::content::Content;
use lopdf::{Document, Object, ObjectId};

use crate::font::{FontInfo, collect_page_fonts, decode_winansi, find_effective_resources, resolve_dict};

/// 2D アフィン変換行列 `[a, b, c, d, e, f]`（PDF の座標回転・平行移動を表す計算板）
#[derive(Debug, Clone, Copy)]
struct Matrix2D {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Matrix2D {
    /// 単位行列（何も動かさない基準座標）を返す。引数なし → 戻り値: 単位 Matrix2D
    fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// 2つの行列を合成する（PDF 仕様の `lhs × rhs`：座標変換を重ね合わせる計算）。
    /// self: 左側の行列、other: 右側の行列 → 戻り値: 合成後の行列
    fn multiply(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            e: self.e * other.a + self.f * other.c + other.e,
            f: self.e * other.b + self.f * other.d + other.f,
        }
    }

    /// 平行移動行列 `(tx, ty)` を左から掛けて座標をずらす（`Td` / `TD` / `T*` 用）。
    /// tx: 横移動量、ty: 縦移動量 → 戻り値: 移動後の行列
    fn translate(self, tx: f64, ty: f64) -> Self {
        let trans = Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: tx,
            f: ty,
        };
        trans.multiply(self)
    }

    /// 現在の原点 `(0, 0)` がページ上のどの `(x, y)` に移るかを返す。引数なし → 戻り値: `(x, y)`
    fn origin(self) -> (f64, f64) {
        (self.e, self.f)
    }

    /// フォントサイズの実効スケール（拡大率）を見積もる。引数なし → 戻り値: 正のスケール値
    fn vertical_scale(self) -> f64 {
        let sy = (self.c * self.c + self.d * self.d).sqrt();
        if sy > 0.01 { sy } else { 1.0 }
    }
}

/// ページ上で描画された1つの文字塊（テキスト断片）と座標情報
#[derive(Debug, Clone)]
pub struct TextFragment {
    /// 復号済みの文字列
    pub text: String,
    /// ページ座標系での X 位置（左が小さく右が大きい）
    pub x: f64,
    /// ページ座標系での Y 位置（下が小さく上が大きい）
    pub y: f64,
    /// 推定フォントサイズ（ポイント単位）
    pub font_size: f64,
    /// 空白を除いた文字数
    pub non_ws_chars: usize,
    /// この断片を描画したフォントが縦書き指定だったか
    pub is_vertical_font: bool,
}

/// 1ページ分の抽出結果と検知用メトリクス集計
#[derive(Debug, Clone)]
pub struct PageLayoutData {
    /// ページ番号（1始まり）
    pub page_number: u32,
    /// 行単位に復元した横書きテキスト一覧
    pub lines: Vec<String>,
    /// 改行で結合したページ全文
    pub text: String,
    /// ページ内の空白除外文字数
    pub char_count: usize,
    /// ページ内で見つかった画像 XObject（埋め込み画像）の数
    pub image_count: usize,
    /// ページ内で実際に使われた、または定義されていた縦書きフォント名
    pub vertical_font_names: Vec<String>,
    /// 連続断片のうち「1〜2文字単位の縦進行」と判定された移動回数
    pub vertical_step_count: usize,
    /// 連続断片の有効な移動総回数
    pub total_step_count: usize,
    /// 1文字だけの細切れ行の数
    pub single_char_line_count: usize,
    /// Stage 2B 縦書き列順復元で再利用する生テキスト断片一覧
    pub fragments: Vec<TextFragment>,
}

/// 1ページ分のテキスト抽出とレイアウト指標計測を実行する。
/// doc: PDF ドキュメント、page_number: 1始まりのページ番号、page_id: ページオブジェクト ID → 戻り値: PageLayoutData
pub fn analyze_page(doc: &Document, page_number: u32, page_id: ObjectId) -> PageLayoutData {
    let fonts = collect_page_fonts(doc, page_id);
    let image_count = count_page_images(doc, page_id);

    // ページ定義に縦書きフォントが含まれているかを先に記録しておく
    let mut vertical_font_set: HashSet<String> = HashSet::new();
    for font in fonts.values() {
        if font.is_vertical_font {
            vertical_font_set.insert(font.resource_name.clone());
        }
    }

    // ページの描画命令ストリームを展開（FlateDecode 等の圧縮解除を lopdf 経由で安全に実行）
    let content_bytes = doc.get_page_content(page_id);
    let fragments = match Content::decode(&content_bytes) {
        Ok(content) => extract_fragments_from_operations(&content.operations, &fonts),
        Err(_) => Vec::new(),
    };

    // 実際に描画された断片から、縦書きフォント利用と連続グリフの座標移動方向を集計する
    let mut vertical_step_count = 0usize;
    let mut total_step_count = 0usize;
    let mut prev: Option<&TextFragment> = None;

    for frag in &fragments {
        if frag.non_ws_chars == 0 {
            continue;
        }
        if let Some(p) = prev {
            let dx = (frag.x - p.x).abs();
            let dy = (frag.y - p.y).abs();
            // わずかな誤差以上の座標移動があった場合だけ「移動ステップ」として数える
            if dx > 0.1 || dy > 0.1 {
                total_step_count += 1;
                // 縦方向移動が横方向より大きく、かつ前後の断片が1〜2文字単位の細かい縦送りなら縦書き進行とみなす
                let is_short_pair = p.non_ws_chars <= 2 && frag.non_ws_chars <= 2;
                let max_step = p.font_size.max(frag.font_size).max(10.0) * 4.0;
                if dy > dx && is_short_pair && dy <= max_step {
                    vertical_step_count += 1;
                }
            }
        }
        prev = Some(frag);
    }

    // 座標情報をもとに横書きの行へ並び替え、自然な改行順のテキストを復元する
    let lines = group_fragments_into_lines(&fragments);
    let single_char_line_count = lines
        .iter()
        .filter(|line| {
            let trimmed: usize = line.chars().filter(|c| !c.is_whitespace()).count();
            trimmed == 1
        })
        .count();

    let text = lines.join("\n");
    let char_count = text.chars().filter(|c| !c.is_whitespace()).count();

    let mut vertical_font_names: Vec<String> = vertical_font_set.into_iter().collect();
    vertical_font_names.sort();

    PageLayoutData {
        page_number,
        lines,
        text,
        char_count,
        image_count,
        vertical_font_names,
        vertical_step_count,
        total_step_count,
        single_char_line_count,
        fragments,
    }
}

/// 縦書き PDF のテキスト断片群から、小フォント右隣ルビを分離し、X 降順（右列→左列）＋ Y 降順（上→下）で本文列順を復元する。
/// fragments: ページ内の生テキスト断片一覧 → 戻り値: `(右列から左列へ復元された行文字列一覧, 分離した埋め込みルビ断片数)`
pub fn reconstruct_vertical_columns(fragments: &[TextFragment]) -> (Vec<String>, usize) {
    let valid: Vec<&TextFragment> = fragments
        .iter()
        .filter(|f| f.non_ws_chars > 0)
        .collect();
    if valid.is_empty() {
        return (Vec::new(), 0);
    }

    // 1. 文字数重み付きのフォントサイズ分布から本文の代表フォントサイズ（中央値〜上位側）を求める工程
    let mut weighted_sizes: Vec<f64> = Vec::new();
    for f in &valid {
        for _ in 0..f.non_ws_chars.max(1) {
            weighted_sizes.push(f.font_size);
        }
    }
    weighted_sizes.sort_by(f64::total_cmp);
    // ルビ文字数が混じっていても本文サイズが代表値になるよう 65 パーセンタイルを採用する
    let body_idx = ((weighted_sizes.len() as f64) * 0.65).floor() as usize;
    let body_font_size = weighted_sizes[body_idx.min(weighted_sizes.len() - 1)].max(4.0);

    // 2. 本文より小さく、かつ本文列の右隣オフセットに置かれた断片を「PDF埋め込みルビ」と判定して本文から分離する工程
    let mut body_frags: Vec<&TextFragment> = Vec::with_capacity(valid.len());
    let mut separated_ruby_count = 0usize;

    for &frag in &valid {
        let is_small = frag.font_size <= body_font_size * 0.72;
        let is_right_adjacent_to_body = if is_small {
            valid.iter().any(|&other| {
                if other.font_size < body_font_size * 0.80 {
                    return false;
                }
                let dx = frag.x - other.x;
                let dy = (frag.y - other.y).abs();
                let vertical_span =
                    other.font_size * (other.non_ws_chars.max(1) as f64 + 1.5);
                dx >= other.font_size * 0.25
                    && dx <= other.font_size * 1.85
                    && dy <= vertical_span
            })
        } else {
            false
        };

        if is_small && is_right_adjacent_to_body {
            separated_ruby_count += 1;
        } else {
            body_frags.push(frag);
        }
    }

    // 3. 残った本文断片を X 座標で近似クラスタリングし、右列→左列（X 降順）へ並べる工程
    body_frags.sort_by(|a, b| b.x.total_cmp(&a.x).then_with(|| b.y.total_cmp(&a.y)));

    struct ColCluster<'a> {
        center_x: f64,
        max_font_size: f64,
        items: Vec<&'a TextFragment>,
    }

    let mut cols: Vec<ColCluster<'_>> = Vec::new();
    for frag in body_frags {
        let mut placed = false;
        for col in &mut cols {
            let tol = (col.max_font_size.max(frag.font_size) * 0.60).max(4.0);
            if (col.center_x - frag.x).abs() <= tol {
                let n = col.items.len() as f64;
                col.center_x = (col.center_x * n + frag.x) / (n + 1.0);
                col.max_font_size = col.max_font_size.max(frag.font_size);
                col.items.push(frag);
                placed = true;
                break;
            }
        }
        if !placed {
            cols.push(ColCluster {
                center_x: frag.x,
                max_font_size: frag.font_size,
                items: vec![frag],
            });
        }
    }

    // 右の列から左の列へ（X 降順）確定させる
    cols.sort_by(|a, b| b.center_x.total_cmp(&a.center_x));

    // 4. 各列の中を上→下（Y 降順）へ並べて1本のセリフ行文字列へ結合する工程
    let mut lines = Vec::with_capacity(cols.len());
    for mut col in cols {
        col.items.sort_by(|a, b| b.y.total_cmp(&a.y));
        let mut line = String::new();
        for frag in col.items {
            line.push_str(frag.text.trim());
        }
        let trimmed = line.trim().to_string();
        if !trimmed.is_empty() {
            lines.push(trimmed);
        }
    }

    (lines, separated_ruby_count)
}

/// PDF 描画命令（オペレータ）の列を先頭から再生し、文字断片とそのページ座標を収集する。
/// operations: 解析済み命令列、fonts: ページのフォント辞書 → 戻り値: テキスト断片の一覧
fn extract_fragments_from_operations(
    operations: &[lopdf::content::Operation],
    fonts: &HashMap<String, FontInfo>,
) -> Vec<TextFragment> {
    let mut fragments = Vec::new();

    // グラフィックス状態（CTM: Current Transformation Matrix = 用紙全体の拡大縮小・移動設定）のスタック
    let mut ctm_stack: Vec<Matrix2D> = Vec::new();
    let mut ctm = Matrix2D::identity();

    // BT..ET ブロック内で維持されるテキスト状態（黒板に文字を書くチョークの現在位置のイメージ）
    let mut in_text_object = false;
    let mut text_matrix = Matrix2D::identity();
    let mut line_matrix = Matrix2D::identity();
    let mut text_leading: f64 = 0.0;
    let mut current_font_name: Option<String> = None;
    let mut current_font_size: f64 = 12.0;

    for op in operations {
        match op.operator.as_str() {
            // `q` / `Q` / `cm`: 描画座標の保存・復元・変換
            "q" => {
                ctm_stack.push(ctm);
            }
            "Q" => {
                if let Some(prev_ctm) = ctm_stack.pop() {
                    ctm = prev_ctm;
                }
            }
            "cm" => {
                if let Some(m) = parse_matrix_operands(&op.operands) {
                    ctm = m.multiply(ctm);
                }
            }
            // `BT`: テキストブロック開始（チョークの位置を基準点にリセットする）
            "BT" => {
                in_text_object = true;
                text_matrix = Matrix2D::identity();
                line_matrix = Matrix2D::identity();
            }
            // `ET`: テキストブロック終了
            "ET" => {
                in_text_object = false;
            }
            // `Tf`: フォント名とフォントサイズの切り替え（例: `/F1 12 Tf`）
            "Tf" => {
                if let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) {
                    current_font_name = Some(String::from_utf8_lossy(name).into_owned());
                }
                if let Some(size) = op.operands.get(1).and_then(object_to_f64) {
                    if size.abs() > 0.01 {
                        current_font_size = size.abs();
                    }
                }
            }
            // `TL`: 行送り幅（Text Leading：改行時に何ポイント下へ下がるか）を設定
            "TL" => {
                if let Some(leading) = op.operands.first().and_then(object_to_f64) {
                    text_leading = leading;
                }
            }
            // `Tm`: テキスト行列を絶対指定する（行頭行列も同時に更新する）
            "Tm" => {
                if in_text_object {
                    if let Some(m) = parse_matrix_operands(&op.operands) {
                        text_matrix = m;
                        line_matrix = m;
                    }
                }
            }
            // `Td`: 現在行の先頭から `(tx, ty)` だけ相対移動する
            "Td" => {
                if in_text_object {
                    let tx = op.operands.first().and_then(object_to_f64).unwrap_or(0.0);
                    let ty = op.operands.get(1).and_then(object_to_f64).unwrap_or(0.0);
                    line_matrix = line_matrix.translate(tx, ty);
                    text_matrix = line_matrix;
                }
            }
            // `TD`: 行送り幅を `-ty` に更新してから `Td(tx, ty)` と同じく移動する
            "TD" => {
                if in_text_object {
                    let tx = op.operands.first().and_then(object_to_f64).unwrap_or(0.0);
                    let ty = op.operands.get(1).and_then(object_to_f64).unwrap_or(0.0);
                    text_leading = -ty;
                    line_matrix = line_matrix.translate(tx, ty);
                    text_matrix = line_matrix;
                }
            }
            // `T*`: 設定済みの行送り幅ぶん次の行へ改行移動する
            "T*" => {
                if in_text_object {
                    line_matrix = line_matrix.translate(0.0, -text_leading);
                    text_matrix = line_matrix;
                }
            }
            // `Tj`: 1つの文字列リテラルを現在位置に描画する
            "Tj" => {
                if in_text_object {
                    if let Some(raw) = op.operands.first().and_then(object_to_bytes) {
                        emit_text_fragment(
                            raw,
                            &current_font_name,
                            current_font_size,
                            fonts,
                            ctm,
                            &mut text_matrix,
                            &mut fragments,
                        );
                    }
                }
            }
            // `TJ`: 文字列とカーニング数値（文字間隔微調整）の配列を連続描画する
            "TJ" => {
                if in_text_object {
                    if let Some(Object::Array(items)) = op.operands.first() {
                        emit_tj_array(
                            items,
                            &current_font_name,
                            current_font_size,
                            fonts,
                            ctm,
                            &mut text_matrix,
                            &mut fragments,
                        );
                    }
                }
            }
            // `'`: 次の行へ移動（`T*`）してから文字列を描画する
            "'" => {
                if in_text_object {
                    line_matrix = line_matrix.translate(0.0, -text_leading);
                    text_matrix = line_matrix;
                    if let Some(raw) = op.operands.first().and_then(object_to_bytes) {
                        emit_text_fragment(
                            raw,
                            &current_font_name,
                            current_font_size,
                            fonts,
                            ctm,
                            &mut text_matrix,
                            &mut fragments,
                        );
                    }
                }
            }
            // `"`: 単語間隔・文字間隔を設定し、改行してから3番目のオペランド文字列を描画する
            "\"" => {
                if in_text_object {
                    line_matrix = line_matrix.translate(0.0, -text_leading);
                    text_matrix = line_matrix;
                    if let Some(raw) = op.operands.get(2).and_then(object_to_bytes) {
                        emit_text_fragment(
                            raw,
                            &current_font_name,
                            current_font_size,
                            fonts,
                            ctm,
                            &mut text_matrix,
                            &mut fragments,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fragments
}

/// `Tj` / `'` / `"` の生バイト列を復号して断片リストへ追加し、テキスト座標を前進させる。
/// raw: 生バイト列、font_name: 選択中フォント名、font_size: フォントサイズ、fonts: フォント辞書、
/// ctm: ページ変換行列、text_matrix: 現在のテキスト行列、fragments: 出力先配列 → 戻り値: なし
fn emit_text_fragment(
    raw: &[u8],
    font_name: &Option<String>,
    font_size: f64,
    fonts: &HashMap<String, FontInfo>,
    ctm: Matrix2D,
    text_matrix: &mut Matrix2D,
    fragments: &mut Vec<TextFragment>,
) {
    let font_info = font_name.as_deref().and_then(|name| fonts.get(name));
    let decoded = match font_info {
        Some(info) => info.decode_pdf_bytes(raw),
        None => decode_winansi(raw),
    };
    let is_vertical_font = font_info.is_some_and(|f| f.is_vertical_font);

    if decoded.is_empty() {
        return;
    }

    // テキスト行列とページ変換行列を掛け合わせて、ページ上の実座標 `(x, y)` を求める
    let render_matrix = text_matrix.multiply(ctm);
    let (x, y) = render_matrix.origin();
    let effective_size = (font_size * render_matrix.vertical_scale()).max(1.0);
    let non_ws_chars = decoded.chars().filter(|c| !c.is_whitespace()).count();

    fragments.push(TextFragment {
        text: decoded.clone(),
        x,
        y,
        font_size: effective_size,
        non_ws_chars,
        is_vertical_font,
    });

    // 描画した文字数ぶんカーソルを前へ進めておく（縦書きフォントなら下方向、横書きなら右方向）
    let estimated_advance = estimate_text_advance(&decoded, font_size);
    if is_vertical_font {
        *text_matrix = text_matrix.translate(0.0, -estimated_advance);
    } else {
        *text_matrix = text_matrix.translate(estimated_advance, 0.0);
    }
}

/// `TJ` 配列（文字列とカーニング数値の混合）を処理し、自然な塊ごとにテキスト断片を出力する。
/// items: `TJ` オペランドの配列、その他は `emit_text_fragment` と同様 → 戻り値: なし
fn emit_tj_array(
    items: &[Object],
    font_name: &Option<String>,
    font_size: f64,
    fonts: &HashMap<String, FontInfo>,
    ctm: Matrix2D,
    text_matrix: &mut Matrix2D,
    fragments: &mut Vec<TextFragment>,
) {
    let font_info = font_name.as_deref().and_then(|name| fonts.get(name));
    let is_vertical_font = font_info.is_some_and(|f| f.is_vertical_font);

    // 同じ TJ 配列内の微小なカーニング調整は1つの語句にまとめ、大きな位置飛びのときだけ別断片へ分ける
    let mut chunk_text = String::new();
    let mut chunk_start_matrix = *text_matrix;

    for item in items {
        if let Some(raw) = object_to_bytes(item) {
            let part = match font_info {
                Some(info) => info.decode_pdf_bytes(raw),
                None => decode_winansi(raw),
            };
            if chunk_text.is_empty() {
                chunk_start_matrix = *text_matrix;
            }
            let adv = estimate_text_advance(&part, font_size);
            if is_vertical_font {
                *text_matrix = text_matrix.translate(0.0, -adv);
            } else {
                *text_matrix = text_matrix.translate(adv, 0.0);
            }
            chunk_text.push_str(&part);
        } else if let Some(adjust) = object_to_f64(item) {
            // PDF 仕様: 調整値は 1/1000 em 単位で引き算する（負の値が前進、正の値が詰め）
            let delta = (-adjust / 1000.0) * font_size;
            if is_vertical_font {
                *text_matrix = text_matrix.translate(0.0, -delta);
            } else {
                *text_matrix = text_matrix.translate(delta, 0.0);
            }

            // 1文字以上の大きな飛びがある場合は、いったん今の塊を確定して別座標の断片へ切る
            if adjust.abs() >= 1000.0 && !chunk_text.is_empty() {
                flush_chunk(
                    &mut chunk_text,
                    chunk_start_matrix,
                    ctm,
                    font_size,
                    is_vertical_font,
                    fragments,
                );
            } else if adjust <= -280.0 && needs_ascii_space(&chunk_text) {
                // 欧文単語の間の空白表現（-280 以上）なら半角スペースを補う
                chunk_text.push(' ');
            }
        }
    }

    if !chunk_text.is_empty() {
        flush_chunk(
            &mut chunk_text,
            chunk_start_matrix,
            ctm,
            font_size,
            is_vertical_font,
            fragments,
        );
    }
}

/// バッファに溜めた `TJ` の文字列塊を1つの `TextFragment` として確定する。
/// chunk_text: 出力する文字列バッファ（空に戻される）、start_matrix: 塊開始時の行列、
/// ctm: ページ変換行列、font_size: フォントサイズ、is_vertical_font: 縦書きか、fragments: 出力先 → 戻り値: なし
fn flush_chunk(
    chunk_text: &mut String,
    start_matrix: Matrix2D,
    ctm: Matrix2D,
    font_size: f64,
    is_vertical_font: bool,
    fragments: &mut Vec<TextFragment>,
) {
    let text = std::mem::take(chunk_text);
    let render_matrix = start_matrix.multiply(ctm);
    let (x, y) = render_matrix.origin();
    let effective_size = (font_size * render_matrix.vertical_scale()).max(1.0);
    let non_ws_chars = text.chars().filter(|c| !c.is_whitespace()).count();
    fragments.push(TextFragment {
        text,
        x,
        y,
        font_size: effective_size,
        non_ws_chars,
        is_vertical_font,
    });
}

/// テキスト断片を Y 座標で近似クラスタリングし、各行の中で X 座標の昇順（左→右）へ並べて行文字列を復元する。
/// fragments: ページ内のテキスト断片一覧 → 戻り値: 上から下へ並んだ行文字列の配列
pub fn group_fragments_into_lines(fragments: &[TextFragment]) -> Vec<String> {
    if fragments.is_empty() {
        return Vec::new();
    }

    // まず Y 座標の高い順（PDF では上が大きい）に並べ、同じ高さの断片どうしが隣り合うようにする
    let mut indices: Vec<usize> = (0..fragments.len()).collect();
    indices.sort_by(|&a, &b| {
        fragments[b]
            .y
            .total_cmp(&fragments[a].y)
            .then_with(|| fragments[a].x.total_cmp(&fragments[b].x))
    });

    // 本棚の段ごとに本を仕分けるように、Y 座標が近い断片を同じ行クラスタへまとめる
    struct LineCluster {
        baseline_y: f64,
        max_font_size: f64,
        items: Vec<usize>,
    }

    let mut clusters: Vec<LineCluster> = Vec::new();
    for idx in indices {
        let frag = &fragments[idx];
        let mut placed = false;

        for cluster in &mut clusters {
            let tolerance = (cluster.max_font_size.max(frag.font_size) * 0.45).max(3.0);
            if (cluster.baseline_y - frag.y).abs() <= tolerance {
                let n = cluster.items.len() as f64;
                cluster.baseline_y = (cluster.baseline_y * n + frag.y) / (n + 1.0);
                cluster.max_font_size = cluster.max_font_size.max(frag.font_size);
                cluster.items.push(idx);
                placed = true;
                break;
            }
        }

        if !placed {
            clusters.push(LineCluster {
                baseline_y: frag.y,
                max_font_size: frag.font_size,
                items: vec![idx],
            });
        }
    }

    // 行クラスタ全体を上から下（Y の降順）に確定させる
    clusters.sort_by(|a, b| b.baseline_y.total_cmp(&a.baseline_y));

    let mut lines = Vec::with_capacity(clusters.len());
    for mut cluster in clusters {
        // 同じ行の中は左から右（X の昇順）に並べる
        cluster
            .items
            .sort_by(|&a, &b| fragments[a].x.total_cmp(&fragments[b].x));

        let mut line = String::new();
        let mut prev_end_x: Option<f64> = None;

        for idx in cluster.items {
            let frag = &fragments[idx];
            if let Some(end_x) = prev_end_x {
                let gap = frag.x - end_x;
                // 前の断片との間に十分な空きがあり、かつ欧文単語どうしや明示的な列区切りならスペースを1つ挟む
                let space_threshold = (frag.font_size * 0.45).max(4.0);
                if gap > space_threshold
                    && !line.ends_with(char::is_whitespace)
                    && !frag.text.starts_with(char::is_whitespace)
                    && (needs_ascii_space(&line) || gap > frag.font_size * 1.2)
                {
                    line.push(' ');
                }
            }
            line.push_str(&frag.text);
            let width = estimate_text_advance(&frag.text, frag.font_size);
            prev_end_x = Some(frag.x + width);
        }

        let trimmed = line.trim().to_string();
        if !trimmed.is_empty() {
            lines.push(trimmed);
        }
    }

    lines
}

/// ページ内の `/Resources` -> `/XObject` を辿り、画像（`/Subtype /Image`）の個数を数える。
/// doc: PDF ドキュメント、page_id: ページオブジェクト ID → 戻り値: 画像 XObject の個数
fn count_page_images(doc: &Document, page_id: ObjectId) -> usize {
    let Some(res_dict) = find_effective_resources(doc, page_id) else {
        return 0;
    };
    let mut visited = HashSet::new();
    count_images_in_resources(doc, res_dict, &mut visited, 0)
}

/// Resources 辞書内の XObject を再帰的に（Form XObject 内も含め最大8階層まで）走査して画像を数える。
/// doc: PDF ドキュメント、res_dict: Resources 辞書、visited: 循環防止セット、depth: 現在の深さ → 戻り値: 画像数
fn count_images_in_resources(
    doc: &Document,
    res_dict: &lopdf::Dictionary,
    visited: &mut HashSet<ObjectId>,
    depth: usize,
) -> usize {
    if depth > 8 {
        return 0;
    }
    let Ok(xobj_entry) = res_dict.get(b"XObject") else {
        return 0;
    };
    let Some(xobj_dict) = resolve_dict(doc, xobj_entry) else {
        return 0;
    };

    let mut count = 0usize;
    // ページに貼られた部品棚（XObject）を点検し、写真・スキャン画像（/Image）を数える
    for (_, val) in xobj_dict.iter() {
        if let Object::Reference(id) = val {
            if !visited.insert(*id) {
                continue;
            }
        }
        let Some(dict) = resolve_dict(doc, val) else {
            continue;
        };
        let subtype = dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok());
        match subtype {
            Some(b"Image") => {
                count += 1;
            }
            Some(b"Form") => {
                if let Ok(sub_res) = dict.get(b"Resources") {
                    if let Some(sub_res_dict) = resolve_dict(doc, sub_res) {
                        count += count_images_in_resources(doc, sub_res_dict, visited, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }

    count
}

/// 6個の数値オペランドから 2D アフィン変換行列を作る。
/// operands: PDF オペランド配列 → 戻り値: 変換行列（不足時は None）
fn parse_matrix_operands(operands: &[Object]) -> Option<Matrix2D> {
    if operands.len() < 6 {
        return None;
    }
    Some(Matrix2D {
        a: object_to_f64(&operands[0])?,
        b: object_to_f64(&operands[1])?,
        c: object_to_f64(&operands[2])?,
        d: object_to_f64(&operands[3])?,
        e: object_to_f64(&operands[4])?,
        f: object_to_f64(&operands[5])?,
    })
}

/// PDF オブジェクトの整数または実数を `f64` として取り出す。
/// obj: 対象オブジェクト → 戻り値: 浮動小数点数（数値以外なら None）
fn object_to_f64(obj: &Object) -> Option<f64> {
    match obj {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r as f64),
        _ => None,
    }
}

/// PDF の文字列オブジェクトから生バイトスライスを取り出す。
/// obj: 対象オブジェクト → 戻り値: バイト列参照（文字列以外なら None）
fn object_to_bytes(obj: &Object) -> Option<&[u8]> {
    match obj {
        Object::String(bytes, _) => Some(bytes.as_slice()),
        _ => None,
    }
}

/// 文字列の見た目幅を簡易見積もりする（全角は 1.0em、半角は 0.55em として計算）。
/// text: 文字列、font_size: フォントサイズ → 戻り値: 推定幅（ポイント）
fn estimate_text_advance(text: &str, font_size: f64) -> f64 {
    let units: f64 = text
        .chars()
        .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
        .sum();
    units * font_size
}

/// 直前の文字列末尾が英数字であり、単語区切りスペースを補うべきか判定する。
/// text: 直前までの文字列 → 戻り値: 末尾が ASCII 英数字なら true
fn needs_ascii_space(text: &str) -> bool {
    text.chars()
        .last()
        .is_some_and(|c| c.is_ascii_alphanumeric())
}
