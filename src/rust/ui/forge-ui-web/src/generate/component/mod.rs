//! Typed reusable component declarations. No raw markup, stylesheet or script variant.

mod validate;

pub(crate) use validate::{is_valid_route, key};

/// A pane's position is presentation, not application navigation or selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanePosition {
    Leading,
    Main,
    Trailing,
    Bottom,
}

impl PanePosition {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Leading => "leading",
            Self::Main => "main",
            Self::Trailing => "trailing",
            Self::Bottom => "bottom",
        }
    }
}

/// Declarative text hierarchy; the generator chooses semantic HTML.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle {
    Body,
    Caption,
    Context,
    Heading,
}

/// Emphasis is authored independently of action semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonEmphasis {
    Standard,
    Primary,
}

/// Presentation references for a list that opens an exclusive detail view.
/// Accepted list context and selection remain owned by the Rust model.
#[derive(Clone, Debug)]
pub struct ListDetailNavigation {
    pub detail: String,
    pub detail_focus: String,
    pub scroll_owner: String,
}

/// A validated same-origin route served by the host application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteRoute {
    href: String,
}

impl SiteRoute {
    pub fn new(href: impl Into<String>) -> Self {
        Self { href: href.into() }
    }

    pub fn href(&self) -> &str {
        &self.href
    }
}

impl From<&str> for SiteRoute {
    fn from(href: &str) -> Self {
        Self::new(href)
    }
}

impl From<String> for SiteRoute {
    fn from(href: String) -> Self {
        Self { href }
    }
}

#[derive(Clone, Debug)]
pub enum Component {
    /// Document identity linking to a same-origin route in the current tab.
    BrandLink {
        id: String,
        label: String,
        document: SiteRoute,
    },
    /// Protected text projected next to the document title.
    BrandContext {
        id: String,
    },
    /// Protected application controls projected into the document header.
    HeaderActions {
        id: String,
        children: Vec<Component>,
    },
    /// Presentation-only confirmation dialog shown before reloading with unsaved work.
    LeaveDialog {
        id: String,
        title: String,
        description: String,
        stay_label: String,
        confirm_label: String,
    },
    /// Native keyboard-accessible progressive disclosure; presentation only.
    Disclosure {
        id: String,
        title: String,
        children: Vec<Component>,
    },
    Screen {
        id: String,
        title: String,
        protected: bool,
        children: Vec<Component>,
    },
    Panel {
        id: String,
        title: String,
        children: Vec<Component>,
    },
    Region {
        id: String,
        children: Vec<Component>,
    },
    Dialog {
        id: String,
        title: String,
        close_action: String,
        initial_focus: String,
        children: Vec<Component>,
    },
    /// Presentation-only native dialog; it does not dispatch an application event.
    Sheet {
        id: String,
        title: String,
        initial_focus: String,
        children: Vec<Component>,
    },
    SheetTrigger {
        id: String,
        label: String,
        target: String,
        glyph: Option<char>,
    },
    Toolbar(Vec<Component>),
    CompactToolbar {
        id: String,
        label: String,
        children: Vec<Component>,
    },
    Navigation {
        id: String,
        title: String,
        children: Vec<Component>,
    },
    /// A protected same-tab route link inside ordinary content.
    DocumentLink {
        id: String,
        label: String,
        document: SiteRoute,
    },
    /// Open a same-origin route in the current tab from navigation.
    NavigationLink {
        id: String,
        label: String,
        document: SiteRoute,
    },
    ReadingColumn(Vec<Component>),
    ReaderLayout(Vec<Component>),
    Transcript {
        id: String,
        label: String,
        user_label: String,
        assistant_label: String,
        empty_message: String,
    },
    TextField {
        id: String,
        label: String,
        action: String,
    },
    /// Native boolean input; the application owns its accepted value.
    Checkbox {
        id: String,
        label: String,
        action: String,
    },
    TextArea {
        id: String,
        label: String,
        action: String,
        placeholder: Option<String>,
        active_editor: bool,
    },
    Row(Vec<Component>),
    Workspace(Vec<Component>),
    PaneLayout {
        id: String,
        /// Keep the two secondary tools mutually exclusive; main/leading remain independent.
        single_secondary: bool,
        /// Put layout options in a header-triggered sheet.
        header_options: bool,
        children: Vec<Component>,
    },
    /// Optional declarations placed next to a pane layout's built-in view options.
    LayoutControls(Vec<Component>),
    /// An optional button adjacent to the pane navigation, outside its landmark.
    PaneAction(Box<Component>),
    Pane {
        id: String,
        title: String,
        position: PanePosition,
        min: u16,
        initial: u16,
        max: u16,
        children: Vec<Component>,
    },
    PaneFooter {
        id: String,
        children: Vec<Component>,
    },
    Text {
        id: String,
        text: String,
        live: bool,
        style: TextStyle,
    },
    Badge {
        id: String,
        label: String,
    },
    MetricCards {
        id: String,
        label: String,
    },
    Timeline {
        id: String,
        label: String,
    },
    FlowDiagram {
        id: String,
        label: String,
    },
    Select {
        id: String,
        label: String,
        action: String,
    },
    Button {
        id: String,
        label: String,
        action: String,
        emphasis: ButtonEmphasis,
        check_input: Option<String>,
        controls: Option<String>,
        uuid_field: Option<String>,
        enter_editor: bool,
    },
    /// A button whose visual glyph is decorative and whose label names the action.
    IconButton {
        id: String,
        label: String,
        action: String,
        emphasis: ButtonEmphasis,
        glyph: char,
        check_input: Option<String>,
        uuid_field: Option<String>,
    },
    DateInput {
        id: String,
        label: String,
        action: String,
    },
    Filter {
        id: String,
        label: String,
        action: String,
        placeholder: Option<String>,
    },
    Reload {
        id: String,
        label: String,
    },
    PairForm {
        id: String,
        label: String,
        action: String,
    },
    Tree {
        id: String,
        label: String,
        stacked: bool,
        navigation: Option<ListDetailNavigation>,
    },
    /// Read-only, bounded source window supplied by the accepted model view.
    Source {
        id: String,
        label: String,
    },
    Diff {
        id: String,
        label: String,
    },
    SourceWrap {
        id: String,
        label: String,
        target: String,
    },
    /// Optional raw and Markdown presentations around one read-only source view.
    SourceFormats {
        prefix: String,
        empty_message: String,
        unavailable_message: String,
        children: Vec<Component>,
    },
    /// Presentation-only route to a declared pane; no application event.
    PaneLink {
        id: String,
        label: String,
        target: String,
    },
    /// A narrow-layout pane link rendered before the pane heading.
    PaneHeaderLink {
        id: String,
        label: String,
        target: String,
        glyph: char,
    },
    Details {
        id: String,
    },
    Facts {
        id: String,
    },
}

/// Component structure, not a string-template macro. Every text value is escaped.
#[macro_export]
macro_rules! component {
    (brand_link $id:expr, $label:expr, $route:expr) => {
        $crate::generate::Component::BrandLink {
            id: $id.into(),
            label: $label.into(),
            document: $crate::generate::SiteRoute::from($route),
        }
    };
    (header_actions $id:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::HeaderActions {
            id: $id.into(),
            children: vec![$($child),*],
        }
    };
    (brand_context $id:expr) => {
        $crate::generate::Component::BrandContext { id: $id.into() }
    };
    (leave_dialog $id:expr, $title:expr, $description:expr, $stay:expr, $confirm:expr) => {
        $crate::generate::Component::LeaveDialog {
            id: $id.into(),
            title: $title.into(),
            description: $description.into(),
            stay_label: $stay.into(),
            confirm_label: $confirm.into(),
        }
    };
    (screen $id:expr, $title:expr, $protected:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Screen {
            id: $id.into(),
            title: $title.into(),
            protected: $protected,
            children: vec![$($child),*],
        }
    };
    (disclosure $id:expr, $title:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Disclosure {
            id: $id.into(),
            title: $title.into(),
            children: vec![$($child),*],
        }
    };
    (panel $id:expr, $title:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Panel {
            id: $id.into(),
            title: $title.into(),
            children: vec![$($child),*],
        }
    };
    (region $id:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Region {
            id: $id.into(),
            children: vec![$($child),*],
        }
    };
    (sheet $id:expr, $title:expr, $focus:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Sheet {
            id: $id.into(),
            title: $title.into(),
            initial_focus: $focus.into(),
            children: vec![$($child),*],
        }
    };
    (sheet_trigger $id:expr, $label:expr, $target:expr) => {
        $crate::generate::Component::SheetTrigger {
            id: $id.into(),
            label: $label.into(),
            target: $target.into(),
            glyph: None,
        }
    };
    (sheet_icon $id:expr, $label:expr, $target:expr, $glyph:expr) => {
        $crate::generate::Component::SheetTrigger {
            id: $id.into(),
            label: $label.into(),
            target: $target.into(),
            glyph: Some($glyph),
        }
    };
    (dialog $id:expr, $title:expr, $close:expr, $focus:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Dialog {
            id: $id.into(),
            title: $title.into(),
            close_action: $close.into(),
            initial_focus: $focus.into(),
            children: vec![$($child),*],
        }
    };
    (navigation $id:expr, $title:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Navigation {
            id: $id.into(),
            title: $title.into(),
            children: vec![$($child),*],
        }
    };
    (document_link $id:expr, $label:expr, $route:expr) => {
        $crate::generate::Component::DocumentLink {
            id: $id.into(),
            label: $label.into(),
            document: $crate::generate::SiteRoute::from($route),
        }
    };
    (navigation_link $id:expr, $label:expr, $route:expr) => {
        $crate::generate::Component::NavigationLink {
            id: $id.into(),
            label: $label.into(),
            document: $crate::generate::SiteRoute::from($route),
        }
    };
    (reader_layout [$sidebar:expr, $body:expr $(,)?]) => {
        $crate::generate::Component::ReaderLayout(vec![$sidebar, $body])
    };
    (reading_column [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::ReadingColumn(vec![$($child),*])
    };
    (transcript $id:expr, $label:expr) => {
        $crate::component!(
            transcript $id,
            $label,
            "You",
            "Forge",
            "Send a message to start this conversation."
        )
    };
    (transcript $id:expr, $label:expr, $user:expr, $assistant:expr, $empty:expr) => {
        $crate::generate::Component::Transcript {
            id: $id.into(),
            label: $label.into(),
            user_label: $user.into(),
            assistant_label: $assistant.into(),
            empty_message: $empty.into(),
        }
    };
    (text_field $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::TextField {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
        }
    };
    (checkbox $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::Checkbox {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
        }
    };
    (textarea $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::TextArea {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            placeholder: None,
            active_editor: false,
        }
    };
    (textarea $id:expr, $label:expr, $action:expr, $placeholder:expr) => {
        $crate::generate::Component::TextArea {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            placeholder: Some($placeholder.into()),
            active_editor: false,
        }
    };
    (editor_textarea $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::TextArea {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            placeholder: None,
            active_editor: true,
        }
    };
    (toolbar [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Toolbar(vec![$($child),*])
    };
    (compact_toolbar $id:expr, $label:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::CompactToolbar {
            id: $id.into(),
            label: $label.into(),
            children: vec![$($child),*],
        }
    };
    (row [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Row(vec![$($child),*])
    };
    (workspace [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Workspace(vec![$($child),*])
    };
    (layout $id:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::PaneLayout {
            id: $id.into(),
            single_secondary: false,
            header_options: false,
            children: vec![$($child),*],
        }
    };
    (focused_layout $id:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::PaneLayout {
            id: $id.into(),
            single_secondary: true,
            header_options: false,
            children: vec![$($child),*],
        }
    };
    (compact_layout $id:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::PaneLayout {
            id: $id.into(),
            single_secondary: true,
            header_options: true,
            children: vec![$($child),*],
        }
    };
    (layout_controls [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::LayoutControls(vec![$($child),*])
    };
    (pane_action $button:expr) => {
        $crate::generate::Component::PaneAction(Box::new($button))
    };
    (pane $id:expr, $title:expr, $position:ident, $min:expr, $initial:expr, $max:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::Pane {
            id: $id.into(),
            title: $title.into(),
            position: $crate::generate::PanePosition::$position,
            min: $min,
            initial: $initial,
            max: $max,
            children: vec![$($child),*],
        }
    };
    (pane_footer $id:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::PaneFooter {
            id: $id.into(),
            children: vec![$($child),*],
        }
    };
    (text $id:expr, $text:expr) => {
        $crate::generate::Component::Text {
            id: $id.into(),
            text: $text.into(),
            live: false,
            style: $crate::generate::TextStyle::Body,
        }
    };
    (badge $id:expr, $label:expr) => {
        $crate::generate::Component::Badge {
            id: $id.into(),
            label: $label.into(),
        }
    };
    (metric_cards $id:expr, $label:expr) => {
        $crate::generate::Component::MetricCards {
            id: $id.into(),
            label: $label.into(),
        }
    };
    (timeline $id:expr, $label:expr) => {
        $crate::generate::Component::Timeline {
            id: $id.into(),
            label: $label.into(),
        }
    };
    (flow_diagram $id:expr, $label:expr) => {
        $crate::generate::Component::FlowDiagram {
            id: $id.into(),
            label: $label.into(),
        }
    };
    (caption $id:expr, $text:expr) => {
        $crate::generate::Component::Text {
            id: $id.into(),
            text: $text.into(),
            live: false,
            style: $crate::generate::TextStyle::Caption,
        }
    };
    (context $id:expr, $text:expr) => {
        $crate::generate::Component::Text {
            id: $id.into(),
            text: $text.into(),
            live: false,
            style: $crate::generate::TextStyle::Context,
        }
    };
    (heading $id:expr, $text:expr) => {
        $crate::generate::Component::Text {
            id: $id.into(),
            text: $text.into(),
            live: false,
            style: $crate::generate::TextStyle::Heading,
        }
    };
    (status $id:expr, $text:expr) => {
        $crate::generate::Component::Text {
            id: $id.into(),
            text: $text.into(),
            live: true,
            style: $crate::generate::TextStyle::Body,
        }
    };
    (select $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::Select {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
        }
    };
    (button $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::Button {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Standard,
            check_input: None,
            controls: None,
            uuid_field: None,
            enter_editor: false,
        }
    };
    (editor_trigger $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::Button {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Standard,
            check_input: None,
            controls: None,
            uuid_field: None,
            enter_editor: true,
        }
    };
    (primary $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::Button {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Primary,
            check_input: None,
            controls: None,
            uuid_field: None,
            enter_editor: false,
        }
    };
    (primary_icon $id:expr, $label:expr, $action:expr, $glyph:expr) => {
        $crate::generate::Component::IconButton {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Primary,
            glyph: $glyph,
            check_input: None,
            uuid_field: None,
        }
    };
    (uuid_icon $id:expr, $label:expr, $action:expr, $input:expr, $uuid_field:expr, $glyph:expr) => {
        $crate::generate::Component::IconButton {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Primary,
            glyph: $glyph,
            check_input: Some($input.into()),
            uuid_field: Some($uuid_field.into()),
        }
    };
    (checked_button $id:expr, $label:expr, $action:expr, $input:expr) => {
        $crate::generate::Component::Button {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Primary,
            check_input: Some($input.into()),
            controls: None,
            uuid_field: None,
            enter_editor: false,
        }
    };
    (uuid_button $id:expr, $label:expr, $action:expr, $input:expr, $uuid_field:expr) => {
        $crate::generate::Component::Button {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Primary,
            check_input: Some($input.into()),
            controls: None,
            uuid_field: Some($uuid_field.into()),
            enter_editor: false,
        }
    };
    (uuid_action $id:expr, $label:expr, $action:expr, $uuid_field:expr) => {
        $crate::generate::Component::Button {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Standard,
            check_input: None,
            controls: None,
            uuid_field: Some($uuid_field.into()),
            enter_editor: false,
        }
    };
    (toggle_panel $id:expr, $label:expr, $action:expr, $controls:expr) => {
        $crate::generate::Component::Button {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            emphasis: $crate::generate::ButtonEmphasis::Standard,
            check_input: None,
            controls: Some($controls.into()),
            uuid_field: None,
            enter_editor: false,
        }
    };
    (date_input $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::DateInput {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
        }
    };
    (filter $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::Filter {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            placeholder: None,
        }
    };
    (filter $id:expr, $label:expr, $action:expr, $placeholder:expr) => {
        $crate::generate::Component::Filter {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
            placeholder: Some($placeholder.into()),
        }
    };
    (reload $id:expr, $label:expr) => {
        $crate::generate::Component::Reload {
            id: $id.into(),
            label: $label.into(),
        }
    };
    (pair $id:expr, $label:expr, $action:expr) => {
        $crate::generate::Component::PairForm {
            id: $id.into(),
            label: $label.into(),
            action: $action.into(),
        }
    };
    (tree $id:expr, $label:expr) => {
        $crate::generate::Component::Tree {
            id: $id.into(),
            label: $label.into(),
            stacked: false,
            navigation: None,
        }
    };
    (stacked_tree $id:expr, $label:expr) => {
        $crate::generate::Component::Tree {
            id: $id.into(),
            label: $label.into(),
            stacked: true,
            navigation: None,
        }
    };
    (list_detail_tree $id:expr, $label:expr, $detail:expr, $focus:expr, $scroll:expr) => {
        $crate::generate::Component::Tree {
            id: $id.into(),
            label: $label.into(),
            stacked: true,
            navigation: Some($crate::generate::ListDetailNavigation {
                detail: $detail.into(),
                detail_focus: $focus.into(),
                scroll_owner: $scroll.into(),
            }),
        }
    };
    (source $id:expr, $label:expr) => {
        $crate::generate::Component::Source {
            id: $id.into(),
            label: $label.into(),
        }
    };
    (diff $id:expr, $label:expr) => {
        $crate::generate::Component::Diff {
            id: $id.into(),
            label: $label.into(),
        }
    };
    (source_wrap $id:expr, $label:expr, $target:expr) => {
        $crate::generate::Component::SourceWrap {
            id: $id.into(),
            label: $label.into(),
            target: $target.into(),
        }
    };
    (source_formats $prefix:expr; [$($child:expr),* $(,)?]) => {
        $crate::component!(
            source_formats $prefix,
            "Empty Markdown file.",
            "Markdown display is unavailable for this file size.";
            [$($child),*]
        )
    };
    (source_formats $prefix:expr, $empty:expr, $unavailable:expr; [$($child:expr),* $(,)?]) => {
        $crate::generate::Component::SourceFormats {
            prefix: $prefix.into(),
            empty_message: $empty.into(),
            unavailable_message: $unavailable.into(),
            children: vec![$($child),*],
        }
    };
    (pane_link $id:expr, $label:expr, $target:expr) => {
        $crate::generate::Component::PaneLink {
            id: $id.into(),
            label: $label.into(),
            target: $target.into(),
        }
    };
    (pane_header_link $id:expr, $label:expr, $target:expr, $glyph:expr) => {
        $crate::generate::Component::PaneHeaderLink {
            id: $id.into(),
            label: $label.into(),
            target: $target.into(),
            glyph: $glyph,
        }
    };
    (facts $id:expr) => {
        $crate::generate::Component::Facts { id: $id.into() }
    };
    (details $id:expr) => {
        $crate::generate::Component::Details { id: $id.into() }
    };
}

#[derive(Clone, Debug)]
pub struct Document {
    pub title: String,
    pub subtitle: String,
    pub children: Vec<Component>,
}
