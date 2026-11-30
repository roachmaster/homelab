forge_macros::render_template!(
    "forge-macros/tests/fixtures/data.yaml",
    "forge-macros/tests/fixtures/template.tmpl",
    "forge-macros/tests/fixtures/schema.yaml"
);

#[test]
fn rendered_fixture_behaves_according_to_yaml_data() {
    assert_eq!(Greeter::DEFAULT_COUNT, 3);
    assert!(std::hint::black_box(Greeter::ENABLED));
    assert_eq!(Greeter::TAGS, &["alpha", "beta"]);

    let greeter = Greeter::new("Forge");
    assert_eq!(greeter.format(), "Hello, Forge!");
}
