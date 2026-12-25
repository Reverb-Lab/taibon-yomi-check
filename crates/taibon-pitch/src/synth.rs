// synth.rs — ディスク非書き出し・メモリ完結の日本語アクセント合成波形ジェネレータ（selftest-synth 用）
// 無声子音ギャップ・倍音フォルマント・微小ビブラート・背景ノイズ・自然下降（ダウンドリフト）を伴う20語波形を合成して検証する。

use std::f64::consts::PI;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::eval::{build_eval_record, summarize_eval_records, EvalSummary, WordEntry};
use crate::nucleus::{analyze_and_wipe, AnalysisConfig};
use crate::privacy::{is_pcm_zeroed, ZeroizingPcmVec};

/// 合成音声の話者・音響ストレス条件プロファイル。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SynthVoiceProfile {
    /// プロファイル識別名
    pub name: String,
    /// サンプリング周波数（Hz）
    pub sample_rate: u32,
    /// 話者の基準基本周波数（例: 男声 110Hz, 女声 260Hz）
    pub base_f0_hz: f64,
    /// 1モーラあたりの標準持続時間（秒。例: 0.145秒）
    pub mora_duration_sec: f64,
    /// 発話全体の自然なダウンドリフト（1拍あたりの下降半音数。例: 0.42 st/mora）
    pub downdrift_st_per_mora: f64,
    /// 微小ビブラート深さ（半音。例: 0.25 st）
    pub vibrato_depth_st: f64,
    /// 背景白色ノイズの振幅（例: 0.012）
    pub noise_amplitude: f64,
    /// 基音(1f0)を弱めて第2・第3倍音を強くする倍音強調モード（オクターブ飛び耐性テスト用）
    pub emphasize_upper_harmonics: bool,
}

impl SynthVoiceProfile {
    // 低い男声（110Hz帯・24kHzサンプリング）の標準合成プロファイルを返す。
    pub fn male_110hz() -> Self {
        Self {
            name: "male-110hz".to_string(),
            sample_rate: 24_000,
            base_f0_hz: 110.0,
            mora_duration_sec: 0.145,
            downdrift_st_per_mora: 0.42,
            vibrato_depth_st: 0.25,
            noise_amplitude: 0.012,
            emphasize_upper_harmonics: false,
        }
    }

    // 高い女声（260Hz帯・48kHzサンプリング）の標準合成プロファイルを返す。
    pub fn female_260hz() -> Self {
        Self {
            name: "female-260hz".to_string(),
            sample_rate: 48_000,
            base_f0_hz: 260.0,
            mora_duration_sec: 0.140,
            downdrift_st_per_mora: 0.42,
            vibrato_depth_st: 0.28,
            noise_amplitude: 0.012,
            emphasize_upper_harmonics: false,
        }
    }

    // ノートPCマイク等を想定した「基音減衰＋倍音優位＋強ノイズ＋16kHzサンプリング」の過酷ストレステスト条件を返す。
    pub fn stress_harmonic_noisy_16khz() -> Self {
        Self {
            name: "stress-harmonic-noisy-16khz".to_string(),
            sample_rate: 16_000,
            base_f0_hz: 145.0,
            mora_duration_sec: 0.145,
            downdrift_st_per_mora: 0.48,
            vibrato_depth_st: 0.32,
            noise_amplitude: 0.024,
            emphasize_upper_harmonics: true,
        }
    }
}

/// `selftest-synth` 全体の実行レポート（複数話者プロファイル一括検証）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelfTestReport {
    /// 主ベンチマーク（男女混合20語：偶数番=男声110Hz帯、奇数番=女声260Hz帯＋倍音・無声子音・ノイズ・ダウンドリフト）
    pub primary_mixed_20: EvalSummary,
    /// 男声 110Hz 帯（24kHz）全20語サブベンチマーク
    pub male_110hz_20: EvalSummary,
    /// 女声 260Hz 帯（48kHz）全20語サブベンチマーク
    pub female_260hz_20: EvalSummary,
    /// 強倍音＋強ノイズ（16kHz）全20語ストレステスト
    pub stress_noisy_16khz_20: EvalSummary,
    /// 合成・検証した全80波形バッファすべてでゼロ消去が確認されたか
    pub all_buffers_zero_verified: bool,
    /// ディスクへの一時ファイル書き出し件数（常に 0）
    pub disk_files_written: usize,
}

/// モーラ先頭の子音タイプ（無声子音ギャップや有声子音のエネルギーくびれをリアルに再現するための分類）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoraOnsetKind {
    /// 無声子音（k, s, sh, t, ch, ts, h, f, p）：子音区間は周期振動なしの摩擦・破裂ノイズになる
    Voiceless,
    /// 有声子音（g, z, d, b, n, m, r, y, w）：周期振動を保ったまま振幅が一度くびれる
    VoicedConsonant,
    /// 母音単体または長音（「あ・い・う・え・お」）：子音のくびれ無しに滑らかにつながる
    PureVowel,
}

// 再現性100%のための軽量擬似乱数生成器（Xorshift64。外部randクレートを増やさず決定論的ノイズを作る）。
struct DeterministicRng(u64);

impl DeterministicRng {
    // 0.0 中心（-1.0〜+1.0）の一様乱数を1つ生成する。
    fn next_signed(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x >> 11) as f64 / ((1u64 << 53) as f64)) * 2.0 - 1.0
    }
}

// ひらがな・カタカナ文字列を1モーラ単位に分割し、各モーラの子音タイプを判定する。
// reading: "しごとが" 等 → 戻り値: 各モーラの MoraOnsetKind ベクタ
fn classify_reading_moras(reading: &str) -> Vec<MoraOnsetKind> {
    let mut kinds = Vec::new();
    for ch in reading.chars() {
        // 拗音の小書き文字（ゃゅょぁぃぅぇぉ）は直前モーラに結合するため新しい拍を増やさない。
        if matches!(
            ch,
            'ゃ' | 'ゅ' | 'ょ' | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'ャ' | 'ュ' | 'ョ'
        ) {
            continue;
        }
        let kind = match ch {
            'あ' | 'い' | 'う' | 'え' | 'お' | 'ア' | 'イ' | 'ウ' | 'エ' | 'オ' | 'ー' => {
                MoraOnsetKind::PureVowel
            }
            'か' | 'き' | 'く' | 'け' | 'こ' | 'さ' | 'し' | 'す' | 'せ' | 'そ' | 'た' | 'ち'
            | 'つ' | 'て' | 'と' | 'は' | 'ひ' | 'ふ' | 'へ' | 'ほ' | 'ぱ' | 'ぴ' | 'ぷ' | 'ぺ'
            | 'ぽ' | 'っ' | 'カ' | 'キ' | 'ク' | 'ケ' | 'コ' | 'サ' | 'シ' | 'ス' | 'セ' | 'ソ'
            | 'タ' | 'チ' | 'ツ' | 'テ' | 'ト' | 'ハ' | 'ヒ' | 'フ' | 'ヘ' | 'ホ' | 'ッ' => {
                MoraOnsetKind::Voiceless
            }
            _ => MoraOnsetKind::VoicedConsonant,
        };
        kinds.push(kind);
    }
    kinds
}

// 1語分の定義と話者プロファイルから、メモリ上だけでリアルな助詞付き合成音声波形（ZeroizingPcmVec）を生成する。
// entry: 単語定義, profile: 話者設定, seed_salt: 乱数シード番号 → 戻り値: 自動ゼロ消去対応PCMバッファ
pub fn synthesize_word_in_memory(
    entry: &WordEntry,
    profile: &SynthVoiceProfile,
    seed_salt: u64,
) -> ZeroizingPcmVec {
    let total_moras = entry.total_moras_with_ga;
    let mut onset_kinds = classify_reading_moras(&entry.reading_hiragana);
    onset_kinds.resize(total_moras, MoraOnsetKind::VoicedConsonant);

    // 東京式アクセントの目標ピッチ曲線（半音）に、発話後半へ向けた自然なダウンドリフトを重ねる工程。
    let k = entry.expected_nucleus;
    let mut target_st = Vec::with_capacity(total_moras);
    for m in 0..total_moras {
        let mora_num = m + 1;
        let canonical = if k == 0 {
            // 平板型：1拍目が低く、2拍目から助詞「が」まで高いプラトーが続く
            if mora_num == 1 {
                -2.3
            } else {
                1.6
            }
        } else if k == 1 {
            // 頭高型：1拍目が高く、2拍目以降は低く推移する
            if mora_num == 1 {
                3.1
            } else {
                -1.3
            }
        } else {
            // 中高型・尾高型：1拍目が低く、2〜k拍目が高く（k拍目に軽い核ピーク）、k+1拍目以降で急落する
            if mora_num == 1 {
                -2.2
            } else if mora_num < k {
                1.8
            } else if mora_num == k {
                2.2
            } else {
                -2.0
            }
        };
        let drift = -profile.downdrift_st_per_mora * (m as f64);
        target_st.push(canonical + drift);
    }

    let sr = profile.sample_rate as f64;
    let lead_silence = (0.120 * sr).round() as usize;
    let tail_silence = (0.140 * sr).round() as usize;
    let mora_samples = (profile.mora_duration_sec * sr).round() as usize;
    let speech_samples = mora_samples * total_moras;
    let total_samples = lead_silence + speech_samples + tail_silence;

    let mut pcm = vec![0.0_f32; total_samples];
    let mut rng = DeterministicRng(0x5330_335F_5359_4E54 ^ seed_salt.wrapping_mul(0x9E37_79B9));

    // 発話の前後に実際の録音部屋のような微弱フロアノイズを敷く工程。
    for s in pcm.iter_mut() {
        *s = (rng.next_signed() * profile.noise_amplitude * 0.35) as f32;
    }

    // 位相（波の回転角度）を途切れなく積分しながら、倍音・ビブラート・無声子音ギャップを持つ声の波を描く工程。
    let mut phase = 0.0_f64;
    let vib_rate_hz = 5.3_f64;
    let harmonic_weights: [f64; 6] = if profile.emphasize_upper_harmonics {
        // 基音(0.28)より第2倍音(0.95)・第3倍音(0.60)が強い過酷条件
        [0.28, 0.95, 0.60, 0.30, 0.16, 0.08]
    } else {
        // 自然な声帯フォルマント倍音バランス
        [0.75, 0.62, 0.40, 0.22, 0.12, 0.06]
    };

    for idx in 0..speech_samples {
        let t_sec = (idx as f64) / sr;
        let mora_pos = (idx as f64) / (mora_samples as f64);
        let m_idx = (mora_pos.floor() as usize).min(total_moras - 1);
        let frac = mora_pos - (m_idx as f64);

        // モーラ境界の前後 22% 区間でコサイン補間し、階段状ではない人間の滑らかな喉の動きを再現する。
        let mut st_now = target_st[m_idx];
        if frac < 0.22 && m_idx > 0 {
            let blend = 0.5 + 0.5 * ((frac / 0.22) * PI).cos(); // frac=0で0.5, frac=0.22で0.0
            st_now = (1.0 - 0.5 * blend) * target_st[m_idx] + (0.5 * blend) * target_st[m_idx - 1];
        } else if frac > 0.78 && m_idx + 1 < total_moras {
            let u = (frac - 0.78) / 0.22;
            let blend = 0.5 * (1.0 - (u * PI).cos()); // u=0で0, u=1で0.5
            st_now = (1.0 - 0.5 * blend) * target_st[m_idx] + (0.5 * blend) * target_st[m_idx + 1];
        }

        // 微小ビブラートと緩やかなピッチゆらぎを加える。
        let vibrato = profile.vibrato_depth_st * (2.0 * PI * vib_rate_hz * t_sec).sin();
        let slow_jitter = 0.08 * (2.0 * PI * 13.7 * t_sec).cos();

        let onset = onset_kinds[m_idx];
        let is_voiceless_gap = onset == MoraOnsetKind::Voiceless && frac < 0.32;

        // 無声子音破裂直後の母音先頭15msにわずかなマイクロプロソディ（+0.35半音の立ち上がり）を付与する。
        let micro_prosody = if onset == MoraOnsetKind::Voiceless && (0.32..0.44).contains(&frac) {
            0.35 * (1.0 - (frac - 0.32) / 0.12)
        } else {
            0.0
        };

        let f0_inst =
            profile.base_f0_hz * 2.0_f64.powf((st_now + vibrato + slow_jitter + micro_prosody) / 12.0);

        let sample_val = if is_voiceless_gap {
            // 無声子音区間（/k, s, sh, t, h/）：周期波を出さず高域寄りの摩擦ノイズだけを出す。
            let env = (frac / 0.32 * PI).sin();
            let n1 = rng.next_signed();
            let n2 = rng.next_signed();
            (n1 - 0.5 * n2) * 0.09 * env
        } else {
            phase += 2.0 * PI * f0_inst / sr;
            if phase > 2.0 * PI {
                phase -= 2.0 * PI;
            }

            // モーラ内の振幅エンベロープ（有声子音のくびれ・長音の連続・語末の緩やかな減衰）を作る。
            let amp_env = match onset {
                MoraOnsetKind::Voiceless => {
                    let v_frac = (frac - 0.32) / 0.68;
                    if v_frac < 0.15 {
                        v_frac / 0.15
                    } else if v_frac > 0.88 && m_idx + 1 == total_moras {
                        (1.0 - v_frac) / 0.12
                    } else {
                        0.92 + 0.08 * (v_frac * PI).sin()
                    }
                }
                MoraOnsetKind::VoicedConsonant => {
                    if frac < 0.22 {
                        0.36 + 0.64 * (frac / 0.22)
                    } else if frac > 0.86 && m_idx + 1 == total_moras {
                        0.25 + 0.75 * ((1.0 - frac) / 0.14)
                    } else {
                        0.95
                    }
                }
                MoraOnsetKind::PureVowel => {
                    if m_idx == 0 && frac < 0.12 {
                        frac / 0.12
                    } else if frac > 0.86 && m_idx + 1 == total_moras {
                        0.25 + 0.75 * ((1.0 - frac) / 0.14)
                    } else {
                        0.96
                    }
                }
            };

            let mut wave = 0.0_f64;
            for (h_i, &w) in harmonic_weights.iter().enumerate() {
                let h_num = (h_i + 1) as f64;
                // ナイキスト周波数（サンプリング周波数の半分）未満の倍音のみ合成して折り返し歪みを防ぐ。
                if f0_inst * h_num < 0.46 * sr {
                    wave += w * (h_num * phase + 0.3 * h_num).sin();
                }
            }
            let bg_noise = rng.next_signed() * profile.noise_amplitude;
            0.34 * amp_env * wave + bg_noise
        };

        pcm[lead_silence + idx] = (sample_val as f32).clamp(-0.98, 0.98);
    }

    ZeroizingPcmVec::new(pcm)
}

// 指定された話者プロファイル関数を使って20語すべてをメモリ上で合成・解析し、PCMゼロ消去まで一括検証する。
pub fn run_synth_benchmark<F>(
    benchmark_name: &str,
    words: &[WordEntry],
    mut profile_fn: F,
) -> Result<EvalSummary, String>
where
    F: FnMut(usize, &WordEntry) -> SynthVoiceProfile,
{
    let started = Instant::now();
    let mut records = Vec::with_capacity(words.len());

    // 1語ずつメモリ上に波形を合成し、核抽出の直後にバッファの全サンプルが 0.0 になったか検査する工程。
    for (i, entry) in words.iter().enumerate() {
        let profile = profile_fn(i, entry);
        let mut synth_pcm = synthesize_word_in_memory(entry, &profile, (i as u64) + 1);
        let word_timer = Instant::now();
        let cfg = AnalysisConfig::new(entry.word_moras, true);
        let est = analyze_and_wipe(&mut synth_pcm, profile.sample_rate, &cfg)
            .map_err(|e| format!("合成語 {} ({}) 解析失敗: {e}", entry.id, entry.surface))?;
        let elapsed_ms = word_timer.elapsed().as_secs_f64() * 1000.0;

        // 二重チェック：呼び出し側の ZeroizingPcmVec もその場で全ビットゼロになっていることを確認する。
        if !is_pcm_zeroed(&synth_pcm) {
            return Err(format!(
                "プライバシー違反検出: {} のPCMバッファがゼロ消去されていません",
                entry.id
            ));
        }

        records.push(build_eval_record(entry, &est, elapsed_ms));
    }

    let total_elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(summarize_eval_records(
        benchmark_name.to_string(),
        words.len(),
        Vec::new(),
        records,
        total_elapsed_ms,
    ))
}

// CLI `selftest-synth` 用のフルスイート（男女混合20語・男声110Hz 20語・女声260Hz 20語・強倍音ノイズ16kHz 20語）を実行する。
pub fn run_full_selftest_suite(words: &[WordEntry]) -> Result<SelfTestReport, String> {
    let primary_mixed_20 = run_synth_benchmark("selftest-synth-mixed-20", words, |idx, _| {
        // 偶数インデックスは低声男声(105〜120Hz, 24kHz)、奇数インデックスは高声女声(248〜272Hz, 44.1kHz)かつ倍音強調も混在させる
        if idx % 2 == 0 {
            let mut p = SynthVoiceProfile::male_110hz();
            p.base_f0_hz = 106.0 + ((idx % 5) as f64) * 3.5;
            p.emphasize_upper_harmonics = idx % 4 == 0;
            p
        } else {
            let mut p = SynthVoiceProfile::female_260hz();
            p.sample_rate = 44_100;
            p.base_f0_hz = 250.0 + ((idx % 5) as f64) * 5.0;
            p.emphasize_upper_harmonics = idx % 3 == 0;
            p
        }
    })?;

    let male_110hz_20 =
        run_synth_benchmark("male-110hz-24khz", words, |_, _| SynthVoiceProfile::male_110hz())?;
    let female_260hz_20 =
        run_synth_benchmark("female-260hz-48khz", words, |_, _| SynthVoiceProfile::female_260hz())?;
    let stress_noisy_16khz_20 = run_synth_benchmark("stress-harmonic-noisy-16khz", words, |_, _| {
        SynthVoiceProfile::stress_harmonic_noisy_16khz()
    })?;

    let all_buffers_zero_verified = primary_mixed_20.all_pcm_wiped
        && male_110hz_20.all_pcm_wiped
        && female_260hz_20.all_pcm_wiped
        && stress_noisy_16khz_20.all_pcm_wiped;

    Ok(SelfTestReport {
        primary_mixed_20,
        male_110hz_20,
        female_260hz_20,
        stress_noisy_16khz_20,
        all_buffers_zero_verified,
        disk_files_written: 0,
    })
}
