//! 云端协议共用密码学与编码工具：Hex、HMAC-SHA256、SHA-1、MD5、SHA-256 与 Dropbox content_hash。
//!
//! 全部基于现有 `sha2` / `md-5` 或 RFC 标准实现，无需额外引入重型加密依赖。

use std::path::Path;

use md5::{Digest as _, Md5};
use sha2::Sha256;
use tokio::io::AsyncReadExt;

/// 小写十六进制编码
pub fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

/// 大写十六进制编码
pub fn hex_encode_upper(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

/// 计算字节切片的 SHA-256（小写十六进制）
pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&Sha256::digest(data))
}

/// 计算字节切片的 MD5（小写十六进制）
pub fn md5_hex(data: &[u8]) -> String {
    hex_encode(&Md5::digest(data))
}

/// RFC 2104 HMAC-SHA256（用于 AWS S3 SigV4 签名）
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

/// RFC 3174 SHA-1 增量摘要器（用于阿里云盘秒传 content_hash / pre_hash 与 OneDrive sha1Hash 校验）
#[derive(Clone)]
pub struct Sha1 {
    h: [u32; 5],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Default for Sha1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha1 {
    pub fn new() -> Self {
        Self {
            h: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 20] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = [0u8; 20];
        for (i, &word) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let [mut a, mut b, mut c, mut d, mut e] = self.h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
    }
}

pub fn sha1_hex(data: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(data);
    hex_encode(&h.finalize())
}

pub fn sha1_hex_upper(data: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(data);
    hex_encode_upper(&h.finalize())
}

/// 异步计算本地文件 MD5（小写十六进制）
pub async fn file_md5_hex(path: &Path) -> std::io::Result<String> {
    let mut f = tokio::fs::File::open(path).await?;
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// 异步计算本地文件 SHA-1（大写十六进制）
pub async fn file_sha1_hex_upper(path: &Path) -> std::io::Result<String> {
    let mut f = tokio::fs::File::open(path).await?;
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode_upper(&hasher.finalize()))
}

/// Dropbox content_hash：每 4 MiB 块取 SHA-256，拼接所有块摘要后再取一次 SHA-256（小写十六进制）
pub async fn file_dropbox_content_hash(path: &Path) -> std::io::Result<String> {
    const BLOCK: usize = 4 * 1024 * 1024;
    let mut f = tokio::fs::File::open(path).await?;
    let mut overall = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut block_hasher = Sha256::new();
    let mut in_block = 0usize;

    loop {
        let need = (BLOCK - in_block).min(buf.len());
        let n = f.read(&mut buf[..need]).await?;
        if n == 0 {
            break;
        }
        block_hasher.update(&buf[..n]);
        in_block += n;
        if in_block == BLOCK {
            let block_digest = block_hasher.finalize_reset();
            overall.update(block_digest);
            in_block = 0;
        }
    }
    if in_block > 0 {
        let block_digest = block_hasher.finalize();
        overall.update(block_digest);
    }
    Ok(hex_encode(&overall.finalize()))
}

/// 把任意 JSON 字符串转为仅含可打印 ASCII 的表示（非 ASCII 字符按 UTF-16 转 `\uXXXX`），
/// 满足 Dropbox `Dropbox-API-Arg` HTTP 头规范。
pub fn json_escape_ascii(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        if ch.is_ascii() && (ch as u32) < 0x7f {
            out.push(ch);
        } else {
            let mut u16_buf = [0u16; 2];
            for code_unit in ch.encode_utf16(&mut u16_buf) {
                out.push_str(&format!("\\u{code_unit:04x}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_nist_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn hmac_sha256_matches_rfc4231_case_2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex_encode(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn json_escape_ascii_encodes_unicode() {
        let s = r#"{"path":"/照片/IMG.JPG"}"#;
        let escaped = json_escape_ascii(s);
        assert!(escaped.is_ascii());
        assert_eq!(escaped, r#"{"path":"/\u7167\u7247/IMG.JPG"}"#);
    }

    #[tokio::test]
    async fn dropbox_content_hash_single_and_empty() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.bin");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(
            file_dropbox_content_hash(&empty).await.unwrap(),
            sha256_hex(b"")
        );

        let small = dir.path().join("small.bin");
        std::fs::write(&small, b"hello dropbox").unwrap();
        let inner = Sha256::digest(b"hello dropbox");
        let expected = sha256_hex(&inner);
        assert_eq!(file_dropbox_content_hash(&small).await.unwrap(), expected);
    }
}
