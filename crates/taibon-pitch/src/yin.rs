// yin.rs — 純Rust実装の YIN 基本周波数（F0）推定器および pYIN 用マルチ閾値候補抽出モジュール
// 声の波を少しずつ横にずらして重ね合わせ、「一番ピタリと重なる周期（声の高さの土台）」をサブサンプル精度で見つけ出す。

use std::f64::consts::PI;

/// YIN アルゴリズムの探索設定パラメータ。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct YinConfig {
    /// 探索する最小 F0（基本周波数＝1秒あたりの声帯振動数。デフォルト 65.0 Hz で低い男声までカバー）
    pub f0_min_hz: f64,
    /// 探索する最大 F0（デフォルト 500.0 Hz で高い女声・声優発声までカバー）
    pub f0_max_hz: f64,
    /// 単一フレーム YIN の非周期性閾値（CMNDF の谷がこの値未満なら周期音とみなす。標準 0.15）
    pub threshold: f64,
    /// 相関積分の窓長（ミリ秒。65Hzの1周期15.4msを上回る 22.0ms を標準とする）
    pub window_ms: f64,
    /// フレームをずらす間隔＝ホップ長（ミリ秒。標準 10.0ms ごとに声の高さを測る）
    pub hop_ms: f64,
    /// 絶対無音とみなす最小 RMS（二乗平均平方根＝音の平均的な大きさ）フロア
    pub silence_rms_floor: f64,
}

impl Default for YinConfig {
    // 男女声優の声域（65Hz〜500Hz）と 16kHz〜48kHz 全サンプルレートに適した標準設定を返す。
    fn default() -> Self {
        Self {
            f0_min_hz: 65.0,
            f0_max_hz: 500.0,
            threshold: 0.15,
            window_ms: 22.0,
            hop_ms: 10.0,
            silence_rms_floor: 0.0025,
        }
    }
}

/// 1つのフレーム内で見つかった F0（基本周波数）候補と確率重み。
#[derive(Debug, Clone)]
pub struct PitchCandidate {
    /// 放物線補間（3点の谷から真の底を推定する曲線当てはめ）後の精密ラグ（サンプル単位）
    pub tau_refined: f64,
    /// 推定された基本周波数（Hz）
    pub f0_hz: f64,
    /// CMNDF 値（0.0 に近いほど綺麗な周期波、1.0 に近いほどノイズ的）
    pub aperiodicity: f64,
    /// pYIN のベータ事前分布（複数閾値の重み付け）から算出された候補確率
    pub probability: f64,
}

/// 1フレーム（約10ms区間）ごとの YIN 解析結果。
#[derive(Debug, Clone)]
pub struct YinFrame {
    /// フレーム中心時刻（秒）
    pub time_sec: f64,
    /// フレーム内の音量 RMS（二乗平均平方根）
    pub rms: f64,
    /// 純粋な単一フレーム YIN による推定 F0（無声と判定された場合は None）
    pub yin_f0_hz: Option<f64>,
    /// 単一フレーム YIN 採用点での非周期性指標（CMNDF 値）
    pub yin_aperiodicity: f64,
    /// pYIN マルチ閾値統合によるこのフレームの有声確率（0.0〜1.0）
    pub voiced_prob: f64,
    /// このフレームで抽出された全ピッチ候補リスト
    pub candidates: Vec<PitchCandidate>,
}

// 基数2（2のべき乗サイズ）の高速フーリエ変換（FFT＝波を周波数成分へ高速分解する計算）をその場で実行する。
// re: 実部配列, im: 虚部配列, invert: trueなら逆変換（IFFT） → 戻り値: なし（配列を直接更新）
fn fft_in_place(re: &mut [f64], im: &mut [f64], invert: bool) {
    let n = re.len();
    debug_assert!(n.is_power_of_two());
    debug_assert_eq!(n, im.len());

    // トランプのカードを「偶数番目・奇数番目」に何度も仕分け直すビット反転並べ替えの工程。
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // 小さな2点ペアから順番に大きな波へと合体させていくバタフライ演算（蝶の羽の形の足し引き）の工程。
    let mut len = 2usize;
    let sign = if invert { 1.0 } else { -1.0 };
    while len <= n {
        let half = len / 2;
        let angle = sign * 2.0 * PI / (len as f64);
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();

        let mut start = 0usize;
        while start < n {
            let mut w_re = 1.0_f64;
            let mut w_im = 0.0_f64;
            for k in 0..half {
                let u_re = re[start + k];
                let u_im = im[start + k];
                let v_re = re[start + k + half] * w_re - im[start + k + half] * w_im;
                let v_im = re[start + k + half] * w_im + im[start + k + half] * w_re;

                re[start + k] = u_re + v_re;
                im[start + k] = u_im + v_im;
                re[start + k + half] = u_re - v_re;
                im[start + k + half] = u_im - v_im;

                let next_w_re = w_re * wlen_re - w_im * wlen_im;
                let next_w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_w_re;
                w_im = next_w_im;
            }
            start += len;
        }
        len <<= 1;
    }

    // 逆フーリエ変換のときは最後にデータ数 N で割って元のスケールに戻す。
    if invert {
        let inv_n = 1.0 / (n as f64);
        for x in re.iter_mut() {
            *x *= inv_n;
        }
        for y in im.iter_mut() {
            *y *= inv_n;
        }
    }
}

// YIN 差分関数 d(tau) = sum_{j=0}^{W-1} (x_j - x_{j+tau})^2 を FFT 相互相関で高速・正確に計算する。
// frame: 長さ W + tau_max 以上の音声スライス, window_len: 積分窓長 W, tau_max: 最大ラグ → 戻り値: d(0..=tau_max)
pub fn compute_difference_function_fft(frame: &[f32], window_len: usize, tau_max: usize) -> Vec<f64> {
    let needed = window_len + tau_max;
    debug_assert!(frame.len() >= needed);

    // 二乗和の累積テーブル（家計簿の累計欄のようなもの）を作り、任意の区間のエネルギーを一瞬で引けるようにする工程。
    let mut prefix_sq = Vec::with_capacity(needed + 1);
    prefix_sq.push(0.0_f64);
    let mut acc = 0.0_f64;
    for &s in &frame[..needed] {
        let v = s as f64;
        acc += v * v;
        prefix_sq.push(acc);
    }

    // 巡回畳み込みの折り返し（端と端が混ざる現象）を防ぐため、2*W + tau_max 以上の2のべき乗サイズを選ぶ。
    let fft_len = (2 * window_len + tau_max + 1).next_power_of_two();
    let mut a_re = vec![0.0_f64; fft_len];
    let mut a_im = vec![0.0_f64; fft_len];
    let mut b_re = vec![0.0_f64; fft_len];
    let mut b_im = vec![0.0_f64; fft_len];

    for i in 0..window_len {
        a_re[i] = frame[i] as f64;
    }
    for i in 0..needed {
        b_re[i] = frame[i] as f64;
    }

    // 2つの波形を周波数領域へ変換し、複素共役を掛け合わせて逆変換することで全ラグの重なり具合を一括計算する工程。
    fft_in_place(&mut a_re, &mut a_im, false);
    fft_in_place(&mut b_re, &mut b_im, false);

    for i in 0..fft_len {
        // C[i] = conj(A[i]) * B[i]
        let c_re = a_re[i] * b_re[i] + a_im[i] * b_im[i];
        let c_im = a_re[i] * b_im[i] - a_im[i] * b_re[i];
        a_re[i] = c_re;
        a_im[i] = c_im;
    }
    fft_in_place(&mut a_re, &mut a_im, true);

    // 展開公式 d(tau) = E_0 + E_tau - 2 * r(tau) で差分関数を組み立てる（丸め誤差による微小な負値は 0.0 に丸める）。
    let e0 = prefix_sq[window_len];
    let mut diff = Vec::with_capacity(tau_max + 1);
    diff.push(0.0_f64);
    for tau in 1..=tau_max {
        let e_tau = prefix_sq[tau + window_len] - prefix_sq[tau];
        let cross = a_re[tau];
        let d = (e0 + e_tau - 2.0 * cross).max(0.0);
        diff.push(d);
    }
    diff
}

// 定義式どおりの素朴な二重ループで差分関数 d(tau) を計算する関数（単体テストでの厳密一致検証用）。
// frame: 音声スライス, window_len: 窓長 W, tau_max: 最大ラグ → 戻り値: d(0..=tau_max)
pub fn compute_difference_function_naive(frame: &[f32], window_len: usize, tau_max: usize) -> Vec<f64> {
    // 透明なシートに描いた波を1目盛りずつ横にずらし、元の波との隙間の面積を地道に足し上げる工程。
    let mut diff = Vec::with_capacity(tau_max + 1);
    diff.push(0.0_f64);
    for tau in 1..=tau_max {
        let mut sum = 0.0_f64;
        for j in 0..window_len {
            let delta = (frame[j] as f64) - (frame[j + tau] as f64);
            sum += delta * delta;
        }
        diff.push(sum);
    }
    diff
}

// 差分関数 d(tau) から CMNDF（累積平均正規化差分関数＝これまでの平均のズレ量で割って 1.0 基準に揃えた指標）を計算する。
// diff: d(0..=tau_max) → 戻り値: d'(0..=tau_max)
pub fn compute_cmndf(diff: &[f64]) -> Vec<f64> {
    // ずらし幅が小さい領域だけで偽の谷が選ばれないよう、それまでの平均値で割り算して公平な土俵に揃える工程。
    let mut cmndf = Vec::with_capacity(diff.len());
    cmndf.push(1.0_f64);
    let mut running_sum = 0.0_f64;

    for tau in 1..diff.len() {
        running_sum += diff[tau];
        if running_sum <= 1e-15 {
            cmndf.push(1.0);
        } else {
            cmndf.push(diff[tau] * (tau as f64) / running_sum);
        }
    }
    cmndf
}

// 離散的な谷の位置 tau の前後3点に放物線（お椀型の二次曲線）を当てはめ、サンプルとサンプルの間にある真の底を求める。
// cmndf: CMNDF配列, tau: 極小点のインデックス → 戻り値: (精密化されたtau, 補間後の極小値)
pub fn parabolic_interpolation(cmndf: &[f64], tau: usize) -> (f64, f64) {
    // 3本の杭の高さを手がかりに、谷底の一番深い地点をミリ単位で割り出す測量工程。
    if tau == 0 || tau + 1 >= cmndf.len() {
        return (tau as f64, cmndf[tau]);
    }
    let y_prev = cmndf[tau - 1];
    let y_curr = cmndf[tau];
    let y_next = cmndf[tau + 1];
    let denom = 2.0 * (y_prev - 2.0 * y_curr + y_next);

    if denom.abs() <= 1e-12 {
        return (tau as f64, y_curr);
    }
    let delta = (y_prev - y_next) / denom;
    if delta.abs() >= 1.0 {
        return (tau as f64, y_curr);
    }
    let refined_tau = (tau as f64) + delta;
    let refined_val = (y_curr - 0.25 * (y_prev - y_next) * delta).clamp(0.0, 1.0);
    (refined_tau, refined_val)
}

// pYIN 用の閾値事前分布 Beta(2, 12) の累積分布関数 F(x) = 1 - (1 - x)^12 * (1 + 12x) を閉形式で計算する。
// x: CMNDF閾値（0.0〜1.0） → 戻り値: 閾値が x 以下となる累積確率（0.0〜1.0）
#[inline]
fn beta_cdf_2_12(x: f64) -> f64 {
    // 「閾値を0.01から0.99まで100通り試す」代わりに、数学の積分公式で一発で確率の面積を出す工程。
    let clamped = x.clamp(0.0, 1.0);
    let one_minus = 1.0 - clamped;
    1.0 - one_minus.powi(12) * (1.0 + 12.0 * clamped)
}

// 1フレームの音声スライスから YIN 推定値と pYIN 用の全ピッチ候補・有声確率を計算する。
// frame: 音声スライス, time_sec: フレーム時刻, sample_rate: Hz, window_len: W, tau_min..=tau_max: 探索ラグ範囲, config: 設定
pub fn analyze_single_frame(
    frame: &[f32],
    time_sec: f64,
    sample_rate: u32,
    window_len: usize,
    tau_min: usize,
    tau_max: usize,
    config: &YinConfig,
) -> YinFrame {
    // まずこのフレームの音量の大きさ（RMS）を測り、完全な無音なら計算を省略して無声フレームとして返す工程。
    let mut sq_sum = 0.0_f64;
    for &s in &frame[..window_len] {
        let v = s as f64;
        sq_sum += v * v;
    }
    let rms = (sq_sum / (window_len as f64)).sqrt();

    if rms < config.silence_rms_floor * 0.25 {
        return YinFrame {
            time_sec,
            rms,
            yin_f0_hz: None,
            yin_aperiodicity: 1.0,
            voiced_prob: 0.0,
            candidates: Vec::new(),
        };
    }

    let diff = compute_difference_function_fft(frame, window_len, tau_max);
    let cmndf = compute_cmndf(&diff);

    // 探索範囲 [tau_min, tau_max] にあるすべての「谷（極小点）」を拾い集める工程。
    // 倍音（2倍の高さ）やサブハーモニクス（半分の高さ）に騙されないよう、小さいラグ（高い音）から順に審査する。
    let sr = sample_rate as f64;
    let mut local_minima: Vec<usize> = Vec::new();
    let search_end = tau_max.min(cmndf.len().saturating_sub(2));

    for tau in tau_min.max(2)..=search_end {
        if cmndf[tau] < 1.0 && cmndf[tau] < cmndf[tau - 1] && cmndf[tau] <= cmndf[tau + 1] {
            local_minima.push(tau);
        }
    }

    // Mauch & Dixon (2014) の「最初の極小点ルール × ベータ事前分布」に従って各候補に確率を割り振る工程。
    let mut candidates = Vec::with_capacity(local_minima.len());
    let mut running_min = 1.0_f64;
    let mut total_voiced_prob = 0.0_f64;
    let mut global_best_idx: Option<(usize, f64)> = None;

    for &tau in &local_minima {
        let (tau_ref, val_ref) = parabolic_interpolation(&cmndf, tau);
        let f0 = sr / tau_ref;
        if !(config.f0_min_hz..=config.f0_max_hz).contains(&f0) {
            continue;
        }

        let mut prob = 0.0_f64;
        if val_ref < running_min {
            // これまで見たどの谷よりも深い谷なので、(val_ref, running_min] の閾値区間を独占獲得する。
            let p_band = (beta_cdf_2_12(running_min) - beta_cdf_2_12(val_ref)).max(0.0);
            prob += p_band;
            running_min = val_ref;
        } else if val_ref < 0.22 {
            // 先行する倍音の谷よりわずかに浅い場合でも、十分周期的ならビタビ追跡用の小さな救済重みを残す。
            prob += 0.03 * (0.22 - val_ref) / 0.22;
        }

        if prob > 1e-5 {
            total_voiced_prob += prob;
            if global_best_idx.map_or(true, |(_, best_v)| val_ref < best_v) {
                global_best_idx = Some((candidates.len(), val_ref));
            }
            candidates.push(PitchCandidate {
                tau_refined: tau_ref,
                f0_hz: f0,
                aperiodicity: val_ref,
                probability: prob,
            });
        }
    }

    // どの谷も閾値を下回らなかった残余確率のほんの一部（1%）だけを最深の谷へ配分する（pYIN原論文の救済項）。
    if let Some((best_i, _)) = global_best_idx {
        let leftover_mass = beta_cdf_2_12(running_min);
        let bonus = 0.01 * leftover_mass;
        candidates[best_i].probability += bonus;
        total_voiced_prob += bonus;
    }

    // 有声確率の合計が 1.0 を超えないよう正規化する。
    if total_voiced_prob > 0.999 {
        let scale = 0.999 / total_voiced_prob;
        for c in &mut candidates {
            c.probability *= scale;
        }
        total_voiced_prob = 0.999;
    }

    // 単一フレーム YIN（Step 4: 閾値 config.threshold を最初に下回る極小点を採用）の推定値も併せて確定する工程。
    let mut yin_choice: Option<(f64, f64)> = None;
    for &tau in &local_minima {
        if cmndf[tau] < config.threshold {
            let (tau_ref, val_ref) = parabolic_interpolation(&cmndf, tau);
            let f0 = sr / tau_ref;
            if (config.f0_min_hz..=config.f0_max_hz).contains(&f0) {
                yin_choice = Some((f0, val_ref));
                break;
            }
        }
    }
    if yin_choice.is_none() {
        if let Some((best_i, best_val)) = global_best_idx {
            if best_val < config.threshold * 1.6 {
                yin_choice = Some((candidates[best_i].f0_hz, best_val));
            }
        }
    }

    let (yin_f0_hz, yin_aperiodicity) = match yin_choice {
        Some((f0, ap)) => (Some(f0), ap),
        None => (None, running_min),
    };

    YinFrame {
        time_sec,
        rms,
        yin_f0_hz,
        yin_aperiodicity,
        voiced_prob: total_voiced_prob.clamp(0.0, 0.999),
        candidates,
    }
}

// 音声全体の PCM バッファを一定間隔（hop_ms）で走査し、全フレームの YinFrame 列を生成する。
// pcm: モノラル音声スライス, sample_rate: Hz, config: YinConfig → 戻り値: フレームごとの YinFrame ベクタ
pub fn analyze_frames(pcm: &[f32], sample_rate: u32, config: &YinConfig) -> Vec<YinFrame> {
    let sr = sample_rate as f64;
    let tau_min = ((sr / config.f0_max_hz).floor() as usize).max(2);
    let tau_max = ((sr / config.f0_min_hz).ceil() as usize).max(tau_min + 2);
    let min_window = tau_max + 4;
    let window_len = ((config.window_ms * 0.001 * sr).round() as usize).max(min_window);
    let hop_len = ((config.hop_ms * 0.001 * sr).round() as usize).max(1);
    let frame_span = window_len + tau_max;

    if pcm.len() < frame_span {
        return Vec::new();
    }

    // 長い巻物（音声全体）に虫眼鏡（解析窓）を当てて、10ミリ秒ずつ右へスライドさせながら読み取る工程。
    let num_frames = (pcm.len() - frame_span) / hop_len + 1;
    let mut frames = Vec::with_capacity(num_frames);

    for idx in 0..num_frames {
        let start = idx * hop_len;
        let center_sample = start + window_len / 2;
        let time_sec = (center_sample as f64) / sr;
        let slice = &pcm[start..start + frame_span];
        frames.push(analyze_single_frame(
            slice,
            time_sec,
            sample_rate,
            window_len,
            tau_min,
            tau_max,
            config,
        ));
    }

    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    // FFT高速版の差分関数が、定義式どおりの二重ループ計算と機械精度（1e-9以下）で一致することを検証する。
    #[test]
    fn test_fft_difference_matches_naive() {
        let mut signal = Vec::with_capacity(600);
        for i in 0..600 {
            let t = i as f32 * 0.07;
            signal.push((t.sin() * 0.6) + ((2.3 * t).cos() * 0.3));
        }
        let d_fft = compute_difference_function_fft(&signal, 250, 200);
        let d_naive = compute_difference_function_naive(&signal, 250, 200);
        assert_eq!(d_fft.len(), d_naive.len());
        for (a, b) in d_fft.iter().zip(d_naive.iter()) {
            assert!((a - b).abs() < 1e-8, "mismatch: fft={a} vs naive={b}");
        }
    }

    // 16kHz / 24kHz / 44.1kHz / 48kHz の各サンプルレートおよび男声110Hz・女声260Hzでの YIN 基本精度を検証する。
    #[test]
    fn test_yin_fundamental_accuracy_across_sample_rates() {
        let config = YinConfig::default();
        for &sr in &[16_000_u32, 24_000, 44_100, 48_000] {
            for &target_f0 in &[110.0_f64, 260.0] {
                let n = (sr as usize) / 4; // 250ms
                let pcm: Vec<f32> = (0..n)
                    .map(|i| {
                        let t = (i as f64) / (sr as f64);
                        (2.0 * PI * target_f0 * t).sin() as f32 * 0.5
                    })
                    .collect();
                let frames = analyze_frames(&pcm, sr, &config);
                assert!(!frames.is_empty());
                let mid = &frames[frames.len() / 2];
                let est = mid.yin_f0_hz.expect("voiced sine wave should yield F0");
                let err_cents = 1200.0 * (est / target_f0).log2().abs();
                assert!(
                    err_cents < 10.0,
                    "sr={sr}, target={target_f0}Hz, est={est}Hz ({err_cents:.2} cents)"
                );
            }
        }
    }

    // 第2倍音・第3倍音が基音（1倍音）より強い音声波形でもオクターブ飛びせず真の基音を捉えることを検証する。
    #[test]
    fn test_yin_resists_strong_harmonics_octave_error() {
        let sr = 24_000_u32;
        let f0 = 135.0_f64;
        let n = (sr as usize) / 3;
        // 基音振幅 0.25 に対し、第2倍音 0.85・第3倍音 0.50 の強い倍音波形
        let pcm: Vec<f32> = (0..n)
            .map(|i| {
                let t = (i as f64) / (sr as f64);
                let w = 2.0 * PI * f0 * t;
                (0.25 * w.sin() + 0.85 * (2.0 * w).sin() + 0.50 * (3.0 * w).cos()) as f32 * 0.4
            })
            .collect();
        let frames = analyze_frames(&pcm, sr, &YinConfig::default());
        let mid = &frames[frames.len() / 2];
        let est = mid.yin_f0_hz.expect("harmonic tone should be voiced");
        assert!(
            (est - f0).abs() < 1.5,
            "expected fundamental {f0}Hz, got {est}Hz (octave jump check)"
        );
    }
}
