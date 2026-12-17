//! Chunk decoding: decrypt, then decompress (VZip/LZMA, VZstd, or plain zip).

use crate::{Error, Result, crypto};
use sha1::{Digest, Sha1};
use std::io::Read;

const MAX_CHUNK_SIZE: usize = 32 * 1024 * 1024;
const MAX_PREALLOC: usize = 1024 * 1024;

pub fn decode(raw: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    let plain = crypto::symmetric_decrypt(raw, key)?;
    decompress(&plain)
}

pub fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    if data.starts_with(b"VSZa") {
        vzstd(data)
    } else if data.starts_with(b"VZa") {
        vzip(data)
    } else if data.starts_with(b"PK") {
        pkzip(data)
    } else {
        Err(Error::Format("unknown chunk compression".into()))
    }
}

/// Valve's LZMA wrapper: "VZa" + u32 + 5 bytes of LZMA properties + data,
/// footer: u32 crc32, u32 uncompressed size, "zv".
fn vzip(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 7 + 5 + 10 || !data.ends_with(b"zv") {
        return Err(Error::Format("bad VZip chunk".into()));
    }
    let footer = &data[data.len() - 10..];
    let size = u32::from_le_bytes(footer[4..8].try_into().unwrap()) as u64;
    if size > MAX_CHUNK_SIZE as u64 {
        return Err(Error::Format("vzip chunk exceeds 32 MiB limit".into()));
    }
    let props = &data[7..12];
    let body = &data[12..data.len() - 10];
    let dict = u32::from_le_bytes(props[1..5].try_into().unwrap());
    let lzma = |e| Error::Format(format!("lzma: {e}"));
    // The dictionary never needs to be larger than the chunk itself.
    let mut dec = lzma_rust2::LzmaReader::new_with_props(body, size, props[0], dict.min(size as u32), None).map_err(lzma)?;
    let mut out = Vec::with_capacity((size as usize).min(MAX_PREALLOC));
    dec.by_ref().take(size).read_to_end(&mut out).map_err(lzma)?;
    Ok(out)
}

/// Valve's zstd wrapper: "VSZa" + u32 crc, then a zstd frame, then a footer.
fn vzstd(data: &[u8]) -> Result<Vec<u8>> {
    let payload = data.get(8..).ok_or_else(|| Error::Format("bad VZstd chunk".into()))?;
    let dec = ruzstd::decoding::StreamingDecoder::new(payload).map_err(|e| Error::Format(format!("zstd: {e}")))?;
    let mut out = Vec::new();
    dec.take(MAX_CHUNK_SIZE as u64 + 1).read_to_end(&mut out).map_err(|e| Error::Format(format!("zstd: {e}")))?;
    if out.len() > MAX_CHUNK_SIZE {
        return Err(Error::Format("vzstd chunk exceeds 32 MiB limit".into()));
    }
    Ok(out)
}

fn pkzip(data: &[u8]) -> Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|e| Error::Format(format!("zip: {e}")))?;
    let file = archive.by_index(0).map_err(|e| Error::Format(format!("zip: {e}")))?;
    if file.size() > MAX_CHUNK_SIZE as u64 {
        return Err(Error::Format("zip chunk exceeds 32 MiB limit".into()));
    }
    let mut out = Vec::with_capacity((file.size() as usize).min(MAX_PREALLOC));
    file.take(MAX_CHUNK_SIZE as u64 + 1).read_to_end(&mut out)?;
    if out.len() > MAX_CHUNK_SIZE {
        return Err(Error::Format("zip chunk exceeds 32 MiB limit".into()));
    }
    Ok(out)
}

/// A chunk's id is the 20-byte SHA-1 of its decompressed bytes.
pub fn verify(data: &[u8], sha: &[u8]) -> bool {
    sha.len() == 20 && Sha1::digest(data).as_slice() == sha
}

#[cfg(test)]
mod verify_tests {
    use super::*;

    #[test]
    fn verify_rejects_empty_or_wrong_len_sha() {
        assert!(!verify(b"chunk payload", &[]));
        assert!(!verify(b"", &[]));
        let full = Sha1::digest(b"chunk payload");
        assert!(!verify(b"chunk payload", &full[..19]));
        assert!(!verify(b"chunk payload", &[0u8; 20]));
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "SteamInRust unpacks this. ", 40 times, the way Steam packs older games.
    const LZMA_CHUNK: &str = "565a61000000005d0000100000299d08a624baca3e51aa69873657dbfc2d995f95af3fc01376100e6a40326af5c1969b8833ccfffff41f400000000000100400007a76";

    fn unhex(s: &str) -> Vec<u8> {
        s.as_bytes().chunks(2).map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap()).collect()
    }

    #[test]
    fn decodes_an_lzma_chunk() {
        assert_eq!(decompress(&unhex(LZMA_CHUNK)).unwrap(), "SteamInRust unpacks this. ".repeat(40).as_bytes());
    }

    #[test]
    fn a_damaged_lzma_chunk_is_an_error_not_a_crash() {
        let good = unhex(LZMA_CHUNK);
        // Cut short, with the footer still in place.
        let mut cut = good[..good.len() - 30].to_vec();
        cut.extend(&good[good.len() - 10..]);
        assert!(decompress(&cut).is_err());
        // LZMA properties that can't be.
        let mut props = good;
        props[7] = 0xff;
        assert!(decompress(&props).is_err());
    }

    #[test]
    fn a_zstd_bomb_is_refused_before_it_fills_the_memory() {
        // One 200-byte block that repeats a byte 13 million times; a block
        // may hold 128 KiB at most (RUSTSEC-2026-0344).
        const N: u8 = 100;
        let mut block = vec![1 | 3 << 2 | (N & 0xf) << 4, N >> 4, 0, b'x', N, 0x54, 1, 0, 52];
        block.extend([0xff; 2 * N as usize]);
        block.push(1);
        let mut bomb = b"VSZa\0\0\0\0\x28\xb5\x2f\xfd\0\x50".to_vec();
        bomb.extend(&(1 | 2 << 1 | (block.len() as u32) << 3).to_le_bytes()[..3]);
        bomb.extend(block);
        let err = decompress(&bomb).map(|data| data.len()).unwrap_err().to_string();
        assert!(err.contains("TooManyBytesGenerated"), "{err}");
    }

    #[test]
    fn decodes_a_zip_chunk() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("z", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            z.write_all(b"chunk payload").unwrap();
            z.finish().unwrap();
        }
        let key = [9u8; 32];
        let enc = crate::crypto::symmetric_encrypt_for_tests(buf.get_ref(), &key, [1u8; 16]);
        let out = decode(&enc, &key).unwrap();
        assert_eq!(out, b"chunk payload");
        assert!(verify(&out, Sha1::digest(b"chunk payload").as_slice()));
    }

    #[test]
    fn rejects_oversized_and_truncated_chunks() {
        use std::io::Write;
        assert!(decompress(b"VSZa12").is_err());

        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("z", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            let block = vec![0u8; 1024 * 1024];
            for _ in 0..33 {
                z.write_all(&block).unwrap();
            }
            z.finish().unwrap();
        }
        assert!(decompress(buf.get_ref()).is_err(), "zip chunk > 32 MiB must fail");

        let mut vzip_bad = vec![b'V', b'Z', b'a', 0, 0, 0, 0, 0x5d, 0, 0, 0x10, 0, 0];
        vzip_bad.extend_from_slice(&0u32.to_le_bytes());
        vzip_bad.extend_from_slice(&(33u32 * 1024 * 1024).to_le_bytes());
        vzip_bad.extend_from_slice(b"zv");
        assert!(decompress(&vzip_bad).is_err(), "vzip chunk > 32 MiB must fail");
    }
}
