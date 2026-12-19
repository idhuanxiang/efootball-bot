//! 图片读取（仅用于 --ocr-test 这类离线自检，运行时不走这条路）。

use std::io;

/// 单张 PNG 像素上限：超过即拒绝，避免畸形 IHDR（如 100000×100000）还没解码
/// 就尝试分配 40GB 而 abort（`vec!` 分配失败是 abort，不是 `Err`）。
const MAX_PIXELS: u64 = 64_000_000;

/// 读 PNG → BGRA8（紧密排列）。不支持 16 位/索引色以外的花哨变体，够自检用。
pub fn load_png_bgra(path: &str) -> io::Result<(Vec<u8>, u32, u32)> {
    decode_png_bgra(std::fs::File::open(path)?)
}

/// Decode a bundled calibration image without a temporary file.
pub fn decode_png_bgra(file: impl io::Read) -> io::Result<(Vec<u8>, u32, u32)> {
    let mut decoder = png::Decoder::new(file);
    // EXPAND：1/2/4-bit 灰度展开到 8-bit、索引色展开到 RGB、tRNS 展开到 alpha。
    // 不展开时 1-bit 图的 buffer 只有 ceil(w/8)*h 字节，灰度分支按 w*h 读会越界 panic。
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info()?;
    // 读 IHDR 后先校验尺寸再分配输出缓冲。
    let (w, h) = reader.info().size();
    if (w as u64).saturating_mul(h as u64) > MAX_PIXELS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("PNG 尺寸过大: {w}x{h}（上限 {MAX_PIXELS} 像素）"),
        ));
    }
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf)?;
    let (w, h) = (info.width, info.height);
    let src = &buf[..info.buffer_size()];

    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    match info.color_type {
        png::ColorType::Rgba => {
            for i in 0..(w * h) as usize {
                bgra[i * 4] = src[i * 4 + 2];
                bgra[i * 4 + 1] = src[i * 4 + 1];
                bgra[i * 4 + 2] = src[i * 4];
                bgra[i * 4 + 3] = src[i * 4 + 3];
            }
        }
        png::ColorType::Rgb => {
            for i in 0..(w * h) as usize {
                bgra[i * 4] = src[i * 3 + 2];
                bgra[i * 4 + 1] = src[i * 3 + 1];
                bgra[i * 4 + 2] = src[i * 3];
                bgra[i * 4 + 3] = 255;
            }
        }
        png::ColorType::Grayscale => {
            for i in 0..(w * h) as usize {
                let v = src[i];
                bgra[i * 4] = v;
                bgra[i * 4 + 1] = v;
                bgra[i * 4 + 2] = v;
                bgra[i * 4 + 3] = 255;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            // 灰度 + tRNS 经 EXPAND 展开而来；alpha 只作自检显示用，丢弃。
            for i in 0..(w * h) as usize {
                let v = src[i * 2];
                bgra[i * 4] = v;
                bgra[i * 4 + 1] = v;
                bgra[i * 4 + 2] = v;
                bgra[i * 4 + 3] = 255;
            }
        }
        other => {
            return Err(io::Error::other(format!("不支持的 PNG 颜色类型 {other:?}")));
        }
    }
    Ok((bgra, w, h))
}
