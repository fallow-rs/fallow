use super::{AgentSource, classify_agent_source_from_env, parse_agent_source_value};

#[test]
fn grok_build_retains_the_cursor_wire_value() {
    for alias in ["cursor", "grok", "grok_build", "grok-build"] {
        let source = parse_agent_source_value(alias).expect("agent source");
        assert_eq!(serde_json::json!(source), "cursor");
    }
    for key in [
        "CURSOR",
        "CURSOR_AGENT",
        "GROK_SESSION_ID",
        "GROK_HOOK_EVENT",
        "GROK_WORKSPACE_ROOT",
    ] {
        assert_eq!(
            classify_agent_source_from_env([key.into()]),
            AgentSource::Cursor
        );
    }
    for key in ["GROK", "GROK_API_KEY", "OTHER_GROK_SESSION_ID"] {
        assert_eq!(
            classify_agent_source_from_env([key.into()]),
            AgentSource::None
        );
    }
}

#[test]
fn parse_agent_source_value_none_and_empty_map_to_agent_none() {
    assert_eq!(parse_agent_source_value("none"), Some(AgentSource::None));
    assert_eq!(parse_agent_source_value(""), Some(AgentSource::None));
    assert_eq!(parse_agent_source_value("  "), Some(AgentSource::None));
}

#[test]
fn parse_agent_source_value_unknown_maps_to_unknown() {
    assert_eq!(
        parse_agent_source_value("unknown"),
        Some(AgentSource::Unknown)
    );
}

#[test]
fn parse_agent_source_value_openai_codex_alias() {
    assert_eq!(
        parse_agent_source_value("openai_codex"),
        Some(AgentSource::Codex)
    );
}

#[test]
fn parse_agent_source_value_github_copilot_alias() {
    assert_eq!(
        parse_agent_source_value("github_copilot"),
        Some(AgentSource::Copilot)
    );
}

#[test]
fn parse_agent_source_value_roo_code_alias() {
    assert_eq!(parse_agent_source_value("roo-code"), Some(AgentSource::Roo));
}

#[test]
fn parse_agent_source_value_open_code_alias() {
    assert_eq!(
        parse_agent_source_value("open-code"),
        Some(AgentSource::Opencode)
    );
}

#[test]
fn parse_agent_source_value_continue_dev_alias() {
    assert_eq!(
        parse_agent_source_value("continue_dev"),
        Some(AgentSource::Continue)
    );
}

#[test]
fn parse_agent_source_value_other_known_alias() {
    assert_eq!(
        parse_agent_source_value("other"),
        Some(AgentSource::OtherKnown)
    );
    assert_eq!(
        parse_agent_source_value("other_known"),
        Some(AgentSource::OtherKnown)
    );
}

#[test]
fn parse_agent_source_value_is_case_insensitive() {
    // The function lowercases before matching, so CURSOR and cursor both work.
    assert_eq!(
        parse_agent_source_value("CURSOR"),
        Some(AgentSource::Cursor)
    );
    assert_eq!(
        parse_agent_source_value("Gemini"),
        Some(AgentSource::Gemini)
    );
}
