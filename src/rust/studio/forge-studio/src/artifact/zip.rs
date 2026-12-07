//! Stored-only zip writer and reader for preview artifacts.

#[cfg(any(test, feature = "server"))]
pub(super) fn zip_write(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0x21u16.to_le_bytes()); // date 1980-01-01
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let central_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub(super) fn zip_read(content: &[u8], wanted: &str) -> Option<Vec<u8>> {
    if content.len() < 22 {
        return None;
    }
    let mut eocd = None;
    let start = content.len().saturating_sub(65_557);
    for index in (start..=content.len() - 22).rev() {
        if content[index..index + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(index);
            break;
        }
    }
    let eocd = eocd?;
    let count = u16::from_le_bytes([content[eocd + 10], content[eocd + 11]]) as usize;
    let mut offset = u32::from_le_bytes(content[eocd + 16..eocd + 20].try_into().ok()?) as usize;
    for _ in 0..count {
        if offset + 46 > content.len() || content[offset..offset + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return None;
        }
        let method = u16::from_le_bytes([content[offset + 10], content[offset + 11]]);
        let size = u32::from_le_bytes(content[offset + 20..offset + 24].try_into().ok()?) as usize;
        let name_len = u16::from_le_bytes([content[offset + 28], content[offset + 29]]) as usize;
        let extra_len = u16::from_le_bytes([content[offset + 30], content[offset + 31]]) as usize;
        let comment_len = u16::from_le_bytes([content[offset + 32], content[offset + 33]]) as usize;
        let local = u32::from_le_bytes(content[offset + 42..offset + 46].try_into().ok()?) as usize;
        let name =
            String::from_utf8_lossy(&content[offset + 46..offset + 46 + name_len]).into_owned();
        if name == wanted {
            if method != 0 || local + 30 > content.len() {
                return None;
            }
            let local_name =
                u16::from_le_bytes([content[local + 26], content[local + 27]]) as usize;
            let local_extra =
                u16::from_le_bytes([content[local + 28], content[local + 29]]) as usize;
            let data_start = local + 30 + local_name + local_extra;
            if data_start + size > content.len() {
                return None;
            }
            return Some(content[data_start..data_start + size].to_vec());
        }
        offset += 46 + name_len + extra_len + comment_len;
    }
    None
}

#[cfg(any(test, feature = "server"))]
fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (index, entry) in table.iter_mut().enumerate() {
        let mut value = index as u32;
        for _ in 0..8 {
            value = if value & 1 != 0 {
                0xEDB88320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        *entry = value;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc = table[((crc ^ u32::from(*byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}
