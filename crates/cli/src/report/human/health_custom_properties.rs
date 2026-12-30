//! Preview one declaration per name. JSON retains every declaration site.

pub(super) fn render(lines: &mut Vec<String>, css: &fallow_output::CssAnalyticsReport) {
    let summary = &css.summary;
    if summary.custom_properties_defined > 0 || summary.custom_properties_undefined > 0 {
        let undefined = if summary.custom_properties_undefined > 0 {
            format!(", {} undefined", summary.custom_properties_undefined)
        } else {
            String::new()
        };
        lines.push(format!(
            "  custom properties: {} defined, {} unreferenced in CSS{undefined} (candidates; may be set from JS)",
            summary.custom_properties_defined,
            summary.custom_properties_unreferenced,
        ));
    }
    let properties = &css.unreferenced_custom_properties;
    if properties.is_empty() {
        return;
    }
    lines.push(
        "  No CSS references found. Check markup, JavaScript and external consumers before removal."
            .to_owned(),
    );
    for property in properties.iter().take(5) {
        if let Some(first) = property.declarations.first() {
            lines.push(format!(
                "  {}:{}: {}",
                first.path, first.line, property.name
            ));
        }
    }
    if properties.len() > 5
        || properties
            .iter()
            .any(|property| property.declarations.len() > 1)
    {
        lines.push("  Use --format json for all names and declaration locations.".to_owned());
    }
}
