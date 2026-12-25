//! 差量补丁应用端（C# `DeltaPatch` 的 `Apply` + `Describe` 移植）。
//!
//! 本模块仅实现应用端，发布链使用 `v2-patchgen` 生成同格式补丁。
//! 生成器使用历史 C# gear 表，并调用本模块验证每个生成的补丁。
//! 更新客户端无需链接生成器或 .NET。
//!
//! 文件格式（小端，与 C# 一字不差）：
//! ```text
//! "EBDP1\0"              6B 魔数
//! int64  newLength       新文件长度
//! int32  opCount
//! op COPY:   byte 1, int64 offset, int32 length
//! op INSERT: byte 2, int32 length, byte[length]
//! 32B    SHA256(新文件)  应用端自校验（不依赖外部清单）
//! ```
//!
//! 安全约束（C# 同款）：应用失败/校验不过 = 什么都不替换，
//! 不留下半成品；补丁永远只是加速路径，不承担正确性——
//! 失败就回落整包下载（调用方 `tools::try_delta` 负责回落）。

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;

use sha2::Digest as _;

/// 魔数（C# `Magic`）。
const MAGIC: &[u8; 6] = b"EBDP1\0";
/// EBDP2 魔数（bsdiff4 + bzip2，由 `qbsdiff` 生成与解码）。
const MAGIC_V2: &[u8; 6] = b"EBDP2\0";
/// 单个 COPY/INSERT 操作的最大字节数（C# `MaxChunk`）。
const MAX_CHUNK: usize = 64 * 1024;
/// 单个 INSERT 操作的最大字节数（C# `MaxInsertOpBytes`）。
const MAX_INSERT_OP_BYTES: i32 = 8 * 1024 * 1024;
/// 新文件长度上限（C# `MaxNewFileBytes`，正常安装包 < 200MB）。
const MAX_NEW_FILE_BYTES: i64 = 1024 * 1024 * 1024;
/// 操作数上限（C# `MaxOpCount`）。
const MAX_OP_COUNT: i32 = 2_000_000;

const OP_COPY: u8 = 1;
const OP_INSERT: u8 = 2;

/// 补丁大小的人话描述（日志用；C# `Describe` 同款）。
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
        MAGIC => apply_ebdp1(old_file, patch_file, &mut patch, out_file),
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
    writer
        .flush()
        .map_err(|e| format!("写输出文件失败：{e}"))?;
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

fn apply_ebdp1(
    old_file: &Path,
    patch_file: &Path,
    patch: &mut BufReader<File>,
    out_file: &Path,
) -> Result<(), String> {
    let new_length = read_i64(patch)?;
    let op_count = read_i32(patch)?;
    if !(0..=MAX_NEW_FILE_BYTES).contains(&new_length) {
        return Err("补丁声明的输出长度异常（超出允许上限）".to_string());
    }
    if !(0..=MAX_OP_COUNT).contains(&op_count) {
        return Err("补丁操作数异常（超出允许上限）".to_string());
    }
    let patch_len = std::fs::metadata(patch_file).map(|m| m.len()).unwrap_or(0);
    // 每个操作至少 5 字节（类型 1 + 长度 4）；操作数比补丁文件还多必是伪造/
    // 损坏头部，提前拒绝，避免在最终 SHA 校验前按声明值疯狂写盘。
    if i64::from(op_count) > patch_len as i64 / 5 {
        return Err("补丁操作数与文件大小不符（头部疑似被篡改）".to_string());
    }

    let mut old = File::open(old_file).map_err(|e| format!("打开旧文件失败：{e}"))?;
    let old_len = old
        .metadata()
        .map(|m| m.len())
        .map_err(|e| format!("读旧文件长度失败：{e}"))?;
    let out = File::create(out_file).map_err(|e| format!("创建输出文件失败：{e}"))?;
    let mut out = std::io::BufWriter::new(out);
    let mut hash = sha2::Sha256::new();
    let mut buffer = vec![0u8; MAX_CHUNK];
    let mut written: i64 = 0;

    for _ in 0..op_count {
        let mut kind = [0u8; 1];
        patch
            .read_exact(&mut kind)
            .map_err(|e| format!("读补丁操作失败：{e}"))?;
        match kind[0] {
            OP_COPY => {
                let offset = read_i64(patch)?;
                let len = read_i32(patch)?;
                if offset < 0
                    || len <= 0
                    || offset as u64 > old_len
                    || i64::from(len) > old_len as i64 - offset
                {
                    return Err("补丁引用了旧文件之外的区间".to_string());
                }
                if i64::from(len) > new_length - written {
                    return Err("补丁产出超过声明长度".to_string());
                }
                use std::io::Seek as _;
                old.seek(std::io::SeekFrom::Start(offset as u64))
                    .map_err(|e| format!("旧文件定位失败：{e}"))?;
                let mut remaining = len;
                while remaining > 0 {
                    let n = old
                        .read(&mut buffer[..remaining.min(MAX_CHUNK as i32) as usize])
                        .map_err(|e| format!("读旧文件失败：{e}"))?;
                    if n == 0 {
                        return Err("读取旧文件失败（长度不符）".to_string());
                    }
                    out.write_all(&buffer[..n])
                        .map_err(|e| format!("写输出文件失败：{e}"))?;
                    hash.update(&buffer[..n]);
                    written += n as i64;
                    remaining -= n as i32;
                }
            }
            OP_INSERT => {
                let len = read_i32(patch)?;
                if !(0..=MAX_INSERT_OP_BYTES).contains(&len) {
                    return Err("补丁插入段长度异常".to_string());
                }
                if i64::from(len) > new_length - written {
                    return Err("补丁产出超过声明长度".to_string());
                }
                let mut remaining = len;
                while remaining > 0 {
                    let n = patch
                        .read(&mut buffer[..remaining.min(MAX_CHUNK as i32) as usize])
                        .map_err(|e| format!("读补丁数据失败：{e}"))?;
                    if n == 0 {
                        return Err("补丁数据不完整".to_string());
                    }
                    out.write_all(&buffer[..n])
                        .map_err(|e| format!("写输出文件失败：{e}"))?;
                    hash.update(&buffer[..n]);
                    written += n as i64;
                    remaining -= n as i32;
                }
            }
            other => return Err(format!("未知补丁操作：{other}")),
        }
    }

    out.flush().map_err(|e| format!("写输出文件失败：{e}"))?;
    drop(out);
    if written != new_length {
        return Err(format!("补丁产出长度不符：{written} != {new_length}"));
    }
    let mut expected = [0u8; 32];
    patch
        .read_exact(&mut expected)
        .map_err(|_| "补丁校验摘要不完整".to_string())?;
    let actual: [u8; 32] = hash.finalize().into();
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

fn read_i32(r: &mut impl Read) -> Result<i32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)
        .map_err(|e| format!("读补丁头部失败：{e}"))?;
    Ok(i32::from_le_bytes(b))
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

    /// 手工拼一个补丁：旧文件 `AAAA BBBB`，新文件 `AAAA XXXX BBBB`
    ///（COPY 前 4 字节 + INSERT 5 字节 + COPY 后 4 字节）。
    fn write_patch(path: &Path, new: &[u8], sha256: &[u8; 32]) {
        let mut f = File::create(path).unwrap();
        f.write_all(MAGIC).unwrap();
        f.write_all(&(new.len() as i64).to_le_bytes()).unwrap();
        f.write_all(&3i32.to_le_bytes()).unwrap();
        // COPY offset=0 len=4
        f.write_all(&[OP_COPY]).unwrap();
        f.write_all(&0i64.to_le_bytes()).unwrap();
        f.write_all(&4i32.to_le_bytes()).unwrap();
        // INSERT " XXXX"
        f.write_all(&[OP_INSERT]).unwrap();
        f.write_all(&5i32.to_le_bytes()).unwrap();
        f.write_all(b" XXXX").unwrap();
        // COPY offset=4 len=5 (" BBBB")
        f.write_all(&[OP_COPY]).unwrap();
        f.write_all(&4i64.to_le_bytes()).unwrap();
        f.write_all(&5i32.to_le_bytes()).unwrap();
        f.write_all(sha256).unwrap();
    }

    #[test]
    fn apply_copy_insert_roundtrip() {
        let dir = tmp("ok");
        let old = dir.join("old.bin");
        let patch = dir.join("p.bin");
        let out = dir.join("out.bin");
        std::fs::write(&old, b"AAAA BBBB").unwrap();
        let want = b"AAAA XXXX BBBB";
        let hash: [u8; 32] = sha2::Sha256::digest(want).into();
        write_patch(&patch, want, &hash);
        apply(&old, &patch, &out).expect("补丁应成功应用");
        assert_eq!(std::fs::read(&out).unwrap(), want);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_rejects_bad_magic_and_bad_hash() {
        let dir = tmp("bad");
        let old = dir.join("old.bin");
        let patch = dir.join("p.bin");
        let out = dir.join("out.bin");
        std::fs::write(&old, b"AAAA BBBB").unwrap();
        let want = b"AAAA XXXX BBBB";
        let hash: [u8; 32] = sha2::Sha256::digest(want).into();
        write_patch(&patch, want, &hash);
        // 坏魔数。
        let mut bytes = std::fs::read(&patch).unwrap();
        bytes[0] = b'X';
        std::fs::write(&patch, &bytes).unwrap();
        assert!(apply(&old, &patch, &out).is_err());
        assert!(!out.exists(), "失败时不应留下半成品");
        // 坏尾部哈希。
        write_patch(&patch, want, &[0u8; 32]);
        assert!(apply(&old, &patch, &out).is_err());
        assert!(!out.exists(), "校验失败时不应留下半成品");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_rejects_out_of_range_copy() {
        let dir = tmp("range");
        let old = dir.join("old.bin");
        let patch = dir.join("p.bin");
        let out = dir.join("out.bin");
        std::fs::write(&old, b"AAAA").unwrap();
        // COPY offset=100（超出旧文件）+ 声明 newLength=4。
        let mut f = File::create(&patch).unwrap();
        f.write_all(MAGIC).unwrap();
        f.write_all(&4i64.to_le_bytes()).unwrap();
        f.write_all(&1i32.to_le_bytes()).unwrap();
        f.write_all(&[OP_COPY]).unwrap();
        f.write_all(&100i64.to_le_bytes()).unwrap();
        f.write_all(&4i32.to_le_bytes()).unwrap();
        f.write_all(&[0u8; 32]).unwrap();
        assert!(apply(&old, &patch, &out).is_err());
        assert!(!out.exists());
        std::fs::remove_dir_all(&dir).ok();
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
