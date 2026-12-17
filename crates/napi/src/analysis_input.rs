//! Input checks shared by analyze and audit.

use napi::Status;
use serde_json::Value;

pub fn take_summary(args: &mut Value) -> napi::Result<bool> {
    args.as_object_mut()
        .and_then(|object| object.remove("summary"))
        .map(super::decode::<bool>)
        .transpose()
        .map(Option::unwrap_or_default)
}

fn validate_selection_input(kind: &Value, args: &Value) -> napi::Result<()> {
    let accepts_rules = matches!(
        kind.as_str(),
        Some("dead-code" | "architecture" | "duplication" | "health")
    );
    let (only, skip) = if accepts_rules {
        ("onlyRules", "skipRules")
    } else {
        ("onlyAnalyses", "skipAnalyses")
    };
    for (old, new) in [
        ("only", only),
        ("skip", skip),
        ("select", "onlyRules"),
        ("deselect", "skipRules"),
    ] {
        if args.get(old).is_some() {
            return Err(napi::Error::new(
                Status::InvalidArg,
                if kind == "flags" {
                    format!("Remove '{old}'. The flags analysis does not accept a selection.")
                } else {
                    format!("Unknown parameter '{old}'. Use {new}.")
                },
            ));
        }
    }
    if kind == "flags" && (args.get("onlyAnalyses").is_some() || args.get("skipAnalyses").is_some())
    {
        return Err(napi::Error::new(
            Status::InvalidArg,
            "Use onlyAnalyses or skipAnalyses with kind = combined.",
        ));
    }
    if accepts_rules && (args.get("onlyAnalyses").is_some() || args.get("skipAnalyses").is_some()) {
        return Err(napi::Error::new(
            Status::InvalidArg,
            "Use onlyRules or skipRules for rules. Use onlyAnalyses or skipAnalyses with kind = combined for analyses.",
        ));
    }
    Ok(())
}

pub fn validate_analysis_input(kind: &Value, args: &Value) -> napi::Result<()> {
    validate_selection_input(kind, args)?;
    if kind == "architecture" {
        for (old, rule) in [
            ("cycles", "cycles"),
            ("boundaries", "boundaries"),
            ("policy", "policy-violation"),
        ] {
            if args.get(old).is_some() {
                return Err(napi::Error::new(
                    Status::InvalidArg,
                    format!("Use onlyRules: [\"{rule}\"] instead of {old}."),
                ));
            }
        }
    }
    if matches!(
        kind.as_str(),
        Some("dead-code" | "architecture" | "combined")
    ) && let Some(object) = args.as_object()
    {
        for (field, value) in object {
            if !value.is_boolean() {
                continue;
            }
            let name = field
                .chars()
                .flat_map(|ch| {
                    if ch.is_ascii_uppercase() {
                        vec!['-', ch.to_ascii_lowercase()]
                    } else {
                        vec![ch]
                    }
                })
                .collect::<String>();
            if let Some(name) = fallow_types::rules::legacy_rule_name(&format!("--{name}")) {
                return Err(napi::Error::new(
                    Status::InvalidArg,
                    format!("Use onlyRules: [\"{name}\"] instead of {field}."),
                ));
            }
        }
    }
    Ok(())
}
