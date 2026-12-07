use crate::bdd::{ensure, parse, Report, Steps};

#[derive(Default)]
struct World {
    name: String,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given("a cat can be given a name", |_, _| Ok(()))
        .when("it is called {}", |w: &mut World, args| {
            w.name = args[0].clone();
            Ok(())
        })
        .then("it comes when {} is called", |w, args| {
            ensure(w.name == args[0], format!("it answers to {}", w.name))
        })
}

#[test]
fn quoted_values_flow_from_the_prose_into_the_binding() {
    let feature = parse(
        "Feature: Names\nScenario: Whiskers\nGiven a cat can be given a name\nWhen it is called \"Whiskers\"\nThen it comes when \"Whiskers\" is called\n",
    )
    .unwrap();
    assert_eq!(
        steps().run(&feature).unwrap(),
        Report {
            scenarios: 1,
            steps: 3
        }
    );
}

#[test]
fn an_unbound_phrase_fails_instead_of_inventing_behaviour() {
    let feature =
        parse("Feature: Names\nScenario: Flying\nGiven a cat can be given a name\nThen it flies\n")
            .unwrap();
    let errors = steps().run(&feature).unwrap_err();
    assert_eq!(errors[0].line, 4);
    assert_eq!(errors[0].reason, "no step is bound to this phrase");
}

#[test]
fn a_wrong_outcome_fails_the_behaviour_step() {
    let feature = parse(
        "Feature: Names\nScenario: Mixup\nGiven a cat can be given a name\nWhen it is called \"Tom\"\nThen it comes when \"Whiskers\" is called\n",
    )
    .unwrap();
    assert_eq!(
        steps().run(&feature).unwrap_err()[0].reason,
        "it answers to Tom"
    );
}
