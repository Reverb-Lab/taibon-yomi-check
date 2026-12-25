// nucleus.rs — 助詞「が」付き発話のF0軌跡から日本語アクセント核位置（0:平板 / 1:頭高 / 2..N-1:中高 / N:尾高）を抽出するモジュール
// ※発音採点機能は一切持たず、「ユーザーが正解として発音した声から核位置を読み取る入力補助」だけを行う。

use serde::{Deserialize, Serialize};

use crate::privacy::{is_pcm_zeroed, wipe_pcm_buffer, PcmWipeGuard};
use crate::pyin::{extract_f0_pyin, PitchError, PyinConfig, PyinFrame};

/// 促音閉鎖（っ+k/t/p 等）を跨ぐ安全条件付き最大ギャップ補間時間（ミリ秒）
const SAFE_BRIDGE_MAX_MS: f64 = 220.0;
/// 通常の無声子音（k, s, t, h, p）の標準ギャップ補間時間（ミリ秒）
const BASE_BRIDGE_MAX_MS: f64 = 150.0;
/// 長ギャップ補間（150〜220ms）を許可する前後有声区間の最大ピッチ段差（半音。1オクターブ=12半音未満に制限）
const MAX_SAFE_BRIDGE_JUMP_ST: f64 = 9.5;

/// 日本語（東京式）ピッチアクセントの4類型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentCategory {
    /// 平板型（核なし＝0。第1拍から上がったあと助詞「が」まで大きく下がらず続く）
    Heiban,
    /// 頭高型（核＝1。第1拍が高く、第2拍へ直ちに急落する）
    Atamadaka,
    /// 中高型（核＝2..N-1。語中の第k拍の直後で急落する）
    Nakadaka,
    /// 尾高型（核＝N。語の最終拍まで高く、直後の助詞「が」で急落する）
    Odaka,
}

impl AccentCategory {
    // 語のモーラ数 N とアクセント核位置 k (0..=N) から対応するアクセント類型を返す。
    // nucleus: 核位置, word_moras: 助詞を除いた語の拍数 N → 戻り値: AccentCategory
    pub fn from_nucleus(nucleus: usize, word_moras: usize) -> Self {
        match nucleus {
            0 => Self::Heiban,
            1 => Self::Atamadaka,
            k if k >= word_moras => Self::Odaka,
            _ => Self::Nakadaka,
        }
    }

    // レポート出力用の日本語ラベルを返す。
    pub fn label_ja(self) -> &'static str {
        match self {
            Self::Heiban => "平板(0)",
            Self::Atamadaka => "頭高(1)",
            Self::Nakadaka => "中高",
            Self::Odaka => "尾高(N)",
        }
    }
}

/// 核抽出パイプラインの設定。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisConfig {
    /// 助詞「が」を除いた単語本体の拍数（モーラ数 N >= 1）
    pub word_moras: usize,
    /// 末尾に1拍の助詞（例：「が」）が付与されているか（S0-3では true が標準で合計 N+1 拍を解析）
    pub with_particle: bool,
    /// 前段の pYIN F0推定設定
    pub pyin: PyinConfig,
}

impl AnalysisConfig {
    // 単語モーラ数 N と助詞の有無から標準設定を組み立てる。
    // word_moras: 語の拍数 N, with_particle: 助詞「が」付きなら true → 戻り値: AnalysisConfig
    pub fn new(word_moras: usize, with_particle: bool) -> Self {
        Self {
            word_moras,
            with_particle,
            pyin: PyinConfig::default(),
        }
    }
}

/// 分割された各モーラ（拍＝「は・し・が」の1文字分のリズム単位）ごとの代表ピッチ情報。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoraPitch {
    /// 1始まりのモーラ番号（1..=total_moras）
    pub mora_index: usize,
    /// 末尾の助詞モーラ（「が」）であるかどうか
    pub is_particle: bool,
    /// このモーラの開始時刻（秒）
    pub start_sec: f64,
    /// このモーラの終了時刻（秒）
    pub end_sec: f64,
    /// モーラ内上位エネルギー有声フレームの中央値 F0（Hz）
    pub f0_hz: f64,
    /// 語全体の基準 F0 に対する相対半音値（semitone＝ピアノの鍵盤1つ分の音程差。12半音＝1オクターブ）
    pub semitone_rel: f64,
    /// このモーラ内で直接観測された有声フレーム数
    pub voiced_frames: usize,
    /// 母音無声化などで直接有声フレームが0個だったため補間ブリッジ値で補ったか
    pub bridged_only: bool,
}

/// 助詞付きモーラ核抽出の最終推定結果（採点スコアではなく、声から読み取った核位置と確信度のみ）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NucleusEstimate {
    /// 単語本体のモーラ数 N
    pub word_moras: usize,
    /// 解析した総モーラ数（助詞付きなら N+1）
    pub total_moras: usize,
    /// 助詞付きモードで解析したか
    pub with_particle: bool,
    /// 推定されたアクセント核位置（0 = 平板, 1 = 頭高, 2..N-1 = 中高, N = 尾高）
    pub estimated_nucleus: usize,
    /// 推定されたアクセント類型
    pub estimated_category: AccentCategory,
    /// 推定の確信度（0.0〜1.0。候補間マージンと有声フレーム充足率から算出）
    pub confidence: f64,
    /// 相対半音計算の基準とした F0（Hz）
    pub reference_f0_hz: f64,
    /// 各モーラのピッチ詳細
    pub mora_pitches: Vec<MoraPitch>,
    /// 隣接モーラ間の下降量 Δ_k = st[k] - st[k+1]（正の値ほど急なピッチ下降を表す）
    pub step_drops_st: Vec<f64>,
    /// 語末モーラ N から助詞「が」(N+1) への落差 Δ_N（助詞なしモードでは None）
    pub particle_drop_st: Option<f64>,
    /// 全モーラ境界の中で最大の下降量（半音）
    pub max_drop_st: f64,
    /// 発話区間全体に対する実観測有声フレームの割合（0.0〜1.0）
    pub voiced_frame_ratio: f64,
    /// 入力 PCM バッファがゼロ消去済みであることの確認フラグ
    pub pcm_wiped: bool,
}

/// 短区間ブリッジ後の内部フレーム表現。
#[derive(Debug, Clone)]
struct BridgedFrame {
    time_sec: f64,
    rms: f64,
    f0_hz: Option<f64>,
    originally_voiced: bool,
}

/// Tauri IPC（デスクトップアプリの画面とRust本体を結ぶ通信口）向けの声登録用アクセント抽出結果。
/// ※ユーザーの発音の上手・下手を採点するスコア（score/grade/pass/fail 等）は一切持たない入力補助専用データ。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceAccentRegistration {
    /// 正規化済みの単語読みひらがな（例: "はし", "さくら", "みずうみ"）
    pub word_reading_hiragana: String,
    /// 録音時に助詞（例: 「が」）を付けて発声したか
    pub particle_attached: bool,
    /// 単語本体のモーラ（拍）数
    pub mora_count: usize,
    /// モーラ単位へ分割されたひらがな配列（例: ["は", "し"]）
    pub moras: Vec<String>,
    /// 抽出されたアクセント核位置（0: 平板, 1: 頭高, 2..N-1: 中高, N: 尾高）
    pub estimated_nucleus: usize,
    /// 抽出されたアクセント類型（heiban / atamadaka / nakadaka / odaka）
    pub accent_category: AccentCategory,
    /// 登録語の拍ごとの高低配列（例: ["L", "H"]。taibon-analyzer の PitchLevel JSON 表現と互換）
    pub pitch_pattern: Vec<String>,
    /// 声優用アクセント辞典記法の下がり目入りかな（例: "はし＼", "は＼し", "はし"）
    pub accented_kana: String,
    /// 核推定の確信度（0.0〜1.0。音量が小さい場合などの再録案内目安）
    pub confidence: f64,
    /// 入力 PCM バッファが解析後に全要素 0.0 で破棄されたことの証明フラグ
    pub pcm_zero_verified: bool,
}

// カタカナ文字（ァ..ヶ）をひらがなへ揃える補助関数。
// input: 任意の文字列 → 戻り値: ひらがな統一済み文字列
fn normalize_to_hiragana(input: &str) -> String {
    // カタカナの札を、同じ音のひらがなの札に1枚ずつ裏返す工程。
    input
        .chars()
        .map(|c| {
            let u = c as u32;
            if (0x30A1..=0x30F6).contains(&u) {
                char::from_u32(u - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

// ひらがな・カタカナ文字列を日本語のモーラ（拍：手拍子1回分の音の単位）配列に分割する。
// reading: 単語の読み文字列 → 戻り値: ひらがなモーラ配列
fn split_japanese_moras(reading: &str) -> Vec<String> {
    // 「きゃ」「しゅ」「ふぁ」など小書き文字は前の文字と合体させ、1拍ずつのお団子に切り分ける工程。
    let hira = normalize_to_hiragana(reading);
    let mut moras: Vec<String> = Vec::new();
    for ch in hira.chars() {
        let u = ch as u32;
        let is_kana = (0x3041..=0x3096).contains(&u) || ch == 'ー';
        if !is_kana {
            continue;
        }
        let is_small_combiner = matches!(
            ch,
            'ゃ' | 'ゅ' | 'ょ' | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'ゎ' | 'ゕ' | 'ゖ'
        );
        if is_small_combiner {
            if let Some(last) = moras.last_mut() {
                if !matches!(last.as_str(), "っ" | "ん" | "ー") {
                    last.push(ch);
                    continue;
                }
            }
        }
        moras.push(ch.to_string());
    }
    moras
}

// 単語モーラ数と核位置から登録単語の高低パターン（"H" / "L"）を組み立てる。
// mora_count: 単語拍数, nucleus: 核位置 → 戻り値: 各拍の "H"/"L" 配列
fn build_word_pitch_pattern(mora_count: usize, nucleus: usize) -> Vec<String> {
    if mora_count == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(mora_count);
    if nucleus == 1 {
        out.push("H".to_string());
        for _ in 1..mora_count {
            out.push("L".to_string());
        }
    } else if nucleus == 0 {
        out.push("L".to_string());
        for _ in 1..mora_count {
            out.push("H".to_string());
        }
    } else {
        let peak_end = nucleus.min(mora_count);
        out.push("L".to_string());
        for idx in 1..mora_count {
            if idx < peak_end {
                out.push("H".to_string());
            } else {
                out.push("L".to_string());
            }
        }
    }
    out
}

// モーラ配列と核位置から下がり目「＼」入りの表記を作る（核0なら記号なし、核Nなら末尾に「＼」）。
// moras: 単語モーラ配列, nucleus: 核位置 → 戻り値: 表示用かな文字列
fn build_accented_kana(moras: &[String], nucleus: usize) -> String {
    let mut out = String::new();
    for (idx, m) in moras.iter().enumerate() {
        out.push_str(m);
        if nucleus > 0 && idx + 1 == nucleus && nucleus <= moras.len() {
            out.push('＼');
        }
    }
    out
}

// Tauri IPC 用の高水準声登録API：録音PCMと読みかなからアクセント核を抽出し、正常時・エラー時を問わずPCMを即時ゼロ消去する。
// pcm: 録音PCM配列（終了時必ず0.0消去）, sample_rate: Hz, word_reading_hiragana: 単語読み（助詞除く）, particle_attached: 助詞付き発声ならtrue
// → 戻り値: VoiceAccentRegistration またはエラー文字列
pub fn extract_voice_accent_for_registration(
    pcm: &mut [f32],
    sample_rate: u32,
    word_reading_hiragana: &str,
    particle_attached: bool,
) -> Result<VoiceAccentRegistration, String> {
    // まず入力された読み文字列が空や記号のみでないか検査し、もし不備があってもPCMだけは必ずシュレッダーにかけてから返す工程。
    let trimmed = word_reading_hiragana.trim();
    if trimmed.is_empty() {
        wipe_pcm_buffer(pcm);
        return Err("word_reading_hiragana が空です（1モーラ以上の読みを指定してください）".to_string());
    }

    let moras = split_japanese_moras(trimmed);
    if moras.is_empty() {
        wipe_pcm_buffer(pcm);
        return Err(
            "word_reading_hiragana に有効なかな（ひらがな・カタカナ）が含まれていません".to_string(),
        );
    }

    let normalized_reading = moras.concat();
    let mora_count = moras.len();
    let cfg = AnalysisConfig::new(mora_count, particle_attached);

    // analyze_and_wipe 内部でも PcmWipeGuard により全終了経路で揮発的ゼロ消去が保証される。
    let est = analyze_and_wipe(pcm, sample_rate, &cfg).map_err(|e| e.to_string())?;
    let mut pcm_zero_verified = is_pcm_zeroed(pcm);
    if !pcm_zero_verified {
        wipe_pcm_buffer(pcm);
        pcm_zero_verified = is_pcm_zeroed(pcm);
    }

    let pitch_pattern = build_word_pitch_pattern(mora_count, est.estimated_nucleus);
    let accented_kana = build_accented_kana(&moras, est.estimated_nucleus);

    Ok(VoiceAccentRegistration {
        word_reading_hiragana: normalized_reading,
        particle_attached,
        mora_count,
        moras,
        estimated_nucleus: est.estimated_nucleus,
        accent_category: est.estimated_category,
        pitch_pattern,
        accented_kana,
        confidence: est.confidence,
        pcm_zero_verified,
    })
}

// 録音PCMスライスからアクセント核位置を推定し、関数終了時（エラー時含む）に入力PCMを即時ゼロ消去する最上位API。
// pcm: 可変の音声サンプルスライス（終了時に全要素0.0へ消去される）, sample_rate: Hz, config: 解析設定 → 戻り値: NucleusEstimate
pub fn analyze_and_wipe(
    pcm: &mut [f32],
    sample_rate: u32,
    config: &AnalysisConfig,
) -> Result<NucleusEstimate, PitchError> {
    // 処理の1行目で自動シュレッダー（PcmWipeGuard）にPCMを預け、どんな経路で抜けても必ず消去させる工程。
    let mut est = {
        let guard = PcmWipeGuard::new(pcm);
        analyze_readonly_internal(guard.samples(), sample_rate, config)?
    };
    // ここで guard が破棄（drop）され、pcm の全要素が揮発的書き込みで 0.0 に上書き済みになっていることを検証する。
    est.pcm_wiped = is_pcm_zeroed(pcm);
    Ok(est)
}

// 内部の核抽出本体（pYIN → 無音トリム → 無声子音ギャップ補間 → エネルギー×時間モーラ分割 → 半音曲線核判定）。
fn analyze_readonly_internal(
    pcm: &[f32],
    sample_rate: u32,
    config: &AnalysisConfig,
) -> Result<NucleusEstimate, PitchError> {
    if config.word_moras == 0 {
        return Err(PitchError::InvalidConfig(
            "word_moras は 1 以上を指定してください".to_string(),
        ));
    }
    let total_moras = if config.with_particle {
        config.word_moras + 1
    } else {
        config.word_moras
    };

    let frames = extract_f0_pyin(pcm, sample_rate, &config.pyin)?;
    let hop_ms = config.pyin.yin.hop_ms.max(1.0);
    let (start_idx, end_idx, raw_voiced_count) = trim_active_speech(&frames, hop_ms)?;

    let active_slice = &frames[start_idx..=end_idx];
    let base_gap_frames = (BASE_BRIDGE_MAX_MS / hop_ms).round().max(1.0) as usize - 1;
    let max_gap_frames = (SAFE_BRIDGE_MAX_MS / hop_ms).round().max(1.0) as usize - 1;
    let bridged = bridge_voiceless_gaps(
        active_slice,
        base_gap_frames,
        max_gap_frames,
        MAX_SAFE_BRIDGE_JUMP_ST,
    );
    let active_len = bridged.len();
    let voiced_frame_ratio = (raw_voiced_count as f64 / active_len.max(1) as f64).clamp(0.0, 1.0);

    // 発話区間が極端に短くモーラ分割できない場合はエラーを返す。
    if active_len < total_moras * 2 {
        return Err(PitchError::InsufficientVoicedFrames {
            voiced_frames: raw_voiced_count,
        });
    }

    let boundaries = segment_moras_energy_time(&bridged, total_moras);
    let hop_sec = config.pyin.yin.hop_ms * 0.001;
    let mut raw_mora_hz = Vec::with_capacity(total_moras);
    let mut mora_meta = Vec::with_capacity(total_moras);

    // 各モーラの箱の中から「子音のノイズや端の乱れを除いた母音の芯（上位エネルギー有声フレーム）」を取り出して中央値を計算する工程。
    for m in 0..total_moras {
        let seg_lo = boundaries[m];
        let seg_hi = boundaries[m + 1].max(seg_lo + 1).min(active_len);
        let seg = &bridged[seg_lo..seg_hi];
        let (f0_hz, v_count, bridged_only) = representative_mora_f0(seg);
        raw_mora_hz.push(f0_hz);
        let start_sec = seg.first().map_or(0.0, |f| f.time_sec - 0.5 * hop_sec).max(0.0);
        let end_sec = seg.last().map_or(start_sec, |f| f.time_sec + 0.5 * hop_sec);
        mora_meta.push((start_sec, end_sec, v_count, bridged_only));
    }

    // 単語モーラ F0 の幾何平均（対数空間の平均）を基準音（0半音）とし、男声・女声の個人差を消去した相対半音曲線へ変換する工程。
    let word_count = config.word_moras.min(raw_mora_hz.len());
    let mean_log2: f64 = raw_mora_hz[..word_count]
        .iter()
        .map(|hz| hz.max(1.0).log2())
        .sum::<f64>()
        / (word_count as f64);
    let reference_f0_hz = 2.0_f64.powf(mean_log2);

    let semitones: Vec<f64> = raw_mora_hz
        .iter()
        .map(|&hz| 12.0 * (hz.max(1.0) / reference_f0_hz).log2())
        .collect();

    let mut mora_pitches = Vec::with_capacity(total_moras);
    for m in 0..total_moras {
        let (start_sec, end_sec, voiced_frames, bridged_only) = mora_meta[m];
        mora_pitches.push(MoraPitch {
            mora_index: m + 1,
            is_particle: config.with_particle && (m + 1 == total_moras),
            start_sec,
            end_sec,
            f0_hz: raw_mora_hz[m],
            semitone_rel: semitones[m],
            voiced_frames,
            bridged_only,
        });
    }

    let mut step_drops_st = Vec::with_capacity(total_moras.saturating_sub(1));
    for k in 0..total_moras.saturating_sub(1) {
        step_drops_st.push(semitones[k] - semitones[k + 1]);
    }

    let max_drop_st = step_drops_st
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let max_drop_st = if max_drop_st.is_finite() {
        max_drop_st
    } else {
        0.0
    };

    let particle_drop_st = if config.with_particle && step_drops_st.len() >= config.word_moras {
        Some(step_drops_st[config.word_moras - 1])
    } else {
        None
    };

    let (estimated_nucleus, raw_conf) =
        classify_nucleus_from_semitones(&semitones, config.word_moras, config.with_particle);
    let quality_factor = (0.55 + 0.45 * voiced_frame_ratio).clamp(0.35, 1.0);
    let confidence = (raw_conf * quality_factor).clamp(0.0, 1.0);
    let estimated_category = AccentCategory::from_nucleus(estimated_nucleus, config.word_moras);

    Ok(NucleusEstimate {
        word_moras: config.word_moras,
        total_moras,
        with_particle: config.with_particle,
        estimated_nucleus,
        estimated_category,
        confidence,
        reference_f0_hz,
        mora_pitches,
        step_drops_st,
        particle_drop_st,
        max_drop_st,
        voiced_frame_ratio,
        pcm_wiped: false,
    })
}

// 150ms超〜220ms以下の促音閉鎖ギャップを安全条件付きで結合してよいか判定する補助関数。
// 前後とも2フレーム以上の有効な有声区間であり、かつ極端なF0ジャンプ（9.5半音超）がない場合のみ許可する。
fn can_safely_bridge_extended_gap(
    frames: &[PyinFrame],
    valid_voiced_indices: &[usize],
    right_pos: usize,
    cur_prev: usize,
    cur_count: usize,
    base_max_diff: usize,
    max_jump_st: f64,
) -> bool {
    // 左側（手前）の有声区間が孤立1フレームノイズでないこと（2フレーム以上）を確かめる。
    if cur_count < 2 {
        return false;
    }
    let idx = valid_voiced_indices[right_pos];
    // 右側（後ろ）にも連続した有効有声フレームがあるか確かめ、1フレームだけの遠方ノイズ誤結合を防ぐ。
    let has_right_support = valid_voiced_indices
        .get(right_pos + 1)
        .is_some_and(|&next_idx| next_idx - idx <= base_max_diff);
    if !has_right_support {
        return false;
    }
    // ギャップ前後でオクターブ飛びや別話者混入に相当する極端なピッチ断絶が起きていないか確かめる。
    match (frames[cur_prev].f0_hz, frames[idx].f0_hz) {
        (Some(f_prev), Some(f_next)) if f_prev > 0.0 && f_next > 0.0 => {
            let jump_st = 12.0 * (f_next / f_prev).log2().abs();
            jump_st <= max_jump_st
        }
        _ => false,
    }
}

// 前後の無音と語末の過度な息抜け（尻切れ）をトリミングし、発話本体の開始・終了フレーム番号を特定する。
// frames: pYINフレーム列, hop_ms: フレーム間隔(ms) → 戻り値: (開始インデックス, 終了インデックス, 有声フレーム数)
fn trim_active_speech(frames: &[PyinFrame], hop_ms: f64) -> Result<(usize, usize, usize), PitchError> {
    let peak_rms = frames.iter().map(|f| f.rms).fold(0.0_f64, f64::max);
    if peak_rms <= 1e-4 {
        return Err(PitchError::InsufficientVoicedFrames { voiced_frames: 0 });
    }

    // 語末で声帯振動が擦れて急低下する「尻切れ」を拾わないよう、ピーク音量の 6.5% 以上の有声フレームを有効とする。
    let voiced_rms_cut = peak_rms * 0.065;
    let valid_voiced_indices: Vec<usize> = frames
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            if f.f0_hz.is_some() && f.rms >= voiced_rms_cut {
                Some(i)
            } else {
                None
            }
        })
        .collect();

    if valid_voiced_indices.len() < 4 {
        return Err(PitchError::InsufficientVoicedFrames {
            voiced_frames: valid_voiced_indices.len(),
        });
    }

    let base_max_diff = (BASE_BRIDGE_MAX_MS / hop_ms).round().max(1.0) as usize;
    let ext_max_diff = (SAFE_BRIDGE_MAX_MS / hop_ms)
        .round()
        .max(base_max_diff as f64) as usize;

    // 通常の無声子音（〜150ms）に加え、前後有効有声＋F0ジャンプ制限付きの促音閉鎖（〜220ms）まで1つの発話として束ねる工程。
    let mut best_cluster = (valid_voiced_indices[0], valid_voiced_indices[0], 1usize);
    let mut cur_start = valid_voiced_indices[0];
    let mut cur_prev = valid_voiced_indices[0];
    let mut cur_count = 1usize;

    for (pos, &idx) in valid_voiced_indices.iter().enumerate().skip(1) {
        let diff = idx - cur_prev;
        let can_merge = if diff <= base_max_diff {
            true
        } else if diff <= ext_max_diff {
            can_safely_bridge_extended_gap(
                frames,
                &valid_voiced_indices,
                pos,
                cur_prev,
                cur_count,
                base_max_diff,
                MAX_SAFE_BRIDGE_JUMP_ST,
            )
        } else {
            false
        };

        if can_merge {
            cur_prev = idx;
            cur_count += 1;
        } else {
            if cur_count > best_cluster.2 {
                best_cluster = (cur_start, cur_prev, cur_count);
            }
            cur_start = idx;
            cur_prev = idx;
            cur_count = 1;
        }
    }
    if cur_count > best_cluster.2 {
        best_cluster = (cur_start, cur_prev, cur_count);
    }

    if best_cluster.2 < 4 {
        return Err(PitchError::InsufficientVoicedFrames {
            voiced_frames: best_cluster.2,
        });
    }

    // 「仕事が(shi-)」「桜が(sa-)」「心が(ko-)」のような語頭無声子音の立ち上がり区間（最大60ms）を先頭に含める工程。
    let mut speech_start = best_cluster.0;
    let consonant_floor = peak_rms * 0.055;
    let lookback_limit = best_cluster.0.saturating_sub(6);
    while speech_start > lookback_limit && frames[speech_start - 1].rms >= consonant_floor {
        speech_start -= 1;
    }

    let speech_end = best_cluster.1;
    Ok((speech_start, speech_end, best_cluster.2))
}

// 語中の無声子音（k, s, t, h, p）および促音閉鎖（〜220ms）によるF0欠損ギャップを対数周波数空間で安全に線形補間ブリッジする。
// active_frames: トリム後の発話フレーム列, base_gap_frames: 標準ギャップ上限, max_gap_frames: 拡張ギャップ上限, max_jump_st: 安全ピッチ差上限
fn bridge_voiceless_gaps(
    active_frames: &[PyinFrame],
    base_gap_frames: usize,
    max_gap_frames: usize,
    max_jump_st: f64,
) -> Vec<BridgedFrame> {
    // 飛び石のように途切れた無声子音や促音閉鎖の隙間に、前後の母音の高さを滑らかにつなぐ仮の橋を渡す工程。
    let mut out: Vec<BridgedFrame> = active_frames
        .iter()
        .map(|f| BridgedFrame {
            time_sec: f.time_sec,
            rms: f.rms,
            f0_hz: f.f0_hz,
            originally_voiced: f.f0_hz.is_some(),
        })
        .collect();

    let n = out.len();
    let mut first_v = None;
    for i in 0..n {
        if out[i].originally_voiced {
            first_v = Some(i);
            break;
        }
    }
    let Some(first_idx) = first_v else {
        return out;
    };

    // 語頭無声子音区間には最初の母音F0をフォールバック値として控えさせておく（originally_voiced=falseのまま）。
    let first_hz = out[first_idx].f0_hz;
    for item in out.iter_mut().take(first_idx) {
        item.f0_hz = first_hz;
    }

    // 有声フレーム同士に挟まれたギャップを半音線形（周波数幾何）補間する。150ms超の区間は極端なジャンプを除外して補間。
    let mut prev_v = first_idx;
    for i in (first_idx + 1)..n {
        if out[i].originally_voiced {
            let gap = i - prev_v - 1;
            if gap > 0 && gap <= max_gap_frames {
                if let (Some(f_lo), Some(f_hi)) = (out[prev_v].f0_hz, out[i].f0_hz) {
                    let jump_st = 12.0 * (f_hi / f_lo).log2().abs();
                    if gap <= base_gap_frames || jump_st <= max_jump_st {
                        let log_lo = f_lo.ln();
                        let log_hi = f_hi.ln();
                        for g in 1..=gap {
                            let ratio = (g as f64) / ((gap + 1) as f64);
                            out[prev_v + g].f0_hz = Some((log_lo + ratio * (log_hi - log_lo)).exp());
                        }
                    }
                }
            }
            prev_v = i;
        }
    }

    out
}

// 日本語の等時拍性（各モーラがほぼ同じ長さになる性質）と子音のエネルギー谷を組み合わせ、動的計画法で N+1 モーラ境界を求める。
// frames: 発話区間フレーム列, total_moras: 分割する拍数 M → 戻り値: 長さ M+1 のフレーム境界インデックス配列
fn segment_moras_energy_time(frames: &[BridgedFrame], total_moras: usize) -> Vec<usize> {
    let len = frames.len();
    if total_moras <= 1 {
        return vec![0, len];
    }

    // 羊羹（ようかん）を等間隔の目盛りを目安にしつつ、子音で音がくびれた谷間に包丁をスッと吸い寄せて切る工程。
    let max_rms = frames.iter().map(|f| f.rms).fold(1e-9_f64, f64::max);
    let mut norm_e = vec![0.0_f64; len + 1];
    for b in 1..len {
        let e_pair = 0.5 * (frames[b - 1].rms + frames[b].rms) / max_rms;
        let unvoiced_dip = if !frames[b - 1].originally_voiced || !frames[b].originally_voiced {
            -0.12
        } else {
            0.0
        };
        norm_e[b] = (e_pair + unvoiced_dip).clamp(0.0, 1.0);
    }

    let ideal_mora = (len as f64) / (total_moras as f64);
    let min_step = ((ideal_mora * 0.62).floor() as usize).max(1);
    let max_step = ((ideal_mora * 1.42).ceil() as usize).max(min_step + 1);
    let radius = (ideal_mora * 0.30).ceil() as usize + 1;

    let mut dp = vec![vec![f64::INFINITY; len + 1]; total_moras + 1];
    let mut parent = vec![vec![0usize; len + 1]; total_moras + 1];
    dp[0][0] = 0.0;

    for m in 1..=total_moras {
        let ideal_pos = (m as f64) * ideal_mora;
        let (b_lo, b_hi) = if m == total_moras {
            (len, len)
        } else {
            let center = ideal_pos.round() as usize;
            (
                center.saturating_sub(radius).max(m),
                (center + radius).min(len.saturating_sub(total_moras - m)),
            )
        };

        for b in b_lo..=b_hi {
            let boundary_cost = if m == total_moras {
                0.0
            } else {
                let pos_err = ((b as f64) - ideal_pos) / ideal_mora;
                0.55 * norm_e[b] + 0.90 * pos_err * pos_err
            };

            let p_lo = b.saturating_sub(max_step);
            let p_hi = b.saturating_sub(min_step);
            if p_lo > p_hi {
                continue;
            }
            for p in p_lo..=p_hi {
                if !dp[m - 1][p].is_finite() {
                    continue;
                }
                let dur = (b - p) as f64;
                let dur_err = (dur - ideal_mora) / ideal_mora;
                let cand_cost = dp[m - 1][p] + boundary_cost + 0.85 * dur_err * dur_err;
                if cand_cost < dp[m][b] {
                    dp[m][b] = cand_cost;
                    parent[m][b] = p;
                }
            }
        }
    }

    // 万一極端に短い発話で制約付きDPが終端に届かなかった場合は安全な等間隔分割にフォールバックする。
    if !dp[total_moras][len].is_finite() {
        return (0..=total_moras)
            .map(|m| ((m * len) + total_moras / 2) / total_moras)
            .collect();
    }

    let mut bounds = vec![0usize; total_moras + 1];
    bounds[total_moras] = len;
    for m in (1..=total_moras).rev() {
        bounds[m - 1] = parent[m][bounds[m]];
    }
    bounds
}

// 1モーラ区間内から子音遷移の影響を避け、上位エネルギー有声フレームの中央値 F0 を算出する。
// seg: 1モーラ分の BridgedFrame スライス → 戻り値: (代表F0 Hz, 実観測有声フレーム数, 補間のみフラグ)
fn representative_mora_f0(seg: &[BridgedFrame]) -> (f64, usize, bool) {
    // 果物の皮（子音との境目の不安定な端）をむいて、一番甘くて果汁の多い芯（エネルギー上位の母音部）の中央値を取る工程。
    let mut direct_voiced: Vec<(usize, f64, f64)> = seg
        .iter()
        .enumerate()
        .filter_map(|(idx, f)| {
            if f.originally_voiced {
                f.f0_hz.map(|hz| (idx, f.rms, hz))
            } else {
                None
            }
        })
        .collect();

    let v_count = direct_voiced.len();
    if !direct_voiced.is_empty() {
        // 無声子音破裂直後の1フレーム（マイクロプロソディでF0が跳ねやすい先頭10ms）は余裕があれば除外する。
        if direct_voiced.len() >= 4 && direct_voiced[0].0 > 0 && !seg[direct_voiced[0].0 - 1].originally_voiced {
            direct_voiced.remove(0);
        }
        direct_voiced.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let keep = ((direct_voiced.len() * 6 + 9) / 10).max(1).min(direct_voiced.len());
        let mut top_f0: Vec<f64> = direct_voiced[..keep].iter().map(|x| x.2).collect();
        return (median_in_place(&mut top_f0), v_count, false);
    }

    // 母音が完全に無声化していた場合は、短区間ブリッジ済みの F0 をフォールバック使用する。
    let mut bridged_pool: Vec<(f64, f64)> = seg
        .iter()
        .filter_map(|f| f.f0_hz.map(|hz| (f.rms, hz)))
        .collect();
    if !bridged_pool.is_empty() {
        bridged_pool.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let keep = ((bridged_pool.len() + 1) / 2).max(1);
        let mut top_f0: Vec<f64> = bridged_pool[..keep].iter().map(|x| x.1).collect();
        return (median_in_place(&mut top_f0), 0, true);
    }

    (150.0, 0, true)
}

// スライスをソートして中央値（真ん中の順位の値。外れ値1個に引っ張られない頑丈な代表値）を返す。
fn median_in_place(vals: &mut [f64]) -> f64 {
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        0.5 * (vals[mid - 1] + vals[mid])
    }
}

// 相対半音曲線 st[0..M] から各アクセント核仮説 k in 0..=N のスコアを評価し、(最良の核位置, 確信度) を返す。
// st: モーラごとの半音配列, word_moras: 単語モーラ数 N, with_particle: 助詞付きフラグ → 戻り値: (核位置 0..=N, 確信度 0..1)
fn classify_nucleus_from_semitones(
    st: &[f64],
    word_moras: usize,
    with_particle: bool,
) -> (usize, f64) {
    let m_len = st.len();
    if m_len <= 1 {
        return (0, 0.5);
    }

    // 助詞なし単独発話（M == N）の場合は尾高(N)と平板(0)が音響的に同形となるため 0..=N-1 を評価し尾高候補は 0 に統合する。
    let max_testable_k = if with_particle {
        word_moras.min(m_len - 1)
    } else {
        word_moras.saturating_sub(1).min(m_len - 1)
    };

    let mut drops = Vec::with_capacity(m_len - 1);
    for i in 0..(m_len - 1) {
        drops.push(st[i] - st[i + 1]);
    }

    let mut scores = vec![f64::NEG_INFINITY; max_testable_k + 1];

    // 山脈の断面図を見て、「どこで急な崖（アクセント滝）が落ちたか」あるいは「なだらかな高原のまま続いたか（平板）」を採点する工程。
    for k in 1..=max_testable_k {
        let immediate_drop = drops[k - 1];
        let plateau_high = if k == 1 {
            st[0]
        } else {
            // 第2拍〜第k拍の高プラトー平均と核直前 st[k-1] のブレンド
            let sum_high: f64 = st[1..k].iter().sum();
            let mean_high = sum_high / ((k - 1) as f64);
            0.5 * mean_high + 0.5 * st[k - 1]
        };
        let tail_slice = &st[k..m_len];
        let tail_low = tail_slice.iter().sum::<f64>() / (tail_slice.len() as f64);
        let level_contrast = plateau_high - tail_low;

        // k より手前の境界で既に大きな急落が起きていた場合は「もっと前に核があった」として減点する。
        let earlier_max_drop = if k >= 2 {
            drops[..(k - 1)].iter().copied().fold(0.0_f64, f64::max)
        } else {
            0.0
        };
        let early_fall_penalty = 1.15 * (earlier_max_drop - 0.95).max(0.0);

        // 東京式アクセントの句頭規則：頭高(k=1)は1→2拍目で上昇せず、非頭高(k>=2)は1→2拍目で急落しない。
        let onset_adj = if k == 1 {
            let rise_12 = (st[1] - st[0]).max(0.0);
            let global_peak_bonus = (st[0] - st[1..].iter().copied().fold(f64::NEG_INFINITY, f64::max)).max(0.0);
            0.40 * global_peak_bonus - 1.50 * rise_12
        } else {
            let fall_12 = (st[0] - st[1] - 0.80).max(0.0);
            -1.50 * fall_12
        };

        scores[k] = immediate_drop + 0.45 * level_contrast + onset_adj - early_fall_penalty;
    }

    // 平板型（k = 0）：第1→第2拍の上昇があり、その後の下降が自然下降（ダウンドリフト 約0.4〜0.6半音/拍）の範囲に収まる仮説。
    let initial_rise = (st[1] - st[0]).max(0.0).min(2.2);
    let initial_fall_pen = (st[0] - st[1] - 0.50).max(0.0) * 1.40;
    let post_onset_peak = st[1..m_len.min(word_moras + 1)]
        .iter()
        .copied()
        .fold(st[1], f64::max);
    let final_st = st[m_len - 1];
    // 自然なダウンドリフト許容幅（拍数が多い語ほど緩やかな総下降を許容する）
    let natural_drift_allowance = 1.30 + 0.25 * ((m_len.saturating_sub(3)) as f64);
    let excess_total_fall = (post_onset_peak - final_st - natural_drift_allowance).max(0.0);
    scores[0] = 2.85 + 0.25 * initial_rise - 0.60 * excess_total_fall - initial_fall_pen;

    // ソフトマックス関数（スコア差を合計1.0の確率分布へ変換する計算）で最良候補と確信度を求める工程。
    let mut best_k = 0usize;
    let mut best_score = f64::NEG_INFINITY;
    for (k, &sc) in scores.iter().enumerate() {
        if sc > best_score {
            best_score = sc;
            best_k = k;
        }
    }

    let sum_exp: f64 = scores.iter().map(|&sc| (sc - best_score).exp()).sum();
    let prob_best = if sum_exp > 0.0 { 1.0 / sum_exp } else { 0.5 };

    (best_k, prob_best.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    // 半音曲線からの核判定ロジックが、自然下降（ダウンドリフト）を伴う平板と尾高・頭高・中高を正しく分離できるか検証する。
    #[test]
    fn test_semitone_classifier_separates_all_four_categories() {
        // 平板 (桜が: N=3, ダウンドリフト付き)
        let (k0, c0) = classify_nucleus_from_semitones(&[-2.0, 1.4, 1.0, 0.4], 3, true);
        assert_eq!(k0, 0);
        assert!(c0 > 0.70);

        // 尾高 (男が: N=3, 助詞「が」で急落)
        let (k3, c3) = classify_nucleus_from_semitones(&[-1.9, 1.3, 1.5, -2.2], 3, true);
        assert_eq!(k3, 3);
        assert!(c3 > 0.75);

        // 頭高 (命が: N=3, 第1拍直後で急落)
        let (k1, c1) = classify_nucleus_from_semitones(&[3.0, -0.9, -1.4, -1.9], 3, true);
        assert_eq!(k1, 1);
        assert!(c1 > 0.80);

        // 中高 (心が: N=3, 第2拍直後で急落)
        let (k2, c2) = classify_nucleus_from_semitones(&[-1.8, 2.3, -1.4, -2.0], 3, true);
        assert_eq!(k2, 2);
        assert!(c2 > 0.80);
    }

    // 180ms促音閉鎖ギャップの安全結合（有効有声＋妥当なF0差）と、300ms休止・14半音大ジャンプの非結合ガードを検証する。
    #[test]
    fn test_trim_active_speech_safe_220ms_sokuon_bridge_guards() {
        let make_frame = |idx: usize, f0: Option<f64>, rms: f64| PyinFrame {
            time_sec: idx as f64 * 0.01,
            f0_hz: f0,
            voiced_prob: if f0.is_some() { 0.95 } else { 0.05 },
            rms,
        };

        // 1) 180msギャップ（idx 5..23）＋F0差 5.0半音（200Hz -> 267Hz）→ 安全条件を満たし結合されること
        let mut sokuon_frames = vec![make_frame(0, None, 0.001); 35];
        for i in 2..=5 {
            sokuon_frames[i] = make_frame(i, Some(200.0), 0.20);
        }
        for i in 23..=30 {
            sokuon_frames[i] = make_frame(i, Some(267.0), 0.20);
        }
        let (s, e, count) = trim_active_speech(&sokuon_frames, 10.0).expect("sokuon cluster should merge");
        assert_eq!((s, e, count), (2, 30, 12));

        // 2) 300ms休止（idx 5..35）→ 220ms上限超えのため別クラスタに分離され、長い側（35..42）だけ選ばれること
        let mut pause_frames = vec![make_frame(0, None, 0.001); 45];
        for i in 2..=5 {
            pause_frames[i] = make_frame(i, Some(200.0), 0.20);
        }
        for i in 35..=42 {
            pause_frames[i] = make_frame(i, Some(210.0), 0.20);
        }
        let (s2, e2, count2) = trim_active_speech(&pause_frames, 10.0).expect("pause should split clusters");
        assert_eq!((s2, e2, count2), (35, 42, 8));

        // 3) 180msギャップでも14半音の極端なF0ジャンプ（120Hz -> 269Hz）は安全条件により誤結合しないこと
        let mut jump_frames = vec![make_frame(0, None, 0.001); 35];
        for i in 2..=5 {
            jump_frames[i] = make_frame(i, Some(120.0), 0.20);
        }
        for i in 23..=30 {
            jump_frames[i] = make_frame(i, Some(269.0), 0.20);
        }
        let (s3, e3, count3) = trim_active_speech(&jump_frames, 10.0).expect("extreme jump should split");
        assert_eq!((s3, e3, count3), (23, 30, 8));
    }
}
