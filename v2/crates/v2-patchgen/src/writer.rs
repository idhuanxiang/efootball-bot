//! The C# generator used content-defined chunking and FNV-1a indexing.
//! Preserve its boundaries, candidate order, operation layout and SHA-256.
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

fn write_patch(mut out: impl Write, old: &[u8], new: &[u8]) -> io::Result<()> {
    if old.len() as u64 > MAX_FILE || new.len() as u64 > MAX_FILE {
        return Err(invalid("input exceeds EBDP1 size limit"));
    }
    let ops = build_ops(old, new);
    if ops.len() > MAX_OPS {
        return Err(invalid("operation count exceeds EBDP1 limit"));
    }
    out.write_all(MAGIC)?;
    out.write_all(&(new.len() as i64).to_le_bytes())?;
    out.write_all(&(ops.len() as i32).to_le_bytes())?;
    for op in ops {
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
        write_patch(BufWriter::new(file), &old_bytes, &new_bytes)?;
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
        write_patch(&mut p, &old, &new).unwrap();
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
        write_patch(&mut p, &old, &new).unwrap();
        assert_eq!(p.len(), 154_535);
        assert_eq!(
            digest(&p),
            "c67e36b3ff0c693704aa7fc3f4b781d59f72baab0b2c894db8588e6c1b4b5044"
        );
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
