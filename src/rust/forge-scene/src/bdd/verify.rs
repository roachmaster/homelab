//! Run whole features and explicitly selected mixed-scope cases.
use super::{check_voice, parse, Report, Steps, FEATURE_SCHEMA};

/// Parse a feature, check its AST against the feature schema, check the voice
/// rules, then run it against `steps`. Every failure is reported with its line.
pub fn verify<W: Default>(source: &str, steps: &Steps<W>) -> Result<Report, String> {
    verify_selected(source, steps, None)
}

/// Execute explicitly named scenarios in a mixed-scope feature. Always validate the
/// whole source, keep original line numbers and emit receipts only for executed cases.
/// An absent, ambiguous, repeated or empty selection is a configuration failure.
pub fn verify_scenarios<W: Default>(
    source: &str,
    steps: &Steps<W>,
    titles: &[&str],
) -> Result<Report, String> {
    verify_selected(source, steps, Some(titles))
}

fn verify_selected<W: Default>(
    source: &str,
    steps: &Steps<W>,
    titles: Option<&[&str]>,
) -> Result<Report, String> {
    let mut feature = parse(source).map_err(|e| e.to_string())?;
    let schema: serde_json::Value =
        serde_json::from_str(FEATURE_SCHEMA).map_err(|e| e.to_string())?;
    crate::json_schema::validate(&schema, &feature.to_json())
        .map_err(|e| format!("feature AST: {e}"))?;
    let voice = check_voice(&feature);
    if !voice.is_empty() {
        return Err(voice
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n"));
    }
    if let Some(titles) = titles {
        let selected: std::collections::BTreeSet<_> = titles.iter().copied().collect();
        if selected.is_empty() || selected.len() != titles.len() {
            return Err("select distinct scenario titles".into());
        }
        for title in &selected {
            if feature
                .scenarios
                .iter()
                .filter(|s| &s.title.as_str() == title)
                .count()
                != 1
            {
                return Err(format!("expected exactly one scenario titled {title:?}"));
            }
        }
        feature
            .scenarios
            .retain(|s| selected.contains(s.title.as_str()));
    }
    let report = steps.run(&feature).map_err(|errors| {
        errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    if std::env::var_os("FORGE_SCENE_BDD_EVIDENCE").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let thread = std::thread::current();
        for scenario in &feature.scenarios {
            eprintln!(
                "FORGE_BDD {}",
                serde_json::json!({
                    "feature": feature.title,
                    "scenario": scenario.title,
                    "line": scenario.line,
                    "test": thread.name(),
                    "assertions": scenario.behaviors.iter().map(|b| &b.0.text).collect::<Vec<_>>(),
                })
            );
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    const FEATURE: &str = "Feature: A scoped test\nScenario: First\n Given a worker can run\n Then the count increases\nScenario: Second\n Given a worker can wait\n Then the count stays unchanged";
    #[test]
    fn requires_unique_existing_names_and_preserves_unbound_failures_in_full_runs() {
        let steps = Steps::<usize>::new()
            .given("a worker can run", |w, _| {
                *w += 1;
                Ok(())
            })
            .then("the count increases", |w, _| {
                super::super::ensure(*w == 1, "worker did not run")
            });
        let subset = verify_scenarios(FEATURE, &steps, &["First"]).unwrap();
        assert_eq!((subset.scenarios, subset.steps), (1, 2));
        assert!(verify(FEATURE, &steps).is_err());
        for invalid in [
            vec![],
            vec!["missing"],
            vec!["First", "First"],
            vec!["Second"],
        ] {
            assert!(verify_scenarios(FEATURE, &steps, &invalid).is_err());
        }
        assert!(verify_scenarios(&FEATURE.replace("Second", "First"), &steps, &["First"]).is_err());
    }
}
