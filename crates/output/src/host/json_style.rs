//! JSON presentation for host reports.
use serde::{Deserialize, Serialize};

/// Presentation of a JSON document.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum JsonStyle {
    #[default]
    /// Write one line.
    Compact,
    /// Indent nested values.
    Pretty,
    /// The `--lean` profile. The document goes through the lean pass in
    /// [`crate::apply_lean_profile`] before it is written.
    Lean(LeanStyle),
    /// Counts and gate outcomes without individual findings.
    Summary {
        /// Indent the document.
        pretty: bool,
    },
}

/// Options of the `--lean` profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LeanStyle {
    /// `--pretty` was also given.
    pub pretty: bool,
    /// Maximum rows per health table. `None` keeps every row (`--full-tables`).
    pub table_cap: Option<usize>,
}

impl JsonStyle {
    /// Render a dead-code or architecture report with the host comparison status.
    pub fn serialize_check(
        self,
        document: crate::json_output::CheckJsonOutputInput<'_>,
    ) -> Result<String, serde_json::Error> {
        let (pretty, lean) = match self {
            JsonStyle::Compact => (false, false),
            JsonStyle::Pretty => (true, false),
            JsonStyle::Lean(style) => (style.pretty, true),
            Self::Summary { .. } => {
                return self.serialize(&crate::json_output::check_render_model(document)?);
            }
        };
        if crate::exit_code::comparison_failed() || crate::exit_code::ci_gates_active() {
            let model = crate::json_output::check_render_model(document)?;
            return self.serialize(&model);
        }
        crate::json_output::render_check_json(document, pretty, lean)
    }

    /// Apply the requested presentation and the report wire format.
    pub fn serialize<T: Serialize + ?Sized>(self, value: &T) -> Result<String, serde_json::Error> {
        let mut document = serde_json::to_value(value)?;
        if let Self::Lean(lean) = self {
            crate::apply_lean_profile(&mut document, lean.table_cap);
        }
        if document.get("kind").is_some()
            || document.get("schema_version").is_some()
            || document.get("error") == Some(&serde_json::Value::Bool(true))
        {
            document = crate::wire::into_report(document);
            crate::exit_code::apply_ci_gates(&mut document);
            if crate::exit_code::comparison_failed() && document.get("error").is_none() {
                document["exit_code"] = crate::exit_code::EXIT_INVALID_INPUT.into();
            }
        }
        if matches!(self, Self::Summary { .. }) {
            crate::wire::retain_summary(&mut document);
        }
        self.serialize_document(&document)
    }

    /// Format an independently versioned JSON document without report metadata.
    pub fn serialize_document<T: Serialize + ?Sized>(
        self,
        document: &T,
    ) -> Result<String, serde_json::Error> {
        if matches!(
            self,
            Self::Pretty
                | Self::Summary { pretty: true }
                | Self::Lean(LeanStyle { pretty: true, .. })
        ) {
            serde_json::to_string_pretty(document)
        } else {
            serde_json::to_string(document)
        }
    }
}
