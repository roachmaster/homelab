//! Pure-Rust deterministic RGBA PNG encoder, IHDR reader, and chunk canonicalizer.

use crate::error::CookError;

pub const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            if (c & 1) != 0 {
                c = (c >> 1) ^ 0xedb8_8320;
            } else {
                c >>= 1;
            }
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = build_crc32_table();

/// Compute IEEE 802.3 CRC-32 (used by PNG chunks).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &byte in data {
        crc = CRC32_TABLE[((crc ^ u32::from(byte)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Compute Adler-32 checksum (used by RFC 1950 zlib streams).
fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

/// Encode raw bytes as a valid RFC 1950 zlib stream using DEFLATE stored blocks (zero external deps).
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let max_block = 65_535usize;
    let block_count = if data.is_empty() {
        1
    } else {
        data.len().div_ceil(max_block)
    };
    let mut out = Vec::with_capacity(2 + data.len() + block_count * 5 + 4);
    // Zlib header: CM=8 (deflate), CINFO=7 (32K window) -> 0x78; FCHECK makes (0x7801 % 31 == 0).
    out.push(0x78);
    out.push(0x01);

    if data.is_empty() {
        out.push(0x01); // BFINAL=1, BTYPE=00 (stored)
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xffffu16.to_le_bytes());
    } else {
        let mut offset = 0;
        while offset < data.len() {
            let remaining = data.len() - offset;
            let len = remaining.min(max_block);
            let is_final = offset + len == data.len();
            out.push(if is_final { 0x01 } else { 0x00 });
            let len16 = len as u16;
            out.extend_from_slice(&len16.to_le_bytes());
            out.extend_from_slice(&(!len16).to_le_bytes());
            out.extend_from_slice(&data[offset..offset + len]);
            offset += len;
        }
    }

    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let checksum = crc32(&out[crc_start..]);
    out.extend_from_slice(&checksum.to_be_bytes());
}

/// Encode tightly packed 8-bit RGBA pixels (`width * height * 4` bytes) as a deterministic PNG.
pub fn encode_rgba_png(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, CookError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| CookError::Png("PNG dimensions overflow".into()))?;
    if pixels.len() != expected {
        return Err(CookError::Png(format!(
            "RGBA buffer size {} does not match {width}x{height}x4",
            pixels.len()
        )));
    }
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for row in 0..(height as usize) {
        raw.push(0); // filter type 0 (None)
        let start = row * row_bytes;
        raw.extend_from_slice(&pixels[start..start + row_bytes]);
    }

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    ihdr[10] = 0; // compression
    ihdr[11] = 0; // filter
    ihdr[12] = 0; // interlace

    let idat = zlib_stored(&raw);
    let mut out = Vec::with_capacity(8 + 25 + idat.len() + 12 + 12);
    out.extend_from_slice(PNG_MAGIC);
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &idat);
    push_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// Parse `(width, height)` from a PNG header prefix (at least 24 bytes).
pub fn parse_png_dimensions(bytes: &[u8]) -> Result<(u32, u32), CookError> {
    if bytes.len() < 24 || !bytes.starts_with(PNG_MAGIC) || &bytes[12..16] != b"IHDR" {
        return Err(CookError::Png("expected a valid PNG header".into()));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Ok((width, height))
}

/// Strip incidental PNG metadata chunks while validating CRCs and 8-bit RGBA IHDR,
/// matching `cook.py:canonical_png` byte-for-byte.
pub fn canonical_png(value: &[u8]) -> Result<Vec<u8>, CookError> {
    if value.len() > 8 * 1024 * 1024 || !value.starts_with(PNG_MAGIC) {
        return Err(CookError::Png(
            "Scout image: expected a PNG no larger than 8 MiB".into(),
        ));
    }
    let mut result = Vec::with_capacity(value.len());
    result.extend_from_slice(PNG_MAGIC);
    let mut position = PNG_MAGIC.len();
    let mut seen_header = false;
    let mut seen_data = false;

    while position + 12 <= value.len() {
        let size = u32::from_be_bytes([
            value[position],
            value[position + 1],
            value[position + 2],
            value[position + 3],
        ]) as usize;
        let kind = &value[position + 4..position + 8];
        let Some(end) = position.checked_add(size).and_then(|v| v.checked_add(12)) else {
            break;
        };
        if end > value.len() {
            break;
        }
        let fragment = &value[position..end];
        let stored_crc = u32::from_be_bytes([
            fragment[fragment.len() - 4],
            fragment[fragment.len() - 3],
            fragment[fragment.len() - 2],
            fragment[fragment.len() - 1],
        ]);
        if crc32(&fragment[4..fragment.len() - 4]) != stored_crc {
            return Err(CookError::Png(
                "Scout image: invalid PNG chunk integrity".into(),
            ));
        }
        if position == PNG_MAGIC.len() {
            if kind != b"IHDR" || size != 13 || &fragment[16..18] != b"\x08\x06" {
                return Err(CookError::Png(
                    "Scout image: expected an 8-bit RGBA PNG".into(),
                ));
            }
            seen_header = true;
        }
        if matches!(
            kind,
            b"IHDR" | b"IDAT" | b"IEND" | b"cHRM" | b"gAMA" | b"iCCP" | b"sRGB"
        ) {
            result.extend_from_slice(fragment);
        }
        if kind == b"IDAT" {
            seen_data = true;
        }
        if kind == b"IEND" && end == value.len() && seen_header && seen_data {
            return Ok(result);
        }
        position = end;
    }

    Err(CookError::Png("Scout image: incomplete PNG".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_canonicalize_roundtrip() {
        let pixels = vec![10, 20, 30, 255, 40, 50, 60, 128];
        let png = encode_rgba_png(2, 1, &pixels).unwrap();
        assert_eq!(parse_png_dimensions(&png).unwrap(), (2, 1));
        assert_eq!(canonical_png(&png).unwrap(), png);
    }

    #[test]
    fn canonical_png_strips_text_chunk_and_rejects_bad_crc() {
        let mut png = encode_rgba_png(1, 1, &[255, 0, 0, 255]).unwrap();
        let iend_start = png.len() - 12;
        let iend = png.split_off(iend_start);
        push_chunk(&mut png, b"tEXt", b"Comment\0noise");
        png.extend_from_slice(&iend);
        let stripped = canonical_png(&png).unwrap();
        assert!(stripped.len() < png.len());

        let mut corrupted = stripped.clone();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 0xff;
        assert!(canonical_png(&corrupted).is_err());
    }
}
