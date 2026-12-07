use super::{error::SyntaxError, model::source_span};
use proc_macro2::{TokenStream, TokenTree};

/// Hard pre-parse token-tree ceiling, including groups and tokens in bodies.
/// Tokenization itself occurs first and is still bounded only by caller bytes.
pub const MAX_SOURCE_TOKENS: usize = 65_536;

// Like syn's file entry point, ignore a BOM and a genuine shebang, but not an
// inner attribute (including leading Rust whitespace/comments after `#!`).
// This handles only the file prefix; token nesting uses the actual lexer.
fn file_content(source: &str) -> &str {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if let Some(after_bang) = source.strip_prefix("#!") {
        if !skip_header_trivia(after_bang).starts_with('[') {
            return source
                .find('\n')
                .map(|index| &source[index..])
                .unwrap_or("");
        }
    }
    source
}

fn skip_header_trivia(mut text: &str) -> &str {
    loop {
        text = text.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '\u{200e}' | '\u{200f}')
        });
        let ordinary_line = text.starts_with("//")
            && !text.starts_with("//!")
            && (!text.starts_with("///") || text.starts_with("////"));
        if ordinary_line {
            match text.find('\n') {
                Some(index) => {
                    text = &text[index + 1..];
                    continue;
                }
                None => return "",
            }
        }
        let ordinary_block = text.starts_with("/**/")
            || (text.starts_with("/*")
                && !text.starts_with("/*!")
                && (!text.starts_with("/**") || text.starts_with("/***")));
        if !ordinary_block {
            return text;
        }
        let bytes = text.as_bytes();
        let mut cursor = 2;
        let mut depth = 1;
        while cursor + 1 < bytes.len() {
            match (bytes[cursor], bytes[cursor + 1]) {
                (b'/', b'*') => {
                    depth += 1;
                    cursor += 2;
                }
                (b'*', b'/') => {
                    depth -= 1;
                    cursor += 2;
                    if depth == 0 {
                        break;
                    }
                }
                _ => cursor += 1,
            }
        }
        if depth != 0 {
            return text;
        }
        text = &text[cursor..];
    }
}

pub(crate) fn preflight(source: &str, max_depth: usize) -> Result<TokenStream, SyntaxError> {
    // Pinned proc-macro2 1.0.107 uses explicit stacks for fallback tokenization
    // and TokenStream drop. Outside a procedural macro these are the normal paths.
    let tokens = file_content(source)
        .parse::<TokenStream>()
        .map_err(|error| SyntaxError::Parse {
            message: error.to_string(),
            span: source_span(error.span()),
        })?;
    let mut stack = vec![(tokens.clone().into_iter(), 0usize)];
    let mut count = 0;
    while let Some((iterator, depth)) = stack.last_mut() {
        let Some(token) = iterator.next() else {
            stack.pop();
            continue;
        };
        if count == MAX_SOURCE_TOKENS {
            return Err(SyntaxError::TokenLimit {
                limit: MAX_SOURCE_TOKENS,
                span: source_span(token.span()),
            });
        }
        count += 1;
        if let TokenTree::Group(group) = token {
            let next_depth = *depth + 1;
            if next_depth > max_depth {
                return Err(SyntaxError::TokenDepthLimit {
                    limit: max_depth,
                    span: source_span(group.span()),
                });
            }
            stack.push((group.stream().into_iter(), next_depth));
        }
    }
    Ok(tokens)
}
