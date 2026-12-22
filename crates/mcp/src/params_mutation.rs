//! Parameters of the mutation MCP tools.

use super::*;

/// Parameters for the static mutation plan. The plan runs no project code.
#[derive(Default, Deserialize, Serialize, JsonSchema)]
pub struct MutationPlanParams {
    /// Project root; defaults to the working directory.
    pub root: Option<String>,

    /// Path to a fallow config file.
    pub config: Option<String>,

    /// Allow trusted HTTPS config `extends` for this request. Defaults to false
    /// and never grants process-global trust.
    pub allow_remote_extends: Option<bool>,

    /// Exclude tests and development files from the JavaScript or TypeScript plan.
    /// Set false to include them even when the environment or config enables production mode.
    pub production: Option<bool>,

    /// Base ref for the default changed-code scope. Omitted: the base is
    /// detected as for `audit`.
    pub changed_since: Option<String>,

    /// Plan all source files (honors `mutation.include`/`ignore`).
    pub all: Option<bool>,

    /// Plan these root-relative files or directories (overrides `mutation.include`, honors `ignore`).
    pub paths: Option<Vec<String>>,

    /// Maximum number of mutants to plan; the rest are `pending`. A run fills
    /// the limit with covered mutants, so it can also run a `pending` one.
    #[schemars(range(min = 1))]
    pub max_mutants: Option<usize>,

    /// Keep at most this many mutants on each line; the rest are `pending`
    /// with the reason `sampled-out`. Omitted: the `mutation.mutantsPerLine`
    /// config key, else no limit.
    #[schemars(range(min = 1))]
    pub mutants_per_line: Option<usize>,

    /// Plan every mutant of each function that holds a changed line. Omitted:
    /// the `mutation.functionScope` config key, else the changed lines only.
    pub function_scope: Option<bool>,

    /// Kebab-case operator names, for example `relational-operator`.
    /// Omitted: the `mutation.operators` config key, else the default set.
    /// The opt-in operators, such as `block-statement`, run only when named.
    pub operators: Option<Vec<String>>,

    /// Also list the mutants that a syntactic rule proves equivalent, as
    /// `skipped`, with `counts.skipped_by_reason`. The plan leaves them out.
    pub skipped: Option<bool>,

    /// Disable the incremental parse cache.
    pub no_cache: Option<bool>,

    /// Parser thread count (1 to 256); defaults to CPU cores.
    #[schemars(range(min = 1, max = 256))]
    pub threads: Option<usize>,

    /// The Cargo package of a Rust workspace with more than one package.
    /// Valid only on a Rust workspace, where the plan covers the whole package
    /// unless `paths` or `changed_since` is set.
    pub package: Option<String>,
}

/// Parameters for one mutant of a saved mutation report.
#[derive(Deserialize, Serialize, JsonSchema)]
pub struct MutationInspectParams {
    /// The `mutant_id` from a mutation plan or report.
    #[schemars(length(min = 1))]
    pub mutant_id: String,

    /// Path to a saved `fallow mutation` report or `mutation_plan` output.
    /// A relative path resolves against `root`. Without `root`, it resolves
    /// against the working directory of the MCP server. Omitted: the report
    /// that the last `fallow mutation` run saved in the Fallow cache of the
    /// project.
    #[schemars(length(min = 1))]
    pub report: Option<String>,

    /// Path to the authored mutants document of the run (`--mutants`). The
    /// report holds no text of an authored edit, so the code of an authored
    /// mutant needs its entry. A relative path resolves as `report` does.
    #[schemars(length(min = 1))]
    pub mutants: Option<String>,

    /// Project root; defaults to the working directory.
    pub root: Option<String>,

    /// Path to a fallow config file. Used only without `report`, to find the
    /// cache directory that holds the report of the last run.
    pub config: Option<String>,

    /// Allow trusted HTTPS config `extends` for this request. Used only
    /// without `report`, as for `config`. Defaults to false and never grants
    /// process-global trust.
    pub allow_remote_extends: Option<bool>,

    /// The Cargo package of a Rust workspace with more than one package.
    /// Valid only on a Rust workspace.
    pub package: Option<String>,
}

/// Parameters for the open tasks of a saved mutation report.
#[derive(Default, Deserialize, Serialize, JsonSchema)]
pub struct MutationTasksParams {
    /// Path to a saved `fallow mutation --format json` report. A relative
    /// path resolves against `root`. Without `root`, it resolves against the
    /// working directory of the MCP server. Omitted: the report that the last
    /// `fallow mutation` run saved in the Fallow cache of the project.
    #[schemars(length(min = 1))]
    pub report: Option<String>,

    /// Path to the authored mutants document of the run (`--mutants`). The
    /// report holds no text of an authored edit, so the code of an authored
    /// mutant needs its entry. A relative path resolves as `report` does.
    #[schemars(length(min = 1))]
    pub mutants: Option<String>,

    /// Project root; defaults to the working directory.
    pub root: Option<String>,

    /// Path to a fallow config file. Used only without `report`, to find the
    /// cache directory that holds the report of the last run.
    pub config: Option<String>,

    /// Allow trusted HTTPS config `extends` for this request. Used only
    /// without `report`, as for `config`. Defaults to false and never grants
    /// process-global trust.
    pub allow_remote_extends: Option<bool>,
}
