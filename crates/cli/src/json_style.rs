use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JsonStyle {
    #[default]
    Compact,
    Pretty,
    /// The `--lean` profile. The document goes through the lean pass in
    /// [`fallow_output::apply_lean_profile`] before it is written.
    Lean(LeanStyle),
}

/// Options of the `--lean` profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LeanStyle {
    /// `--pretty` was also given.
    pub pretty: bool,
    /// Maximum rows per health table. `None` keeps every row (`--full-tables`).
    pub table_cap: Option<usize>,
}

impl JsonStyle {
    pub fn serialize<T: Serialize + ?Sized>(self, value: &T) -> Result<String, serde_json::Error> {
        let mut document = serde_json::to_value(value)?;
        if let Self::Lean(lean) = self {
            fallow_output::apply_lean_profile(&mut document, lean.table_cap);
        }
        if document.get("kind").is_some()
            || document.get("schema_version").is_some()
            || document.get("fixes").is_some()
            || document.get("error") == Some(&serde_json::Value::Bool(true))
        {
            document = fallow_output::wire::into_report(document);
        }
        if matches!(
            self,
            Self::Pretty | Self::Lean(LeanStyle { pretty: true, .. })
        ) {
            serde_json::to_string_pretty(&document)
        } else {
            serde_json::to_string(&document)
        }
    }
}

/// Global flags that change how the JSON document is written.
#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub struct JsonPresentationArgs {
    /// Indent JSON output for readability. Requires JSON output.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub pretty: bool,

    /// Compact JSON output for dead-code, health, and combined reports by omitting empty arrays and zero summary counts, grouping workspace diagnostics, capping health tables, and moving repeated action text to `_meta.actions`. Exits with code 2 on unsupported commands or non-JSON output.
    ///
    /// Run without `--lean` for the full diagnostic list and uncapped tables.
    #[arg(hide_short_help = true, long, global = true, help_heading = "Output")]
    pub lean: bool,

    /// With `--lean`, keep all rows in health tables (`hotspots`, `file_scores`, `large_functions`).
    #[arg(
        hide_short_help = true,
        long,
        global = true,
        requires = "lean",
        help_heading = "Output"
    )]
    pub full_tables: bool,
}
