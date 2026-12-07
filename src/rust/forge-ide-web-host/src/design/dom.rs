//! Static HTML node primitives and renderer for build-time portal pages.
use super::game_engine;
use super::markup::escape;
use std::fmt::Write;

macro_rules! html_names {
    ($kind:ident { $($variant:ident => $literal:literal),+ $(,)? }) => {
        #[derive(Clone, Copy)]
        pub(super) enum $kind { $($variant),+ }

        impl $kind {
            fn name(self) -> &'static str {
                match self { $(Self::$variant => $literal),+ }
            }
        }
    };
}

html_names!(Tag {
    A => "a", Article => "article", Aside => "aside", Button => "button", Canvas => "canvas", Code => "code",
    Dd => "dd", Details => "details", Dialog => "dialog", Div => "div",
    Dl => "dl", Dt => "dt", Figcaption => "figcaption", Figure => "figure",
    Footer => "footer", Form => "form", H1 => "h1", H2 => "h2", H3 => "h3", H4 => "h4",
    Img => "img", Input => "input", Label => "label", Li => "li", Nav => "nav",
    Ol => "ol", P => "p", Path => "path", Pre => "pre", Section => "section", Select => "select", Small => "small", Svg => "svg",
    Span => "span", Strong => "strong", Summary => "summary", Table => "table", Tbody => "tbody", Td => "td", Th => "th", Thead => "thead", Tr => "tr", Textarea => "textarea", Ul => "ul",
});

html_names!(Attribute {
    Accept => "accept", Alt => "alt", AriaAtomic => "aria-atomic", AriaCurrent => "aria-current",
    AriaDescribedby => "aria-describedby", AriaHidden => "aria-hidden", AriaLabel => "aria-label",
    AriaLabelledby => "aria-labelledby", AriaLive => "aria-live", AriaPressed => "aria-pressed",
    Autocomplete => "autocomplete", Autofocus => "autofocus",
    Class => "class", DataHistoryDismiss => "data-history-dismiss",
    DataPreviewChat => "data-preview-chat", DataRole => "data-role",
    DataPlaytestAction => "data-playtest-action",
    DataPlaytestTraceChannel => "data-playtest-trace-channel", Disabled => "disabled",
    D => "d", Fill => "fill", Focusable => "focusable", For => "for", Height => "height", Hidden => "hidden", Href => "href",
    Id => "id", Loading => "loading", Maxlength => "maxlength", Method => "method", Open => "open",
    Required => "required", Role => "role", Rows => "rows",
    Src => "src", Stroke => "stroke", StrokeLinecap => "stroke-linecap", StrokeLinejoin => "stroke-linejoin", StrokeWidth => "stroke-width",
    Tabindex => "tabindex", Type => "type", ViewBox => "viewBox", Width => "width",
});

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Terminal,
    Studio,
    Playtest,
}

pub(super) enum Node {
    Text(&'static str),
    Element(Tag, &'static [(Attribute, &'static str)], &'static [Node]),
    GameEngineReport,
    Markdown(&'static str),
    Icon(Icon),
}

pub(super) const fn text(value: &'static str) -> Node {
    Node::Text(value)
}

macro_rules! element {
    ($tag:ident $([$($key:ident = $value:literal),* $(,)?])? $(; $($child:expr),* $(,)?)?) => {
        Node::Element(Tag::$tag, &[$($( (Attribute::$key, $value) ),*)?], &[$($($child),*)?])
    };
}

pub(super) fn render(nodes: &[Node], output: &mut String) {
    for node in nodes {
        match node {
            Node::Text(value) => output.push_str(&escape(value)),
            Node::Element(tag, attributes, children) => {
                render_element(*tag, attributes, output, |out| render(children, out));
            }
            Node::GameEngineReport => game_engine::render_report(output),
            Node::Markdown(source) => render_element(
                Tag::Article,
                &[(Attribute::Class, "implementation-report")],
                output,
                |out| game_engine::render_prose(source, out),
            ),
            Node::Icon(icon) => render_icon(*icon, output),
        }
    }
}

fn render_icon(icon: Icon, output: &mut String) {
    let paths: &[&str] = match icon {
        Icon::Terminal => &[
            "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z",
            "m7 9 3 3-3 3M13 15h4",
        ],
        Icon::Studio => &["m12 3 9 5-9 5-9-5 9-5Z", "m3 12 9 5 9-5M3 16l9 5 9-5"],
        Icon::Playtest => &[
            "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z",
            "m10 8 6 4-6 4V8Z",
        ],
    };
    render_element(
        Tag::Svg,
        &[
            (Attribute::ViewBox, "0 0 24 24"),
            (Attribute::Width, "20"),
            (Attribute::Height, "20"),
            (Attribute::AriaHidden, "true"),
            (Attribute::Focusable, "false"),
            (Attribute::Fill, "none"),
            (Attribute::Stroke, "currentColor"),
            (Attribute::StrokeWidth, "1.6"),
            (Attribute::StrokeLinecap, "round"),
            (Attribute::StrokeLinejoin, "round"),
        ],
        output,
        |out| {
            for path in paths {
                render_element(Tag::Path, &[(Attribute::D, path)], out, |_| {});
            }
        },
    );
}

pub(super) fn render_element(
    tag: Tag,
    attributes: &[(Attribute, &str)],
    output: &mut String,
    body: impl FnOnce(&mut String),
) {
    let name = tag.name();
    let _ = write!(output, "<{name}");
    for (attribute, value) in attributes {
        let _ = write!(output, " {}=\"{}\"", attribute.name(), escape(value));
    }
    output.push('>');
    if !matches!(tag, Tag::Img | Tag::Input) {
        body(output);
        let _ = write!(output, "</{name}>");
    }
}
