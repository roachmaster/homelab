use super::super::{
    catalog::{
        descriptors, help, presence, HELP_OPTION, HELP_ROUTE, METHODS, METHODS_ROUTE, RENDER,
        RENDER_ROUTE,
    },
    input::HelpTarget,
};
use forge_core::command::{validate_descriptors, DataType};

#[test]
fn descriptors_are_valid_and_are_the_exact_binding_catalog() {
    validate_descriptors(descriptors()).unwrap();
    assert_eq!(
        descriptors()
            .iter()
            .map(|descriptor| descriptor.name)
            .collect::<Vec<_>>(),
        [RENDER_ROUTE, METHODS_ROUTE, HELP_ROUTE]
    );
    assert!(descriptors()
        .iter()
        .flat_map(|descriptor| descriptor.arguments)
        .all(|argument| argument.name != HELP_OPTION.name));
    assert_eq!(HELP_OPTION.data_type, DataType::Bool);
}

#[test]
fn global_help_uses_every_registered_description() {
    let output = help(None);
    for descriptor in descriptors() {
        assert!(output.contains(descriptor.name));
        assert!(output.contains(descriptor.help));
    }
    assert!(output.contains(HELP_OPTION.help));
    assert!(output.contains("--help"));
    assert!(output.contains("-h"));
}

#[test]
fn render_help_uses_argument_names_types_presence_and_group_caveats() {
    let output = help(Some(HelpTarget::Render));
    for field in RENDER.arguments {
        assert!(output.contains(&format!(
            "--{}: {} ({})",
            field.name,
            field.data_type,
            presence(field.presence)
        )));
        assert!(output.contains(field.help));
    }
    assert!(output.contains("Required source group"));
    assert!(output.contains("mutually exclusive"));
    assert!(output.contains("unique across all types"));
    assert!(output.contains("flat scalar"));
    assert!(output.contains("--null NAME"));
    assert!(!output.contains("--null NAME=VALUE"));
    assert!(output.contains("256 arguments"));
    assert!(output.contains("128 bindings"));
}

#[test]
fn method_help_describes_no_rendering_and_no_business_arguments() {
    let output = help(Some(HelpTarget::Methods));
    assert!(output.contains(METHODS.help));
    assert!(output.contains("Arguments: none"));
    assert!(!output.contains("--template"));
    assert!(output.contains(HELP_OPTION.help));
}
