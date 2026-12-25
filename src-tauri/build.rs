// src-tauri/build.rs — Tauri v2 のビルド時設定（アイコン・権限・CSP 情報の埋め込み）を実行するスクリプト

fn main() {
    // Tauri v2 の標準ビルドヘルパーを呼び出し、tauri.conf.json と capabilities/ をバイナリへ反映する。
    tauri_build::build();
}
