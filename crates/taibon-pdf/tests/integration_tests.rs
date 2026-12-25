// integration_tests.rs — テスト用合成日本語 PDF 4種＋不正 PDF ガードの自動結合テスト
// 外部の実台本ファイルには一切依存せず、lopdf と flate2 で毎回メモリ上に合成 PDF を組み立てて検証する

use std::collections::HashMap;
use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, Stream, StringFormat, dictionary};
use taibon_pdf::{LayoutStatus, extract_from_bytes, extract_from_bytes_json};

/// 指定した文字列集合から 2バイト CID（文字番号）対応表と ToUnicode CMap ストリームを自動生成する補助構造体
struct SyntheticCidFont {
    /// 文字 -> 2バイト CID コード（例: `'あ' -> [0x00, 0x01]`）
    char_to_cid: HashMap<char, [u8; 2]>,
    /// 登録順の `(cid, char)` 一覧
    entries: Vec<([u8; 2], char)>,
}

impl SyntheticCidFont {
    /// テストで使う文字列群をすべて登録し、重複のない 2バイト CID 表を作る。
    /// texts: PDF 内に描画するすべての文字列 → 戻り値: SyntheticCidFont
    fn from_texts(texts: &[&str]) -> Self {
        let mut char_to_cid = HashMap::new();
        let mut entries = Vec::new();
        let mut next_cid: u16 = 1;

        // 登場する文字に 0x0001 から順番に背番号を割り振っていく（名簿作りのイメージ）
        for text in texts {
            for ch in text.chars() {
                if !char_to_cid.contains_key(&ch) {
                    let cid = next_cid.to_be_bytes();
                    char_to_cid.insert(ch, cid);
                    entries.push((cid, ch));
                    next_cid += 1;
                }
            }
        }

        Self {
            char_to_cid,
            entries,
        }
    }

    /// 文字列を 2バイト CID の生バイト列へエンコードする。
    /// text: 変換したい文字列 → 戻り値: PDF の `Tj` / `TJ` へ渡すバイト列
    fn encode(&self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() * 2);
        for ch in text.chars() {
            if let Some(cid) = self.char_to_cid.get(&ch) {
                out.extend_from_slice(cid);
            }
        }
        out
    }

    /// PDF 埋め込み用の `ToUnicode` CMap テキストを生成する（サロゲートペアにも対応）。
    /// 引数なし → 戻り値: CMap のバイト列
    fn build_tounicode_cmap(&self) -> Vec<u8> {
        let mut s = String::new();
        s.push_str("/CIDInit /ProcSet findresource begin\n");
        s.push_str("12 dict begin\nbegincmap\n");
        s.push_str("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
        s.push_str(&format!("{} beginbfchar\n", self.entries.len()));

        // 各文字を UTF-16BE の16進数表記へ変換し、1行ずつ対応表へ書き出す
        for (cid, ch) in &self.entries {
            let mut utf16_buf = [0u16; 2];
            let units = ch.encode_utf16(&mut utf16_buf);
            let mut hex_dst = String::new();
            for u in units {
                hex_dst.push_str(&format!("{u:04X}"));
            }
            s.push_str(&format!("<{:02X}{:02X}> <{}>\n", cid[0], cid[1], hex_dst));
        }

        s.push_str("endbfchar\nendcmap\nend\nend\n");
        s.into_bytes()
    }
}

/// バイト列を zlib（FlateDecode：PDF で最も広く使われる可逆圧縮形式）で圧縮する。
/// raw: 圧縮前のバイト列 → 戻り値: 圧縮済みバイト列
fn flate_compress(raw: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(raw).expect("zlib write");
    encoder.finish().expect("zlib finish")
}

/// 合成 Type0 日本語フォントと指定された描画命令から、メモリ上の完全な PDF バイト列を組み立てる。
/// cid_font: CID 変換表、encoding_name: `"Identity-H"` や `"Identity-V"`、wmode: `Some(1)` 等、
/// operations: ページ描画命令列、compress_streams: FlateDecode 圧縮するか → 戻り値: PDF バイト列
fn build_synthetic_text_pdf(
    cid_font: &SyntheticCidFont,
    encoding_name: &str,
    wmode: Option<i64>,
    operations: Vec<Operation>,
    compress_streams: bool,
) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();

    // ToUnicode CMap ストリームを必要に応じて FlateDecode 圧縮して PDF に埋め込む
    let cmap_raw = cid_font.build_tounicode_cmap();
    let cmap_stream = if compress_streams {
        Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            flate_compress(&cmap_raw),
        )
    } else {
        Stream::new(Dictionary::new(), cmap_raw)
    };
    let to_unicode_id = doc.add_object(cmap_stream);

    // Type0 日本語フォント辞書を構築する（必要なら WMode を付与して縦書き PDF を再現する）
    let mut font_dict = dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => "SyntheticJP-Regular",
        "Encoding" => encoding_name,
        "ToUnicode" => to_unicode_id,
    };
    if let Some(mode) = wmode {
        font_dict.set("WMode", mode);
    }
    let font_id = doc.add_object(font_dict);

    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => font_id,
        },
    });

    // ページ描画ストリームをエンコードし、必要なら FlateDecode で圧縮する
    let content = Content { operations };
    let content_raw = content.encode().expect("encode content");
    let content_stream = if compress_streams {
        Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            flate_compress(&content_raw),
        )
    } else {
        Stream::new(Dictionary::new(), content_raw)
    };
    let content_id = doc.add_object(content_stream);

    // ページ辞書・ページ一覧・ルートカタログを接続して PDF を完成させる
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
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
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let mut out = Vec::new();
    doc.save_to(&mut out).expect("save synthetic pdf");
    out
}

/// テスト①: 正常横書きデータ PDF（ToUnicode CMap + Identity-H + FlateDecode 圧縮 + サロゲートペア文字）
#[test]
fn test_01_normal_horizontal_japanese_pdf_exact_match() {
    let line1 = "早急に代替案を精査し、重複した記述を割愛します。";
    let line2 = "橋を渡る前に、端の席で箸を置いた。拡張漢字𠀋も復号する。";
    let cid_font = SyntheticCidFont::from_texts(&[line1, line2]);

    // 圧縮ストリーム内に 2 行の横書き日本語テキストを配置する
    let ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 12.into()]),
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 72.into(), 760.into()],
        ),
        Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(line1), StringFormat::Hexadecimal)],
        ),
        Operation::new("Td", vec![0.into(), (-20).into()]),
        Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(line2), StringFormat::Hexadecimal)],
        ),
        Operation::new("ET", vec![]),
    ];

    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-H", None, ops, true);
    let result = extract_from_bytes(&pdf_bytes);

    assert_eq!(result.status, LayoutStatus::HorizontalOk);
    assert!(!result.manual_paste_recommended);
    assert!(result.warning_message.is_none());
    assert_eq!(result.pages.len(), 1);
    assert_eq!(result.pages[0].lines, vec![line1.to_string(), line2.to_string()]);
    assert_eq!(result.full_text, format!("{line1}\n{line2}"));

    // JSON 出力関数も正常な JSON としてパースできることを確認する
    let json_text = extract_from_bytes_json(&pdf_bytes);
    let parsed: serde_json::Value = serde_json::from_str(&json_text).expect("valid json");
    assert_eq!(parsed["status"], "HorizontalOk");
}

/// テスト②: 横書きセリフ台本 PDF（話者名＋複数行セリフ、TJ カーニング＆ストリーム逆順配置からの正しい行復元）
#[test]
fn test_02_horizontal_dialogue_script_pdf_order_restoration() {
    let speaker1 = "立花：";
    let body1_a = "この企画の趣旨を踏まえ、";
    let body1_b = "明日の収録までに台本の読みを確認してください。";
    let line2 = "ナレーター：冷たい雨が降る午後に、甘い飴をひとつ口に含んだ。";
    let line3 = "立花：本当にその読み方で大丈夫ですか、声に出して確かめましょう。";

    let cid_font = SyntheticCidFont::from_texts(&[speaker1, body1_a, body1_b, line2, line3]);

    // 意図的にストリーム上の出現順を「3行目 → 1行目の後半 → 1行目の話者名 → 2行目」に入れ替え、
    // Y 降順・X 昇順の座標グルーピングで自然な台本順へ復元できることを実証する
    let ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 11.into()]),
        // 先に3行目（Y=700）を描画
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 72.into(), 700.into()],
        ),
        Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(line3), StringFormat::Hexadecimal)],
        ),
        // 1行目の後半セリフ（X=110, Y=760）を TJ カーニング付きで描画
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 110.into(), 760.into()],
        ),
        Operation::new(
            "TJ",
            vec![Object::Array(vec![
                Object::String(cid_font.encode(body1_a), StringFormat::Hexadecimal),
                Object::Integer(-40),
                Object::String(cid_font.encode(body1_b), StringFormat::Hexadecimal),
            ])],
        ),
        // 1行目の話者名（X=72, Y=760）を後から描画
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 72.into(), 760.into()],
        ),
        Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(speaker1), StringFormat::Hexadecimal)],
        ),
        // 2行目（X=72, Y=730）を TL + T* の代わりに TD で移動して描画
        Operation::new("TD", vec![0.into(), (-30).into()]),
        Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(line2), StringFormat::Hexadecimal)],
        ),
        Operation::new("ET", vec![]),
    ];

    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-H", None, ops, true);
    let result = extract_from_bytes(&pdf_bytes);

    assert_eq!(result.status, LayoutStatus::HorizontalOk);
    assert!(!result.manual_paste_recommended);
    assert_eq!(
        result.pages[0].lines,
        vec![
            format!("{speaker1}{body1_a}{body1_b}"),
            line2.to_string(),
            line3.to_string(),
        ]
    );
    assert_eq!(result.metrics.vertical_step_ratio, 0.0);
}

/// テスト③-A: 縦書き構造 PDF（Identity-V + WMode 1 フォント指定による検知）
#[test]
fn test_03a_vertical_pdf_detected_by_font_and_wmode() {
    let vertical_text = "縦書き台本のテスト文章です";
    let cid_font = SyntheticCidFont::from_texts(&[vertical_text]);

    // 1文字ずつ下方向（dy = -16）へ進めながら縦組みを描画する
    let mut ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 14.into()]),
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 500.into(), 760.into()],
        ),
    ];
    for (idx, ch) in vertical_text.chars().enumerate() {
        if idx > 0 {
            ops.push(Operation::new("Td", vec![0.into(), (-16).into()]));
        }
        let s = ch.to_string();
        ops.push(Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(&s), StringFormat::Hexadecimal)],
        ));
    }
    ops.push(Operation::new("ET", vec![]));

    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-V", Some(1), ops, true);
    let result = extract_from_bytes(&pdf_bytes);

    assert_eq!(result.status, LayoutStatus::VerticalDetected);
    assert!(result.manual_paste_recommended);
    assert!(result.metrics.has_vertical_font);
    assert!(result.metrics.vertical_step_ratio >= 0.9);
    assert!(
        result
            .warning_message
            .as_deref()
            .is_some_and(|m| m.contains("縦書き") && m.contains("手動"))
    );
}

/// テスト③-B: 縦書き構造 PDF（フォント名が Identity-H でも座標が1文字ずつ縦進行するパターンを検知）
#[test]
fn test_03b_vertical_pdf_detected_by_coordinate_progression_alone() {
    let vertical_text = "座標進行だけで縦書きを検知する";
    let cid_font = SyntheticCidFont::from_texts(&[vertical_text]);

    let mut ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 14.into()]),
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 480.into(), 760.into()],
        ),
    ];
    for (idx, ch) in vertical_text.chars().enumerate() {
        if idx > 0 {
            ops.push(Operation::new("Td", vec![0.into(), (-16).into()]));
        }
        let s = ch.to_string();
        ops.push(Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(&s), StringFormat::Hexadecimal)],
        ));
    }
    ops.push(Operation::new("ET", vec![]));

    // フォント指定をわざと横書き名（Identity-H）にして、座標進行率だけで縦書きを掴めるか検証する
    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-H", None, ops, false);
    let result = extract_from_bytes(&pdf_bytes);

    assert_eq!(result.status, LayoutStatus::VerticalDetected);
    assert!(!result.metrics.has_vertical_font);
    assert!(result.metrics.vertical_step_ratio >= 0.9);
    assert!(result.manual_paste_recommended);
}

/// テスト④: 画像のみスキャン PDF（/XObject /Image のみ、テキストオペレータなし → ImageOnlyWarning）
#[test]
fn test_04_image_only_scan_pdf_triggers_ocr_warning() {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();

    // 1x1 ピクセルの最小ダミー画像 XObject を作成してページへ貼り付ける
    let image_stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 1,
            "Height" => 1,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        },
        vec![0xFF],
    );
    let image_id = doc.add_object(image_stream);

    let resources_id = doc.add_object(dictionary! {
        "XObject" => dictionary! {
            "Im1" => image_id,
        },
    });

    // テキスト命令を一切含まず、画像貼り付け（Do）だけのページストリームを作る
    let content = Content {
        operations: vec![
            Operation::new("q", vec![]),
            Operation::new(
                "cm",
                vec![595.into(), 0.into(), 0.into(), 842.into(), 0.into(), 0.into()],
            ),
            Operation::new("Do", vec!["Im1".into()]),
            Operation::new("Q", vec![]),
        ],
    };
    let content_id = doc.add_object(Stream::new(
        Dictionary::new(),
        content.encode().expect("encode"),
    ));

    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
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
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let mut pdf_bytes = Vec::new();
    doc.save_to(&mut pdf_bytes).expect("save scan pdf");

    let result = extract_from_bytes(&pdf_bytes);
    assert_eq!(result.status, LayoutStatus::ImageOnlyWarning);
    assert!(result.metrics.is_image_only);
    assert_eq!(result.metrics.total_chars, 0);
    assert_eq!(result.metrics.image_xobject_count, 1);
    assert!(result.manual_paste_recommended);
    assert!(
        result
            .warning_message
            .as_deref()
            .is_some_and(|m| m.contains("OCR") && m.contains("手動"))
    );
}

/// テスト⑤: 細切れ1文字行崩れ PDF（段組崩れ疑い → FragmentedWarning）
#[test]
fn test_05_fragmented_single_char_lines_triggers_warning() {
    let chars = ["あ", "い", "う", "え", "お", "か", "き", "く"];
    let cid_font = SyntheticCidFont::from_texts(&chars);

    // 各行が1文字しかなく、かつ横方向へ大きくバラけている（dx > dy で縦進行ではない）崩れレイアウトを再現
    let mut ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 12.into()]),
    ];
    for (idx, ch) in chars.iter().enumerate() {
        let x = 60 + (idx as i64) * 55;
        let y = 760 - (idx as i64) * 20;
        ops.push(Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), x.into(), y.into()],
        ));
        ops.push(Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(ch), StringFormat::Hexadecimal)],
        ));
    }
    ops.push(Operation::new("ET", vec![]));

    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-H", None, ops, false);
    let result = extract_from_bytes(&pdf_bytes);

    assert_eq!(result.status, LayoutStatus::FragmentedWarning);
    assert!(result.metrics.single_char_line_ratio >= 0.9);
    assert!(result.manual_paste_recommended);
}

/// テスト⑥: 壊れたバイト列・空バイト列・暗号化トレーラー付き PDF の安全なエラーハンドリング
#[test]
fn test_06_corrupt_and_encrypted_pdf_safe_handling() {
    // 空データと破損データでパニックせず EncryptedOrCorrupt を返すことを確認
    let empty_res = extract_from_bytes(&[]);
    assert_eq!(empty_res.status, LayoutStatus::EncryptedOrCorrupt);
    assert!(empty_res.manual_paste_recommended);

    let corrupt_res = extract_from_bytes(b"%PDF-1.7\nthis is corrupted garbage bytes");
    assert_eq!(corrupt_res.status, LayoutStatus::EncryptedOrCorrupt);
    assert!(corrupt_res.manual_paste_recommended);

    // `/Encrypt` 辞書を持つ最小 PDF を組み立て、暗号化判定が安全に働くことを検証する
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    let encrypt_id = doc.add_object(dictionary! {
        "Filter" => "Standard",
        "V" => 2,
        "R" => 3,
        "Length" => 128,
        "P" => -4,
        "O" => Object::String(vec![0u8; 32], StringFormat::Hexadecimal),
        "U" => Object::String(vec![0u8; 32], StringFormat::Hexadecimal),
    });
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Encrypt", encrypt_id);

    let mut encrypted_bytes = Vec::new();
    doc.save_to(&mut encrypted_bytes).expect("save encrypted marker pdf");

    let enc_res = extract_from_bytes(&encrypted_bytes);
    assert_eq!(enc_res.status, LayoutStatus::EncryptedOrCorrupt);
    assert!(enc_res.manual_paste_recommended);
}

/// テスト⑦: WinAnsi フォールバック・T*/'/" 改行描画オペレータの動作検証
#[test]
fn test_07_winansi_fallback_and_quote_operators() {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();

    // ToUnicode を持たない標準 Type1 Helvetica フォント（WinAnsiEncoding）を作る
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });

    // TL + T* + ' + " の各テキスト移動・描画オペレータを使って4行を出力する
    let content = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
            Operation::new("TL", vec![18.into()]),
            Operation::new(
                "Tm",
                vec![1.into(), 0.into(), 0.into(), 1.into(), 72.into(), 760.into()],
            ),
            Operation::new(
                "Tj",
                vec![Object::String(b"Line1: Hello".to_vec(), StringFormat::Literal)],
            ),
            Operation::new("T*", vec![]),
            Operation::new(
                "Tj",
                vec![Object::String(b"Line2: Script".to_vec(), StringFormat::Literal)],
            ),
            Operation::new(
                "'",
                vec![Object::String(b"Line3: QuoteOp".to_vec(), StringFormat::Literal)],
            ),
            Operation::new(
                "\"",
                vec![
                    0.into(),
                    0.into(),
                    Object::String(b"Line4: DoubleQuote".to_vec(), StringFormat::Literal),
                ],
            ),
            Operation::new("ET", vec![]),
        ],
    };
    let content_id = doc.add_object(Stream::new(
        Dictionary::new(),
        content.encode().expect("encode"),
    ));

    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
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
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let mut pdf_bytes = Vec::new();
    doc.save_to(&mut pdf_bytes).expect("save winansi pdf");

    let result = extract_from_bytes(&pdf_bytes);
    assert_eq!(result.status, LayoutStatus::HorizontalOk);
    assert_eq!(
        result.pages[0].lines,
        vec![
            "Line1: Hello".to_string(),
            "Line2: Script".to_string(),
            "Line3: QuoteOp".to_string(),
            "Line4: DoubleQuote".to_string(),
        ]
    );
}

/// テスト⑧: CLI バイナリ `taibon-pdf-cli extract <pdf_path>` の実ファイル入出力と JSON 整合性を検証する
#[test]
fn test_08_cli_extract_json_end_to_end() {
    let line = "ナレーター：ローカル抽出の動作確認テキストです。";
    let cid_font = SyntheticCidFont::from_texts(&[line]);
    let ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 12.into()]),
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 72.into(), 750.into()],
        ),
        Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(line), StringFormat::Hexadecimal)],
        ),
        Operation::new("ET", vec![]),
    ];
    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-H", None, ops, true);

    // テスト終了時に確実に削除する一時ファイルへ合成 PDF を書き出し、CLI 実行結果を検証する
    let tmp_path = std::env::temp_dir().join(format!(
        "taibon_pdf_cli_test_{}.pdf",
        std::process::id()
    ));
    std::fs::write(&tmp_path, &pdf_bytes).expect("write temp synthetic pdf");

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_taibon-pdf-cli"))
        .arg("extract")
        .arg(&tmp_path)
        .output()
        .expect("run taibon-pdf-cli");

    let _ = std::fs::remove_file(&tmp_path);

    assert!(output.status.success(), "CLI stderr: {}", String::from_utf8_lossy(&output.stderr));
    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("CLI output must be valid JSON");
    assert_eq!(parsed["status"], "HorizontalOk");
    assert_eq!(parsed["full_text"], line);
    assert_eq!(parsed["manual_paste_recommended"], false);
}

/// テスト⑨: 1,000字超の横書き日本語台本 PDF（FlateDecode 圧縮）の完全抽出一致と処理時間計測
#[test]
fn test_09_thousand_char_horizontal_script_speed_and_accuracy() {
    let base_lines = [
        "ナレーター：早急に代替案を精査し、重複した記述を割愛します。",
        "立花：橋を渡る前に、端の席で箸を置いた。冷たい雨が降る午後に甘い飴を口に含んだ。",
        "進行役：この企画の趣旨を踏まえ、明日の収録までに台本の読みを確認してください。",
    ];
    let mut lines: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    let mut idx = 0usize;
    while total_chars < 1050 {
        let line = format!("【{:02}】{}", idx + 1, base_lines[idx % base_lines.len()]);
        total_chars += line.chars().count();
        lines.push(line);
        idx += 1;
    }

    let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let cid_font = SyntheticCidFont::from_texts(&line_refs);

    let mut ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 10.into()]),
        Operation::new("TL", vec![14.into()]),
        Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 50.into(), 800.into()],
        ),
    ];
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            ops.push(Operation::new("T*", vec![]));
        }
        ops.push(Operation::new(
            "Tj",
            vec![Object::String(cid_font.encode(line), StringFormat::Hexadecimal)],
        ));
    }
    ops.push(Operation::new("ET", vec![]));

    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-H", None, ops, true);

    // 5回連続抽出して実測時間（ミリ秒）を確認する
    let mut timings_ms = Vec::with_capacity(5);
    let mut last_result = None;
    for _ in 0..5 {
        let t0 = std::time::Instant::now();
        let res = extract_from_bytes(&pdf_bytes);
        timings_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        last_result = Some(res);
    }

    let result = last_result.expect("result exists");
    assert_eq!(result.status, LayoutStatus::HorizontalOk);
    assert_eq!(result.pages[0].lines, lines);
    assert!(result.metrics.total_chars >= 1050);

    timings_ms.sort_by(f64::total_cmp);
    println!(
        "[S0-5 BENCH] pdf_bytes={} chars={} lines={} median_ms={:.3} min_ms={:.3} max_ms={:.3}",
        pdf_bytes.len(),
        result.metrics.total_chars,
        result.metrics.total_lines,
        timings_ms[2],
        timings_ms[0],
        timings_ms[4]
    );
}

/// テスト⑩（Phase 4A Stage 2B）: 複数列の縦書き台本 PDF（3列＋小フォント右隣ルビ埋め込み）で、
/// 右列→左列・上→下の列順復元と埋め込みルビ分離が正しく行われ、既存 extract_from_bytes 後方互換も維持されることを検証
#[test]
fn test_10_stage2b_vertical_column_reconstruction_and_ruby_separation() {
    use taibon_pdf::{extract_from_bytes_with_options, PdfExtractOptions};

    // 右から順に 1列目(X=480) → 2列目(X=420) → 3列目(X=360) の縦書き台本を構成（あえて左列から描画して順序復元を検証）
    let col1 = "ナレーター：早急に確認する。";
    let col2 = "立花：橋を渡る前に箸を置いた。";
    let col3 = "進行役：明日の収録を開始します。";
    let ruby1 = "さっきゅう";
    let ruby2 = "はし";

    let cid_font = SyntheticCidFont::from_texts(&[col1, col2, col3, ruby1, ruby2]);

    let mut ops = vec![Operation::new("BT", vec![])];

    // 列ごとに1〜2文字ずつ縦方向（Y 降順）へ配置するヘルパー
    let mut emit_vertical_col = |x: i64, start_y: i64, font_size: i64, text: &str| {
        ops.push(Operation::new("Tf", vec!["F1".into(), font_size.into()]));
        let step_y = font_size + 2;
        for (idx, ch) in text.chars().enumerate() {
            let y = start_y - (idx as i64) * step_y;
            ops.push(Operation::new(
                "Tm",
                vec![1.into(), 0.into(), 0.into(), 1.into(), x.into(), y.into()],
            ));
            let s = ch.to_string();
            ops.push(Operation::new(
                "Tj",
                vec![Object::String(cid_font.encode(&s), StringFormat::Hexadecimal)],
            ));
        }
    };

    // あえて左列（col3）→ 右列（col1）→ 中央列（col2）の順で PDF ストリームへ書き出す
    emit_vertical_col(360, 740, 12, col3);
    emit_vertical_col(480, 740, 12, col1);
    emit_vertical_col(420, 740, 12, col2);

    // 本文 12pt の右隣（+10pt = X=490, X=430）に小フォント 6pt の PDF 埋め込みルビを配置
    emit_vertical_col(490, 656, 6, ruby1);
    emit_vertical_col(430, 698, 6, ruby2);

    ops.push(Operation::new("ET", vec![]));

    let pdf_bytes = build_synthetic_text_pdf(&cid_font, "Identity-V", Some(1), ops, false);

    // 1. 既存 API（reconstruct_vertical: false）は従来通り VerticalDetected + manual_paste_recommended=true
    let legacy = extract_from_bytes(&pdf_bytes);
    assert_eq!(legacy.status, LayoutStatus::VerticalDetected);
    assert!(legacy.manual_paste_recommended);

    // 2. Stage 2B（reconstruct_vertical: true）は右列→左列・上→下で3行復元し、小フォント右隣ルビを本文から分離する
    let reconstructed = extract_from_bytes_with_options(
        &pdf_bytes,
        PdfExtractOptions {
            reconstruct_vertical: true,
        },
    );
    assert_eq!(reconstructed.status, LayoutStatus::VerticalDetected);
    assert!(!reconstructed.manual_paste_recommended);
    assert!(
        reconstructed
            .warning_message
            .as_deref()
            .unwrap_or("")
            .contains("縦書き列順復元モードで抽出済")
    );
    assert_eq!(reconstructed.pages[0].lines, vec![col1, col2, col3]);
    assert!(!reconstructed.full_text.contains(ruby1));
    assert!(!reconstructed.full_text.contains(ruby2));
}



