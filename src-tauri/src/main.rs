// src-tauri/src/main.rs — デスクトップアプリの起動エントリーポイント（lib.rs の run() を呼び出すだけの薄い起動殻）

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// OS からアプリが起動されたときに最初に呼ばれる関数。実処理は lib.rs の run() へ委譲する。
fn main() {
    taibon_yomi_check_desktop_lib::run();
}
