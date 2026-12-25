// dict.rs — TBDC v1（Tier 1 常用辞書）および TBD2 v1（Tier 2 SudachiDict 長尾辞書）を高速メモリ展開し、前方一致検索と要注意語照合を提供するモジュール
// ポケット用の「常用手帳（Tier 1）」と後から差し込める「長尾大辞典（Tier 2）」の2冊を同じ索引方式でミリ秒検索します。

use crate::phonology::{hira_to_kata, kata_to_hira};

/// Tier 1 バイナリ辞書の先頭マジックナンバー（「TBDC」の4文字）
pub const TBDC_MAGIC: &[u8; 4] = b"TBDC";
/// Tier 2 長尾バイナリ辞書の先頭マジックナンバー（「TBD2」の4文字）
pub const TBD2_MAGIC: &[u8; 4] = b"TBD2";
/// 対応するフォーマットバージョン
pub const TBDC_VERSION: u16 = 1;

/// 注意フラグのビットマスク：複数読み・難読語（🟡）
pub const FLAG_MULTIPLE_OR_RARE_READING: u8 = 0b0000_0001;
/// 注意フラグのビットマスク：アクセント迷い語（🔵）
pub const FLAG_CONFUSABLE_ACCENT: u8 = 0b0000_0010;
/// 注意フラグのビットマスク：第1候補への初期値強制上書き（「早急」「重複」「一段落」のみ有効）
pub const FLAG_OVERRIDE_DEFAULT: u8 = 0b0000_0100;

/// 品詞3階層（品詞大分類・中分類・小分類）を保持する構造体
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosTuple {
    pub pos1: String,
    pub pos2: String,
    pub pos3: String,
}

/// 未知語（辞書に載っていない文字種）の標準コストと品詞ルール
#[derive(Debug, Clone, Copy)]
pub struct UnkRule {
    pub ctx_idx: u16,
    pub wcost_q: i8,
    pub pos_idx: u8,
    pub group_contiguous: bool,
}

/// 要注意語の候補1件（読みひらがな・核位置・ラベル）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HazardCandidateRecord {
    pub reading_hiragana: String,
    pub accent_nucleus: u8,
    pub label: String,
}

/// 要注意語1語分のオーバーレイ情報
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HazardRecord {
    pub surface: String,
    pub flags_mask: u8,
    pub note: String,
    pub candidates: Vec<HazardCandidateRecord>,
}

/// Tier 1 / Tier 2 で共通利用するゼロアロケーション語彙ストア
pub struct LexiconStore {
    pub num_surfaces: usize,
    pub num_tokens: usize,
    surface_arena: Vec<u8>,
    surface_offsets: Vec<u32>,
    surface_token_starts: Vec<u32>,
    first_char_ranges: Vec<(char, u32, u32)>,
    ctx_ids: Vec<u16>,
    wcosts: Vec<i8>,
    pos_and_renyou: Vec<u8>,
    accent_nuclei: Vec<u8>,
    chain_rule_ids: Vec<u8>,
    reading_arena: Vec<u8>,
    reading_offsets: Vec<u32>,
}

/// メモリ上に展開された Tier 1 ＋ 任意 Tier 2 統合辞書本体
pub struct Tier1Dictionary {
    pub quant_scale: u16,
    pub num_ctx_ids: usize,
    pub num_surfaces: usize,
    pub num_tokens: usize,
    pub pos_table: Vec<PosTuple>,
    pub chain_rules: Vec<String>,
    pub unk_rules: [Option<UnkRule>; 8],
    matrix: Vec<i8>,
    pub tier1: LexiconStore,
    pub tier2: Option<LexiconStore>,
    proper_noun_hashes: Vec<u32>,
    hazards: Vec<HazardRecord>,
    tier2_hazards: Vec<HazardRecord>,
}

/// バイト列を先頭から安全に読み進めるカーソル（しおり付きの読書ガイド）
struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    // 新しい読み取りカーソルを作る。data: 入力バイト列 → 戻り値: ByteReader
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    // 1バイト読み取る。引数なし → 戻り値: 1バイトまたは末尾到達エラー
    fn read_u8(&mut self) -> Result<u8, String> {
        if self.pos >= self.data.len() {
            return Err("辞書バイナリが途中で切れています(u8)".to_string());
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    // リトルエンディアンで2バイト整数を読み取る。引数なし → 戻り値: u16
    fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_slice(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    // リトルエンディアンで4バイト整数を読み取る。引数なし → 戻り値: u32
    fn read_u32(&mut self) -> Result<u32, String> {
        let s = self.read_slice(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    // 指定バイト数のスライスを安全に切り出す。len: バイト数 → 戻り値: バイトスライス
    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "辞書サイズ計算オーバーフロー".to_string())?;
        if end > self.data.len() {
            return Err(format!(
                "辞書バイナリの範囲外参照: pos={}, len={}, total={}",
                self.pos,
                len,
                self.data.len()
            ));
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    // 「1バイトの長さ＋UTF-8文字列」を読み取る。引数なし → 戻り値: String
    fn read_short_string(&mut self) -> Result<String, String> {
        let len = self.read_u8()? as usize;
        let bytes = self.read_slice(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_string())
            .map_err(|e| format!("辞書内UTF-8文字列が不正です: {e}"))
    }

    // LEB128 可変長32ビット整数を読み取る。引数なし → 戻り値: u32
    fn read_varint_u32(&mut self) -> Result<u32, String> {
        let mut result = 0u32;
        let mut shift = 0u32;
        loop {
            if shift >= 35 {
                return Err("不正なvarintデータです".to_string());
            }
            let b = self.read_u8()?;
            result |= ((b & 0x7F) as u32) << shift;
            if (b & 0x80) == 0 {
                break;
            }
            shift += 7;
        }
        Ok(result)
    }
}

// 文字列に対する 32ビット FNV-1a ハッシュ（辞書ビルダーと同一の指紋計算式）を求める。s: 文字列 → 戻り値: u32
pub fn fnv1a_u32(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in s.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

// バイトストリームから見出し語・列データ・読みアリーナを一括展開して LexiconStore を構築する。r: ByteReader, num_surfaces: 見出し語数, num_tokens: トークン数 → 戻り値: LexiconStore
fn decode_lexicon_store(
    r: &mut ByteReader<'_>,
    num_surfaces: usize,
    num_tokens: usize,
) -> Result<LexiconStore, String> {
    let surf_byte_len = r.read_u32()? as usize;
    let surf_bytes = r.read_slice(surf_byte_len)?;
    let mut sr = ByteReader::new(surf_bytes);

    let mut surface_arena: Vec<u8> = Vec::with_capacity(num_surfaces * 10);
    let mut surface_offsets: Vec<u32> = Vec::with_capacity(num_surfaces + 1);
    let mut surface_token_starts: Vec<u32> = Vec::with_capacity(num_surfaces + 1);
    surface_offsets.push(0);
    surface_token_starts.push(0);

    let mut prev_start = 0usize;
    let mut prev_len = 0usize;
    let mut running_tokens = 0u32;

    for _ in 0..num_surfaces {
        let lcp = sr.read_u8()? as usize;
        let rem_len = sr.read_u8()? as usize;
        let rem = sr.read_slice(rem_len)?;
        let tcount = sr.read_u8()? as u32;
        if lcp > prev_len {
            return Err("見出し語の前方圧縮LCP長が不正です".to_string());
        }
        let cur_start = surface_arena.len();
        for k in 0..lcp {
            let b = surface_arena[prev_start + k];
            surface_arena.push(b);
        }
        surface_arena.extend_from_slice(rem);
        let cur_end = surface_arena.len();
        surface_offsets.push(cur_end as u32);
        running_tokens += tcount;
        surface_token_starts.push(running_tokens);
        prev_start = cur_start;
        prev_len = cur_end - cur_start;
    }

    if running_tokens as usize != num_tokens {
        return Err(format!(
            "見出し語トークン合計({})とnum_tokens({})が一致しません",
            running_tokens, num_tokens
        ));
    }

    // 1文字目の爪見出し範囲表を作って検索区間を平均数十語に絞り込む工程
    let mut first_char_ranges: Vec<(char, u32, u32)> = Vec::with_capacity(5500);
    for s_idx in 0..num_surfaces {
        let st = surface_offsets[s_idx] as usize;
        let en = surface_offsets[s_idx + 1] as usize;
        let s_str = std::str::from_utf8(&surface_arena[st..en])
            .map_err(|_| "見出し語UTF-8不正".to_string())?;
        if let Some(ch) = s_str.chars().next() {
            if let Some(last) = first_char_ranges.last_mut() {
                if last.0 == ch {
                    last.2 = (s_idx + 1) as u32;
                    continue;
                }
            }
            first_char_ranges.push((ch, s_idx as u32, (s_idx + 1) as u32));
        }
    }
    first_char_ranges.sort_unstable_by_key(|x| x.0);

    let ctx_hi = r.read_slice(num_tokens)?;
    let ctx_lo = r.read_slice(num_tokens)?;
    let mut ctx_ids = Vec::with_capacity(num_tokens);
    for i in 0..num_tokens {
        ctx_ids.push(((ctx_hi[i] as u16) << 8) | (ctx_lo[i] as u16));
    }
    let wcosts: Vec<i8> = r.read_slice(num_tokens)?.iter().map(|&b| b as i8).collect();
    let pos_and_renyou = r.read_slice(num_tokens)?.to_vec();
    let accent_nuclei = r.read_slice(num_tokens)?.to_vec();
    let chain_rule_ids = r.read_slice(num_tokens)?.to_vec();

    let read_byte_len = r.read_u32()? as usize;
    let read_bytes = r.read_slice(read_byte_len)?;
    let mut rr = ByteReader::new(read_bytes);

    let mut reading_arena: Vec<u8> = Vec::with_capacity(num_tokens * 4);
    let mut reading_offsets: Vec<u32> = Vec::with_capacity(num_tokens + 1);
    reading_offsets.push(0);
    let mut prev_stem: Vec<u8> = Vec::with_capacity(32);

    for _ in 0..num_tokens {
        let tag = rr.read_u8()?;
        if tag == 0xFF {
            reading_offsets.push(reading_arena.len() as u32);
        } else if tag == 0xFE {
            let len = rr.read_u8()? as usize;
            let raw = rr.read_slice(len)?;
            reading_arena.push(0x02);
            reading_arena.extend_from_slice(raw);
            reading_offsets.push(reading_arena.len() as u32);
        } else {
            let k_suf = tag;
            let lcp = rr.read_u8()? as usize;
            let rem_len = rr.read_u8()? as usize;
            let rem = rr.read_slice(rem_len)?;
            if lcp > prev_stem.len() {
                return Err("読み前方圧縮のLCP長が不正です".to_string());
            }
            prev_stem.truncate(lcp);
            prev_stem.extend_from_slice(rem);
            reading_arena.push(0x01);
            reading_arena.push(k_suf);
            reading_arena.extend_from_slice(&prev_stem);
            reading_offsets.push(reading_arena.len() as u32);
        }
    }

    Ok(LexiconStore {
        num_surfaces,
        num_tokens,
        surface_arena,
        surface_offsets,
        surface_token_starts,
        first_char_ranges,
        ctx_ids,
        wcosts,
        pos_and_renyou,
        accent_nuclei,
        chain_rule_ids,
        reading_arena,
        reading_offsets,
    })
}

// 要注意語ストリームをデコードする共通関数。r: ByteReader, num_hazards: 件数 → 戻り値: Vec<HazardRecord>
fn decode_hazard_records(
    r: &mut ByteReader<'_>,
    num_hazards: usize,
) -> Result<Vec<HazardRecord>, String> {
    let hazard_byte_len = r.read_u32()? as usize;
    let hazard_bytes = r.read_slice(hazard_byte_len)?;
    let mut hr = ByteReader::new(hazard_bytes);
    let mut hazards = Vec::with_capacity(num_hazards);
    for _ in 0..num_hazards {
        let surface = hr.read_short_string()?;
        let flags_mask = hr.read_u8()?;
        let note = hr.read_short_string()?;
        let ccount = hr.read_u8()? as usize;
        let mut candidates = Vec::with_capacity(ccount);
        for _ in 0..ccount {
            let reading_hiragana = hr.read_short_string()?;
            let accent_nucleus = hr.read_u8()?;
            let label = hr.read_short_string()?;
            candidates.push(HazardCandidateRecord {
                reading_hiragana,
                accent_nucleus,
                label,
            });
        }
        hazards.push(HazardRecord {
            surface,
            flags_mask,
            note,
            candidates,
        });
    }
    Ok(hazards)
}

impl LexiconStore {
    // 見出し語番号から UTF-8 スライスを取り出す。surf_idx: 見出し語番号 → 戻り値: バイトスライス
    #[inline]
    fn surface_bytes(&self, surf_idx: u32) -> &[u8] {
        let st = self.surface_offsets[surf_idx as usize] as usize;
        let en = self.surface_offsets[surf_idx as usize + 1] as usize;
        &self.surface_arena[st..en]
    }

    // テキスト現在位置から始まる前方一致単語をすべてゼロアロケーションで列挙する。text_slice: 文字列, callback: (文字数, token開始, token終了)
    pub fn for_each_prefix_match<F>(&self, text_slice: &str, mut callback: F)
    where
        F: FnMut(usize, u32, u32),
    {
        let mut chars = text_slice.char_indices();
        let Some((_, first_ch)) = chars.next() else {
            return;
        };
        let Ok(range_idx) = self
            .first_char_ranges
            .binary_search_by_key(&first_ch, |&(c, _, _)| c)
        else {
            return;
        };
        let (_, mut lo, hi) = self.first_char_ranges[range_idx];
        let src_bytes = text_slice.as_bytes();

        let mut char_count = 1usize;
        loop {
            let next_opt = chars.next();
            let byte_end = next_opt.map(|(b, _)| b).unwrap_or(src_bytes.len());
            if byte_end > 96 {
                break;
            }
            let target = &src_bytes[..byte_end];

            let mut left = lo;
            let mut right = hi;
            while left < right {
                let mid = left + (right - left) / 2;
                if self.surface_bytes(mid) < target {
                    left = mid + 1;
                } else {
                    right = mid;
                }
            }
            lo = left;
            if lo >= hi {
                break;
            }
            if self.surface_bytes(lo) == target {
                let t_start = self.surface_token_starts[lo as usize];
                let t_end = self.surface_token_starts[lo as usize + 1];
                callback(char_count, t_start, t_end);
                lo += 1;
            }

            if next_opt.is_none() {
                break;
            }
            char_count += 1;
        }
    }

    // 見出し語の完全一致検索を行い、トークン区間を返す。surface: 表記 → 戻り値: Option<(u32, u32)>
    pub fn find_exact_tokens(&self, surface: &str) -> Option<(u32, u32)> {
        let first_ch = surface.chars().next()?;
        let range_idx = self
            .first_char_ranges
            .binary_search_by_key(&first_ch, |&(c, _, _)| c)
            .ok()?;
        let (_, mut left, mut right) = self.first_char_ranges[range_idx];
        let target = surface.as_bytes();
        while left < right {
            let mid = left + (right - left) / 2;
            match self.surface_bytes(mid).cmp(target) {
                std::cmp::Ordering::Less => left = mid + 1,
                std::cmp::Ordering::Greater => right = mid,
                std::cmp::Ordering::Equal => {
                    return Some((
                        self.surface_token_starts[mid as usize],
                        self.surface_token_starts[mid as usize + 1],
                    ));
                }
            }
        }
        None
    }

    #[inline]
    pub fn token_ctx_id(&self, idx: u32) -> u16 {
        self.ctx_ids[idx as usize]
    }

    #[inline]
    pub fn token_wcost(&self, idx: u32) -> i32 {
        self.wcosts[idx as usize] as i32
    }

    #[inline]
    pub fn token_pos_idx(&self, idx: u32) -> usize {
        (self.pos_and_renyou[idx as usize] & 0x3F) as usize
    }

    #[inline]
    pub fn token_keep_literal_vowels(&self, idx: u32) -> bool {
        (self.pos_and_renyou[idx as usize] & 0x40) != 0
    }

    #[inline]
    pub fn token_is_renyou(&self, idx: u32) -> bool {
        (self.pos_and_renyou[idx as usize] & 0x80) != 0
    }

    #[inline]
    pub fn token_accent_nucleus(&self, idx: u32) -> Option<u8> {
        let n = self.accent_nuclei[idx as usize];
        if n == 255 {
            None
        } else {
            Some(n)
        }
    }

    #[inline]
    pub fn token_chain_rule_id(&self, idx: u32) -> usize {
        self.chain_rule_ids[idx as usize] as usize
    }

    // トークン番号と表記からカタカナ読みを復元する。token_idx: トークン番号, surface: 表記 → 戻り値: カタカナ読み
    pub fn token_reading_katakana(&self, token_idx: u32, surface: &str) -> String {
        let st = self.reading_offsets[token_idx as usize] as usize;
        let en = self.reading_offsets[token_idx as usize + 1] as usize;
        if st == en {
            return hira_to_kata(surface);
        }
        let slice = &self.reading_arena[st..en];
        match slice[0] {
            0x02 => String::from_utf8_lossy(&slice[1..]).into_owned(),
            0x01 if slice.len() >= 2 => {
                let k_suf = slice[1] as usize;
                let mut out = String::with_capacity((slice.len() - 2 + k_suf) * 3);
                for &code in &slice[2..] {
                    if (1..=90).contains(&code) {
                        if let Some(c) = char::from_u32(0x30A0 + code as u32) {
                            out.push(c);
                        }
                    } else if code == 91 {
                        out.push('ー');
                    }
                }
                if k_suf > 0 {
                    let surf_chars: Vec<char> = surface.chars().collect();
                    let start_c = surf_chars.len().saturating_sub(k_suf);
                    let tail: String = surf_chars[start_c..].iter().collect();
                    out.push_str(&hira_to_kata(&tail));
                }
                out
            }
            _ => hira_to_kata(surface),
        }
    }
}

impl Tier1Dictionary {
    // TBDC v1 形式のバイト列からメモリ上の Tier 1 辞書を構築する。bytes: 辞書バイナリ → 戻り値: Tier1Dictionary
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let mut r = ByteReader::new(bytes);

        let magic = r.read_slice(4)?;
        if magic != TBDC_MAGIC {
            return Err("TBDC マジックナンバーが一致しません".to_string());
        }
        let version = r.read_u16()?;
        if version != TBDC_VERSION {
            return Err(format!("未対応の辞書バージョンです: {version}"));
        }

        let quant_scale = r.read_u16()?;
        let num_ctx_ids = r.read_u32()? as usize;
        let num_surfaces = r.read_u32()? as usize;
        let num_tokens = r.read_u32()? as usize;
        let num_proper_hashes = r.read_u32()? as usize;
        let num_hazards = r.read_u32()? as usize;
        let _reserved = r.read_u32()?;

        let pos_count = r.read_u8()? as usize;
        let mut pos_table = Vec::with_capacity(pos_count);
        for _ in 0..pos_count {
            pos_table.push(PosTuple {
                pos1: r.read_short_string()?,
                pos2: r.read_short_string()?,
                pos3: r.read_short_string()?,
            });
        }

        let chain_count = r.read_u8()? as usize;
        let mut chain_rules = Vec::with_capacity(chain_count);
        for _ in 0..chain_count {
            chain_rules.push(r.read_short_string()?);
        }

        let unk_count = r.read_u8()? as usize;
        let mut unk_rules = [None; 8];
        for _ in 0..unk_count {
            let cat_id = r.read_u8()? as usize;
            let ctx_idx = r.read_u16()?;
            let wcost_q = r.read_u8()? as i8;
            let pos_idx = r.read_u8()?;
            let group_contig = r.read_u8()? != 0;
            if cat_id < 8 {
                unk_rules[cat_id] = Some(UnkRule {
                    ctx_idx,
                    wcost_q,
                    pos_idx,
                    group_contiguous: group_contig,
                });
            }
        }

        let mat_len = num_ctx_ids
            .checked_mul(num_ctx_ids)
            .ok_or_else(|| "連接行列サイズが不正です".to_string())?;
        let mat_delta = r.read_slice(mat_len)?;
        let mut matrix = vec![0i8; mat_len];
        for row in 0..num_ctx_ids {
            let row_off = row * num_ctx_ids;
            if row == 0 {
                for col in 0..num_ctx_ids {
                    matrix[col] = mat_delta[col] as i8;
                }
            } else {
                let prev_off = (row - 1) * num_ctx_ids;
                for col in 0..num_ctx_ids {
                    let prev_val = matrix[prev_off + col] as u8;
                    matrix[row_off + col] = prev_val.wrapping_add(mat_delta[row_off + col]) as i8;
                }
            }
        }

        let tier1 = decode_lexicon_store(&mut r, num_surfaces, num_tokens)?;

        let proper_byte_len = r.read_u32()? as usize;
        let proper_bytes = r.read_slice(proper_byte_len)?;
        let mut pr = ByteReader::new(proper_bytes);
        let mut proper_noun_hashes = Vec::with_capacity(num_proper_hashes);
        let mut acc_hash = 0u32;
        for _ in 0..num_proper_hashes {
            acc_hash = acc_hash.wrapping_add(pr.read_varint_u32()?);
            proper_noun_hashes.push(acc_hash);
        }

        let hazards = decode_hazard_records(&mut r, num_hazards)?;

        Ok(Self {
            quant_scale,
            num_ctx_ids,
            num_surfaces,
            num_tokens,
            pos_table,
            chain_rules,
            unk_rules,
            matrix,
            tier1,
            tier2: None,
            proper_noun_hashes,
            hazards,
            tier2_hazards: Vec::new(),
        })
    }

    // TBD2 v1 形式の Tier 2 長尾辞書（SudachiDict 統合データ）を追加ロードし、合計トークン数を返す。bytes: Tier2バイナリ → 戻り値: Tier1+Tier2合計トークン数
    pub fn load_tier2(&mut self, bytes: &[u8]) -> Result<usize, String> {
        let mut r = ByteReader::new(bytes);
        let magic = r.read_slice(4)?;
        if magic != TBD2_MAGIC {
            return Err("TBD2 マジックナンバーが一致しません".to_string());
        }
        let version = r.read_u16()?;
        if version != TBDC_VERSION {
            return Err(format!("未対応の Tier 2 バージョンです: {version}"));
        }
        let expected_ctx = r.read_u16()? as usize;
        if expected_ctx != self.num_ctx_ids {
            return Err(format!(
                "Tier 1({}) と Tier 2({}) の文脈行列サイズが一致しません",
                self.num_ctx_ids, expected_ctx
            ));
        }
        let t2_surfaces = r.read_u32()? as usize;
        let t2_tokens = r.read_u32()? as usize;
        let t2_hazards_len = r.read_u32()? as usize;
        let _reserved = r.read_u32()?;

        let store = decode_lexicon_store(&mut r, t2_surfaces, t2_tokens)?;
        let t2_hazards = decode_hazard_records(&mut r, t2_hazards_len)?;

        self.tier2 = Some(store);
        self.tier2_hazards = t2_hazards;
        Ok(self.total_token_count())
    }

    // 現在ロードされている全階層（Tier 1 + Tier 2）の合計トークン件数を返す。引数なし → 戻り値: 合計件数
    pub fn total_token_count(&self) -> usize {
        self.tier1.num_tokens + self.tier2.as_ref().map(|t| t.num_tokens).unwrap_or(0)
    }

    // 連接コストを取り出す。right_ctx: 前ID, left_ctx: 次ID → 戻り値: コスト整数
    #[inline]
    pub fn conn_cost(&self, right_ctx: u16, left_ctx: u16) -> i32 {
        let r = right_ctx as usize;
        let l = left_ctx as usize;
        if r < self.num_ctx_ids && l < self.num_ctx_ids {
            self.matrix[r * self.num_ctx_ids + l] as i32
        } else {
            50
        }
    }

    // Tier 1 の前方一致検索（後方互換ヘルパー）
    pub fn for_each_prefix_match<F>(&self, text_slice: &str, callback: F)
    where
        F: FnMut(usize, u32, u32),
    {
        self.tier1.for_each_prefix_match(text_slice, callback);
    }

    // Tier 1 または Tier 2 に見出し語が完全一致で存在するか判定する。surface: 表記 → 戻り値: 存在すれば true
    pub fn contains_exact_surface(&self, surface: &str) -> bool {
        self.tier1.find_exact_tokens(surface).is_some()
            || self
                .tier2
                .as_ref()
                .and_then(|t2| t2.find_exact_tokens(surface))
                .is_some()
    }

    // 1文字漢字の代表読み（ひらがな）を辞書から引く（「X々」畳語フォールバック用）。ch: 漢字1文字 → 戻り値: Option<String>
    pub fn lookup_single_kanji_hiragana(&self, ch: char) -> Option<String> {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        if let Some((st, en)) = self.tier1.find_exact_tokens(s) {
            if st < en {
                return Some(kata_to_hira(&self.tier1.token_reading_katakana(st, s)));
            }
        }
        if let Some(ref t2) = self.tier2 {
            if let Some((st, en)) = t2.find_exact_tokens(s) {
                if st < en {
                    return Some(kata_to_hira(&t2.token_reading_katakana(st, s)));
                }
            }
        }
        None
    }

    // 結合規則IDから文字列を取り出す。cid: 規則ID → 戻り値: 規則文字列
    #[inline]
    pub fn chain_rule_str(&self, cid: usize) -> &str {
        self.chain_rules.get(cid).map(|s| s.as_str()).unwrap_or("*")
    }

    // 固有名詞ハッシュ表に含まれているか二分探索で判定する。span: 漢字列 → 戻り値: 固有名詞候補なら true
    pub fn is_proper_noun_hash(&self, span: &str) -> bool {
        let h = fnv1a_u32(span);
        self.proper_noun_hashes.binary_search(&h).is_ok()
    }

    // Tier 1 および Tier 2 の要注意語オーバーレイ表から表記を二分探索する。surface: 表記 → 戻り値: 見つかれば HazardRecord
    pub fn lookup_hazard(&self, surface: &str) -> Option<&HazardRecord> {
        let target = surface.as_bytes();
        if let Ok(idx) = self
            .hazards
            .binary_search_by(|hz| hz.surface.as_bytes().cmp(target))
        {
            return Some(&self.hazards[idx]);
        }
        if let Ok(idx) = self
            .tier2_hazards
            .binary_search_by(|hz| hz.surface.as_bytes().cmp(target))
        {
            return Some(&self.tier2_hazards[idx]);
        }
        None
    }

    pub fn hazard_count(&self) -> usize {
        self.hazards.len() + self.tier2_hazards.len()
    }

    pub fn proper_noun_hash_count(&self) -> usize {
        self.proper_noun_hashes.len()
    }
}
