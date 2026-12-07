use crate::ports::DocError;

/// Pure SVG safety validation matching `render.py:validate_svg`.
///
/// Rejects non-SVG roots, `<script>` or `<foreignObject>` elements, `on*` event handler
/// attributes, external non-`#` `href` attributes, and leaked `file:///` URLs.
pub fn validate_svg_bytes(bytes: &[u8], file_label: &str) -> Result<(), DocError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| DocError::Validation(format!("Invalid UTF-8 in {file_label}")))?;
    if text.contains("file:///") {
        return Err(DocError::Validation(format!(
            "Local filesystem URL leaked into {file_label}"
        )));
    }

    let mut pos = 0;
    let len = text.len();
    let mut saw_root = false;

    while let Some(rel_lt) = text[pos..].find('<') {
        let start = pos + rel_lt;
        let rest = &text[start + 1..];
        if rest.starts_with("!--") {
            let end = rest
                .find("-->")
                .ok_or_else(|| DocError::Validation(format!("Unclosed comment in {file_label}")))?;
            pos = start + 1 + end + 3;
            continue;
        }
        if rest.starts_with("![CDATA[") {
            let end = rest
                .find("]]>")
                .ok_or_else(|| DocError::Validation(format!("Unclosed CDATA in {file_label}")))?;
            pos = start + 1 + end + 3;
            continue;
        }
        if rest.starts_with('?') {
            let end = rest
                .find("?>")
                .ok_or_else(|| DocError::Validation(format!("Unclosed PI in {file_label}")))?;
            pos = start + 1 + end + 2;
            continue;
        }
        if rest.starts_with('!') {
            let end = rest
                .find('>')
                .ok_or_else(|| DocError::Validation(format!("Unclosed decl in {file_label}")))?;
            pos = start + 1 + end + 1;
            continue;
        }
        if rest.starts_with('/') {
            let end = rest
                .find('>')
                .ok_or_else(|| DocError::Validation(format!("Unclosed end tag in {file_label}")))?;
            pos = start + 1 + end + 1;
            continue;
        }

        let (tag_raw, attrs, after_gt) = parse_open_tag(text, start, file_label)?;
        let local_name = tag_raw.rsplit(':').next().unwrap_or(tag_raw);

        if !saw_root {
            saw_root = true;
            let has_svg_ns = attrs.iter().any(|(k, v)| {
                (*k == "xmlns" || k.starts_with("xmlns:")) && v == "http://www.w3.org/2000/svg"
            });
            if local_name != "svg" || !has_svg_ns {
                return Err(DocError::Validation(format!("Not SVG: {file_label}")));
            }
        }

        if local_name.eq_ignore_ascii_case("script")
            || local_name.eq_ignore_ascii_case("foreignObject")
        {
            return Err(DocError::Validation(format!(
                "Unexpected active/HTML content in {file_label}"
            )));
        }

        for (key, value) in &attrs {
            let key_local = key.rsplit(':').next().unwrap_or(key);
            if key.to_ascii_lowercase().starts_with("on")
                || key_local.to_ascii_lowercase().starts_with("on")
            {
                return Err(DocError::Validation(format!(
                    "Unexpected event handler in {file_label}"
                )));
            }
            if key_local == "href" && !value.starts_with('#') {
                return Err(DocError::Validation(format!(
                    "Unexpected external reference in {file_label}"
                )));
            }
        }

        pos = after_gt;
    }

    if !saw_root || pos > len {
        return Err(DocError::Validation(format!("Not SVG: {file_label}")));
    }
    Ok(())
}

type OpenTag<'a> = (&'a str, Vec<(&'a str, String)>, usize);

fn parse_open_tag<'a>(
    text: &'a str,
    lt_pos: usize,
    file_label: &str,
) -> Result<OpenTag<'a>, DocError> {
    let bytes = text.as_bytes();
    let mut i = lt_pos + 1;
    let name_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    if i == name_start {
        return Err(DocError::Validation(format!(
            "Malformed tag in {file_label}"
        )));
    }
    let tag_name = &text[name_start..i];
    let mut attrs = Vec::new();

    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(DocError::Validation(format!(
                "Unclosed tag in {file_label}"
            )));
        }
        if bytes[i] == b'/' {
            i += 1;
            if i < bytes.len() && bytes[i] == b'>' {
                return Ok((tag_name, attrs, i + 1));
            }
            return Err(DocError::Validation(format!(
                "Malformed self-closing tag in {file_label}"
            )));
        }
        if bytes[i] == b'>' {
            return Ok((tag_name, attrs, i + 1));
        }

        let k_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let key = &text[k_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return Err(DocError::Validation(format!(
                "Malformed attribute {key} in {file_label}"
            )));
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(DocError::Validation(format!(
                "Unquoted attribute {key} in {file_label}"
            )));
        }
        let quote = bytes[i];
        i += 1;
        let v_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(DocError::Validation(format!(
                "Unterminated attribute {key} in {file_label}"
            )));
        }
        let value = text[v_start..i].to_string();
        i += 1;
        attrs.push((key, value));
    }
}

#[cfg(test)]
#[path = "../mermaid_test.rs"]
mod tests;
