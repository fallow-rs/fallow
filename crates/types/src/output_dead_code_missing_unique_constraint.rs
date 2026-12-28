//! Typed envelope wrapper for missing unique constraint findings.

use super::*;
use crate::results::MissingUniqueConstraint;

/// Wire-shape envelope for a [`MissingUniqueConstraint`] finding under the
/// `missing_unique_constraints` key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissingUniqueConstraintFinding {
    /// The underlying dead-code entry.
    #[serde(flatten)]
    pub create: MissingUniqueConstraint,
    /// Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a
    /// `~<k>` suffix when several findings of one type share an identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Suggested next steps. Always emitted (possibly empty for
    /// forward-compat).
    pub actions: Vec<FindingAction>,
    /// Set by the audit pass when this finding is introduced relative to
    /// the merge-base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Gate severity of this finding after `rules` and `overrides[].rules`
    /// resolve for its path.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl MissingUniqueConstraintFinding {
    /// Suggest the constraint for the schema, and a line-level suppression.
    #[must_use]
    pub fn with_actions(create: MissingUniqueConstraint) -> Self {
        let actions = vec![
            manual_framework_fix(
                FixActionType::AddUniqueConstraint,
                &constraint_steps(&create),
                &constraint_note(&create),
            ),
            suppress_line("// fallow-ignore-next-line missing-unique-constraint"),
        ];
        Self {
            create,
            finding_id: None,
            actions,
            introduced: None,
            effective_severity: None,
        }
    }
}

fn constraint_steps(create: &MissingUniqueConstraint) -> String {
    format!(
        "Remove duplicate rows, add a unique constraint on {} to {}, then handle the conflict that the database reports",
        create.fields.join(", "),
        create.model
    )
}

fn constraint_note(create: &MissingUniqueConstraint) -> String {
    format!(
        "{} The database does not compare NULL values, so a nullable field still permits duplicates.",
        constraint_code(create)
    )
}

/// The constraint to write in the schema, in the syntax of the ORM.
fn constraint_code(create: &MissingUniqueConstraint) -> String {
    let fields = create.fields.join(", ");
    if !create.null_fields.is_empty() {
        return format!(
            "Use a partial unique index on {fields} with the condition that {} is null. Add it in a SQL migration when the ORM schema does not support it. Then handle the unique violation in the code.",
            create.null_fields.join(", ")
        );
    }
    let is_prisma = create
        .schema_path
        .extension()
        .is_some_and(|extension| extension == "prisma");
    if is_prisma {
        return format!(
            "Add `@@unique([{fields}])` to the model and handle the error code `P2002`."
        );
    }
    let columns: Vec<String> = create
        .fields
        .iter()
        .map(|field| format!("t.{field}"))
        .collect();
    format!(
        "Add `unique().on({})` to the table and use `onConflictDoNothing()` or `onConflictDoUpdate()`.",
        columns.join(", ")
    )
}

impl_gated_finding!(MissingUniqueConstraintFinding);
