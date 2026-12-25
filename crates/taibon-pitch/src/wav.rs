// wav.rs — 外部クレート非依存の純Rust簡易WAVデコーダ（16-bit / 24-bit PCM・32-bit float、Mono/Stereo自動ミックス）
// 音声ファイルの箱（RIFFチャンク構造）を開けて中身の波形を取り出し、元のバイト列も即座にゼロ消去できるモジュール。

use std::fmt;
use std::fs;
use std::path::Path;

use crate::privacy::{wipe_bytes_buffer, ZeroizingPcmVec};

/// WAVデコード中に発生しうるエラーの種類。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WavError {
    /// ファイル読み込みエラー
    IoError(String),
    /// RIFF/WAVEヘッダ不正
    InvalidHeader(&'static str),
    /// 未対応のフォーマットタグまたはビット深度
    UnsupportedFormat(String),
    /// fmtチャンクまたはdataチャンクが見つからない
    MissingChunk(&'static str),
}

impl fmt::Display for WavError {
    // エラー内容を人間が読みやすい日本語メッセージに整形する。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IoError(msg) => write!(f, "WAV読み込みエラー: {msg}"),
            Self::InvalidHeader(msg) => write!(f, "不正なWAVヘッダ: {msg}"),
            Self::UnsupportedFormat(msg) => write!(f, "未対応のWAVフォーマット: {msg}"),
            Self::MissingChunk(msg) => write!(f, "必須チャンク欠落: {msg}"),
        }
    }
}

impl std::error::Error for WavError {}

/// デコード結果のモノラル音声データ（ZeroizingPcmVecにより破棄時に自動ゼロ消去される）。
#[derive(Debug, Clone)]
pub struct DecodedWav {
    /// サンプリング周波数（Hz＝1秒間に何回音を記録したか。例: 16000, 24000, 44100, 48000）
    pub sample_rate: u32,
    /// 元ファイルのチャンネル数（1=モノラル、2=ステレオなど）
    pub original_channels: u16,
    /// 元ファイルのビット深度（16, 24, 32）
    pub bits_per_sample: u16,
    /// -1.0〜+1.0 に正規化・モノラルミックス済みのPCMサンプル列（自動ゼロ消去保護付き）
    pub samples: ZeroizingPcmVec,
}

// ファイルパスからWAVをメモリへ読み込み、デコード完了と同時に生バイト列をゼロ消去して返す。
// path: WAVファイルへのパス → 戻り値: デコード済みモノラルPCM（DecodedWav）またはエラー
pub fn load_wav_file(path: &Path) -> Result<DecodedWav, WavError> {
    // ディスクから一度だけメモリに読み込み、デコード直後に生バイトの器をシュレッダーにかける工程。
    let mut raw_bytes = fs::read(path).map_err(|e| WavError::IoError(e.to_string()))?;
    decode_wav_and_wipe_bytes(&mut raw_bytes)
}

// メモリ上のWAVバイト列をデコードし、終了時（エラー時含む）に入力バイト列をすべてゼロ上書き消去する。
// raw_bytes: WAVファイル全体の可変バイトスライス → 戻り値: DecodedWav または WavError
pub fn decode_wav_and_wipe_bytes(raw_bytes: &mut [u8]) -> Result<DecodedWav, WavError> {
    let result = decode_wav_slice(raw_bytes);
    wipe_bytes_buffer(raw_bytes);
    result
}

// WAVのバイトスライスを解析し、モノラル f32 サンプル列へ変換する本体関数。
// data: WAVバイト列 → 戻り値: DecodedWav または WavError
pub fn decode_wav_slice(data: &[u8]) -> Result<DecodedWav, WavError> {
    // まず宅配便の伝票にあたる先頭12バイト（"RIFF" + サイズ + "WAVE"）が正しいか確認する工程。
    if data.len() < 12 {
        return Err(WavError::InvalidHeader("ファイルサイズが12バイト未満です"));
    }
    if &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(WavError::InvalidHeader("RIFF/WAVEシグネチャが見つかりません"));
    }

    let mut offset = 12usize;
    let mut fmt_info: Option<(u16, u16, u32, u16)> = None; // (format_tag, channels, sample_rate, bits_per_sample)
    let mut pcm_bytes: Option<&[u8]> = None;

    // 弁当箱の仕切り（チャンク＝"fmt "や"data"などの小部屋）を順番に開けて中身を探す工程。
    // JUNK や LIST など録音ソフトが付与したおまけの小部屋があっても安全に読み飛ばす。
    while offset + 8 <= data.len() {
        let chunk_id = &data[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
            data[offset + 7],
        ]) as usize;
        let body_start = offset + 8;
        let body_end = body_start.saturating_add(chunk_size).min(data.len());
        let body = &data[body_start..body_end];

        if chunk_id == b"fmt " {
            if body.len() < 16 {
                return Err(WavError::InvalidHeader("fmtチャンクが16バイト未満です"));
            }
            let mut format_tag = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let bits_per_sample = u16::from_le_bytes([body[14], body[15]]);

            // WAVE_FORMAT_EXTENSIBLE (0xFFFE) の場合は拡張領域先頭の SubFormat 先頭2バイトから実形式を読む。
            if format_tag == 0xFFFE && body.len() >= 26 {
                format_tag = u16::from_le_bytes([body[24], body[25]]);
            }
            fmt_info = Some((format_tag, channels, sample_rate, bits_per_sample));
        } else if chunk_id == b"data" {
            pcm_bytes = Some(body);
            if fmt_info.is_some() {
                break;
            }
        }

        // RIFF仕様では奇数バイトのチャンク後ろに1バイトの詰め物（パディング）が入るため偶数境界へ進める。
        let padded_size = chunk_size.saturating_add(chunk_size & 1);
        offset = match body_start.checked_add(padded_size) {
            Some(next) => next,
            None => break,
        };
    }

    let (format_tag, channels, sample_rate, bits_per_sample) =
        fmt_info.ok_or(WavError::MissingChunk("fmt チャンクが見つかりません"))?;
    let raw_pcm = pcm_bytes.ok_or(WavError::MissingChunk("data チャンクが見つかりません"))?;

    if channels == 0 || sample_rate == 0 {
        return Err(WavError::InvalidHeader("チャンネル数またはサンプルレートが0です"));
    }

    // 各サンプルのバイト幅を計算し、左右のスピーカー（ステレオ等）を平均して1本のモノラル波形に合流させる工程。
    let bytes_per_sample = match (format_tag, bits_per_sample) {
        (1, 16) => 2usize,
        (1, 24) => 3usize,
        (1, 32) | (3, 32) => 4usize,
        _ => {
            return Err(WavError::UnsupportedFormat(format!(
                "format_tag={format_tag}, bits_per_sample={bits_per_sample}"
            )));
        }
    };

    let ch_count = channels as usize;
    let frame_stride = bytes_per_sample * ch_count;
    let num_frames = raw_pcm.len() / frame_stride;
    let mut mono = Vec::with_capacity(num_frames);

    for frame_idx in 0..num_frames {
        let frame_base = frame_idx * frame_stride;
        let mut sum = 0.0_f32;
        for ch in 0..ch_count {
            let s_off = frame_base + ch * bytes_per_sample;
            let val = decode_single_sample(&raw_pcm[s_off..s_off + bytes_per_sample], format_tag, bits_per_sample);
            sum += val;
        }
        mono.push(sum / (ch_count as f32));
    }

    Ok(DecodedWav {
        sample_rate,
        original_channels: channels,
        bits_per_sample,
        samples: ZeroizingPcmVec::new(mono),
    })
}

// 1サンプル分のバイト列を -1.0〜+1.0 の f32 値へ変換する補助関数。
// bytes: 1サンプル分のスライス, format_tag: 1(整数PCM)または3(IEEE float), bits: ビット深度 → 戻り値: 正規化済みf32
fn decode_single_sample(bytes: &[u8], format_tag: u16, bits: u16) -> f32 {
    // 16bit/24bitの整数目盛りや32bit小数を、すべて同じ「-1.0〜+1.0の共通モノサシ」に揃える工程。
    match (format_tag, bits) {
        (1, 16) => {
            let v = i16::from_le_bytes([bytes[0], bytes[1]]);
            (v as f32) / 32768.0_f32
        }
        (1, 24) => {
            // 24ビット符号付き整数（3バイト）を左シフトして32ビット符号付き整数へ符号拡張する。
            let packed = ((bytes[2] as i32) << 24) | ((bytes[1] as i32) << 16) | ((bytes[0] as i32) << 8);
            let signed24 = packed >> 8;
            (signed24 as f32) / 8_388_608.0_f32
        }
        (1, 32) => {
            let v = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            (v as f32) / 2_147_483_648.0_f32
        }
        (3, 32) => {
            let v = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if v.is_finite() {
                v.clamp(-1.5, 1.5)
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy::is_bytes_zeroed;

    // テスト用にメモリ上で任意のRIFF WAVバイト列を組み立てるヘルパー関数。
    fn build_wav_bytes(format_tag: u16, channels: u16, sample_rate: u32, bits: u16, data_payload: &[u8], with_junk: bool) -> Vec<u8> {
        let mut chunks = Vec::new();
        if with_junk {
            chunks.extend_from_slice(b"JUNK");
            chunks.extend_from_slice(&3u32.to_le_bytes());
            chunks.extend_from_slice(&[1, 2, 3, 0]); // 奇数サイズ3 + 1バイトパディング
        }
        let block_align = channels * (bits / 8);
        let byte_rate = sample_rate * (block_align as u32);
        chunks.extend_from_slice(b"fmt ");
        chunks.extend_from_slice(&16u32.to_le_bytes());
        chunks.extend_from_slice(&format_tag.to_le_bytes());
        chunks.extend_from_slice(&channels.to_le_bytes());
        chunks.extend_from_slice(&sample_rate.to_le_bytes());
        chunks.extend_from_slice(&byte_rate.to_le_bytes());
        chunks.extend_from_slice(&block_align.to_le_bytes());
        chunks.extend_from_slice(&bits.to_le_bytes());

        chunks.extend_from_slice(b"data");
        chunks.extend_from_slice(&(data_payload.len() as u32).to_le_bytes());
        chunks.extend_from_slice(data_payload);

        let riff_size = (4 + chunks.len()) as u32;
        let mut out = Vec::with_capacity(8 + riff_size as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(&chunks);
        out
    }

    // 16-bit Mono（JUNKチャンク付き）のデコードとバイト列ゼロ消去を検証するテスト。
    #[test]
    fn test_decode_pcm16_mono_and_wipe() {
        let mut payload = Vec::new();
        for &s in &[0_i16, 16384, -16384, 32767] {
            payload.extend_from_slice(&s.to_le_bytes());
        }
        let mut wav = build_wav_bytes(1, 1, 24000, 16, &payload, true);
        let decoded = decode_wav_and_wipe_bytes(&mut wav).expect("16-bit WAV should decode");
        assert!(is_bytes_zeroed(&wav), "raw WAV bytes must be wiped immediately");
        assert_eq!(decoded.sample_rate, 24000);
        assert_eq!(decoded.samples.len(), 4);
        assert!((decoded.samples[1] - 0.5).abs() < 1e-4);
        assert!((decoded.samples[2] + 0.5).abs() < 1e-4);
    }

    // 24-bit Stereo の自動モノラルミックスを検証するテスト。
    #[test]
    fn test_decode_pcm24_stereo_mixdown() {
        // L = +4_194_304 (+0.5), R = -2_097_152 (-0.25) -> 平均 +0.125
        let l: i32 = 4_194_304;
        let r: i32 = -2_097_152;
        let payload = vec![
            (l & 0xFF) as u8,
            ((l >> 8) & 0xFF) as u8,
            ((l >> 16) & 0xFF) as u8,
            (r & 0xFF) as u8,
            ((r >> 8) & 0xFF) as u8,
            ((r >> 16) & 0xFF) as u8,
        ];
        let wav = build_wav_bytes(1, 2, 48000, 24, &payload, false);
        let decoded = decode_wav_slice(&wav).expect("24-bit stereo WAV should decode");
        assert_eq!(decoded.sample_rate, 48000);
        assert_eq!(decoded.original_channels, 2);
        assert_eq!(decoded.samples.len(), 1);
        assert!((decoded.samples[0] - 0.125).abs() < 1e-5);
    }

    // 32-bit IEEE Float Stereo のデコードを検証するテスト。
    #[test]
    fn test_decode_float32_stereo() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&0.8_f32.to_le_bytes());
        payload.extend_from_slice(&0.2_f32.to_le_bytes());
        let wav = build_wav_bytes(3, 2, 44100, 32, &payload, false);
        let decoded = decode_wav_slice(&wav).expect("32-bit float WAV should decode");
        assert_eq!(decoded.sample_rate, 44100);
        assert_eq!(decoded.samples.len(), 1);
        assert!((decoded.samples[0] - 0.5).abs() < 1e-6);
    }
}
