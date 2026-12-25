// pyin.rs — HMM（隠れマルコフモデル）と Viterbi（ビタビ法）を用いた確率的 F0 追跡（pYIN）モジュール
// フレームごとの候補から「オクターブ飛びや有声/無声のチラつきを抑えた一番滑らかな声の軌跡」を一本選び出す。

use std::fmt;

use crate::yin::{analyze_frames, YinConfig, YinFrame};

/// ピッチ解析全体で発生しうるエラー型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PitchError {
    /// 不正な設定値または未対応のサンプリング周波数
    InvalidConfig(String),
    /// 入力音声が短すぎて1フレームも解析できない
    AudioTooShort { samples: usize, min_required: usize },
    /// 無音またはノイズのみで、核抽出に必要な有声フレームが得られなかった
    InsufficientVoicedFrames { voiced_frames: usize },
}

impl fmt::Display for PitchError {
    // エラーの原因を日本語の案内文に変換する。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "設定エラー: {msg}"),
            Self::AudioTooShort {
                samples,
                min_required,
            } => write!(
                f,
                "音声が短すぎます（サンプル数: {samples}, 最低必要数: {min_required}）"
            ),
            Self::InsufficientVoicedFrames { voiced_frames } => write!(
                f,
                "有声区間が不足しています（検出有声フレーム数: {voiced_frames}）"
            ),
        }
    }
}

impl std::error::Error for PitchError {}

/// pYIN（確率的YIN＋HMMビタビ平滑化）の設定パラメータ。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PyinConfig {
    /// 前段の YIN 候補抽出設定
    pub yin: YinConfig,
    /// 対数周波数グリッドの1ビン幅（セント単位。100セント=1半音、10セント=0.1半音）
    pub cents_per_bin: f64,
    /// 1フレーム（10ms）あたりに許容する最大ピッチ移動幅（半音単位。急激な12半音オクターブ飛びを遮断）
    pub max_jump_semitones_per_frame: f64,
    /// 有声状態が次フレームも有声に留まる自己遷移確率（チャタリング＝細かな点滅を防ぐ慣性）
    pub stay_voiced_prob: f64,
    /// 無声状態が次フレームも無声に留まる自己遷移確率
    pub stay_unvoiced_prob: f64,
}

impl Default for PyinConfig {
    // 日本語の発話イントネーション（無声子音またぎの下降や促音前・急上昇時の短い有声拍を含む）に最適化した標準設定を返す。
    fn default() -> Self {
        Self {
            yin: YinConfig::default(),
            cents_per_bin: 10.0,
            max_jump_semitones_per_frame: 3.0,
            stay_voiced_prob: 0.85,
            stay_unvoiced_prob: 0.85,
        }
    }
}

/// pYIN のビタビ復号によって平滑化された1フレームごとの出力。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PyinFrame {
    /// フレーム中心時刻（秒）
    pub time_sec: f64,
    /// 平滑化後の推定 F0（Hz。無声フレームと判定された場合は None）
    pub f0_hz: Option<f64>,
    /// エネルギー重み補正後の有声確率（0.0〜1.0）
    pub voiced_prob: f64,
    /// フレーム音量 RMS
    pub rms: f64,
}

// PCM波形から pYIN（マルチ閾値候補抽出 + 対数周波数 HMM Viterbi 復号）で滑らかな F0 系列を抽出する。
// pcm: モノラル音声スライス, sample_rate: Hz(16k/24k/44.1k/48k等), config: PyinConfig → 戻り値: フレーム列またはエラー
pub fn extract_f0_pyin(
    pcm: &[f32],
    sample_rate: u32,
    config: &PyinConfig,
) -> Result<Vec<PyinFrame>, PitchError> {
    if !(8_000..=96_000).contains(&sample_rate) {
        return Err(PitchError::InvalidConfig(format!(
            "未対応のサンプリングレートです: {sample_rate} Hz（対応範囲 8000〜96000 Hz）"
        )));
    }
    if config.yin.f0_min_hz <= 20.0 || config.yin.f0_max_hz <= config.yin.f0_min_hz {
        return Err(PitchError::InvalidConfig(
            "F0探索範囲が不正です（20Hz < f0_min < f0_max が必要）".to_string(),
        ));
    }

    let sr = sample_rate as f64;
    let tau_max = (sr / config.yin.f0_min_hz).ceil() as usize;
    let window_len = ((config.yin.window_ms * 0.001 * sr).round() as usize).max(tau_max + 4);
    let min_required = window_len + tau_max;
    if pcm.len() < min_required {
        return Err(PitchError::AudioTooShort {
            samples: pcm.len(),
            min_required,
        });
    }

    let yin_frames = analyze_frames(pcm, sample_rate, &config.yin);
    if yin_frames.is_empty() {
        return Err(PitchError::AudioTooShort {
            samples: pcm.len(),
            min_required,
        });
    }

    Ok(viterbi_decode_frames(&yin_frames, config))
}

// YIN のフレーム候補列に対し、音量ゲート補正と対数周波数ビンの HMM Viterbi デコードを適用する内部関数。
// yin_frames: YIN解析済みフレーム列, config: PyinConfig → 戻り値: 平滑化済み PyinFrame 列
fn viterbi_decode_frames(yin_frames: &[YinFrame], config: &PyinConfig) -> Vec<PyinFrame> {
    let f_min = config.yin.f0_min_hz;
    let f_max = config.yin.f0_max_hz;
    let cents_step = config.cents_per_bin.max(2.0);
    let total_cents = 1200.0 * (f_max / f_min).log2();
    let num_bins = (total_cents / cents_step).ceil() as usize + 1;
    let num_states = num_bins * 2; // 0..num_bins: 有声状態(V), num_bins..2*num_bins: 無声ピッチ記憶状態(U)
    let t_len = yin_frames.len();

    // 発話全体の上位音量（95パーセンタイル付近）を基準に、背景ノイズだけの静かな区間は有声確率を減衰させる工程。
    let mut sorted_rms: Vec<f64> = yin_frames.iter().map(|f| f.rms).collect();
    sorted_rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let ref_rms = sorted_rms[(sorted_rms.len() * 95 / 100).min(sorted_rms.len() - 1)];
    let soft_gate = (ref_rms * 0.045).max(config.yin.silence_rms_floor);

    let adjusted_vprobs: Vec<f64> = yin_frames
        .iter()
        .map(|f| {
            if ref_rms < config.yin.silence_rms_floor {
                0.0
            } else if f.rms < soft_gate {
                let ratio = (f.rms / soft_gate).clamp(0.0, 1.0);
                // 静かな区間では二乗カーブで滑らかに有声確率を絞る
                (f.voiced_prob * ratio * ratio).clamp(0.0, 0.999)
            } else {
                f.voiced_prob.clamp(0.0, 0.999)
            }
        })
        .collect();

    // Viterbi（ビタビ法＝時刻ごとに「ここへ至る最ももっともらしい直前の足跡」を記録して最後に逆たどりする動的計画法）の準備。
    let max_jump_bins =
        ((config.max_jump_semitones_per_frame * 100.0) / cents_step).ceil() as isize;
    let log_vv = config.stay_voiced_prob.clamp(0.5, 0.999).ln();
    let log_vu = (1.0 - config.stay_voiced_prob.clamp(0.5, 0.999)).ln();
    let log_uu = config.stay_unvoiced_prob.clamp(0.5, 0.999).ln();
    let log_uv = (1.0 - config.stay_unvoiced_prob.clamp(0.5, 0.999)).ln();

    // 1ビン移動あたりのピッチ変化ペナルティ（有声中は滑らかさを強く求め、無声閉鎖区間では声帯リセットによる自然な高さ移動を許容する）。
    let pitch_slope_voiced = 0.14_f64 * (cents_step / 10.0);
    let pitch_slope_unvoiced = 0.005_f64 * (cents_step / 10.0);

    let mut backpointers = vec![0_u16; t_len * num_states];
    let mut prev_scores = vec![f64::NEG_INFINITY; num_states];
    let mut curr_scores = vec![f64::NEG_INFINITY; num_states];
    let mut voiced_emit = vec![0.0_f64; num_bins];

    for t in 0..t_len {
        let pv = adjusted_vprobs[t];
        let frame = &yin_frames[t];
        let energy_scale = if frame.voiced_prob > 1e-6 {
            pv / frame.voiced_prob
        } else {
            0.0
        };

        // 各候補の周波数を対数ビン座標へ写し、周囲数ビンへ小さなガウス山（ぼかし）として確率を配る工程。
        voiced_emit.fill(1e-6 * pv.max(1e-4));
        let sigma_bins = 15.0 / cents_step; // 標準偏差15セント
        let radius = (sigma_bins * 3.0).ceil() as isize;

        for cand in &frame.candidates {
            let bin_pos = 1200.0 * (cand.f0_hz / f_min).log2() / cents_step;
            let center = bin_pos.round() as isize;
            let cand_p = cand.probability * energy_scale;
            let b_lo = (center - radius).max(0) as usize;
            let b_hi = (center + radius).min((num_bins as isize) - 1).max(0) as usize;
            for b in b_lo..=b_hi {
                let dist = (b as f64 - bin_pos) / sigma_bins;
                let weight = (-0.5 * dist * dist).exp();
                let score = cand_p * weight;
                if score > voiced_emit[b] {
                    voiced_emit[b] = score;
                }
            }
        }

        let unvoiced_log_emit = (1.0 - pv).max(1e-6).ln();

        if t == 0 {
            // 最初のフレームは発話前の無音から始まることが多いため無声状態をわずかに優遇して初期化する。
            let init_v = (0.35_f64).ln();
            let init_u = (0.65_f64).ln();
            for b in 0..num_bins {
                curr_scores[b] = init_v + voiced_emit[b].max(1e-9).ln();
                curr_scores[num_bins + b] = init_u + unvoiced_log_emit;
            }
        } else {
            // 直前フレームの近傍ピッチビンから一番スコアの高い遷移元を選ぶ工程。
            let row_base = t * num_states;
            for b in 0..num_bins {
                let b_isize = b as isize;
                let lo_v = (b_isize - max_jump_bins).max(0) as usize;
                let hi_v = (b_isize + max_jump_bins).min((num_bins as isize) - 1) as usize;

                // 1) 現フレームが有声状態 V_b に入る最良パス（直前 V_p または 直前 U_p から遷移）
                let mut best_v_score = f64::NEG_INFINITY;
                let mut best_v_prev = b;
                for p in lo_v..=hi_v {
                    let step = (b_isize - (p as isize)).unsigned_abs() as f64;
                    let from_v = prev_scores[p] + log_vv - pitch_slope_voiced * step;
                    if from_v > best_v_score {
                        best_v_score = from_v;
                        best_v_prev = p;
                    }
                    let from_u = prev_scores[num_bins + p] + log_uv - pitch_slope_unvoiced * step;
                    if from_u > best_v_score {
                        best_v_score = from_u;
                        best_v_prev = num_bins + p;
                    }
                }
                curr_scores[b] = best_v_score + voiced_emit[b].max(1e-9).ln();
                backpointers[row_base + b] = best_v_prev as u16;

                // 2) 現フレームが無声状態 U_b に入る最良パス（無声子音中に喉の高さが動く余地を残す）
                let mut best_u_score = f64::NEG_INFINITY;
                let mut best_u_prev = num_bins + b;
                for p in lo_v..=hi_v {
                    let step = (b_isize - (p as isize)).unsigned_abs() as f64;
                    let from_u = prev_scores[num_bins + p] + log_uu - pitch_slope_unvoiced * step;
                    if from_u > best_u_score {
                        best_u_score = from_u;
                        best_u_prev = num_bins + p;
                    }
                    let from_v = prev_scores[p] + log_vu - pitch_slope_unvoiced * step;
                    if from_v > best_u_score {
                        best_u_score = from_v;
                        best_u_prev = p;
                    }
                }
                curr_scores[num_bins + b] = best_u_score + unvoiced_log_emit;
                backpointers[row_base + num_bins + b] = best_u_prev as u16;
            }
        }

        prev_scores.copy_from_slice(&curr_scores);
    }

    // 最終フレームで最もスコアが高かったゴール地点から、記録した足跡を逆向きにたどって最適ルートを復元する工程。
    let mut best_final_state = 0usize;
    let mut best_final_score = f64::NEG_INFINITY;
    for (s, &sc) in prev_scores.iter().enumerate() {
        if sc > best_final_score {
            best_final_score = sc;
            best_final_state = s;
        }
    }

    let mut state_path = vec![0usize; t_len];
    state_path[t_len - 1] = best_final_state;
    for t in (1..t_len).rev() {
        let curr_s = state_path[t];
        state_path[t - 1] = backpointers[t * num_states + curr_s] as usize;
    }

    // 選ばれたビンの近くに元の放物線補間候補があればその精密周波数を採用し、無ければビン中心周波数を返す工程。
    let mut out = Vec::with_capacity(t_len);
    for t in 0..t_len {
        let st = state_path[t];
        let yf = &yin_frames[t];
        let f0_hz = if st < num_bins {
            let bin_hz = f_min * 2.0_f64.powf((st as f64 * cents_step) / 1200.0);
            let mut snapped = bin_hz;
            let mut best_prob = -1.0_f64;
            for cand in &yf.candidates {
                let diff_cents = (1200.0 * (cand.f0_hz / bin_hz).log2()).abs();
                if diff_cents <= cents_step * 2.5 && cand.probability > best_prob {
                    best_prob = cand.probability;
                    snapped = cand.f0_hz;
                }
            }
            Some(snapped)
        } else {
            None
        };

        out.push(PyinFrame {
            time_sec: yf.time_sec,
            f0_hz,
            voiced_prob: adjusted_vprobs[t],
            rms: yf.rms,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    // 途中で1フレームだけ強い第2倍音ノイズが混入しても、pYINのビタビ平滑化がオクターブ飛びを抑え込むことを検証する。
    #[test]
    fn test_pyin_suppresses_transient_octave_glitch_and_chattering() {
        let sr = 24_000_u32;
        let f0 = 150.0_f64;
        let total_samples = (sr as usize) * 4 / 10; // 400ms
        let glitch_start = (sr as usize) * 18 / 100;
        let glitch_end = (sr as usize) * 20 / 100; // 20msだけ倍音優位グリッチ

        let pcm: Vec<f32> = (0..total_samples)
            .map(|i| {
                let t = (i as f64) / (sr as f64);
                let w = 2.0 * PI * f0 * t;
                if (glitch_start..glitch_end).contains(&i) {
                    (0.08 * w.sin() + 0.90 * (2.0 * w).sin()) as f32 * 0.4
                } else {
                    (0.60 * w.sin() + 0.30 * (2.0 * w).sin()) as f32 * 0.4
                }
            })
            .collect();

        let frames = extract_f0_pyin(&pcm, sr, &PyinConfig::default()).expect("pYIN should succeed");
        let voiced: Vec<f64> = frames.iter().filter_map(|f| f.f0_hz).collect();
        assert!(voiced.len() >= 25);
        for &hz in &voiced {
            // 2倍の 300Hz へ飛ばず、全フレームが 150Hz 近傍に保たれていることを確認する。
            assert!(
                (hz - f0).abs() < 8.0,
                "pYIN allowed octave jump: got {hz:.2} Hz instead of ~{f0} Hz"
            );
        }
    }
}
