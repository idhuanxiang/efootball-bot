//! Generate and independently verify the EBDP2 release patch.
use super::delta_patch;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAGIC_V2: &[u8; 6] = b"EBDP2\0";
const MAX_FILE: u64 = 1024 * 1024 * 1024;

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn read_input(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > MAX_FILE {
        return Err(invalid("input exceeds EBDP2 size limit"));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid("input exceeds EBDP2 size limit"));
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
                return Err(invalid(
                    "reconstructed EBDP2 output differs from the new input",
                ));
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
            let (_, len) = create_verified_v2(&old, &new, &patch).unwrap();
            assert_eq!(len, b.len() as u64);
            delta_patch::apply(&old, &patch, &out).unwrap();
            assert_eq!(fs::read(&out).unwrap(), b);
            let before = fs::read(&patch).unwrap();
            assert!(create_verified_v2(&old, &new, &patch).is_err());
            assert_eq!(fs::read(&patch).unwrap(), before);
            assert!(create_verified_v2(&old, &new, &old).is_err());
            assert_eq!(fs::read(&old).unwrap(), a);
            fs::remove_file(&patch).unwrap();
        }
        for f in [old, new, out] {
            fs::remove_file(f).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
