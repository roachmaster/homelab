//! Hand-rolled ustar reader for `git archive` streams.

pub(super) struct TarEntry {
    pub(super) name: String,
    pub(super) is_dir: bool,
    pub(super) is_file: bool,
    pub(super) data_range: (usize, usize),
}

fn parse_octal(field: &[u8]) -> u64 {
    let text: String = field
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as char)
        .collect();
    u64::from_str_radix(text.trim().trim_start_matches('0'), 8).unwrap_or(0)
}

pub(super) fn parse_tar(archive: &[u8]) -> Result<Vec<TarEntry>, String> {
    let mut entries = Vec::new();
    let mut offset = 0usize;
    let mut pending_name: Option<String> = None;
    while offset + 512 <= archive.len() {
        let header = &archive[offset..offset + 512];
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let name_field = &header[0..100];
        let name_end = name_field.iter().position(|byte| *byte == 0).unwrap_or(100);
        let mut name = String::from_utf8_lossy(&name_field[..name_end]).into_owned();
        let size = parse_octal(&header[124..136]) as usize;
        let typeflag = header[156];
        // ustar prefix
        if &header[257..262] == b"ustar" {
            let prefix = &header[345..500];
            let prefix_end = prefix.iter().position(|byte| *byte == 0).unwrap_or(155);
            if prefix_end > 0 {
                name = format!(
                    "{}/{}",
                    String::from_utf8_lossy(&prefix[..prefix_end]),
                    name
                );
            }
        }
        let data_start = offset + 512;
        let data_end = data_start + size;
        if data_end > archive.len() {
            return Err("incomplete git archive".to_string());
        }
        match typeflag {
            b'x' | b'g' => {
                // pax extended header: look for the path record.
                let text = String::from_utf8_lossy(&archive[data_start..data_end]);
                let mut rest = text.as_ref();
                while !rest.is_empty() {
                    let Some(space) = rest.find(' ') else { break };
                    let Ok(length) = rest[..space].parse::<usize>() else {
                        break;
                    };
                    if length == 0 || length > rest.len() {
                        break;
                    }
                    let record = &rest[..length];
                    if let Some(value) = record
                        .trim_end_matches('\n')
                        .split_once(' ')
                        .and_then(|(_, kv)| kv.strip_prefix("path="))
                    {
                        pending_name = Some(value.to_string());
                    }
                    rest = &rest[length..];
                }
            }
            b'L' => {
                let raw = &archive[data_start..data_end];
                let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
                pending_name = Some(String::from_utf8_lossy(&raw[..end]).into_owned());
            }
            _ => {
                let effective = pending_name.take().unwrap_or(name);
                entries.push(TarEntry {
                    name: effective,
                    is_dir: typeflag == b'5',
                    is_file: typeflag == b'0' || typeflag == 0,
                    data_range: (data_start, data_end),
                });
            }
        }
        offset = data_start + size.div_ceil(512) * 512;
    }
    Ok(entries)
}
