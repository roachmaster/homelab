use super::super::render::{
    render_markdown, render_markdown_file, MAX_MARKDOWN_FILE_BYTES, MAX_RENDERED_HTML_BYTES,
};

#[test]
fn blank_input_renders_nothing() {
    assert_eq!(render_markdown(""), None);
    assert_eq!(render_markdown("  \n\t\n"), None);
    assert_eq!(render_markdown_file("  \n\t\n"), Some(String::new()));
}

#[test]
fn file_preview_uses_separate_input_output_and_work_limits() {
    let text = "x".repeat(36 * 1024);
    assert!(render_markdown(&text).is_none());
    assert_eq!(
        render_markdown_file(&text).unwrap(),
        format!("<p>{text}</p>")
    );
    assert!(render_markdown_file(&"x".repeat(MAX_MARKDOWN_FILE_BYTES + 1)).is_none());
    assert!(render_markdown_file(&"&".repeat(MAX_MARKDOWN_FILE_BYTES)).is_none());
    assert!(render_markdown_file(&"[".repeat(MAX_MARKDOWN_FILE_BYTES)).is_none());
}

#[test]
fn plain_paragraph_is_escaped() {
    assert_eq!(
        render_markdown("Reply <img src=x onerror=alert(1)>").as_deref(),
        Some("<p>Reply &lt;img src=x onerror=alert(1)&gt;</p>")
    );
    assert_eq!(
        render_markdown("Tom & Jerry \"quoted\"").as_deref(),
        Some("<p>Tom &amp; Jerry &quot;quoted&quot;</p>")
    );
}

#[test]
fn headings_and_paragraphs() {
    assert_eq!(
        render_markdown("## Human Metapneumovirus\n\nA single-stranded virus.").as_deref(),
        Some("<h2>Human Metapneumovirus</h2><p>A single-stranded virus.</p>")
    );
    assert_eq!(
        render_markdown("# Title #\n\nBody").as_deref(),
        Some("<h1>Title</h1><p>Body</p>")
    );
    assert_eq!(
        render_markdown("## C#\n\n## C# ###\n\n## Title\\#").as_deref(),
        Some("<h2>C#</h2><h2>C#</h2><h2>Title#</h2>")
    );
}

#[test]
fn inline_emphasis_and_code() {
    assert_eq!(
        render_markdown("**bold** and *italic* and `code` and ***both***").as_deref(),
        Some("<p><strong>bold</strong> and <em>italic</em> and <code>code</code> and <strong><em>both</em></strong></p>")
    );
    assert_eq!(
        render_markdown("snake_case stays literal, __bold__ works").as_deref(),
        Some("<p>snake_case stays literal, <strong>bold</strong> works</p>")
    );
    assert_eq!(
        render_markdown("unmatched **stars stay literal").as_deref(),
        Some("<p>unmatched **stars stay literal</p>")
    );
    assert_eq!(
        render_markdown("2 * 3 * 4 and 2 ** 3 ** 4; *valid* emphasis").as_deref(),
        Some("<p>2 * 3 * 4 and 2 ** 3 ** 4; <em>valid</em> emphasis</p>")
    );
}

#[test]
fn code_spans_do_not_parse_markdown() {
    assert_eq!(
        render_markdown("Use `**not bold**` here").as_deref(),
        Some("<p>Use <code>**not bold**</code> here</p>")
    );
    assert_eq!(
        render_markdown("Reply `<img src=x onerror=alert(1)>`").as_deref(),
        Some("<p>Reply <code>&lt;img src=x onerror=alert(1)&gt;</code></p>")
    );
    assert_eq!(
        render_markdown("`` `tick` inside ``").as_deref(),
        Some("<p><code> `tick` inside </code></p>")
    );
}

#[test]
fn links_allow_http_only() {
    assert_eq!(
        render_markdown("[Forge](https://example.com/a?b=1&c=2)").as_deref(),
        Some("<p><a href=\"https://example.com/a?b=1&amp;c=2\" target=\"_blank\" rel=\"noopener noreferrer\">Forge</a></p>")
    );
    assert_eq!(
        render_markdown("[click](javascript:alert(1))").as_deref(),
        Some("<p>click</p>")
    );
    assert_eq!(
        render_markdown("[text](not a url)").as_deref(),
        Some("<p>[text](not a url)</p>")
    );
}

#[test]
fn images_render_as_fixed_elements_for_safe_urls() {
    assert_eq!(
        render_markdown("![alt text](https://example.com/x.png)").as_deref(),
        Some("<p><img src=\"https://example.com/x.png\" alt=\"alt text\"></p>")
    );
    // Unsafe schemes, data URIs and relative URLs fall back to alt text.
    assert_eq!(
        render_markdown("![alt](javascript:alert(1))").as_deref(),
        Some("<p>alt</p>")
    );
    assert_eq!(
        render_markdown("![alt](/relative/path.png)").as_deref(),
        Some("<p>alt</p>")
    );
    assert_eq!(
        render_markdown("![alt](data:image/png;base64,AAAA)").as_deref(),
        Some("<p>alt</p>")
    );
    // Alt text is plain escaped text: quotes and markup cannot break out
    // of the attribute or become elements.
    assert_eq!(
        render_markdown("![a\"b<c](https://example.com/x.png)").as_deref(),
        Some("<p><img src=\"https://example.com/x.png\" alt=\"a&quot;b&lt;c\"></p>")
    );
    assert_eq!(
        render_markdown("![**bold**](https://example.com/x.png)").as_deref(),
        Some("<p><img src=\"https://example.com/x.png\" alt=\"**bold**\"></p>")
    );
    // Unterminated image syntax renders literally.
    assert_eq!(
        render_markdown("![alt](https://example.com/x.png").as_deref(),
        Some("<p>![alt](https://example.com/x.png</p>")
    );
}

#[test]
fn autolinks_allow_http_only() {
    assert_eq!(
        render_markdown("See <https://example.com> now").as_deref(),
        Some("<p>See <a href=\"https://example.com\" target=\"_blank\" rel=\"noopener noreferrer\">https://example.com</a> now</p>")
    );
    assert_eq!(
        render_markdown("a <script> tag").as_deref(),
        Some("<p>a &lt;script&gt; tag</p>")
    );
}

#[test]
fn fenced_code_block() {
    assert_eq!(
        render_markdown("```rust\nlet x = 1 < 2;\n```").as_deref(),
        Some("<pre><code>let x = 1 &lt; 2;</code></pre>")
    );
}

#[test]
fn lists_and_blockquote_and_rule() {
    assert_eq!(
        render_markdown("- one\n- two\n\n1. first\n2. second").as_deref(),
        Some("<ul><li>one</li><li>two</li></ul><ol><li>first</li><li>second</li></ol>")
    );
    assert_eq!(
        render_markdown("> quoted **text**").as_deref(),
        Some("<blockquote><p>quoted <strong>text</strong></p></blockquote>")
    );
    assert_eq!(
        render_markdown("Above\n\n---\n\nBelow").as_deref(),
        Some("<p>Above</p><hr><p>Below</p>")
    );
}

#[test]
fn gfm_table_with_inline_markup() {
    assert_eq!(
        render_markdown("| Topic | Key Points |\n|-------|------------|\n| **What it is** | A virus |\n| Spread | Airborne |").as_deref(),
        Some("<table><thead><tr><th>Topic</th><th>Key Points</th></tr></thead><tbody><tr><td><strong>What it is</strong></td><td>A virus</td></tr><tr><td>Spread</td><td>Airborne</td></tr></tbody></table>")
    );
    assert_eq!(
        render_markdown("Topic | Key\n--- | ---\nA | B").as_deref(),
        Some("<table><thead><tr><th>Topic</th><th>Key</th></tr></thead><tbody><tr><td>A</td><td>B</td></tr></tbody></table>")
    );
}

#[test]
fn hard_breaks_and_escapes() {
    assert_eq!(
        render_markdown("line one  \nline two").as_deref(),
        Some("<p>line one<br>line two</p>")
    );
    assert_eq!(
        render_markdown("a \\*star\\* and \\| pipe").as_deref(),
        Some("<p>a *star* and | pipe</p>")
    );
}

#[test]
fn oversized_rendering_returns_none() {
    let input = "<".repeat(MAX_RENDERED_HTML_BYTES);
    assert_eq!(render_markdown(&input), None);
}

#[test]
fn full_reply_like_the_screenshot() {
    let input = "## Human Metapneumovirus (hMPV)\n\n| Topic | Key Points |\n|-------|------------|\n| **What it is** | A single-stranded RNA virus |\n\nIt spreads through *close contact*.";
    assert_eq!(
        render_markdown(input).as_deref(),
        Some("<h2>Human Metapneumovirus (hMPV)</h2><table><thead><tr><th>Topic</th><th>Key Points</th></tr></thead><tbody><tr><td><strong>What it is</strong></td><td>A single-stranded RNA virus</td></tr></tbody></table><p>It spreads through <em>close contact</em>.</p>")
    );
}
