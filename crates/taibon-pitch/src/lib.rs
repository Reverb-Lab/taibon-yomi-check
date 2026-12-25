// lib.rs — taibon-pitch クレートの統合エントリポイント（純Rust YIN/pYIN F0推定＋助詞付きアクセント核抽出＋PCM即時ゼロ消去）
// 発音採点は行わず、声優・ナレーターが「自分の正解読み」として発声した助詞付き音声からアクセント核位置を安全に抽出する。

pub mod eval;
pub mod nucleus;
pub mod privacy;
pub mod pyin;
pub mod synth;
pub mod wav;
pub mod yin;

pub use eval::{
    builtin_s03_word_list, evaluate_recordings_dir, format_eval_report_text, load_word_list,
    EvalSummary, OdakaHeibanConfusion, WordEntry, WordEvalRecord,
};
pub use nucleus::{
    analyze_and_wipe, extract_voice_accent_for_registration, AccentCategory, AnalysisConfig,
    MoraPitch, NucleusEstimate, VoiceAccentRegistration,
};
pub use privacy::{
    is_bytes_zeroed, is_pcm_zeroed, wipe_bytes_buffer, wipe_pcm_buffer, PcmWipeGuard,
    ZeroizingPcmVec,
};
pub use pyin::{extract_f0_pyin, PitchError, PyinConfig, PyinFrame};
pub use synth::{
    run_full_selftest_suite, run_synth_benchmark, synthesize_word_in_memory, SelfTestReport,
    SynthVoiceProfile,
};
pub use wav::{decode_wav_and_wipe_bytes, decode_wav_slice, load_wav_file, DecodedWav, WavError};
pub use yin::{YinConfig, YinFrame};

#[cfg(test)]
mod tests {
    use super::*;

    // 「はしが」三つ巴ミニマルペア（端が[0] / 箸が[1] / 橋が[2]）＋中高（お菓子が[2]）の4類型分離とPCM完全ゼロ消去を検証する。
    #[test]
    fn test_four_accent_categories_separation_and_zero_wipe() {
        let words = builtin_s03_word_list();
        assert_eq!(words.len(), 20);

        // ID 01(端が=0), 07(橋が=2), 13(箸が=1), 19(お菓子が=2) を抜き出して検証する
        for target_id in ["01", "07", "13", "19"] {
            let entry = words
                .iter()
                .find(|w| w.id == target_id)
                .expect("target word must exist");
            let mut pcm = synthesize_word_in_memory(entry, &SynthVoiceProfile::male_110hz(), 42);
            assert!(!is_pcm_zeroed(&pcm), "synthesized audio must be non-zero before analysis");

            let cfg = AnalysisConfig::new(entry.word_moras, true);
            let est = analyze_and_wipe(&mut pcm, 24_000, &cfg).expect("analysis must succeed");

            assert!(est.pcm_wiped, "NucleusEstimate must report pcm_wiped=true");
            assert!(is_pcm_zeroed(&pcm), "caller PCM slice must be completely zeroed");
            assert_eq!(
                est.estimated_nucleus, entry.expected_nucleus,
                "word {} ({}) expected nucleus {}, got {}",
                entry.id, entry.surface, entry.expected_nucleus, est.estimated_nucleus
            );
            assert_eq!(est.estimated_category, entry.category);
        }
    }

    // エラー終了時（無音・短すぎるバッファ）でも analyze_and_wipe が確実に入力PCMをゼロ消去することを検証する。
    #[test]
    fn test_analyze_and_wipe_zeroes_buffer_even_on_error() {
        let mut too_short = vec![0.35_f32, -0.25, 0.15, -0.45];
        let cfg = AnalysisConfig::new(2, true);
        let err = analyze_and_wipe(&mut too_short, 24_000, &cfg);
        assert!(err.is_err());
        assert!(
            is_pcm_zeroed(&too_short),
            "PCM buffer must be wiped even when returning AudioTooShort error"
        );
    }

    // 男声110Hz帯・女声260Hz帯・強倍音ノイズ16kHz条件を含む全スイートが S0-3 合格ゲート（>=14/20, 尾高↔平板 <=20%）を満たすことを検証する。
    #[test]
    fn test_full_20_word_selftest_passes_all_gates() {
        let words = builtin_s03_word_list();
        let report = run_full_selftest_suite(&words).expect("selftest suite must succeed");

        assert!(report.all_buffers_zero_verified);
        assert_eq!(report.disk_files_written, 0);

        for summary in [
            &report.primary_mixed_20,
            &report.male_110hz_20,
            &report.female_260hz_20,
            &report.stress_noisy_16khz_20,
        ] {
            assert!(
                summary.gate_passed,
                "benchmark {} failed S0-3 gate: correct={}/20, mutual_err={:.2}%",
                summary.benchmark_name,
                summary.correct_words,
                summary.confusion.mutual_misclassification_rate_pct
            );
            assert!(summary.correct_words >= 18, "expected high accuracy on {}", summary.benchmark_name);
            assert_eq!(summary.confusion.mutual_misclassification_rate_pct, 0.0);
        }
    }

    // experiments/s0-3_word_list_20.json 実ファイルのスキーマ・語数（平板6・尾高6・頭高4・中高4）・助詞「が」付与を検証する。
    #[test]
    fn test_word_list_20_json_schema_and_counts() {
        let json_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../experiments/s0-3_word_list_20.json");
        let words = load_word_list(&json_path).expect("s0-3_word_list_20.json must load cleanly");
        assert_eq!(words.len(), 20);

        let mut heiban = 0usize;
        let mut odaka = 0usize;
        let mut atamadaka = 0usize;
        let mut nakadaka = 0usize;
        for w in &words {
            assert!(w.surface.ends_with('が'), "{} must end with が", w.surface);
            assert!(
                w.reading_hiragana.ends_with('が'),
                "{} must end with が",
                w.reading_hiragana
            );
            assert!(!w.contrast_note.is_empty());
            assert_eq!(w.total_moras_with_ga, w.word_moras + 1);
            match w.category {
                AccentCategory::Heiban => {
                    assert_eq!(w.expected_nucleus, 0);
                    heiban += 1;
                }
                AccentCategory::Odaka => {
                    assert_eq!(w.expected_nucleus, w.word_moras);
                    odaka += 1;
                }
                AccentCategory::Atamadaka => {
                    assert_eq!(w.expected_nucleus, 1);
                    atamadaka += 1;
                }
                AccentCategory::Nakadaka => {
                    assert!(w.expected_nucleus >= 2 && w.expected_nucleus < w.word_moras);
                    nakadaka += 1;
                }
            }
        }
        assert_eq!((heiban, odaka, atamadaka, nakadaka), (6, 6, 4, 4));
    }

    // 2極IIRフォルマント共振フィルタ（声道の母音共鳴を模擬）＋強めの自然下降(0.55st/拍)＋話速ゆらぎ条件での20語耐性を検証する。
    #[test]
    fn test_formant_filtered_declination_jitter_20_words() {
        let words = builtin_s03_word_list();
        let mut correct = 0usize;
        let mut mutual_ho_err = 0usize;

        for (i, entry) in words.iter().enumerate() {
            let mut profile = if i % 2 == 0 {
                SynthVoiceProfile::male_110hz()
            } else {
                SynthVoiceProfile::female_260hz()
            };
            // 話速の個人差（1拍 125ms〜165ms）と強めの自然下降（0.55半音/拍）を付与する
            profile.mora_duration_sec = 0.125 + ((i % 5) as f64) * 0.010;
            profile.downdrift_st_per_mora = 0.55;
            profile.noise_amplitude = 0.020;

            let mut pcm = synthesize_word_in_memory(entry, &profile, 900 + i as u64);

            // 声道第1フォルマント（約650Hz, 帯域幅140Hz）を模した2次IIRバンドパス強調フィルタをメモリ上で重畳する工程。
            let sr = profile.sample_rate as f64;
            let f_res = 650.0_f64;
            let bw = 140.0_f64;
            let r = (-std::f64::consts::PI * bw / sr).exp();
            let a1 = -2.0 * r * (2.0 * std::f64::consts::PI * f_res / sr).cos();
            let a2 = r * r;
            let gain = 1.0 - r;
            let (mut y1, mut y2) = (0.0_f64, 0.0_f64);
            for s in pcm.iter_mut() {
                let x = *s as f64;
                let y = gain * x - a1 * y1 - a2 * y2;
                y2 = y1;
                y1 = y;
                *s = (0.45 * x + 0.55 * y).clamp(-0.98, 0.98) as f32;
            }

            let cfg = AnalysisConfig::new(entry.word_moras, true);
            let est = analyze_and_wipe(&mut pcm, profile.sample_rate, &cfg)
                .expect("formant-filtered speech must analyze cleanly");
            assert!(is_pcm_zeroed(&pcm));

            if est.estimated_nucleus == entry.expected_nucleus {
                correct += 1;
            } else if (entry.category == AccentCategory::Heiban
                && est.estimated_category == AccentCategory::Odaka)
                || (entry.category == AccentCategory::Odaka
                    && est.estimated_category == AccentCategory::Heiban)
            {
                mutual_ho_err += 1;
            }
        }

        assert!(
            correct >= 18,
            "formant-filtered stress test expected >=18/20, got {correct}/20"
        );
        assert_eq!(
            mutual_ho_err, 0,
            "expected 0 Odaka<->Heiban mutual errors under formant resonance, got {mutual_ho_err}"
        );
    }

    // Tauri IPC 用高水準声登録API：平板・尾高・頭高・中高の4類型抽出、高低パターン、下がり目表記、非採点性、PCMゼロ消去を検証する。
    #[test]
    fn test_extract_voice_accent_for_registration_four_categories() {
        let words = builtin_s03_word_list();
        // (word_id, 単語読み, 期待moras, 期待accented_kana, 期待pitch_pattern)
        let cases = [
            ("01", "はし", vec!["は", "し"], "はし", vec!["L", "H"]),       // 平板(0)
            ("07", "はし", vec!["は", "し"], "はし＼", vec!["L", "H"]),     // 尾高(2)
            ("13", "はし", vec!["は", "し"], "は＼し", vec!["H", "L"]),     // 頭高(1)
            ("19", "おかし", vec!["お", "か", "し"], "おか＼し", vec!["L", "H", "L"]), // 中高(2)
        ];

        for (id, word_reading, exp_moras, exp_acc, exp_pat) in cases {
            let entry = words.iter().find(|w| w.id == id).expect("entry exists");
            let mut pcm = synthesize_word_in_memory(entry, &SynthVoiceProfile::male_110hz(), 77);
            assert!(!is_pcm_zeroed(&pcm));

            let reg = extract_voice_accent_for_registration(&mut pcm, 24_000, word_reading, true)
                .expect("registration extraction should succeed");

            assert!(reg.pcm_zero_verified);
            assert!(is_pcm_zeroed(&pcm), "caller pcm must be wiped");
            assert_eq!(reg.word_reading_hiragana, word_reading);
            assert!(reg.particle_attached);
            assert_eq!(reg.mora_count, exp_moras.len());
            assert_eq!(reg.moras, exp_moras);
            assert_eq!(reg.estimated_nucleus, entry.expected_nucleus);
            assert_eq!(reg.accent_category, entry.category);
            assert_eq!(reg.accented_kana, exp_acc);
            assert_eq!(reg.pitch_pattern, exp_pat);
            assert!(reg.confidence > 0.5);

            // 発音採点スコア項目を一切持たないことをシリアライズJSONで確認する
            let json = serde_json::to_string(&reg).expect("serialize ok");
            assert!(!json.contains("score") && !json.contains("grade") && !json.contains("pass"));
        }
    }

    // 助詞なし（particle_attached: false）でも安全に動作し、平板/頭高が誤パニックしないこと＋短尺・空読みエラーでもPCMゼロ消去されることを検証する。
    #[test]
    fn test_extract_voice_accent_for_registration_no_particle_and_error_guards() {
        let words = builtin_s03_word_list();
        // 助詞なし単独発話模擬：単語「あめ」頭高(1)
        let ame_atama = words.iter().find(|w| w.id == "14").expect("id 14");
        let solo_entry = WordEntry {
            id: "solo-14".to_string(),
            surface: "雨".to_string(),
            reading_hiragana: "あめ".to_string(),
            word_moras: 2,
            total_moras_with_ga: 2,
            expected_nucleus: 1,
            category: AccentCategory::Atamadaka,
            contrast_note: "助詞なし単独テスト".to_string(),
        };
        let mut solo_pcm = synthesize_word_in_memory(&solo_entry, &SynthVoiceProfile::female_260hz(), 11);
        let reg = extract_voice_accent_for_registration(&mut solo_pcm, 48_000, "アメ", false)
            .expect("no-particle mode should succeed safely");
        assert!(reg.pcm_zero_verified);
        assert!(is_pcm_zeroed(&solo_pcm));
        assert!(!reg.particle_attached);
        assert_eq!(reg.word_reading_hiragana, "あめ");
        assert_eq!(reg.estimated_nucleus, 1);
        assert_eq!(reg.accent_category, AccentCategory::Atamadaka);
        assert_eq!(reg.accented_kana, "あ＼め");

        // 1拍語・助詞なしでもパニックせず安全終了すること
        let _ = ame_atama;
        let one_mora_entry = WordEntry {
            id: "solo-1m".to_string(),
            surface: "木".to_string(),
            reading_hiragana: "き".to_string(),
            word_moras: 1,
            total_moras_with_ga: 1,
            expected_nucleus: 1,
            category: AccentCategory::Atamadaka,
            contrast_note: "1拍語安全テスト".to_string(),
        };
        let mut one_pcm = synthesize_word_in_memory(&one_mora_entry, &SynthVoiceProfile::male_110hz(), 12);
        let reg_1m = extract_voice_accent_for_registration(&mut one_pcm, 24_000, "き", false)
            .expect("1-mora no-particle should not panic");
        assert!(reg_1m.pcm_zero_verified);
        assert!(is_pcm_zeroed(&one_pcm));
        assert_eq!(reg_1m.mora_count, 1);

        // 短尺エラー終了時も PCM がゼロ消去されること
        let mut short_pcm = vec![0.42_f32, -0.31, 0.22, -0.18];
        let err_short = extract_voice_accent_for_registration(&mut short_pcm, 24_000, "はし", true);
        assert!(err_short.is_err());
        assert!(is_pcm_zeroed(&short_pcm), "short audio error must still wipe pcm");

        // 空文字・空白のみ・記号のみ入力ガードでもエラー返却かつ PCM がゼロ消去されること
        for bad_reading in ["", "   ", "123!"] {
            let mut pcm = vec![0.75_f32; 256];
            let err = extract_voice_accent_for_registration(&mut pcm, 24_000, bad_reading, true);
            assert!(err.is_err(), "reading '{bad_reading}' must be rejected");
            assert!(is_pcm_zeroed(&pcm), "empty/invalid reading error must still wipe pcm");
        }
    }
}
