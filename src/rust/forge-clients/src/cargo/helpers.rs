//! Domain package/feature selection types and shared flag formatters for `cargo`.

use super::{CargoFmtOptions, CargoMetadataOptions, CargoOptions};
use crate::process::ProcessError;
use crate::tool::validate_flag_safe_token;

/// Package selection scope for cargo commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CargoPackageSelection {
    #[default]
    Default,
    Workspace,
    Packages(Vec<String>),
}

/// Feature selection flags shared by cargo build/check/test/clippy/metadata commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CargoFeatures {
    pub all_features: bool,
    pub no_default_features: bool,
    pub features: Vec<String>,
}

fn push_package_selection(
    argv: &mut Vec<String>,
    selection: &CargoPackageSelection,
    workspace_flag: &str,
) -> Result<(), ProcessError> {
    match selection {
        CargoPackageSelection::Default => {}
        CargoPackageSelection::Workspace => argv.push(workspace_flag.to_string()),
        CargoPackageSelection::Packages(pkgs) => {
            if pkgs.is_empty() {
                return Err(ProcessError::InvalidRequest(
                    "cargo package list must not be empty when Packages is selected".into(),
                ));
            }
            for pkg in pkgs {
                validate_flag_safe_token("cargo package", pkg)?;
                argv.push("-p".to_string());
                argv.push(pkg.clone());
            }
        }
    }
    Ok(())
}

fn push_features(argv: &mut Vec<String>, features: &CargoFeatures) -> Result<(), ProcessError> {
    if features.no_default_features {
        argv.push("--no-default-features".to_string());
    }
    if features.all_features {
        argv.push("--all-features".to_string());
    }
    if !features.features.is_empty() {
        for feat in &features.features {
            validate_flag_safe_token("cargo feature", feat)?;
        }
        argv.push("--features".to_string());
        argv.push(features.features.join(","));
    }
    Ok(())
}

pub(crate) fn push_subcommand_selection(
    argv: &mut Vec<String>,
    options: &CargoOptions,
) -> Result<(), ProcessError> {
    push_package_selection(argv, &options.package, "--workspace")?;
    push_features(argv, &options.features)
}

pub(crate) fn push_fmt_selection(
    argv: &mut Vec<String>,
    options: &CargoFmtOptions,
) -> Result<(), ProcessError> {
    push_package_selection(argv, &options.package, "--all")
}

pub(crate) fn push_metadata_features(
    argv: &mut Vec<String>,
    options: &CargoMetadataOptions,
) -> Result<(), ProcessError> {
    push_features(argv, &options.features)
}
