//! EBDP2 differential update decoder; failures leave no partial output.

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;

use sha2::Digest as _;

const MAGIC_V2: &[u8; 6] = b"EBDP2\0";
const MAX_NEW_FILE_BYTES: i64 = 1024 * 1024 * 1024;

#[must_use]
pub fn describe(patch_bytes: u64, new_bytes: u64) -> String {
    if new_bytes == 0 {
        format!("{}KB", patch_bytes / 1024)
    } else {
        format!(
            "{}KB（整包 {}MB 的 {:.1}%）",
            patch_bytes / 1024,
            new_bytes / 1024 / 1024,
            patch_bytes as f64 * 100.0 / new_bytes as f64
        )
    }
}

/// 把补丁应用到旧文件，产出新文件；任何不符都返回 `Err` 且不留下半成品。
/// （C# `DeltaPatch.Apply` 同款：头部上限、操作越界、产出超长、尾部 SHA256
/// 逐项校验；失败时删掉已写一半的输出文件。）
pub fn apply(old_file: &Path, patch_file: &Path, out_file: &Path) -> Result<(), String> {
    let result = apply_inner(old_file, patch_file, out_file);
    if result.is_err() {
        let _ = std::fs::remove_file(out_file);
    }
    result
}

fn apply_inner(old_file: &Path, patch_file: &Path, out_file: &Path) -> Result<(), String> {
    let patch = File::open(patch_file).map_err(|e| format!("打开补丁失败：{e}"))?;
    let mut patch = BufReader::new(patch);
    let mut magic = [0u8; 6];
    patch
        .read_exact(&mut magic)
        .map_err(|e| format!("读补丁魔数失败：{e}"))?;
    match &magic {
        MAGIC_V2 => apply_ebdp2(old_file, patch_file, &mut patch, out_file),
        _ => Err("补丁格式不正确（魔数不匹配）".to_string()),
    }
}

struct HashingWriter<W> {
    inner: W,
    hash: sha2::Sha256,
    written: i64,
    limit: i64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let delta = i64::try_from(buf.len()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "补丁产出长度溢出")
        })?;
        let next = self.written.checked_add(delta).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "补丁产出长度溢出")
        })?;
        if next > self.limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "补丁产出超过声明长度",
            ));
        }
        self.inner.write_all(buf)?;
        self.hash.update(buf);
        self.written = next;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn apply_ebdp2(
    old_file: &Path,
    patch_file: &Path,
    patch: &mut BufReader<File>,
    out_file: &Path,
) -> Result<(), String> {
    let patch_len = std::fs::metadata(patch_file)
        .map_err(|e| format!("读补丁大小失败：{e}"))?
        .len();
    const HEADER_AND_TRAILER: u64 = 6 + 8 + 32;
    if patch_len < HEADER_AND_TRAILER {
        return Err("EBDP2 补丁文件不完整".to_string());
    }
    let new_length = read_i64(patch)?;
    if !(0..=MAX_NEW_FILE_BYTES).contains(&new_length) {
        return Err("补丁声明的输出长度异常（超出允许上限）".to_string());
    }
    let payload_len = patch_len - HEADER_AND_TRAILER;
    if payload_len > MAX_NEW_FILE_BYTES as u64 {
        return Err("EBDP2 补丁体积异常（超出允许上限）".to_string());
    }
    let mut payload = Vec::with_capacity(payload_len.min(64 * 1024 * 1024) as usize);
    patch
        .by_ref()
        .take(payload_len)
        .read_to_end(&mut payload)
        .map_err(|e| format!("读 EBDP2 补丁数据失败：{e}"))?;
    if payload.len() as u64 != payload_len {
        return Err("EBDP2 补丁数据不完整".to_string());
    }
    let mut expected = [0u8; 32];
    patch
        .read_exact(&mut expected)
        .map_err(|_| "补丁校验摘要不完整".to_string())?;

    let old_meta = std::fs::metadata(old_file).map_err(|e| format!("读旧文件信息失败：{e}"))?;
    if old_meta.len() > MAX_NEW_FILE_BYTES as u64 {
        return Err("旧文件超出允许上限".to_string());
    }
    let old_bytes = std::fs::read(old_file).map_err(|e| format!("读旧文件失败：{e}"))?;
    let patcher =
        qbsdiff::Bspatch::new(&payload).map_err(|e| format!("EBDP2 补丁解析失败：{e}"))?;
    if patcher.hint_target_size() != new_length as u64 {
        return Err(format!(
            "EBDP2 补丁声明长度与目标不一致：{} != {}",
            patcher.hint_target_size(),
            new_length
        ));
    }

    let out = File::create(out_file).map_err(|e| format!("创建输出文件失败：{e}"))?;
    let mut writer = HashingWriter {
        inner: std::io::BufWriter::new(out),
        hash: sha2::Sha256::new(),
        written: 0,
        limit: new_length,
    };
    patcher
        .apply(&old_bytes, &mut writer)
        .map_err(|e| format!("EBDP2 补丁应用失败：{e}"))?;
    writer.flush().map_err(|e| format!("写输出文件失败：{e}"))?;
    let HashingWriter {
        inner,
        hash,
        written,
        ..
    } = writer;
    drop(inner);
    let actual: [u8; 32] = hash.finalize().into();
    if written != new_length {
        return Err(format!("补丁产出长度不符：{written} != {new_length}"));
    }
    if actual != expected {
        let to_hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        return Err(format!(
            "补丁结果校验失败：{}… != {}…",
            &to_hex(&actual)[..12],
            &to_hex(&expected)[..12]
        ));
    }
    Ok(())
}

fn read_i64(r: &mut impl Read) -> Result<i64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)
        .map_err(|e| format!("读补丁头部失败：{e}"))?;
    Ok(i64::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("v2-delta-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn describe_matches_csharp_format() {
        assert_eq!(describe(1024, 0), "1KB");
        assert!(describe(1024, 1024 * 1024).contains("整包 1MB"));
    }

    #[test]
    fn apply_ebdp2_roundtrip_and_rejects_corruption() {
        let dir = tmp("ebdp2");
        let old = dir.join("old.bin");
        let patch = dir.join("p.ebdp2");
        let out = dir.join("out.bin");
        let old_data: Vec<u8> = (0..16_384).map(|i| ((i * 31 + 7) % 251) as u8).collect();
        let mut new_data = old_data.clone();
        new_data[100..120].copy_from_slice(&[0xAA; 20]);
        new_data.extend_from_slice(b"tail-v2");
        std::fs::write(&old, &old_data).unwrap();

        let mut bsdiff_buf = Vec::new();
        qbsdiff::Bsdiff::new(&old_data, &new_data)
            .compression_level(9)
            .compare(std::io::Cursor::new(&mut bsdiff_buf))
            .unwrap();
        let hash: [u8; 32] = sha2::Sha256::digest(&new_data).into();
        let mut full = MAGIC_V2.to_vec();
        full.extend_from_slice(&(new_data.len() as i64).to_le_bytes());
        full.extend_from_slice(&bsdiff_buf);
        full.extend_from_slice(&hash);
        std::fs::write(&patch, &full).unwrap();

        apply(&old, &patch, &out).expect("EBDP2 补丁应成功应用");
        assert_eq!(std::fs::read(&out).unwrap(), new_data);

        // 篡改尾部 SHA256 必须失败且不留半成品
        let mut bad_magic = full.clone();
        bad_magic[0] = b'X';
        std::fs::write(&patch, &bad_magic).unwrap();
        assert!(apply(&old, &patch, &out).is_err());
        assert!(!out.exists());

        let mut bad_hash = full.clone();
        let last = bad_hash.len() - 1;
        bad_hash[last] ^= 0xFF;
        std::fs::write(&patch, &bad_hash).unwrap();
        assert!(apply(&old, &patch, &out).is_err());
        assert!(!out.exists());

        // 篡改声明长度必须失败且不留半成品
        let mut bad_len = full.clone();
        bad_len[6..14].copy_from_slice(&((new_data.len() + 10) as i64).to_le_bytes());
        std::fs::write(&patch, &bad_len).unwrap();
        assert!(apply(&old, &patch, &out).is_err());
        assert!(!out.exists());

        // 截断数据必须失败
        std::fs::write(&patch, &full[..20]).unwrap();
        assert!(apply(&old, &patch, &out).is_err());
        assert!(!out.exists());

        std::fs::remove_dir_all(&dir).ok();
    }
}
