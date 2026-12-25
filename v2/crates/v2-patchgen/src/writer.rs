//! The C# generator used content-defined chunking and FNV-1a indexing.
//! Keep the exact legacy pass as the fallback; refine only its inserted ranges.
//! Both paths use the same COPY/INSERT format and SHA-256.
use super::{delta_patch, gear::GEAR};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAGIC: &[u8; 6] = b"EBDP1\0";
const MAGIC_V2: &[u8; 6] = b"EBDP2\0";
const MIN_CHUNK: usize = 2 * 1024;
const MAX_CHUNK: usize = 64 * 1024;
const MAX_INSERT: usize = 8 * 1024 * 1024;
const MAX_FILE: u64 = 1024 * 1024 * 1024;
const MAX_OPS: usize = 2_000_000;
const MASK: u64 = (1 << 13) - 1;
const MAX_CANDIDATES: usize = 8;

#[derive(Clone, Copy)]
enum Op {
    Copy { offset: usize, len: usize },
    Insert { offset: usize, len: usize },
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

struct Chunks<'a> {
    data: &'a [u8],
    start: usize,
}

impl Iterator for Chunks<'_> {
    type Item = (usize, usize);
    fn next(&mut self) -> Option<Self::Item> {
        if self.start == self.data.len() {
            return None;
        }
        let start = self.start;
        let max = MAX_CHUNK.min(self.data.len() - start);
        let mut cut = max;
        let mut hash = 0u64;
        for (i, &byte) in self.data[start..start + max].iter().enumerate() {
            hash = (hash << 1).wrapping_add(GEAR[byte as usize]);
            if i + 1 >= MIN_CHUNK && hash & MASK == 0 {
                cut = i + 1;
                break;
            }
        }
        self.start += cut;
        Some((start, cut))
    }
}

fn chunks(data: &[u8]) -> Chunks<'_> {
    Chunks { data, start: 0 }
}

fn hash_bytes(data: &[u8]) -> u64 {
    data.iter().fold(14695981039346656037u64, |h, &byte| {
        (h ^ u64::from(byte)).wrapping_mul(1099511628211)
    })
}

fn flush_insert(ops: &mut Vec<Op>, pending: &mut Option<usize>, end: usize) {
    if let Some(mut offset) = pending.take() {
        while offset < end {
            let len = MAX_INSERT.min(end - offset);
            ops.push(Op::Insert { offset, len });
            offset += len;
        }
    }
}

fn build_ops(old: &[u8], new: &[u8]) -> Vec<Op> {
    let mut index: HashMap<u64, Vec<usize>> = HashMap::new();
    for (offset, len) in chunks(old) {
        let candidates = index
            .entry(hash_bytes(&old[offset..offset + len]))
            .or_default();
        if candidates.len() < MAX_CANDIDATES {
            candidates.push(offset);
        }
    }
    let mut ops = Vec::new();
    let mut pending = None;
    for (offset, len) in chunks(new) {
        let target = &new[offset..offset + len];
        let matched = index.get(&hash_bytes(target)).and_then(|candidates| {
            candidates
                .iter()
                .copied()
                .find(|&candidate| old.get(candidate..candidate + len) == Some(target))
        });
        if let Some(candidate) = matched {
            flush_insert(&mut ops, &mut pending, offset);
            ops.push(Op::Copy {
                offset: candidate,
                len,
            });
        } else if pending.is_none() {
            pending = Some(offset);
        }
    }
    flush_insert(&mut ops, &mut pending, new.len());
    ops
}

// Secondary fixed-stride anchors only refine byte ranges the legacy pass
// would otherwise insert. Full byte verification keeps hash collisions harmless.
const ANCHOR: usize = 24;
const ANCHOR_BASE: u64 = 257;
const MIN_MATCH: usize = 128;
const MAX_ANCHORS: usize = 400_000;
const MAX_ANCHOR_CANDIDATES: usize = 4;

fn anchor_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |h, &b| {
        h.wrapping_mul(ANCHOR_BASE).wrapping_add(u64::from(b))
    })
}

fn emit_copy(ops: &mut Vec<Op>, mut offset: usize, mut len: usize) {
    while len != 0 {
        let n = len.min(MAX_CHUNK);
        ops.push(Op::Copy { offset, len: n });
        offset += n;
        len -= n;
    }
}

fn encoded_cost(ops: &[Op]) -> usize {
    ops.iter()
        .map(|op| match op {
            Op::Copy { .. } => 13,
            Op::Insert { len, .. } => 5 + len,
        })
        .sum()
}

fn refine_ops(old: &[u8], new: &[u8], baseline: &[Op]) -> Vec<Op> {
    let inserted: usize = baseline
        .iter()
        .map(|x| match x {
            Op::Insert { len, .. } => *len,
            _ => 0,
        })
        .sum();
    if old.len() < MIN_MATCH || inserted < MIN_MATCH {
        return baseline.to_vec();
    }
    let stride = 128.max(old.len().div_ceil(MAX_ANCHORS));
    let mut index: HashMap<u64, [u32; MAX_ANCHOR_CANDIDATES]> =
        HashMap::with_capacity(old.len().div_ceil(stride));
    for pos in (0..=old.len() - ANCHOR).step_by(stride) {
        let hash = anchor_hash(&old[pos..pos + ANCHOR]);
        let slots = index
            .entry(hash)
            .or_insert([u32::MAX; MAX_ANCHOR_CANDIDATES]);
        if let Some(slot) = slots.iter_mut().find(|s| **s == u32::MAX) {
            *slot = pos as u32;
        }
    }
    let power = (0..ANCHOR - 1).fold(1u64, |n, _| n.wrapping_mul(ANCHOR_BASE));
    let mut result = Vec::with_capacity(baseline.len());
    for &op in baseline {
        let Op::Insert { offset, len } = op else {
            result.push(op);
            continue;
        };
        if len < MIN_MATCH {
            result.push(op);
            continue;
        }
        let end = offset + len;
        let mut pending = Some(offset);
        let mut pos = offset;
        let mut hash = anchor_hash(&new[pos..pos + ANCHOR]);
        while pos + ANCHOR <= end {
            let mut best = None::<(usize, usize, usize)>; // new start, old start, length
            if let Some(slots) = index.get(&hash) {
                for &slot in slots {
                    if slot == u32::MAX {
                        break;
                    }
                    let candidate = slot as usize;
                    if old[candidate..candidate + ANCHOR] != new[pos..pos + ANCHOR] {
                        continue;
                    }
                    let max_back = (pos - pending.unwrap_or(pos)).min(candidate);
                    let back = old[candidate - max_back..candidate]
                        .iter()
                        .rev()
                        .zip(new[pos - max_back..pos].iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let max_forward = (old.len() - candidate).min(end - pos);
                    let tail = old[candidate + ANCHOR..candidate + max_forward]
                        .iter()
                        .zip(&new[pos + ANCHOR..pos + max_forward])
                        .take_while(|(a, b)| a == b)
                        .count();
                    let total = back + ANCHOR + tail;
                    if total >= MIN_MATCH && best.is_none_or(|(_, _, n)| total > n) {
                        best = Some((pos - back, candidate - back, total));
                    }
                }
            }
            if let Some((start, source, len)) = best {
                flush_insert(&mut result, &mut pending, start);
                emit_copy(&mut result, source, len);
                pos = start + len;
                pending = Some(pos);
                if pos + ANCHOR > end {
                    break;
                }
                hash = anchor_hash(&new[pos..pos + ANCHOR]);
            } else {
                if pos + ANCHOR == end {
                    break;
                }
                hash = hash
                    .wrapping_sub(u64::from(new[pos]).wrapping_mul(power))
                    .wrapping_mul(ANCHOR_BASE)
                    .wrapping_add(u64::from(new[pos + ANCHOR]));
                pos += 1;
            }
        }
        flush_insert(&mut result, &mut pending, end);
        if result.len() > MAX_OPS {
            return baseline.to_vec();
        }
    }
    if encoded_cost(&result) < encoded_cost(baseline) {
        result
    } else {
        baseline.to_vec()
    }
}

fn write_patch(out: impl Write, old: &[u8], new: &[u8], refine: bool) -> io::Result<()> {
    if old.len() as u64 > MAX_FILE || new.len() as u64 > MAX_FILE {
        return Err(invalid("input exceeds EBDP1 size limit"));
    }
    let baseline = build_ops(old, new);
    let ops = if refine {
        refine_ops(old, new, &baseline)
    } else {
        baseline
    };
    write_ops(out, new, &ops)
}

fn write_ops(mut out: impl Write, new: &[u8], ops: &[Op]) -> io::Result<()> {
    if ops.len() > MAX_OPS {
        return Err(invalid("operation count exceeds EBDP1 limit"));
    }
    out.write_all(MAGIC)?;
    out.write_all(&(new.len() as i64).to_le_bytes())?;
    out.write_all(&(ops.len() as i32).to_le_bytes())?;
    for &op in ops {
        match op {
            Op::Copy { offset, len } => {
                out.write_all(&[1])?;
                out.write_all(&(offset as i64).to_le_bytes())?;
                out.write_all(&(len as i32).to_le_bytes())?;
            }
            Op::Insert { offset, len } => {
                out.write_all(&[2])?;
                out.write_all(&(len as i32).to_le_bytes())?;
                out.write_all(&new[offset..offset + len])?;
            }
        }
    }
    out.write_all(&Sha256::digest(new))?;
    out.flush()
}

fn read_input(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > MAX_FILE {
        return Err(invalid("input exceeds EBDP1 size limit"));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid("input exceeds EBDP1 size limit"));
    }
    Ok(bytes)
}

// Use a fresh, owned temp directory; never risk overwriting an existing file
// during the client-decoder verification of the newly generated patch.
fn verification_dir() -> io::Result<PathBuf> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("v2-patchgen-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir)?;
    Ok(dir)
}

pub fn create_verified(old: &Path, new: &Path, patch: &Path) -> io::Result<(u64, u64)> {
    let old_bytes = read_input(old)?;
    let new_bytes = read_input(new)?;
    // Refuse to overwrite (including if output accidentally points at an input).
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(patch)?;
    let result = (|| {
        write_patch(BufWriter::new(file), &old_bytes, &new_bytes, true)?;
        let new_len = new_bytes.len() as u64;
        drop(old_bytes);
        // Read the reconstructed bytes through the production consumer, which
        // validates all op bounds, output length and embedded SHA-256.
        let dir = verification_dir()?;
        let reconstructed = dir.join("verified.bin");
        let verification = delta_patch::apply(old, patch, &reconstructed).map_err(io::Error::other);
        let result = verification.and_then(|()| {
            if fs::read(&reconstructed)? != new_bytes {
                return Err(invalid("reconstructed output differs from the new input"));
            }
            Ok((fs::metadata(patch)?.len(), new_len))
        });
        let _ = fs::remove_file(&reconstructed);
        let _ = fs::remove_dir(&dir);
        result
    })();
    if result.is_err() {
        let _ = fs::remove_file(patch);
    }
    result
}

/// Generate a verified EBDP2 (bsdiff4 + bzip2 via `qbsdiff`) patch file.
/// Refuses to overwrite an existing output file and validates the result
/// through the production `delta_patch::apply` decoder.
pub fn create_verified_v2(old: &Path, new: &Path, patch: &Path) -> io::Result<(u64, u64)> {
    let old_bytes = read_input(old)?;
    let new_bytes = read_input(new)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(patch)?;
    let result = (|| {
        let mut out = BufWriter::new(file);
        out.write_all(MAGIC_V2)?;
        out.write_all(&(new_bytes.len() as i64).to_le_bytes())?;
        qbsdiff::Bsdiff::new(&old_bytes, &new_bytes)
            .compression_level(9)
            .parallel_scheme(qbsdiff::ParallelScheme::Auto)
            .compare(&mut out)?;
        out.write_all(&Sha256::digest(&new_bytes))?;
        out.flush()?;
        drop(out);
        let new_len = new_bytes.len() as u64;
        drop(old_bytes);
        let dir = verification_dir()?;
        let reconstructed = dir.join("verified.bin");
        let verification = delta_patch::apply(old, patch, &reconstructed).map_err(io::Error::other);
        let result = verification.and_then(|()| {
            if fs::read(&reconstructed)? != new_bytes {
                return Err(invalid("reconstructed EBDP2 output differs from the new input"));
            }
            Ok((fs::metadata(patch)?.len(), new_len))
        });
        let _ = fs::remove_file(&reconstructed);
        let _ = fs::remove_dir(&dir);
        result
    })();
    if result.is_err() {
        let _ = fs::remove_file(patch);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(n: usize) -> Vec<u8> {
        let mut x = 0x123456789abcdef0u64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn digest(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    #[test]
    fn legacy_generator_exact_mixed_patch() {
        let old = rng(400_000);
        let mut new = old[..43_210].to_vec();
        new.extend_from_slice(&b"inserted payload".repeat(137));
        new.extend_from_slice(&old[43_210..215_760]);
        new.extend_from_slice(&old[217_760..]);
        new.extend_from_slice(b"end");
        let mut p = Vec::new();
        write_patch(&mut p, &old, &new, false).unwrap();
        assert_eq!(p.len(), 66_001);
        // Fixture SHA captured from the prior C# generator on .NET 10.0.404.
        assert_eq!(
            digest(&p),
            "cff02f439bbd1f0756f4d15f915591d6b5138d54f5f46212cc5aac05e1e0b86c"
        );
    }

    #[test]
    fn legacy_generator_exact_repeated_patch() {
        let old = b"AB".repeat(100_000);
        let mut new = b"AB".repeat(50_000);
        new.extend_from_slice(b"new");
        new.extend_from_slice(&b"AB".repeat(60_000));
        let mut p = Vec::new();
        write_patch(&mut p, &old, &new, false).unwrap();
        assert_eq!(p.len(), 154_535);
        assert_eq!(
            digest(&p),
            "c67e36b3ff0c693704aa7fc3f4b781d59f72baab0b2c894db8588e6c1b4b5044"
        );
    }

    #[test]
    fn shifted_short_chunks_refine_to_copy_and_decode() {
        // Below the CDC minimum, one inserted byte defeats the legacy whole-chunk match.
        let old = rng(1_500);
        let mut new = vec![42];
        new.extend_from_slice(&old);
        new.extend_from_slice(b"trailer");
        let base = build_ops(&old, &new);
        let refined = refine_ops(&old, &new, &base);
        assert!(encoded_cost(&refined) < encoded_cost(&base));
        let dir = verification_dir().unwrap();
        let a = dir.join("a");
        let b = dir.join("b");
        let patch = dir.join("patch");
        let out = dir.join("out");
        fs::write(&a, &old).unwrap();
        fs::write(&b, &new).unwrap();
        create_verified(&a, &b, &patch).unwrap();
        delta_patch::apply(&a, &patch, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), new);
        for f in [a, b, patch, out] {
            fs::remove_file(f).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn ebdp2_roundtrip_and_shrinks_shifted_binary_diff() {
        let old = rng(200_000);
        let mut new = vec![0x90; 128];
        new.extend_from_slice(&old);
        let dir = verification_dir().unwrap();
        let a = dir.join("old.bin");
        let b = dir.join("new.bin");
        let p_v2 = dir.join("patch.ebdp2");
        let out = dir.join("out.bin");
        fs::write(&a, &old).unwrap();
        fs::write(&b, &new).unwrap();
        let (patch_bytes, new_bytes) = create_verified_v2(&a, &b, &p_v2).unwrap();
        assert_eq!(new_bytes, new.len() as u64);
        assert!(
            patch_bytes < new_bytes / 10,
            "expected EBDP2 patch ({patch_bytes}B) to be <10% of new ({new_bytes}B)"
        );
        delta_patch::apply(&a, &p_v2, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), new);
        for f in [a, b, p_v2, out] {
            fs::remove_file(f).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn no_matching_bytes_keep_exact_baseline() {
        let old = vec![0x11; 32_000];
        let new = vec![0x22; 32_000];
        let mut baseline = Vec::new();
        let mut optimized = Vec::new();
        write_patch(&mut baseline, &old, &new, false).unwrap();
        write_patch(&mut optimized, &old, &new, true).unwrap();
        assert_eq!(baseline, optimized);
    }

    #[test]
    fn refinement_is_deterministic_and_never_larger() {
        let old = rng(80_000);
        for offset in [0, 1, 127, 128, 129, 4096, 65535] {
            let mut new = old[..offset].to_vec();
            new.extend_from_slice(&b"edited".repeat(59));
            new.extend_from_slice(&old[offset..]);
            let mut baseline = Vec::new();
            let mut optimized = Vec::new();
            let mut repeat = Vec::new();
            write_patch(&mut baseline, &old, &new, false).unwrap();
            write_patch(&mut optimized, &old, &new, true).unwrap();
            write_patch(&mut repeat, &old, &new, true).unwrap();
            assert!(optimized.len() <= baseline.len());
            assert_eq!(repeat, optimized);
        }
    }

    #[test]
    fn large_insert_is_split_at_client_limit() {
        let mut new = vec![7; MAX_INSERT + 17];
        new[0] = 8;
        let ops = build_ops(&[], &new);
        assert!(matches!(
            ops.as_slice(),
            [
                Op::Insert {
                    offset: 0,
                    len: MAX_INSERT
                },
                Op::Insert {
                    offset: MAX_INSERT,
                    len: 17
                }
            ]
        ));
    }

    #[test]
    fn create_and_verify_round_trips_empty_identical_and_changed_files() {
        let dir = verification_dir().unwrap();
        let old = dir.join("old");
        let new = dir.join("new");
        let patch = dir.join("patch");
        let out = dir.join("out");
        let data = rng(80_000);
        for (a, b) in [
            (&[][..], &[][..]),
            (&data[..], &[][..]),
            (&[][..], &data[..]),
            (&data[..], &data[..]),
            (&data[..], b"changed"),
        ] {
            fs::write(&old, a).unwrap();
            fs::write(&new, b).unwrap();
            let (_, len) = create_verified(&old, &new, &patch).unwrap();
            assert_eq!(len, b.len() as u64);
            delta_patch::apply(&old, &patch, &out).unwrap();
            assert_eq!(fs::read(&out).unwrap(), b);
            let before = fs::read(&patch).unwrap();
            assert!(create_verified(&old, &new, &patch).is_err());
            assert_eq!(fs::read(&patch).unwrap(), before);
            assert!(create_verified(&old, &new, &old).is_err());
            assert_eq!(fs::read(&old).unwrap(), a);
            fs::remove_file(&patch).unwrap();
        }
        for f in [old, new, out] {
            fs::remove_file(f).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
