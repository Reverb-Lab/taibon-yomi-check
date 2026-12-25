// cmap.rs — PDF 内の ToUnicode CMap（文字コードと Unicode の対応表）を解析して日本語文字列へ復号するモジュール
// beginbfchar / beginbfrange（範囲指定・配列指定）・UTF-16BE サロゲートペアに対応する純 Rust パーサー

use std::collections::HashMap;

/// CMap（Character Map：PDF 内部の文字番号を Unicode 文字へ翻訳する辞書）を表す構造体
#[derive(Debug, Clone, Default)]
pub struct ToUnicodeCMap {
    /// コード長ごとの変換テーブル（キー: バイト長 1〜4、値: 元のバイト列 -> Unicode 文字列）
    mappings: HashMap<usize, HashMap<Vec<u8>, String>>,
    /// 出現した有効なバイト長を長い順に並べた一覧（2バイト CID を優先して照合するため）
    code_lengths: Vec<usize>,
}

/// CMap テキストを切り出すときに使うトークン（単語の最小単位）
#[derive(Debug, Clone, PartialEq, Eq)]
enum CMapToken {
    /// `<...>` で囲まれた16進数バイト列（例: `<3042>`）
    Hex(Vec<u8>),
    /// `[` 配列の開始記号
    ArrayStart,
    /// `]` 配列の終了記号
    ArrayEnd,
    /// `beginbfchar` などのキーワード文字列
    Word(String),
}

impl ToUnicodeCMap {
    /// 空の CMap 辞書を新しく作る。引数なし → 戻り値: 空の ToUnicodeCMap
    pub fn new() -> Self {
        Self::default()
    }

    /// 登録済みの変換エントリ総数を返す。引数なし → 戻り値: エントリ数
    pub fn len(&self) -> usize {
        self.mappings.values().map(HashMap::len).sum()
    }

    /// 変換テーブルが空かどうかを返す。引数なし → 戻り値: 空なら true
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 2バイト以上のコード空間（CID フォント等）を含むかを判定する。引数なし → 戻り値: 2バイト対応なら true
    pub fn has_two_byte_codes(&self) -> bool {
        self.code_lengths.iter().any(|&len| len >= 2)
    }

    /// 1件のコード対応を辞書に登録する。src: 元のバイト列、dst: 変換後の文字列 → 戻り値: なし
    fn insert(&mut self, src: Vec<u8>, dst: String) {
        if src.is_empty() || dst.is_empty() {
            return;
        }
        // 元のバイト長ごとの引き出しに仕分けして、あとから最長一致で探せるようにする
        let byte_len = src.len();
        self.mappings.entry(byte_len).or_default().insert(src, dst);
        if !self.code_lengths.contains(&byte_len) {
            self.code_lengths.push(byte_len);
            // 長いバイト列から優先して照合できるよう降順に並べておく（熟語を1文字より先に辞書引きする感覚）
            self.code_lengths.sort_by(|a, b| b.cmp(a));
        }
    }

    /// PDF の生バイト列を CMap に従って Unicode（世界中の文字に共通番号を振る規格）文字列へ変換する。
    /// raw: PDF ストリーム内の文字列バイト列 → 戻り値: 復号済み文字列
    pub fn decode_bytes(&self, raw: &[u8]) -> String {
        let mut out = String::new();
        let mut idx = 0;

        // 暗号文を先頭から少しずつ辞書と照らし合わせながら翻訳していく工程
        while idx < raw.len() {
            let mut matched = false;
            for &len in &self.code_lengths {
                if idx + len <= raw.len() {
                    if let Some(table) = self.mappings.get(&len) {
                        if let Some(decoded) = table.get(&raw[idx..idx + len]) {
                            out.push_str(decoded);
                            idx += len;
                            matched = true;
                            break;
                        }
                    }
                }
            }

            // 辞書に載っていない未登録コードは、印字可能な ASCII（半角英数字記号）だけ安全に拾って次へ進む
            if !matched {
                let b = raw[idx];
                if (0x20..=0x7E).contains(&b) {
                    out.push(b as char);
                }
                idx += 1;
            }
        }

        out
    }
}

/// ToUnicode CMap のバイト列を解析して `ToUnicodeCMap` を構築する。
/// bytes: 展開済みの ToUnicode ストリーム生バイト列 → 戻り値: 解析済み ToUnicodeCMap
pub fn parse_tounicode_cmap(bytes: &[u8]) -> ToUnicodeCMap {
    let tokens = tokenize_cmap(bytes);
    let mut cmap = ToUnicodeCMap::new();
    let mut i = 0;

    // 辞書の目次を頭から読み進め、`beginbfchar` と `beginbfrange` の章だけを拾い上げる
    while i < tokens.len() {
        match &tokens[i] {
            CMapToken::Word(w) if w == "beginbfchar" => {
                i += 1;
                i = parse_bfchar_section(&tokens, i, &mut cmap);
            }
            CMapToken::Word(w) if w == "beginbfrange" => {
                i += 1;
                i = parse_bfrange_section(&tokens, i, &mut cmap);
            }
            CMapToken::Word(w) if w == "begincodespacerange" => {
                i += 1;
                i = parse_codespace_section(&tokens, i, &mut cmap);
            }
            _ => {
                i += 1;
            }
        }
    }

    cmap
}

/// `begincodespacerange`〜`endcodespacerange` を読み、使用されるバイト長を記録する。
/// tokens: トークン列、start_idx: 開始位置、cmap: 登録先辞書 → 戻り値: 次の読取位置
fn parse_codespace_section(
    tokens: &[CMapToken],
    mut i: usize,
    cmap: &mut ToUnicodeCMap,
) -> usize {
    // 各範囲の開始コードのバイト長を見て、1バイト辞書か2バイト辞書かを把握する
    while i < tokens.len() {
        if matches!(&tokens[i], CMapToken::Word(w) if w == "endcodespacerange") {
            return i + 1;
        }
        if let (Some(CMapToken::Hex(start)), Some(CMapToken::Hex(_end))) =
            (tokens.get(i), tokens.get(i + 1))
        {
            let len = start.len();
            if len > 0 && !cmap.code_lengths.contains(&len) {
                cmap.code_lengths.push(len);
                cmap.code_lengths.sort_by(|a, b| b.cmp(a));
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    i
}

/// `beginbfchar`〜`endbfchar` の1対1対応（例: `<0001> <3042>`）を読み込む。
/// tokens: トークン列、start_idx: 開始位置、cmap: 登録先辞書 → 戻り値: 次の読取位置
fn parse_bfchar_section(tokens: &[CMapToken], mut i: usize, cmap: &mut ToUnicodeCMap) -> usize {
    // 1行ごとに「元の番号」と「対応する文字」のペアを取り出して単語帳へ書き写す
    while i < tokens.len() {
        if matches!(&tokens[i], CMapToken::Word(w) if w == "endbfchar") {
            return i + 1;
        }
        if let (Some(CMapToken::Hex(src)), Some(CMapToken::Hex(dst_hex))) =
            (tokens.get(i), tokens.get(i + 1))
        {
            if let Some(decoded) = decode_utf16be_hex(dst_hex) {
                cmap.insert(src.clone(), decoded);
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    i
}

/// `beginbfrange`〜`endbfrange` の連番範囲（単一開始値または配列指定）を読み込む。
/// tokens: トークン列、start_idx: 開始位置、cmap: 登録先辞書 → 戻り値: 次の読取位置
fn parse_bfrange_section(tokens: &[CMapToken], mut i: usize, cmap: &mut ToUnicodeCMap) -> usize {
    // 例: `<0001> <0003> <3042>` のような連番や、`<0001> <0002> [<3042> <3044>]` の配列を処理する
    while i < tokens.len() {
        if matches!(&tokens[i], CMapToken::Word(w) if w == "endbfrange") {
            return i + 1;
        }

        let (Some(CMapToken::Hex(start_hex)), Some(CMapToken::Hex(end_hex))) =
            (tokens.get(i), tokens.get(i + 1))
        else {
            i += 1;
            continue;
        };

        let Some(start_num) = bytes_to_u32(start_hex) else {
            i += 2;
            continue;
        };
        let Some(end_num) = bytes_to_u32(end_hex) else {
            i += 2;
            continue;
        };
        let byte_len = start_hex.len();

        // 3番目の要素が配列 `[...]` か単一の開始コード `<...>` かで処理を切り替える
        match tokens.get(i + 2) {
            Some(CMapToken::ArrayStart) => {
                i += 3;
                let mut offset: u32 = 0;
                while i < tokens.len() {
                    match &tokens[i] {
                        CMapToken::ArrayEnd => {
                            i += 1;
                            break;
                        }
                        CMapToken::Hex(dst_hex) => {
                            if let Some(code) = start_num.checked_add(offset) {
                                if code <= end_num {
                                    if let Some(decoded) = decode_utf16be_hex(dst_hex) {
                                        cmap.insert(u32_to_bytes(code, byte_len), decoded);
                                    }
                                }
                            }
                            offset = offset.saturating_add(1);
                            i += 1;
                        }
                        _ => {
                            i += 1;
                        }
                    }
                }
            }
            Some(CMapToken::Hex(dst_start_hex)) => {
                // 悪意ある巨大な範囲指定でメモリが溢れないよう、1範囲あたり最大 65,536 件に制限する
                let span = end_num.saturating_sub(start_num).min(65_535);
                let mut current_dst = dst_start_hex.clone();

                for step in 0..=span {
                    if let Some(decoded) = decode_utf16be_hex(&current_dst) {
                        let src_bytes = u32_to_bytes(start_num + step, byte_len);
                        cmap.insert(src_bytes, decoded);
                    }
                    // PDF 仕様に従い、次の文字へ進むときは末尾の UTF-16 コード単位を +1 する
                    if !increment_utf16be_last_unit(&mut current_dst) {
                        break;
                    }
                }
                i += 3;
            }
            _ => {
                i += 2;
            }
        }
    }

    i
}

/// CMap テキストをトークン列に分解する。
/// bytes: CMap の生バイト列 → 戻り値: トークンの配列
fn tokenize_cmap(bytes: &[u8]) -> Vec<CMapToken> {
    let mut tokens = Vec::new();
    let mut i = 0;

    // 文字列を頭からスキャンし、コメント `%` を飛ばしながら `<...>` や `[` `]` や単語を拾う
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // `%` から行末までは PostScript（PDF の元になった印刷言語）形式のコメントなので読み飛ばす
        if b == b'%' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b == b'[' {
            tokens.push(CMapToken::ArrayStart);
            i += 1;
            continue;
        }
        if b == b']' {
            tokens.push(CMapToken::ArrayEnd);
            i += 1;
            continue;
        }
        // `<<` `>>` は辞書区切りなのでスキップし、単体の `<...>` だけを16進数リテラルとして読む
        if b == b'<' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'<' {
                i += 2;
                continue;
            }
            i += 1;
            let mut hex_chars = Vec::new();
            while i < bytes.len() && bytes[i] != b'>' {
                if bytes[i].is_ascii_hexdigit() {
                    hex_chars.push(bytes[i]);
                }
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'>' {
                i += 1;
            }
            if let Some(parsed) = parse_hex_bytes(&hex_chars) {
                tokens.push(CMapToken::Hex(parsed));
            }
            continue;
        }
        if b == b'>' {
            i += 1;
            continue;
        }

        // それ以外の連続する非区切り文字をひとつのキーワードとして切り出す
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'<' | b'>' | b'[' | b']' | b'%')
        {
            i += 1;
        }
        if start < i {
            let word = String::from_utf8_lossy(&bytes[start..i]).into_owned();
            tokens.push(CMapToken::Word(word));
        }
    }

    tokens
}

/// ASCII 16進数文字の並びをバイト列へ変換する（奇数桁の場合は末尾に 0 を補う）。
/// hex_chars: `'0'..'9'`, `'a'..'f'`, `'A'..'F'` の配列 → 戻り値: 変換済みバイト列
fn parse_hex_bytes(hex_chars: &[u8]) -> Option<Vec<u8>> {
    if hex_chars.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(hex_chars.len().div_ceil(2));
    let mut idx = 0;

    // 2桁の16進数（例: `3` と `0`）を1つの箱（1バイト `0x30`）に詰めていく
    while idx < hex_chars.len() {
        let hi = hex_nibble(hex_chars[idx])?;
        let lo = if idx + 1 < hex_chars.len() {
            hex_nibble(hex_chars[idx + 1])?
        } else {
            0
        };
        out.push((hi << 4) | lo);
        idx += 2;
    }

    Some(out)
}

/// 1文字の16進数 ASCII を 0〜15 の数値へ変換する。b: 文字バイト → 戻り値: 0〜15 または None
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// UTF-16BE（2バイト単位で上位バイトから先に並べる文字コード方式）のバイト列を Rust 文字列へ復号する。
/// サロゲートペア（4バイトで表す絵文字や拡張漢字）にも対応する。
/// bytes: 変換先の生バイト列 → 戻り値: 有効な文字列なら Some(String)
pub fn decode_utf16be_hex(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    // 1バイトだけ指定された場合はそのまま Latin-1 の1文字として扱う
    if bytes.len() == 1 {
        let ch = bytes[0] as char;
        return Some(ch.to_string());
    }

    // 2バイトずつ組にして 16ビット整数の列を作り、`char::decode_utf16` でサロゲートペアを自動結合する
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        units.push(u16::from_be_bytes([chunk[0], chunk[1]]));
    }

    let mut out = String::new();
    for decoded in char::decode_utf16(units) {
        match decoded {
            Ok(ch) if ch != '\0' => out.push(ch),
            _ => {}
        }
    }

    if out.is_empty() { None } else { Some(out) }
}

/// UTF-16BE バイト列の末尾の16ビット単位を +1 する（`beginbfrange` の連番展開用）。
/// buf: 可変の UTF-16BE バイト列 → 戻り値: 繰り上がり超過せず進められたら true
fn increment_utf16be_last_unit(buf: &mut [u8]) -> bool {
    if buf.is_empty() {
        return false;
    }
    if buf.len() == 1 {
        if let Some(next) = buf[0].checked_add(1) {
            buf[0] = next;
            return true;
        }
        return false;
    }

    // 末尾2バイトを取り出して +1 し、再びビッグエンディアン（上位バイト先頭）で戻す
    let len = buf.len();
    let last = u16::from_be_bytes([buf[len - 2], buf[len - 1]]);
    let Some(next) = last.checked_add(1) else {
        return false;
    };
    let encoded = next.to_be_bytes();
    buf[len - 2] = encoded[0];
    buf[len - 1] = encoded[1];
    true
}

/// 最大4バイトのビッグエンディアンバイト列を `u32` に変換する。
/// bytes: 1〜4バイトの配列 → 戻り値: 数値（範囲外なら None）
fn bytes_to_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    let mut val: u32 = 0;
    for &b in bytes {
        val = (val << 8) | (b as u32);
    }
    Some(val)
}

/// `u32` を指定したバイト幅のビッグエンディアンバイト列へ戻す。
/// val: 数値、byte_len: 元のバイト幅 → 戻り値: バイト列
fn u32_to_bytes(val: u32, byte_len: usize) -> Vec<u8> {
    let full = val.to_be_bytes();
    let len = byte_len.clamp(1, 4);
    full[4 - len..].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bfchar_and_bfrange_and_surrogate_pair() {
        // 1対1変換（bfchar）、連番（bfrange）、配列（bfrange array）、サロゲートペア（𠀋 = U+2000B = D840 DC0B）を検証
        let cmap_src = br#"
/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
2 beginbfchar
<0001> <65E5>
<0002> <D840DC0B>
endbfchar
2 beginbfrange
<0010> <0012> <3042>
<0020> <0021> [<672C> <8A9E>]
endbfrange
endcmap
"#;

        let cmap = parse_tounicode_cmap(cmap_src);
        assert!(cmap.has_two_byte_codes());
        assert_eq!(cmap.decode_bytes(&[0x00, 0x01]), "日");
        assert_eq!(cmap.decode_bytes(&[0x00, 0x02]), "𠀋");
        assert_eq!(
            cmap.decode_bytes(&[0x00, 0x10, 0x00, 0x11, 0x00, 0x12]),
            "あぃい"
        );
        assert_eq!(cmap.decode_bytes(&[0x00, 0x20, 0x00, 0x21]), "本語");
    }
}
