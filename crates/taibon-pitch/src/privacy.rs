// privacy.rs — 録音PCM（生の音声波形データ）をメモリから即座に完全ゼロ消去するプライバシー保護モジュール
// 声優・ナレーターの声紋や実録音データを解析終了と同時に跡形もなく消し去る「自動シュレッダー」の役割を担う。

use std::hint::black_box;
use std::ops::{Deref, DerefMut};
use std::ptr::write_volatile;
use std::sync::atomic::{compiler_fence, Ordering};

// PCM（パルス符号変調＝音の波を細かな数値の列で表したデータ）のf32配列をすべて 0.0 で揮発的（volatile）に上書き消去する。
// pcm: 消去したい音声サンプル配列（可変スライス） → 戻り値: なし（その場で全要素が +0.0 に書き換わる）
pub fn wipe_pcm_buffer(pcm: &mut [f32]) {
    // ホワイトボードに書かれた秘密の波形を、1マス残らず消しゴムで真っ白に塗りつぶす工程。
    // write_volatile（コンパイラによる「どうせ後で使わないから消す処理を省こう」という勝手な最適化を禁止する書き込み）を使う。
    for sample in pcm.iter_mut() {
        // SAFETY: sample は有効かつアラインメント済みの &mut f32 参照から得たポインタなので安全に書き込める。
        unsafe {
            write_volatile(sample as *mut f32, 0.0_f32);
        }
    }
    // compiler_fence（命令の並べ替えを防ぐ防護柵）と black_box（中身を覗かせない黒い箱）で消去完了を確定させる。
    compiler_fence(Ordering::SeqCst);
    black_box(pcm.as_ptr());
}

// WAVファイルから読み込んだ生のバイト列（u8配列）をすべて 0 で揮発的に上書き消去する。
// bytes: 消去したいバイト配列（可変スライス） → 戻り値: なし（その場で全バイトが 0 に書き換わる）
pub fn wipe_bytes_buffer(bytes: &mut [u8]) {
    // 封筒から手紙（PCM波形）を取り出した直後に、元の封筒とコピー用紙もシュレッダーにかける工程。
    for byte in bytes.iter_mut() {
        // SAFETY: byte は有効な &mut u8 参照から得たポインタであるため安全。
        unsafe {
            write_volatile(byte as *mut u8, 0_u8);
        }
    }
    compiler_fence(Ordering::SeqCst);
    black_box(bytes.as_ptr());
}

// PCMバッファの全要素がビット単位で完全にゼロ（+0.0_f32 = 0x0000_0000）になっているかを検査する。
// pcm: 検査対象の音声サンプル配列 → 戻り値: 全要素が完全ゼロなら true、1つでも残っていれば false
pub fn is_pcm_zeroed(pcm: &[f32]) -> bool {
    // シュレッダー後に紙片が1ミリも残っていないかライトで照らして点検する工程。
    pcm.iter().all(|sample| sample.to_bits() == 0)
}

// バイト配列の全要素が 0_u8 になっているかを検査する。
// bytes: 検査対象のバイト配列 → 戻り値: 全要素が 0 なら true
pub fn is_bytes_zeroed(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

/// スコープ（処理の区画）を抜けた瞬間に、預かった外部PCMスライスを自動でゼロ消去するガード構造体。
/// 正常終了だけでなく途中エラーで早期リターンしたときにも確実に消去が走る「自動ロック付き金庫」。
pub struct PcmWipeGuard<'a> {
    pcm: &'a mut [f32],
}

impl<'a> PcmWipeGuard<'a> {
    // 外部のPCMスライスを預かり、自動消去ガードを作成する。
    // pcm: 解析後に必ず消去したい音声スライス → 戻り値: PcmWipeGuard インスタンス
    pub fn new(pcm: &'a mut [f32]) -> Self {
        Self { pcm }
    }

    // ガード内部の音声スライスを読み取り専用で参照する。
    // 引数: &self → 戻り値: &[f32] スライス
    pub fn samples(&self) -> &[f32] {
        self.pcm
    }
}

impl Drop for PcmWipeGuard<'_> {
    // ガードが寿命を迎えた瞬間に呼ばれ、預かっていたPCMバッファを完全ゼロ消去する。
    fn drop(&mut self) {
        wipe_pcm_buffer(self.pcm);
    }
}

/// ヒープ上の `Vec<f32>` を包み、破棄（Drop）時に自動でゼロ消去する安全な音声バッファ。
/// ステレオ→モノラル変換など一時的に作られた内部コピーもメモリ上に残さないために使う。
#[derive(Debug, Clone)]
pub struct ZeroizingPcmVec {
    inner: Vec<f32>,
}

impl ZeroizingPcmVec {
    // Vec<f32> を包んで自動ゼロ消去対応バッファを作る。
    // inner: 音声サンプル列 → 戻り値: ZeroizingPcmVec
    pub fn new(inner: Vec<f32>) -> Self {
        Self { inner }
    }

    // 現在のバッファを手動で即座にゼロ消去する（Dropを待たずに明示消去したい場面向け）。
    // 引数: &mut self → 戻り値: なし
    pub fn wipe_now(&mut self) {
        wipe_pcm_buffer(&mut self.inner);
    }
}

impl Deref for ZeroizingPcmVec {
    type Target = [f32];

    // 通常のスライス &[f32] として読み取れるようにする。
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for ZeroizingPcmVec {
    // 可変スライス &mut [f32] として扱えるようにする（analyze_and_wipe へそのまま渡せる）。
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Drop for ZeroizingPcmVec {
    // メモリ解放の直前に中身をすべて 0.0 で上書きしてからヒープを解放する。
    fn drop(&mut self) {
        wipe_pcm_buffer(&mut self.inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // PCMバッファが揮発的書き込みによって確実に全要素ビットゼロになることを検証するテスト。
    #[test]
    fn test_wipe_pcm_buffer_clears_every_bit() {
        let mut buf = vec![0.42_f32, -0.98, 1e-5, -0.0, f32::MIN_POSITIVE, 0.12345];
        assert!(!is_pcm_zeroed(&buf));
        wipe_pcm_buffer(&mut buf);
        assert!(is_pcm_zeroed(&buf));
    }

    // スコープ途中で抜けた場合でも PcmWipeGuard が確実にバッファを消去することを検証するテスト。
    #[test]
    fn test_pcm_wipe_guard_wipes_on_early_return() {
        let mut buf = vec![0.5_f32; 128];
        let result: Result<(), &'static str> = (|| {
            let guard = PcmWipeGuard::new(&mut buf);
            if guard.samples()[0] > 0.0 {
                return Err("simulated early error");
            }
            Ok(())
        })();
        assert!(result.is_err());
        assert!(is_pcm_zeroed(&buf));
    }
}
