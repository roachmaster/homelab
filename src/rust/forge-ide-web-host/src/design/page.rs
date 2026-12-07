//! Shared portal document shell, page catalog, and stylesheet entry points.
use super::markup::escape;
use super::{
    agent_autonomy, characters, coding_agents, content_identity, dispatch, docs, feedback_loop,
    forge_providers, forge_workers, game_asset_pipeline, game_engine, game_physics, history, home,
    implementation, landing, mail, playtest, previous_chats, render, render_element, studio, text,
    wireframes, workspace, Attribute, Node, Tag,
};
use std::fmt::Write;

pub enum DesignPage {
    Home,
    Overview,
    Implementation,
    Characters,
    PreviousChats,
    Wireframes,
    Workspace,
    ForgeProviders,
    ChatHistory,
    ChatDispatch,
    Mail,
    GameStudio,
    GamePhysics,
    GameAssetPipeline,
    ForgeWorkers,
    ForgeWorkersPlaytest,
    ForgeWorkersStudio,
    CodingAgents,
    AgentUsage,
    AgentFeedback,
    AgentAutonomy,
    ContentIdentity,
    Playtest,
    Studio,
}

impl DesignPage {
    fn topic(&self) -> Option<&'static str> {
        match self {
            Self::Implementation
            | Self::ForgeProviders
            | Self::ForgeWorkers
            | Self::ForgeWorkersPlaytest
            | Self::ForgeWorkersStudio
            | Self::CodingAgents
            | Self::AgentUsage
            | Self::AgentFeedback
            | Self::ContentIdentity
            | Self::AgentAutonomy => Some("forge-foundations"),
            Self::PreviousChats | Self::ChatHistory | Self::ChatDispatch | Self::Mail => {
                Some("chat-and-mail")
            }
            Self::Characters | Self::GameStudio | Self::GamePhysics | Self::GameAssetPipeline => {
                Some("game-development")
            }
            Self::Wireframes | Self::Workspace => Some("wireframes-and-workspace"),
            _ => None,
        }
    }

    /// Render a complete document using the shared portal design shell.
    pub fn render(self) -> String {
        let (title, back_href, back_label, body) = match self {
            Self::Home => ("Forge portal · Forge IDE", "/", "Back to Forge", home::BODY),
            Self::Overview => ("Forge IDE design", "/", "Back to Forge", landing::BODY),
            Self::Characters => (
                "Scout character creation · Forge IDE",
                "/design#game-development",
                "Back to Design",
                characters::BODY,
            ),
            Self::Implementation => (
                "Current implementation · Forge IDE",
                "/design#forge-foundations",
                "Back to Design",
                implementation::BODY,
            ),
            Self::PreviousChats => (
                "Previous chats · Forge IDE",
                "/design#chat-and-mail",
                "Back to Design",
                previous_chats::BODY,
            ),
            Self::Wireframes => (
                "Wireframes · Forge IDE",
                "/design#wireframes-and-workspace",
                "Back to Design",
                wireframes::BODY,
            ),
            Self::Workspace => (
                "Workspace data flow · Forge IDE",
                "/design#wireframes-and-workspace",
                "Back to Design",
                workspace::BODY,
            ),
            Self::ForgeProviders => (
                "Forge plug-and-play · Forge IDE",
                "/design#forge-foundations",
                "Back to Design",
                forge_providers::BODY,
            ),
            Self::ChatHistory => (
                "Previous chats technical design · Forge IDE",
                "/design/previous-chats",
                "Back to Previous chats",
                history::BODY,
            ),
            Self::ChatDispatch => (
                "PostgreSQL event dispatch · Forge IDE",
                "/design",
                "Back to Design",
                dispatch::BODY,
            ),
            Self::Mail => (
                "Mail design · Forge IDE",
                "/design",
                "Back to Design",
                mail::BODY,
            ),
            Self::GameStudio => (
                "Extending Homelab with a Rust Game Engine · Forge IDE",
                "/design",
                "Back to Design",
                game_engine::BODY,
            ),
            Self::GamePhysics => (
                "Physics for the Forge Game Runtime · Forge IDE",
                "/design",
                "Back to Design",
                game_physics::BODY,
            ),
            Self::GameAssetPipeline => (
                "Asset Pipeline for the Forge Game Runtime · Forge IDE",
                "/design",
                "Back to Design",
                game_asset_pipeline::BODY,
            ),
            Self::ForgeWorkers => (
                "Forge worker and main-thread ownership · Forge IDE",
                "/design",
                "Back to Design",
                forge_workers::OWNERSHIP,
            ),
            Self::ForgeWorkersPlaytest => (
                "Playtest worker flow · Forge IDE",
                "/design/forge-workers",
                "Back to worker ownership",
                forge_workers::PLAYTEST,
            ),
            Self::ForgeWorkersStudio => (
                "Studio build worker flow · Forge IDE",
                "/design/forge-workers",
                "Back to worker ownership",
                forge_workers::STUDIO,
            ),
            Self::CodingAgents => (
                "Coding-agent dispatch · Forge IDE",
                "/design#forge-foundations",
                "Back to Design",
                coding_agents::DISPATCH,
            ),
            Self::AgentAutonomy => (
                "Autonomous agent workflow · Forge IDE",
                "/design#forge-foundations",
                "Back to Design",
                agent_autonomy::BODY,
            ),
            Self::AgentFeedback => (
                "Agent feedback and repair · Forge IDE",
                "/design#forge-foundations",
                "Back to Design",
                feedback_loop::BODY,
            ),
            Self::AgentUsage => (
                "Agent usage and token limits · Forge IDE",
                "/design#forge-foundations",
                "Back to Design",
                coding_agents::USAGE,
            ),
            Self::ContentIdentity => (
                "Source content and verification identity · Forge IDE",
                "/design#forge-foundations",
                "Back to Design",
                content_identity::BODY,
            ),
            Self::Playtest => (
                "Room One · Forge Playtest",
                "/design/game-studio",
                "Back to game engine design",
                playtest::BODY,
            ),
            Self::Studio => ("Forge Studio", "/", "Back to Forge", studio::BODY),
        };
        let mut output = String::from(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
        );
        let _ = write!(
            output,
            "<title>{}</title><link rel=\"stylesheet\" href=\"/design/style.css\">",
            escape(title),
        );
        output.push_str(match self {
            Self::Home => "<link rel=\"stylesheet\" href=\"/design/home.css\">",
            Self::Overview => "<link rel=\"stylesheet\" href=\"/design/index.css\">",
            Self::PreviousChats => "<script src=\"/design/previous-chats.js\" defer></script>",
            Self::Characters => "<link rel=\"stylesheet\" href=\"/design/characters.css\">",
            Self::GameStudio => "<link rel=\"stylesheet\" href=\"/design/game-studio.css\">",
            Self::Playtest => concat!(
                "<link rel=\"stylesheet\" href=\"/playtest/style.css\">",
                "<script src=\"/playtest/main.js\" defer></script>",
            ),
            Self::Studio => concat!(
                "<link rel=\"stylesheet\" href=\"/studio/style.css\">",
                "<script src=\"/studio/main.js\" defer></script>",
            ),
            _ => "<link rel=\"stylesheet\" href=\"/design/chat-history.css\">",
        });
        let is_docs = !matches!(self, Self::Home | Self::Playtest | Self::Studio);
        if is_docs {
            output.push_str("<link rel=\"stylesheet\" href=\"/design/docs.css\">");
        }
        let main = if matches!(self, Self::Overview) {
            "page-width docs-index"
        } else if is_docs {
            "page-width history-contract docs-reader"
        } else if matches!(self, Self::Home | Self::Playtest) {
            "page-width"
        } else {
            "page-width history-contract"
        };
        let body_class = if matches!(self, Self::Home) {
            "home-page"
        } else if is_docs {
            "docs-page"
        } else {
            ""
        };
        let _ = write!(
            output,
            "</head><body class=\"{body_class}\"><a class=\"skip-link\" href=\"#main\">Skip to content</a>\
             <header class=\"site-header\"><div class=\"page-width header-inner\">\
             <a class=\"wordmark return-link\" href=\"/home\"><span class=\"mark\" aria-hidden=\"true\">F</span> Forge IDE</a>",
        );
        if matches!(self, Self::Home) {
            render_element(
                Tag::A,
                &[
                    (Attribute::Class, "return-link home-github"),
                    (Attribute::Href, "https://github.com/roachmaster/homelab"),
                    (Attribute::AriaLabel, "GitHub"),
                ],
                &mut output,
                |out| {
                    out.push_str("GitHub ");
                    render_element(Tag::Span, &[(Attribute::AriaHidden, "true")], out, |out| {
                        out.push('↗')
                    });
                },
            );
        } else if !is_docs {
            let _ = write!(
                output,
                "<a class=\"return-link\" href=\"{}\"><span aria-hidden=\"true\">←</span> {}</a>",
                escape(back_href),
                escape(back_label)
            );
        }
        output.push_str("</div>");
        if is_docs {
            render(DOCS_GLOBAL_NAV, &mut output);
        }
        output.push_str("</header>");
        if is_docs {
            render_topics(self.topic(), &mut output);
        }
        let _ = write!(output, "<main id=\"main\" class=\"{main}\">");
        if is_docs && !matches!(self, Self::Overview) {
            render_element(
                Tag::Nav,
                &[
                    (Attribute::Class, "docs-breadcrumb"),
                    (Attribute::AriaLabel, "Breadcrumb"),
                ],
                &mut output,
                |out| {
                    render_element(Tag::A, &[(Attribute::Href, back_href)], out, |out| {
                        render_element(Tag::Span, &[(Attribute::AriaHidden, "true")], out, |out| {
                            out.push_str("← ")
                        });
                        out.push_str(&escape(back_label));
                    });
                },
            );
        }
        render(body, &mut output);
        output.push_str("</main></body></html>\n");
        output
    }
}

pub fn index_stylesheet() -> String {
    landing::stylesheet()
}

pub fn home_stylesheet() -> String {
    home::stylesheet()
}

const DOCS_GLOBAL_NAV: &[Node] = &[
    element!(Nav [Class = "page-width docs-global-nav", AriaLabel = "Forge views"];
        element!(A [Href = "/#agents"]; text("Agents")),
        element!(A [Href = "/#workbench"]; text("Workbench")),
        element!(A [Href = "/home"]; text("Home")),
        element!(A [Href = "/design", AriaCurrent = "page"]; text("Design")),
    ),
];

fn render_topics(active: Option<&str>, output: &mut String) {
    render_element(
        Tag::Nav,
        &[
            (Attribute::Class, "docs-topics"),
            (Attribute::AriaLabel, "Design topics"),
        ],
        output,
        |out| {
            for (id, label) in [
                ("forge-foundations", "Foundations"),
                ("chat-and-mail", "Chat & Mail"),
                ("game-development", "Game Dev"),
                ("wireframes-and-workspace", "Wireframes"),
            ] {
                let href = format!("/design#{id}");
                let mut attrs = vec![(Attribute::Href, href.as_str())];
                if active == Some(id) {
                    attrs.push((Attribute::AriaCurrent, "location"));
                }
                render_element(Tag::A, &attrs, out, |out| out.push_str(&escape(label)));
            }
        },
    );
}

pub fn docs_stylesheet() -> String {
    docs::stylesheet()
}

pub fn characters_stylesheet() -> String {
    characters::stylesheet()
}
