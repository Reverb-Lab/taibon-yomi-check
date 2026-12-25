// taibon-pitch-cli.rs — S0-3 助詞付きF0核抽出エンジンのコマンドライン検証ツール（analyze / eval / selftest-synth）
// 単一WAVの核位置抽出（PCM即時ゼロ消去付き）、20語録音ディレクトリ一括評価、メモリ完結の合成20語ベンチマークを提供する。

use std::env;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Instant;

use serde::Serialize;
use taibon_pitch::{
    analyze_and_wipe, builtin_s03_word_list, evaluate_recordings_dir, format_eval_report_text,
    is_pcm_zeroed, load_wav_file, load_word_list, run_full_selftest_suite, AnalysisConfig,
    NucleusEstimate,
};

/// `analyze` サブコマンドの JSON 出力フォーマット。
#[derive(Debug, Serialize)]
struct AnalyzeCliOutput {
    wav_file_name: String,
    sample_rate: u32,
    original_channels: u16,
    bits_per_sample: u16,
    duration_ms: f64,
    processing_time_ms: f64,
    caller_pcm_zero_verified: bool,
    estimate: NucleusEstimate,
}

// エントリポイント：コマンドライン引数を読み取り、3つのサブコマンド（analyze / eval / selftest-synth）へ振り分ける。
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_usage();
        return;
    }

    let result = match args[0].as_str() {
        "analyze" => cmd_analyze(&args[1..]),
        "eval" => cmd_eval(&args[1..]),
        "selftest-synth" => cmd_selftest_synth(&args[1..]),
        other => Err(format!("不明なサブコマンドです: '{other}'（--help で使い方を確認できます）")),
    };

    if let Err(msg) = result {
        eprintln!("エラー: {msg}");
        process::exit(1);
    }
}

// 使い方の案内メッセージを表示する。
fn print_usage() {
    println!(
        "taibon-pitch-cli — 純Rust YIN/pYIN 助詞付きアクセント核抽出CLI (MIT / PCM即時ゼロ消去)

使い方:
  taibon-pitch-cli analyze <wav_path> --moras <N> [--with-particle]
      単一WAVからアクセント核位置を抽出しJSON出力します（メモリ上の生バイト・PCMは即座にゼロ消去）。

  taibon-pitch-cli eval --dir <recordings_dir> --list <experiments/s0-3_word_list_20.json> [--json]
      録音ディレクトリ内の20語WAVを一括評価し、正答数・尾高↔平板混同行列・合否判定を表示します。

  taibon-pitch-cli selftest-synth [--list <experiments/s0-3_word_list_20.json>] [--json]
      メモリ上のみで20語の合成テスト波形（倍音・無声子音・ビブラート・ノイズ・自然下降）を生成し、
      20語ベンチマークとPCMゼロ消去検証を実行します（ディスクへ音声ファイルを一切書き出しません）。"
    );
}

// `analyze <wav_path> --moras <N> [--with-particle]` を実行する関数。
fn cmd_analyze(args: &[String]) -> Result<(), String> {
    let mut wav_path: Option<PathBuf> = None;
    let mut moras: Option<usize> = None;
    let mut with_particle = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--moras" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "--moras の後に拍数（正の整数）を指定してください".to_string())?;
                moras = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("--moras の値が不正です: {val}"))?,
                );
            }
            "--with-particle" => {
                with_particle = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("不明なオプションです: {flag}"));
            }
            pos => {
                if wav_path.is_some() {
                    return Err(format!("WAVパスが複数指定されています: {pos}"));
                }
                wav_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path = wav_path.ok_or_else(|| "解析対象の <wav_path> を指定してください".to_string())?;
    let word_moras = moras.ok_or_else(|| "--moras <N> を指定してください".to_string())?;

    // WAVの読み込み・デコードと同時に元バイト列をゼロ消去し、核抽出の直後にPCMサンプルもゼロ消去する工程。
    let started = Instant::now();
    let mut decoded = load_wav_file(&path).map_err(|e| e.to_string())?;
    let duration_ms = (decoded.samples.len() as f64) * 1000.0 / (decoded.sample_rate as f64);
    let cfg = AnalysisConfig::new(word_moras, with_particle);
    let estimate = analyze_and_wipe(&mut decoded.samples, decoded.sample_rate, &cfg)
        .map_err(|e| e.to_string())?;
    let zero_ok = is_pcm_zeroed(&decoded.samples);
    let processing_time_ms = started.elapsed().as_secs_f64() * 1000.0;

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("input.wav")
        .to_string();

    let output = AnalyzeCliOutput {
        wav_file_name: file_name,
        sample_rate: decoded.sample_rate,
        original_channels: decoded.original_channels,
        bits_per_sample: decoded.bits_per_sample,
        duration_ms,
        processing_time_ms,
        caller_pcm_zero_verified: zero_ok,
        estimate,
    };

    let json = serde_json::to_string_pretty(&output).map_err(|e| e.to_string())?;
    println!("{json}");
    Ok(())
}

// `eval --dir <recordings_dir> --list <list.json> [--json]` を実行する関数。
fn cmd_eval(args: &[String]) -> Result<(), String> {
    let mut dir: Option<PathBuf> = None;
    let mut list_path: Option<PathBuf> = None;
    let mut json_mode = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--dir の後にディレクトリパスを指定してください".to_string())?;
                dir = Some(PathBuf::from(v));
            }
            "--list" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--list の後にJSONパスを指定してください".to_string())?;
                list_path = Some(PathBuf::from(v));
            }
            "--json" => json_mode = true,
            other => return Err(format!("不明な引数です: {other}")),
        }
        i += 1;
    }

    let recordings_dir = dir.ok_or_else(|| "--dir <recordings_dir> を指定してください".to_string())?;
    let list = list_path.ok_or_else(|| "--list <s0-3_word_list_20.json> を指定してください".to_string())?;
    let words = load_word_list(&list)?;
    let summary = evaluate_recordings_dir(&recordings_dir, &words)?;

    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?
        );
    } else {
        print!("{}", format_eval_report_text(&summary));
    }

    if !summary.gate_passed {
        return Err(format!(
            "S0-3 合格ゲート未達（正答 {}/{}, 尾高↔平板誤判別 {:.2}%, 未検出 {} 件）",
            summary.correct_words,
            summary.total_words,
            summary.confusion.mutual_misclassification_rate_pct,
            summary.missing_words.len()
        ));
    }
    Ok(())
}

// `selftest-synth [--list <path>] [--json]` を実行する関数。
fn cmd_selftest_synth(args: &[String]) -> Result<(), String> {
    let mut list_path: Option<PathBuf> = None;
    let mut json_mode = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--list" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--list の後にJSONパスを指定してください".to_string())?;
                list_path = Some(PathBuf::from(v));
            }
            "--json" => json_mode = true,
            other => return Err(format!("不明な引数です: {other}")),
        }
        i += 1;
    }

    // 指定があればそのJSONを、無ければ標準パスの s0-3_word_list_20.json を探し、無ければ内蔵20語リストを使う。
    let default_candidates = [
        Path::new("experiments/s0-3_word_list_20.json"),
        Path::new("../../experiments/s0-3_word_list_20.json"),
    ];
    let words = if let Some(p) = list_path {
        load_word_list(&p)?
    } else if let Some(found) = default_candidates.iter().find(|p| p.is_file()) {
        load_word_list(found)?
    } else {
        builtin_s03_word_list()
    };

    let report = run_full_selftest_suite(&words)?;

    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        print!("{}", format_eval_report_text(&report.primary_mixed_20));
        println!("\n=== 追加話者・過酷条件サブベンチマーク集計 ===");
        for sub in [
            &report.male_110hz_20,
            &report.female_260hz_20,
            &report.stress_noisy_16khz_20,
        ] {
            println!(
                "  - {:<28}: 正答 {:>2}/{:<2} ({:>5.1}%), 尾高↔平板誤判別 {:>5.2}%, 処理時間 {:>6.2} ms, ゼロ消去={}, 判定={}",
                sub.benchmark_name,
                sub.correct_words,
                sub.total_words,
                sub.accuracy_pct,
                sub.confusion.mutual_misclassification_rate_pct,
                sub.total_elapsed_ms,
                if sub.all_pcm_wiped { "OK" } else { "NG" },
                if sub.gate_passed { "PASS" } else { "FAIL" }
            );
        }
        println!(
            "  - ディスク書き出しファイル数: {} 件（全80波形メモリ上ゼロ消去確認={}）",
            report.disk_files_written, report.all_buffers_zero_verified
        );
    }

    if !report.primary_mixed_20.gate_passed || !report.all_buffers_zero_verified {
        return Err("selftest-synth が S0-3 合格ゲートを通過しませんでした".to_string());
    }
    Ok(())
}
