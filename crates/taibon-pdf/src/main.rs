// main.rs — taibon-pdf-cli のエントリポイント（指定 PDF をローカル抽出し、結果を JSON で標準出力へ返す CLI）
// ネットワーク通信や外部送信は一切行わず、手元のファイル読み取りだけで完結する

use std::env;
use std::fs;
use std::process;

use taibon_pdf::extract_from_bytes_json;

/// コマンドライン引数を解釈し、`extract <pdf_path>` を実行するメイン関数。
/// 引数: プロセス引数（`taibon-pdf-cli extract <pdf_path>`） → 戻り値: なし（失敗時は終了コード 1 で終了）
fn main() {
    let args: Vec<String> = env::args().collect();

    // サブコマンド `extract` とファイルパスが揃っているか確認する（受付窓口で申込書の必須欄を見る工程）
    if args.len() != 3 || args[1] != "extract" {
        eprintln!("使い方: taibon-pdf-cli extract <pdf_path>");
        process::exit(1);
    }

    let pdf_path = &args[2];

    // ローカルの PDF ファイルをまるごとメモリへ読み込む
    let bytes = match fs::read(pdf_path) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("PDF ファイルの読み込みに失敗しました ({pdf_path}): {err}");
            process::exit(1);
        }
    };

    // ライブラリ関数へバイト列を渡し、抽出結果の JSON 文字列を標準出力へ出す
    let json = extract_from_bytes_json(&bytes);
    println!("{json}");
}
