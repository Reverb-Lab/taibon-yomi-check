// font.rs — PDF ページのフォント辞書を読み取り、ToUnicode CMap・縦書き判定・文字復号を管理するモジュール
// Identity-H / Identity-V / WMode 1 / WinAnsi フォールバックを安全に処理する

use std::collections::HashMap;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::cmap::{ToUnicodeCMap, decode_utf16be_hex, parse_tounicode_cmap};

/// ページ内で定義されている1つのフォント（例: `/F1`）の復号・縦書き情報を保持する構造体
#[derive(Debug, Clone)]
pub struct FontInfo {
    /// PDF ページ内のフォント参照名（例: `"F1"`）
    pub resource_name: String,
    /// フォントのエンコーディング名（例: `"Identity-H"`, `"Identity-V"`, `"WinAnsiEncoding"`）
    pub encoding_name: Option<String>,
    /// 縦書きフォント（`-V` 終了または `/WMode 1`）かどうか
    pub is_vertical_font: bool,
    /// 2バイト CID（Character Identifier：日本語等の多文字種を2バイト番号で扱う方式）かどうか
    pub is_two_byte_cid: bool,
    /// 添付されている `ToUnicode` CMap（存在する場合）
    pub to_unicode: Option<ToUnicodeCMap>,
}

impl FontInfo {
    /// このフォントのルールを使って、PDF の文字列バイト列を Unicode 文字列へ復号する。
    /// raw: `Tj` / `TJ` 等に渡された生バイト列 → 戻り値: 復号された文字列
    pub fn decode_pdf_bytes(&self, raw: &[u8]) -> String {
        // 最優先: ToUnicode CMap があれば、PDF 作者が明示した正しい対応表で変換する
        if let Some(cmap) = &self.to_unicode {
            return cmap.decode_bytes(raw);
        }

        // 次点: 2バイト CID かつ偶数長で UTF-16BE として読める場合は UTF-16BE 復号を試す
        if self.is_two_byte_cid && raw.len() >= 2 && raw.len() % 2 == 0 {
            if let Some(decoded) = decode_utf16be_hex(raw) {
                if decoded.chars().all(|c| !c.is_control() || c == '\t') {
                    return decoded;
                }
            }
        }

        // 最終フォールバック: 欧文 PDF で一般的な WinAnsi（Windows-1252）/ ASCII として1バイトずつ変換する
        decode_winansi(raw)
    }
}

/// 指定したページ（および親の `/Pages` ノードから継承された `/Resources`）のフォント一覧を収集する。
/// doc: 解析済み PDF ドキュメント、page_id: 対象ページのオブジェクト ID → 戻り値: フォント名 -> FontInfo のマップ
pub fn collect_page_fonts(doc: &Document, page_id: ObjectId) -> HashMap<String, FontInfo> {
    let mut fonts = HashMap::new();

    // ページ自身の Resources だけでなく、親ノードから継承された Resources も辿って見落としを防ぐ
    let Some(resources_dict) = find_effective_resources(doc, page_id) else {
        return fonts;
    };

    let Ok(font_dict_obj) = resources_dict.get(b"Font") else {
        return fonts;
    };
    let Some(font_dict) = resolve_dict(doc, font_dict_obj) else {
        return fonts;
    };

    // フォント棚に並んでいる `/F1`, `/F2` などを1つずつ取り出して中身の仕様書を確認する
    for (key, value) in font_dict.iter() {
        let resource_name = String::from_utf8_lossy(key).into_owned();
        if let Some(dict) = resolve_dict(doc, value) {
            let info = inspect_font_dict(doc, &resource_name, dict);
            fonts.insert(resource_name, info);
        }
    }

    fonts
}

/// 1つのフォント辞書からエンコーディング・縦書き属性・ToUnicode CMap を読み取る。
/// doc: PDF ドキュメント、resource_name: フォント名、dict: フォント辞書 → 戻り値: 解析済み FontInfo
fn inspect_font_dict(doc: &Document, resource_name: &str, dict: &Dictionary) -> FontInfo {
    let subtype = dict
        .get(b"Subtype")
        .ok()
        .and_then(|o| o.as_name().ok())
        .map(|n| String::from_utf8_lossy(n).into_owned());

    let mut encoding_name: Option<String> = None;
    let mut is_vertical_font = false;

    // `/WMode 1` がフォント辞書直下に書かれていれば縦書き（Writing Mode 1 = 縦組み）とみなす
    if has_wmode_vertical(dict) {
        is_vertical_font = true;
    }

    // `/Encoding` が名前（例: `/Identity-V`）か辞書/ストリームかを調べて縦書き指定を検知する
    if let Ok(enc_obj) = dict.get(b"Encoding") {
        let resolved_enc = resolve_object(doc, enc_obj);
        match resolved_enc {
            Some(Object::Name(name_bytes)) => {
                let name = String::from_utf8_lossy(name_bytes).into_owned();
                if is_vertical_encoding_name(&name) {
                    is_vertical_font = true;
                }
                encoding_name = Some(name);
            }
            Some(Object::Stream(stream)) => {
                if has_wmode_vertical(&stream.dict) {
                    is_vertical_font = true;
                }
                if let Ok(cmap_name) = stream.dict.get(b"CMapName").and_then(|o| o.as_name()) {
                    let name = String::from_utf8_lossy(cmap_name).into_owned();
                    if is_vertical_encoding_name(&name) {
                        is_vertical_font = true;
                    }
                    encoding_name = Some(name);
                }
                if let Ok(content) = stream.decompressed_content() {
                    if stream_mentions_wmode_one(&content) {
                        is_vertical_font = true;
                    }
                }
            }
            Some(Object::Dictionary(enc_dict)) => {
                if has_wmode_vertical(enc_dict) {
                    is_vertical_font = true;
                }
                if let Ok(base_enc) = enc_dict.get(b"BaseEncoding").and_then(|o| o.as_name()) {
                    let name = String::from_utf8_lossy(base_enc).into_owned();
                    if is_vertical_encoding_name(&name) {
                        is_vertical_font = true;
                    }
                    encoding_name = Some(name);
                }
            }
            _ => {}
        }
    }

    // Type0（複合フォント）の子フォント `/DescendantFonts` 側に `/WMode 1` が書かれている場合も確認する
    if let Ok(desc_obj) = dict.get(b"DescendantFonts") {
        if let Some(Object::Array(arr)) = resolve_object(doc, desc_obj) {
            for item in arr {
                if let Some(cid_dict) = resolve_dict(doc, item) {
                    if has_wmode_vertical(cid_dict) {
                        is_vertical_font = true;
                    }
                }
            }
        }
    }

    // `/ToUnicode` ストリームがあれば展開して文字変換辞書を作る
    let mut to_unicode: Option<ToUnicodeCMap> = None;
    if let Ok(tu_obj) = dict.get(b"ToUnicode") {
        if let Some(Object::Stream(stream)) = resolve_object(doc, tu_obj) {
            if has_wmode_vertical(&stream.dict) {
                is_vertical_font = true;
            }
            // FlateDecode 等で圧縮されていれば展開し、無圧縮ならそのまま生バイト列を読む
            let raw_bytes = stream
                .decompressed_content()
                .unwrap_or_else(|_| stream.content.clone());
            if stream_mentions_wmode_one(&raw_bytes) {
                is_vertical_font = true;
            }
            let parsed = parse_tounicode_cmap(&raw_bytes);
            if !parsed.is_empty() {
                to_unicode = Some(parsed);
            }
        }
    }

    // Type0 フォントや Identity-H / Identity-V、または 2バイト CMap があれば2バイト CID フォントと判定する
    let is_two_byte_cid = matches!(subtype.as_deref(), Some("Type0"))
        || matches!(
            encoding_name.as_deref(),
            Some("Identity-H") | Some("Identity-V")
        )
        || to_unicode
            .as_ref()
            .is_some_and(ToUnicodeCMap::has_two_byte_codes);

    FontInfo {
        resource_name: resource_name.to_string(),
        encoding_name,
        is_vertical_font,
        is_two_byte_cid,
        to_unicode,
    }
}

/// ページ自身または親の `/Pages` ノードから有効な `/Resources` 辞書を取得する。
/// doc: PDF ドキュメント、page_id: 対象ページ ID → 戻り値: 見つかった Resources 辞書
pub fn find_effective_resources<'a>(doc: &'a Document, page_id: ObjectId) -> Option<&'a Dictionary> {
    let mut current_id = Some(page_id);
    // 循環参照で無限ループしないよう、親を辿る回数は最大 32 階層までに制限する
    for _ in 0..32 {
        let id = current_id?;
        let dict = doc.get_object(id).ok()?.as_dict().ok()?;
        if let Ok(res_obj) = dict.get(b"Resources") {
            if let Some(res_dict) = resolve_dict(doc, res_obj) {
                return Some(res_dict);
            }
        }
        current_id = dict
            .get(b"Parent")
            .ok()
            .and_then(|o| o.as_reference().ok());
    }
    None
}

/// PDF オブジェクトが間接参照（`12 0 R` のような付箋リンク）なら実体まで辿って返す。
/// doc: PDF ドキュメント、obj: 対象オブジェクト → 戻り値: 実体オブジェクトの参照
pub fn resolve_object<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    let mut current = obj;
    for _ in 0..16 {
        match current {
            Object::Reference(id) => {
                current = doc.get_object(*id).ok()?;
            }
            _ => return Some(current),
        }
    }
    None
}

/// PDF オブジェクトを間接参照込みで辞書（Dictionary）として取り出す。
/// doc: PDF ドキュメント、obj: 対象オブジェクト → 戻り値: 辞書参照
pub fn resolve_dict<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Dictionary> {
    match resolve_object(doc, obj)? {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

/// エンコーディング名が縦書き規約（末尾が `-V`）に一致するか判定する。
/// name: エンコーディング名 → 戻り値: 縦書き名なら true
fn is_vertical_encoding_name(name: &str) -> bool {
    name.ends_with("-V") || name.ends_with("_V")
}

/// 辞書内に `/WMode 1`（PDF 仕様における縦書きモード指定）が含まれるか調べる。
/// dict: 検査対象の PDF 辞書 → 戻り値: 縦書き指定なら true
fn has_wmode_vertical(dict: &Dictionary) -> bool {
    dict.get(b"WMode")
        .ok()
        .and_then(|o| o.as_i64().ok())
        .is_some_and(|mode| mode == 1)
}

/// CMap ストリーム本文に `/WMode 1` が記述されているか簡易検査する。
/// bytes: CMap 生バイト列 → 戻り値: `/WMode 1` を含めば true
fn stream_mentions_wmode_one(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    // 空白や改行を1スペースに正規化して `/WMode 1` を安全に検出する
    let normalized: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    normalized.contains("/WMode 1")
}

/// WinAnsi（Windows-1252）バイト列を Unicode 文字列へ変換する。
/// raw: 1バイト文字コードの配列 → 戻り値: 復号された文字列
pub fn decode_winansi(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    // Windows-1252 の拡張領域（0x80〜0x9F）だけ個別変換し、それ以外は Unicode 番号へ直接写す
    for &b in raw {
        let ch = match b {
            0x80 => '\u{20AC}',
            0x82 => '\u{201A}',
            0x83 => '\u{0192}',
            0x84 => '\u{201E}',
            0x85 => '\u{2026}',
            0x86 => '\u{2020}',
            0x87 => '\u{2021}',
            0x88 => '\u{02C6}',
            0x89 => '\u{2030}',
            0x8A => '\u{0160}',
            0x8B => '\u{2039}',
            0x8C => '\u{0152}',
            0x8E => '\u{017D}',
            0x91 => '\u{2018}',
            0x92 => '\u{2019}',
            0x93 => '\u{201C}',
            0x94 => '\u{201D}',
            0x95 => '\u{2022}',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            0x98 => '\u{02DC}',
            0x99 => '\u{2122}',
            0x9A => '\u{0161}',
            0x9B => '\u{203A}',
            0x9C => '\u{0153}',
            0x9E => '\u{017E}',
            0x9F => '\u{0178}',
            0x09 | 0x0A | 0x0D | 0x20..=0x7E | 0xA0..=0xFF => b as char,
            _ => continue,
        };
        out.push(ch);
    }
    out
}
