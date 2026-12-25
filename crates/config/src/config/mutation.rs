use fallow_types::mutation_typecheck::{self, TypecheckMode};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Controls whether `fallow mutation` filters dry-run test files using recorded function reach.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationReachSelection {
    /// Do not record function reach or skip test files.
    #[default]
    Off,
    /// Record which functions each test file enters, and skip a test file during
    /// the dry run if the cached record shows it cannot reach any mutant.
    On,
    /// Record function reach as in `on`, still dry-run every test file, and
    /// report any test file that would be dropped but still covers a mutant.
    Check,
}

/// Which tests re-run to confirm a surviving mutant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationRetryScope {
    /// Re-run every test in the test files containing the covering tests.
    /// Catches tests that depend on state cached by an earlier test in the same file.
    #[default]
    File,
    /// Re-run only the covering tests from the first run in a fresh runner process.
    /// Faster, but a survivor confirmed this way is weaker evidence.
    Covering,
}

/// How the mutation cache keys hash a source file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationCacheKey {
    /// Hash the content of the file. Each edit of a source file, also of a
    /// comment, runs the affected mutants again.
    #[default]
    Bytes,
    /// Hash the code of a JavaScript or TypeScript source file, without plain
    /// comments and white space between tokens.
    Code,
}

/// Test runner used by `fallow mutation`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationRunner {
    /// Auto-detect the runner from the project: a `vitest` dependency, test
    /// imports in test files, a `vite-plus` dependency, a Bun file at the
    /// project root, or a `node --test` script.
    #[default]
    Auto,
    /// Vitest 4.1 to 5 from the project's `node_modules`.
    Vitest,
    /// Node.js built-in test runner (`node:test`) on Node.js 22.23 or later.
    /// Each test file runs in its own Node process.
    NodeTest,
    /// Bun's built-in test runner (`bun test`) on Bun 1.4 or later.
    /// Each test file runs in its own Bun process.
    BunTest,
}

/// Mutation operator name (kebab-case).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationOperatorName {
    /// Swaps arithmetic operators (for example `a + b` to `a - b`).
    ArithmeticOperator,
    /// Changes relational operators (for example `a < b` to `a <= b`).
    RelationalOperator,
    /// Swaps `a && b` and `a || b`.
    LogicalOperator,
    /// Negates a condition.
    NegateCondition,
    /// Removes or changes a unary operator.
    UnaryOperator,
    /// Swaps `i++` and `i--`.
    UpdateOperator,
    /// Removes a call statement.
    RemovedCall,
    /// Changes a return value.
    ReturnValue,
    /// Swaps `true` and `false`.
    BooleanLiteral,
    /// Empties a non-empty string or template literal, or fills an empty one.
    StringLiteral,
    /// Replaces optional chaining `a?.b` with `a.b`.
    OptionalChaining,
    /// Mutates one token in a regular expression literal: removes an anchor or
    /// quantifier, shortens `{n,m}` to `{n}`, negates a character class, or
    /// flips a character-class escape case.
    RegexLiteral,
    /// Removes one call link from a fluent chain in a module-level `const`
    /// initializer (for example `z.number().int()` to `z.number()`).
    RemovedChainLink,
    /// Opt-in. Empties the statements of a block or function body.
    BlockStatement,
    /// Opt-in. Changes `[x]` to `[]` and `[]` to `["fallow"]`.
    ArrayLiteral,
    /// Opt-in. Changes a non-empty object literal to `{}`.
    ObjectLiteral,
    /// Opt-in. Swaps paired methods (such as `startsWith` and `endsWith`), or
    /// replaces calls such as `s.trim()` with `s`.
    MethodExpression,
    /// Opt-in. Empties the statements of a `case` clause.
    SwitchCase,
    /// Opt-in. Replaces a call in expression position with `void 0`.
    CallExpression,
    /// Opt-in. Removes a `throw new X(...)` statement.
    ThrowStatement,
    /// Opt-in. Applies regex mutations to a `new RegExp("...")` pattern string.
    RegexConstructor,
    /// Opt-in. Negates a lookaround or swaps `\b` and `\B`.
    RegexAssertion,
    /// Opt-in. Replaces `a ?? b` with `a`.
    NullishFallback,
    /// Opt-in, changed scope only. Replaces the body of a changed function
    /// with its body at the base ref. Outside the mutation score.
    RevertedChange,
}

impl MutationOperatorName {
    /// The kebab-case name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ArithmeticOperator => "arithmetic-operator",
            Self::RelationalOperator => "relational-operator",
            Self::LogicalOperator => "logical-operator",
            Self::NegateCondition => "negate-condition",
            Self::UnaryOperator => "unary-operator",
            Self::UpdateOperator => "update-operator",
            Self::RemovedCall => "removed-call",
            Self::ReturnValue => "return-value",
            Self::BooleanLiteral => "boolean-literal",
            Self::StringLiteral => "string-literal",
            Self::OptionalChaining => "optional-chaining",
            Self::RegexLiteral => "regex-literal",
            Self::RemovedChainLink => "removed-chain-link",
            Self::BlockStatement => "block-statement",
            Self::ArrayLiteral => "array-literal",
            Self::ObjectLiteral => "object-literal",
            Self::MethodExpression => "method-expression",
            Self::SwitchCase => "switch-case",
            Self::CallExpression => "call-expression",
            Self::ThrowStatement => "throw-statement",
            Self::RegexConstructor => "regex-constructor",
            Self::RegexAssertion => "regex-assertion",
            Self::NullishFallback => "nullish-fallback",
            Self::RevertedChange => "reverted-change",
        }
    }
}

fn deserialize_percent<'de, D>(deserializer: D, key: &str) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<f64>::deserialize(deserializer)?;
    if let Some(percent) = value
        && (!percent.is_finite() || !(0.0..=100.0).contains(&percent))
    {
        return Err(serde::de::Error::custom(crate::parse_error::own_message(
            format!("{key} must be between 0 and 100 (got {percent})"),
        )));
    }
    Ok(value)
}

fn deserialize_min_score<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_percent(deserializer, "mutation.minScore")
}

fn deserialize_min_coverage<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_percent(deserializer, "mutation.minCoverage")
}

fn deserialize_concurrency<'de, D>(deserializer: D) -> Result<Option<usize>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<usize>::deserialize(deserializer)?;
    if value == Some(0) {
        return Err(serde::de::Error::custom(crate::parse_error::own_message(
            "mutation.concurrency must be at least 1",
        )));
    }
    Ok(value)
}

fn deserialize_mutants_per_line<'de, D>(deserializer: D) -> Result<Option<usize>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<usize>::deserialize(deserializer)?;
    if value == Some(0) {
        return Err(serde::de::Error::custom(crate::parse_error::own_message(
            "mutation.mutantsPerLine must be at least 1",
        )));
    }
    Ok(value)
}

fn deserialize_typecheck<'de, D>(deserializer: D) -> Result<Option<TypecheckMode>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    mutation_typecheck::setting::deserialize(&value)
        .map(Some)
        .map_err(|_| {
            serde::de::Error::custom(crate::parse_error::own_message(format!(
                "mutation.typecheck must be {} (got {value})",
                mutation_typecheck::SETTING_VALUES
            )))
        })
}

#[expect(
    clippy::ref_option,
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes each field by reference to the serializer"
)]
fn serialize_typecheck<S>(mode: &Option<TypecheckMode>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match mode {
        Some(mode) => mutation_typecheck::setting::serialize(mode, serializer),
        None => serializer.serialize_none(),
    }
}

#[cfg(feature = "schema")]
fn typecheck_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "anyOf": [
            { "type": "boolean" },
            { "type": "string", "enum": ["survivors", "all"] },
            { "type": "null" }
        ]
    })
}

/// Project settings for `fallow mutation`.
///
/// Settings in the config file cannot widen what a run executes. Keeping
/// mutants near file system, process, network, or database sinks requires the
/// `--allow-side-effects` CLI flag, and no config key starts a mutation run.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MutationConfig {
    /// Test runner to use (`auto`, `vitest`, `node-test`, or `bun-test`).
    /// Defaults to `auto`, which detects the runner from the project.
    #[serde(default)]
    pub runner: MutationRunner,

    /// Project-root-relative glob patterns selecting files for `--all` and
    /// changed-code mutation runs. Omit or leave empty to select all
    /// non-ignored source files. Explicit positional CLI paths override
    /// `mutation.include`. Top-level `ignorePatterns` and `mutation.ignore`
    /// still exclude matching files.
    ///
    /// A single `*` matches within one path segment; use `**` to match across
    /// directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub include: Vec<String>,

    /// Project-root-relative glob patterns for files to exclude from mutation
    /// testing without affecting `dead-code`, `health`, or `duplication`. Applies to
    /// `--all`, changed-code, and explicit positional CLI path runs. Global
    /// `ignorePatterns` still apply first, and `mutation.ignore` takes
    /// precedence over `mutation.include` and explicit positional CLI paths.
    ///
    /// A single `*` matches within one path segment; use `**` to match across
    /// directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore: Vec<String>,

    /// Mutation operators to run. Omit to use the default operator set.
    /// Opt-in operators run only when listed here or passed via `--operators`.
    /// The `--operators` CLI flag takes precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operators: Option<Vec<MutationOperatorName>>,

    /// Minimum mutation score (0 to 100). If the run scores lower,
    /// `fallow mutation` exits with code 1.
    ///
    /// Omit to never fail on score. The `--min-score` CLI flag takes
    /// precedence.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_min_score"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 0.0, max = 100.0)))]
    pub min_score: Option<f64>,

    /// Minimum mutant coverage (0 to 100). If the share of mutants reached by
    /// tests (`summary.coverage * 100`) is lower, `fallow mutation` exits with
    /// code 1.
    ///
    /// Applies to both capped (`--max-mutants`) and uncapped runs because
    /// coverage measures the full plan. Omit to never fail on coverage. The
    /// `--min-coverage` CLI flag takes precedence.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_min_coverage"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 0.0, max = 100.0)))]
    pub min_coverage: Option<f64>,

    /// Number of parallel mutation runner processes.
    ///
    /// When omitted, fallow uses one process per usable CPU core up to 4 plus
    /// half of the cores above 4 (at least 4), capped at one process per GiB
    /// of memory above 1 GiB. Container CPU sets, CPU quotas, and memory
    /// limits are respected. The `--concurrency` CLI flag takes precedence.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_concurrency"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub concurrency: Option<usize>,

    /// Maximum number of mutants tested on a single source line.
    ///
    /// When a line produces more mutants than this limit, fallow keeps the
    /// most productive mutants first (relational, condition, arithmetic, and
    /// logical operators) and marks the rest `pending` with reason
    /// `sampled-out`. Omit to keep every mutant. The `--mutants-per-line` CLI
    /// flag takes precedence.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_mutants_per_line"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub mutants_per_line: Option<usize>,

    /// Expand each changed line to its enclosing function so parameter or
    /// signature edits also select mutants inside the function body.
    ///
    /// Applies only to changed-code runs. When omitted or `false`, only the
    /// changed lines are mutated. Pass `--function-scope` on the CLI to enable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_scope: Option<bool>,

    /// Type-check mutants with type-aware analysis (the same checker used by
    /// `--type-aware`).
    ///
    /// `true` or `"survivors"` checks each surviving mutant after its tests.
    /// `"all"` checks each covered mutant before its tests, so a mutant that
    /// fails type-checking runs no test. This saves time when the tests cost
    /// more than the type check.
    ///
    /// Mutants that fail type-checking are marked `compile_error` and
    /// excluded from the mutation score. A survivor that removes an optional
    /// chaining link or nullish fallback from a receiver whose type excludes
    /// `null` and `undefined` gets an `equivalence_hint` note without changing
    /// its status or score.
    ///
    /// When omitted or `false`, mutants are not type-checked. The
    /// `--typecheck` and `--typecheck=all` CLI flags take precedence.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_typecheck",
        serialize_with = "serialize_typecheck"
    )]
    #[cfg_attr(feature = "schema", schemars(schema_with = "typecheck_schema"))]
    pub typecheck: Option<TypecheckMode>,

    /// Skip covered static mutants (module-level code that executes during
    /// module load) without running tests and exclude them from the mutation
    /// score.
    ///
    /// Skipped static mutants get status `pruned` with `prune_reason`
    /// `ignored-static`, keep `static_mutant: true`, stay counted as covered
    /// in mutant coverage, and are counted in `summary.ignored_static`.
    ///
    /// Defaults to `false`. Pass `--ignore-static` or `--no-ignore-static` on
    /// the CLI to override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_static: Option<bool>,

    /// Path to the test runner config file, relative to the project root (for
    /// example `vitest.integration.config.mjs`). The file must exist inside
    /// the project root.
    ///
    /// Used only by the Vitest runner. When omitted, Vitest uses its default
    /// config discovery. The `--runner-config` CLI flag takes precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_config: Option<String>,

    /// Vitest project names to run, matching the Vitest `--project` flag (for
    /// example `["unit"]`). Names support `*` wildcards.
    ///
    /// All other projects in the Vitest config are ignored, including projects
    /// defined in separate config files. Used only by the Vitest runner. When
    /// omitted, all projects run. The `--runner-project` CLI flag takes
    /// precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_projects: Option<Vec<String>>,

    /// Filter dry-run test files by recorded function reach (`off`, `on`, or
    /// `check`). Requires the cache.
    ///
    /// Runs with `on` or `check` record in the cache which functions each test
    /// file enters. A later `on` run skips a test file during the dry run if
    /// its cached record proves it cannot reach any mutant in that run. `check`
    /// dry-runs every file and reports any file that would be dropped but still
    /// covers a mutant.
    ///
    /// Defaults to `on` for Vitest and `off` for other runners. The
    /// `--reach-selection` CLI flag takes precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_selection: Option<MutationReachSelection>,

    /// Which tests re-run to confirm a surviving mutant (`file` or `covering`).
    ///
    /// `file` re-runs every test in the test files containing the covering
    /// tests, catching tests that depend on state cached by an earlier test in
    /// the same file. `covering` re-runs only the covering tests from the first
    /// run in a fresh runner process; it is faster, but a survivor confirmed
    /// this way is weaker evidence.
    ///
    /// Defaults to `file`. The `--retry-scope` CLI flag takes precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_scope: Option<MutationRetryScope>,

    /// How the mutation cache keys hash a source file (`bytes` or `code`).
    ///
    /// With `code`, an edit of a plain comment or of the white space between
    /// tokens in a JavaScript or TypeScript source file keeps the cached
    /// results. A comment that a tool can read (such as `@ts-expect-error` or
    /// `#__PURE__`) stays in the key. Test files, and files that a module
    /// imports as text (such as `./a.ts?raw`), always use `bytes`. Do not use
    /// `code` when a test reads a line position, for example from a stack
    /// trace, the text of a function, or a source file through `fs`: its cached
    /// result can then be wrong.
    ///
    /// Defaults to `bytes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<MutationCacheKey>,

    /// Cap on measured test execution time per mutant, as a duration such as
    /// `90s` or `3m`, or `off`.
    ///
    /// A mutant whose dry-run estimate exceeds the cap runs its covering tests
    /// in stages. If measured stage time hits the cap before all covering tests
    /// finish and no test has killed the mutant, it is marked `pending` with
    /// reason `mutant-time-cap`.
    ///
    /// Defaults to `3m` (uncapped under `--kill-matrix`). The
    /// `--mutant-time-cap` CLI flag takes precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutant_time_cap: Option<String>,

    /// Wait limit for each mutation runner process to start, complete each
    /// dry-run test file, or reload, as a duration such as `2m` or `5m`.
    ///
    /// Multi-file dry runs reset this timer after each completed test file, so
    /// healthy suites do not fail against one flat batch timeout while a single
    /// hung test file still fails at the limit.
    ///
    /// Defaults to `2m`. The `--setup-timeout` CLI flag takes precedence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_timeout: Option<String>,
}

impl MutationConfig {
    /// True when no key is set.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<MutationConfig, String> {
        serde_json::from_str::<MutationConfig>(json).map_err(|error| error.to_string())
    }

    #[test]
    fn every_key_parses_in_camel_case() {
        let config = parse(
            r#"{"runner":"vitest","include":["src/**"],"ignore":["scripts/**"],
                "operators":["arithmetic-operator","removed-call"],
                "minScore":80,"minCoverage":70,"concurrency":4,"mutantsPerLine":2,"functionScope":true,"typecheck":true,
                "ignoreStatic":true,
                "runnerConfig":"vitest.integration.config.mjs","runnerProjects":["unit"],
                "reachSelection":"check","cacheKey":"code","setupTimeout":"5m"}"#,
        )
        .expect("valid config");
        assert_eq!(config.runner, MutationRunner::Vitest);
        assert_eq!(config.include, vec!["src/**"]);
        assert_eq!(config.ignore, vec!["scripts/**"]);
        assert_eq!(
            config.operators,
            Some(vec![
                MutationOperatorName::ArithmeticOperator,
                MutationOperatorName::RemovedCall
            ])
        );
        assert_eq!(config.min_score, Some(80.0));
        assert_eq!(config.min_coverage, Some(70.0));
        assert_eq!(config.concurrency, Some(4));
        assert_eq!(config.mutants_per_line, Some(2));
        assert_eq!(config.function_scope, Some(true));
        assert_eq!(config.typecheck, Some(TypecheckMode::Survivors));
        assert_eq!(config.ignore_static, Some(true));
        assert_eq!(config.reach_selection, Some(MutationReachSelection::Check));
        assert_eq!(config.cache_key, Some(MutationCacheKey::Code));
        assert_eq!(
            config.runner_config.as_deref(),
            Some("vitest.integration.config.mjs")
        );
        assert_eq!(config.runner_projects, Some(vec!["unit".to_owned()]));
        assert_eq!(config.setup_timeout.as_deref(), Some("5m"));
    }

    #[test]
    fn typecheck_takes_a_boolean_or_a_mode_name() {
        for (value, mode, written) in [
            ("false", TypecheckMode::Off, "false"),
            ("true", TypecheckMode::Survivors, "true"),
            (r#""survivors""#, TypecheckMode::Survivors, "true"),
            (r#""all""#, TypecheckMode::All, r#""all""#),
        ] {
            let config = parse(&format!(r#"{{"typecheck":{value}}}"#)).expect(value);
            assert_eq!(config.typecheck, Some(mode), "{value}");
            let text = serde_json::to_string(&config).expect("serializes");
            assert!(
                text.contains(&format!(r#""typecheck":{written}"#)),
                "{value}: {text}"
            );
        }
        assert_eq!(
            parse(r#"{"typecheck":null}"#).expect("null").typecheck,
            None
        );
        for value in [r#""everything""#, r#""off""#, "1"] {
            let error = parse(&format!(r#"{{"typecheck":{value}}}"#)).expect_err(value);
            assert!(
                error.contains(&format!(
                    r#"mutation.typecheck must be true, false, "survivors" or "all" (got {value})"#
                )),
                "{value}: {error}"
            );
        }
    }

    #[test]
    fn the_runner_names_node_test_and_bun_test() {
        let node = parse(r#"{"runner":"node-test"}"#).expect("node-test");
        assert_eq!(node.runner, MutationRunner::NodeTest);
        let bun = parse(r#"{"runner":"bun-test"}"#).expect("bun-test");
        assert_eq!(bun.runner, MutationRunner::BunTest);
        assert!(parse(r#"{"runner":"jest"}"#).is_err());
    }

    #[test]
    fn an_empty_section_is_the_default() {
        let config = parse("{}").expect("empty section");
        assert!(config.is_default());
        assert_eq!(config.runner, MutationRunner::Auto);
        assert!(config.include.is_empty());
        assert!(config.ignore.is_empty());
        assert!(!parse(r#"{"minScore":10}"#).expect("set").is_default());
        assert!(!parse(r#"{"minCoverage":10}"#).expect("set").is_default());
        assert!(
            !parse(r#"{"include":["src/**"]}"#)
                .expect("include set")
                .is_default()
        );
        assert!(
            !parse(r#"{"ignore":["scripts/**"]}"#)
                .expect("ignore set")
                .is_default()
        );
        assert_eq!(
            parse(r#"{"ignoreStatic":false}"#)
                .expect("ignoreStatic false")
                .ignore_static,
            Some(false)
        );
        assert!(
            !parse(r#"{"ignoreStatic":true}"#)
                .expect("ignoreStatic true")
                .is_default()
        );
        assert!(parse(r#"{"ignoreStatic":"yes"}"#).is_err());
    }

    #[test]
    fn side_effect_override_is_not_a_config_key() {
        let error = parse(r#"{"allowSideEffects":true}"#).expect_err("flag only");
        assert!(error.contains("allowSideEffects"), "{error}");
    }

    #[test]
    fn include_and_ignore_parse_glob_lists() {
        let config = parse(r#"{"include":["src/**"],"ignore":["scripts/**"]}"#)
            .expect("include and ignore should parse");
        assert_eq!(config.include, vec!["src/**"]);
        assert_eq!(config.ignore, vec!["scripts/**"]);
    }

    #[test]
    fn keys_that_the_run_does_not_apply_are_rejected() {
        for key in ["exclude", "timeoutFactor", "timeoutMs"] {
            let json = if key.starts_with("timeout") {
                format!(r#"{{"{key}":2}}"#)
            } else {
                format!(r#"{{"{key}":["src/**"]}}"#)
            };
            let error = parse(&json).expect_err(&json);
            assert!(error.contains("unknown field"), "{json}: {error}");
        }
    }

    #[test]
    fn out_of_range_values_fail_loud() {
        for (json, needle) in [
            (r#"{"minScore":101}"#, "between 0 and 100"),
            (r#"{"minScore":-1}"#, "between 0 and 100"),
            (r#"{"minCoverage":101}"#, "between 0 and 100"),
            (r#"{"minCoverage":-1}"#, "between 0 and 100"),
            (r#"{"concurrency":0}"#, "concurrency must be at least 1"),
            (
                r#"{"mutantsPerLine":0}"#,
                "mutantsPerLine must be at least 1",
            ),
            (r#"{"runner":"jest"}"#, "unknown variant"),
            (r#"{"operators":["bogus"]}"#, "unknown variant"),
        ] {
            let error = parse(json).expect_err(json);
            assert!(error.contains(needle), "{json}: {error}");
        }
        assert_eq!(
            parse(r#"{"minScore":0}"#).expect("zero").min_score,
            Some(0.0)
        );
        assert_eq!(
            parse(r#"{"minScore":100}"#).expect("max").min_score,
            Some(100.0)
        );
        assert_eq!(
            parse(r#"{"minCoverage":0}"#).expect("zero").min_coverage,
            Some(0.0)
        );
        assert_eq!(
            parse(r#"{"minCoverage":100}"#).expect("max").min_coverage,
            Some(100.0)
        );
    }

    #[test]
    fn operator_names_round_trip_through_serde() {
        for name in [
            MutationOperatorName::ArithmeticOperator,
            MutationOperatorName::RelationalOperator,
            MutationOperatorName::LogicalOperator,
            MutationOperatorName::NegateCondition,
            MutationOperatorName::UnaryOperator,
            MutationOperatorName::UpdateOperator,
            MutationOperatorName::RemovedCall,
            MutationOperatorName::ReturnValue,
            MutationOperatorName::BooleanLiteral,
            MutationOperatorName::StringLiteral,
            MutationOperatorName::OptionalChaining,
            MutationOperatorName::NullishFallback,
            MutationOperatorName::RevertedChange,
        ] {
            let json = serde_json::to_value(name).expect("serializes");
            assert_eq!(json, serde_json::Value::String(name.as_str().to_owned()));
        }
    }
}
