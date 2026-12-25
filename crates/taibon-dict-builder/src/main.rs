// main.rs — コマンドラインから NAIST-JDIC と SudachiDict を読み込み、Tier 1 常用辞書と Tier 2 長尾辞書を出力するエントリポイント
// 製本工場の運転パネルにあたり、上流の公開辞書CSVからコンパクトな2階層バイナリ辞書と統計JSONを書き出します。

use std::env;
use std::fs;
use std::path::PathBuf;
use taibon_dict_builder::compile_tiered_dictionaries;

// コマンドライン引数を解釈して Tier 1 / Tier 2 辞書ビルドを実行するメイン関数。引数なし → 戻り値: 終了ステータス
fn main() {
    let args: Vec<String> = env::args().collect();
    let mut input_dir: Option<PathBuf> = None;
    let mut sudachi_dir: Option<PathBuf> = None;
    let mut output_bin: Option<PathBuf> = None;
    let mut output_tier2: Option<PathBuf> = None;
    let mut stats_json: Option<PathBuf> = None;

    // オプション（NAIST入力元・Sudachi入力元・Tier1出力先・Tier2出力先・統計出力先）を読み取る工程
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--input-dir" if i + 1 < args.len() => {
                input_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--sudachi-dir" if i + 1 < args.len() => {
                sudachi_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--output" if i + 1 < args.len() => {
                output_bin = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--output-tier2" if i + 1 < args.len() => {
                output_tier2 = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--stats-json" if i + 1 < args.len() => {
                stats_json = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other => {
                eprintln!(
                    "不明な引数: {other}\n使い方: taibon-dict-builder --input-dir <mecab-naist-jdic> --output <tier1.bin> [--sudachi-dir <sudachi_csv_dir> --output-tier2 <tier2.bin>] [--stats-json <stats.json>]"
                );
                std::process::exit(1);
            }
        }
    }

    let in_dir = input_dir.unwrap_or_else(|| {
        eprintln!("--input-dir を指定してください");
        std::process::exit(1);
    });
    let out_path = output_bin.unwrap_or_else(|| {
        eprintln!("--output を指定してください");
        std::process::exit(1);
    });

    // 2階層辞書コンパイラを実行し、Tier 1・Tier 2 バイナリと統計JSONを書き出す工程
    let (t1_bytes, t2_opt, stats) = match compile_tiered_dictionaries(&in_dir, sudachi_dir.as_deref())
    {
        Ok(res) => res,
        Err(err) => {
            eprintln!("辞書コンパイルエラー: {err}");
            std::process::exit(1);
        }
    };

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).expect("Tier 1 出力ディレクトリの作成に失敗");
    }
    fs::write(&out_path, &t1_bytes).expect("Tier 1 辞書バイナリの書き出しに失敗");

    if let (Some(t2_path), Some(t2_bytes)) = (output_tier2, t2_opt) {
        if let Some(parent) = t2_path.parent() {
            fs::create_dir_all(parent).expect("Tier 2 出力ディレクトリの作成に失敗");
        }
        fs::write(&t2_path, &t2_bytes).expect("Tier 2 辞書バイナリの書き出しに失敗");
    }

    let pretty_stats = serde_json::to_string_pretty(&stats).expect("統計JSONの生成に失敗");
    if let Some(sp) = stats_json {
        if let Some(parent) = sp.parent() {
            fs::create_dir_all(parent).expect("統計出力ディレクトリの作成に失敗");
        }
        fs::write(&sp, &pretty_stats).expect("統計JSONの書き出しに失敗");
    }
    println!("{pretty_stats}");
}
