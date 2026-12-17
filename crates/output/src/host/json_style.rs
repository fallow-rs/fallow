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
    /// Stream a dead-code or architecture report directly to `writer`.
    ///
    /// # Errors
    ///
    /// Returns a serde error when serialization or writing fails.
    pub fn write_check<W: std::io::Write>(
        self,
        mut writer: W,
        document: crate::json_output::CheckJsonOutputInput<'_>,
    ) -> Result<(), serde_json::Error> {
        let (pretty, lean) = match self {
            JsonStyle::Compact => (false, false),
            JsonStyle::Pretty => (true, false),
            JsonStyle::Lean(style) => (style.pretty, true),
            Self::Summary { .. } => {
                let model = crate::json_output::check_render_model(document)?;
                return self.write_value(writer, model);
            }
        };
        if crate::exit_code::comparison_failed() || crate::exit_code::ci_gates_active() {
            let model = crate::json_output::check_render_model(document)?;
            return self.write_value(writer, model);
        }
        crate::json_output::write_check_json(&mut writer, document, pretty, lean)
    }

    /// Render a dead-code or architecture report with the host comparison status.
    pub fn serialize_check(
        self,
        document: crate::json_output::CheckJsonOutputInput<'_>,
    ) -> Result<String, serde_json::Error> {
        let mut buf = Vec::with_capacity(64 * 1024);
        self.write_check(&mut buf, document)?;
        String::from_utf8(buf).map_err(serde::ser::Error::custom)
    }

    /// Apply the requested presentation and the report wire format to an owned
    /// JSON document and write it directly to `writer`.
    ///
    /// # Errors
    ///
    /// Returns a serde error when serialization or writing fails.
    pub fn write_value<W: std::io::Write>(
        self,
        mut writer: W,
        mut document: serde_json::Value,
    ) -> Result<(), serde_json::Error> {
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
        self.write_document(&mut writer, &document)
    }

    /// Apply the requested presentation and the report wire format.
    pub fn serialize<T: Serialize + ?Sized>(self, value: &T) -> Result<String, serde_json::Error> {
        let document = serde_json::to_value(value)?;
        let mut buf = Vec::with_capacity(16 * 1024);
        self.write_value(&mut buf, document)?;
        String::from_utf8(buf).map_err(serde::ser::Error::custom)
    }

    /// Write an independently versioned JSON document directly to `writer`.
    ///
    /// # Errors
    ///
    /// Returns a serde error when serialization or writing fails.
    pub fn write_document<W: std::io::Write, T: Serialize + ?Sized>(
        self,
        writer: W,
        document: &T,
    ) -> Result<(), serde_json::Error> {
        if matches!(
            self,
            Self::Pretty
                | Self::Summary { pretty: true }
                | Self::Lean(LeanStyle { pretty: true, .. })
        ) {
            serde_json::to_writer_pretty(writer, document)
        } else {
            serde_json::to_writer(writer, document)
        }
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
