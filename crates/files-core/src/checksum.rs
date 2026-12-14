// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist
//
// Streaming file integrity verifier computing SHA-256 and MD5 concurrently
// in bounded chunks with cooperative cancellation and sidecar hash detection.

use crate::error::{FilesError, FilesResult};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const DIGEST_CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDigests {
    pub sha256: String,
    pub md5: String,
    pub size_bytes: u64,
}

#[rustfmt::skip]
const MD5_SHIFTS: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
    5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
    4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
    6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

#[rustfmt::skip]
const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee,
    0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be,
    0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa,
    0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
    0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
    0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05,
    0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039,
    0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1,
    0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

/// Streaming RFC 1321 MD5 digest implementation.
#[derive(Clone)]
pub struct Md5Hasher {
    state: [u32; 4],
    total_bytes: u64,
    buf: [u8; 64],
    buf_len: usize,
}

impl Default for Md5Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Md5Hasher {
    pub fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            total_bytes: 0,
            buf: [0u8; 64],
            buf_len: 0,
        }
    }

    pub fn update(&mut self, input: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(input.len() as u64);
        let mut offset = 0usize;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(input.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            offset += take;
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while offset + 64 <= input.len() {
            let block: [u8; 64] = input[offset..offset + 64]
                .try_into()
                .expect("slice length is 64");
            self.compress(&block);
            offset += 64;
        }
        if offset < input.len() {
            let rem = input.len() - offset;
            self.buf[..rem].copy_from_slice(&input[offset..]);
            self.buf_len = rem;
        }
    }

    pub fn finalize_hex(mut self) -> String {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.update(&[0x80]);
        let pad_len = if self.buf_len <= 56 {
            56 - self.buf_len
        } else {
            64 - self.buf_len + 56
        };
        if pad_len > 0 {
            let zeros = [0u8; 64];
            self.update(&zeros[..pad_len]);
        }
        self.update(&bit_len.to_le_bytes());

        let mut hex = String::with_capacity(32);
        for word in self.state {
            for b in word.to_le_bytes() {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{b:02x}");
            }
        }
        hex
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut m = [0u32; 16];
        for (idx, chunk) in block.chunks_exact(4).enumerate() {
            m[idx] = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(MD5_K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(MD5_SHIFTS[i]));
            a = temp;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}

fn to_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes SHA-256 and MD5 concurrently for a regular file.
pub fn compute_file_digests<F>(
    path: &Path,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> FilesResult<FileDigests>
where
    F: FnMut(u64, u64),
{
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(FilesError::InvalidInput(
            "Checksums can only be computed for regular files".into(),
        ));
    }
    let total = meta.len();
    let mut f = File::open(path)?;
    let mut sha = Sha256::new();
    let mut md5 = Md5Hasher::new();
    let mut buf = vec![0u8; DIGEST_CHUNK_BYTES];
    let mut done = 0u64;

    on_progress(0, total);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(FilesError::Cancelled);
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        md5.update(&buf[..n]);
        done = done.saturating_add(n as u64);
        on_progress(done, total);
    }

    Ok(FileDigests {
        sha256: to_lower_hex(&sha.finalize()),
        md5: md5.finalize_hex(),
        size_bytes: total,
    })
}

fn extract_hash_from_sum_file(sum_file: &Path, target_name: &str, hex_len: usize) -> Option<String> {
    let raw = fs::read_to_string(sum_file).ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let digest = first.to_ascii_lowercase();
        if digest.len() == hex_len && digest.chars().all(|c| c.is_ascii_hexdigit()) {
            match parts.next() {
                None => return Some(digest),
                Some(name_part) => {
                    let clean_name = name_part.trim_start_matches('*');
                    if Path::new(clean_name)
                        .file_name()
                        .and_then(|n| n.to_str())
                        == Some(target_name)
                    {
                        return Some(digest);
                    }
                }
            }
        }
    }
    None
}

/// Checks sidecar `.sha256`, `.md5`, or `SHA256SUMS` / `MD5SUMS` files next to `path`.
pub fn detect_expected_checksum_from_sidecar(path: &Path) -> Option<(String, String)> {
    let file_name = path.file_name()?.to_str()?;
    let parent = path.parent()?;

    let candidates: Vec<(std::path::PathBuf, &str, usize)> = vec![
        (parent.join(format!("{file_name}.sha256")), "SHA-256", 64),
        (path.with_extension("sha256"), "SHA-256", 64),
        (parent.join("SHA256SUMS"), "SHA-256", 64),
        (parent.join(format!("{file_name}.md5")), "MD5", 32),
        (path.with_extension("md5"), "MD5", 32),
        (parent.join("MD5SUMS"), "MD5", 32),
    ];

    for (cand_path, algo, hex_len) in candidates {
        if cand_path.is_file() {
            if let Some(hex) = extract_hash_from_sum_file(&cand_path, file_name, hex_len) {
                return Some((algo.to_string(), hex));
            }
        }
    }
    None
}
