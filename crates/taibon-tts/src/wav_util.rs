// crates/taibon-tts/src/wav_util.rs — チャンク走査方式で 16-bit PCM モノラル WAV を安全に結合するユーティリティ
// 固定44バイト決め打ちを避け、JUNK や LIST 等の付帯チャンクが含まれていても fmt / data を正しく取り出して無音付き結合を行う

use crate::error::TtsError;

/// WAV ファイルから抽出した PCM16 モノラル仕様と波形データ本体。
struct ParsedPcm16Mono<'a> {
    sample_rate: u32,
    pcm_bytes: &'a [u8],
}

// 2本の 16-bit PCM モノラル WAV を指定ミリ秒（silence_ms）の無音フレームを挟んで 1 本の WAV へ結合する。
// 引数: wav_first（1本目 WAV）, wav_second（2本目 WAV）, silence_ms（間の無音長・ミリ秒） → 戻り値: 結合済み WAV バイト列または TtsError
pub fn concat_pcm16_mono_wavs_with_silence(
    wav_first: &[u8],
    wav_second: &[u8],
    silence_ms: u32,
) -> Result<Vec<u8>, TtsError> {
    // まず2本の WAV をチャンク走査で解析し、形式（PCM16 Mono）とサンプルレートが揃っているか確認する。
    let p1 = parse_pcm16_mono_wav(wav_first)?;
    let p2 = parse_pcm16_mono_wav(wav_second)?;
    if p1.sample_rate != p2.sample_rate {
        return Err(TtsError::ProtocolError {
            engine: "wav-concat".to_string(),
            detail: format!(
                "結合する WAV のサンプルレートが一致しません ({}Hz vs {}Hz)",
                p1.sample_rate, p2.sample_rate
            ),
        });
    }

    // 間の無音サンプル数（16-bit Mono = 1サンプル 2バイト）を計算してゼロ埋めの間を作る。
    let silence_samples = ((p1.sample_rate as u64) * (silence_ms as u64) / 1000) as usize;
    let silence_bytes = silence_samples * 2;
    let total_data_len = p1.pcm_bytes.len() + silence_bytes + p2.pcm_bytes.len();
    let data_bytes_u32 = u32::try_from(total_data_len).map_err(|_| TtsError::ProtocolError {
        engine: "wav-concat".to_string(),
        detail: "結合後の WAV データ長が 4GiB 上限を超過しました".to_string(),
    })?;

    // 標準的な 44 バイト RIFF/WAVE ヘッダを先頭に書き、Pass 1 → 無音 → Pass 2 の順に波形を並べる。
    let riff_size = 36u32.saturating_add(data_bytes_u32);
    let byte_rate = p1.sample_rate * 2;
    let mut out = Vec::with_capacity(44 + total_data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // 非圧縮 PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // Mono (1ch)
    out.extend_from_slice(&p1.sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block_align = 2
    out.extend_from_slice(&16u16.to_le_bytes()); // bits_per_sample = 16
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes_u32.to_le_bytes());
    out.extend_from_slice(p1.pcm_bytes);
    out.resize(out.len() + silence_bytes, 0u8);
    out.extend_from_slice(p2.pcm_bytes);
    Ok(out)
}

// RIFF/WAVE の各チャンクを先頭から順に走査し、`fmt `（PCM16 Mono）と `data` スライスを安全に抽出する。
// 引数: wav（生 WAV バイト列） → 戻り値: ParsedPcm16Mono または ProtocolError
fn parse_pcm16_mono_wav(wav: &[u8]) -> Result<ParsedPcm16Mono<'_>, TtsError> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err(TtsError::ProtocolError {
            engine: "wav-concat".to_string(),
            detail: "RIFF/WAVE ヘッダが不正です".to_string(),
        });
    }

    let mut sample_rate: Option<u32> = None;
    let mut pcm_bytes: Option<&[u8]> = None;
    let mut pos = 12usize;

    // 箱（チャンク）のラベル4文字と長さ4バイトを読みながら、JUNK 等の余分な箱を読み飛ばして fmt と data を探す。
    while pos + 8 <= wav.len() {
        let tag = &wav[pos..pos + 4];
        let chunk_size =
            u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
        pos += 8;
        if pos + chunk_size > wav.len() {
            return Err(TtsError::ProtocolError {
                engine: "wav-concat".to_string(),
                detail: "WAV チャンク長がファイル末尾を超えています".to_string(),
            });
        }
        let body = &wav[pos..pos + chunk_size];

        if tag == b"fmt " {
            if body.len() < 16 {
                return Err(TtsError::ProtocolError {
                    engine: "wav-concat".to_string(),
                    detail: "fmt チャンクが 16 バイト未満です".to_string(),
                });
            }
            let audio_fmt = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let sr = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            if audio_fmt != 1 || channels != 1 || bits != 16 || sr == 0 {
                return Err(TtsError::ProtocolError {
                    engine: "wav-concat".to_string(),
                    detail: format!(
                        "PCM16 Mono 以外の WAV は結合できません (fmt={audio_fmt}, ch={channels}, bits={bits}, sr={sr})"
                    ),
                });
            }
            sample_rate = Some(sr);
        } else if tag == b"data" {
            if chunk_size % 2 != 0 {
                return Err(TtsError::ProtocolError {
                    engine: "wav-concat".to_string(),
                    detail: "data チャンク長が 16-bit 境界（偶数バイト）ではありません".to_string(),
                });
            }
            pcm_bytes = Some(body);
        }

        // RIFF 規格に従い、奇数長チャンクの後ろにある 1 バイトパディングを飛ばす。
        pos += chunk_size + (chunk_size & 1);
    }

    match (sample_rate, pcm_bytes) {
        (Some(sr), Some(data)) => Ok(ParsedPcm16Mono {
            sample_rate: sr,
            pcm_bytes: data,
        }),
        _ => Err(TtsError::ProtocolError {
            engine: "wav-concat".to_string(),
            detail: "fmt または data チャンクが見つかりません".to_string(),
        }),
    }
}
