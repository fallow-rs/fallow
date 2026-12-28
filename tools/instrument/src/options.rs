//! The JavaScript options of `instrument` and their mapping to the options of
//! the instrumenter and of the wall-time sampling.

use std::collections::BTreeMap;

use fallow_wall_time::WallTimeOptions as CoreWallTimeOptions;
use napi::bindgen_prelude::Either;
use napi_derive::napi;
use oxc_coverage_instrument::{
    CompatProfile as CoreCompatProfile, CounterSet as CoreCounterSet,
    CoverageMapStorage as CoreCoverageMapStorage, DecoratorMode, InputMapCoverage, InputSourceMap,
    InstrumentSourceType as CoreInstrumentSourceType, RangeEnds, TypeScriptOptions,
};

/// Compatibility preset for the generated coverage shape.
#[napi(string_enum = "lowercase")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompatProfile {
    /// Match `istanbul-lib-instrument` wherever the typed model permits it.
    Istanbul,
}

impl From<CompatProfile> for CoreCompatProfile {
    fn from(profile: CompatProfile) -> Self {
        match profile {
            CompatProfile::Istanbul => Self::Istanbul,
        }
    }
}

/// Parser source type supplied explicitly by an embedding host.
#[napi(string_enum = "lowercase")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstrumentSourceType {
    /// ECMAScript module JavaScript.
    Module,
    /// Classic script JavaScript.
    Script,
    /// CommonJS JavaScript.
    CommonJs,
    /// JavaScript with JSX syntax.
    Jsx,
    /// TypeScript without JSX.
    Ts,
    /// TypeScript with JSX syntax.
    Tsx,
}

impl From<InstrumentSourceType> for CoreInstrumentSourceType {
    fn from(source_type: InstrumentSourceType) -> Self {
        match source_type {
            InstrumentSourceType::Module => Self::Module,
            InstrumentSourceType::Script => Self::Script,
            InstrumentSourceType::CommonJs => Self::CommonJs,
            InstrumentSourceType::Jsx => Self::Jsx,
            InstrumentSourceType::Ts => Self::Ts,
            InstrumentSourceType::Tsx => Self::Tsx,
        }
    }
}

/// The counters that the instrumenter adds to the code.
#[napi(string_enum = "lowercase")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CounterSet {
    /// Statement, function and branch counters.
    All,
    /// Function counters only.
    Functions,
}

impl From<CounterSet> for CoreCounterSet {
    fn from(counters: CounterSet) -> Self {
        match counters {
            CounterSet::All => Self::All,
            CounterSet::Functions => Self::Functions,
        }
    }
}

/// Where the instrumented code gets `statementMap`, `fnMap` and `branchMap`.
#[napi(string_enum = "lowercase")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverageMapStorage {
    /// The code has the full coverage map.
    Inline,
    /// The code has the counters only.
    External,
}

impl From<CoverageMapStorage> for CoreCoverageMapStorage {
    fn from(storage: CoverageMapStorage) -> Self {
        match storage {
            CoverageMapStorage::Inline => Self::Inline,
            CoverageMapStorage::External => Self::External,
        }
    }
}

/// Options for the instrument function.
#[napi(object)]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstrumentOptions {
    /// Compatibility preset. Use `istanbul` for strict Istanbul output shape.
    #[napi(ts_type = "CompatProfile | `${CompatProfile}`")]
    pub compat: Option<CompatProfile>,
    /// Explicit parser source type. Overrides filename inference.
    #[napi(ts_type = "InstrumentSourceType | `${InstrumentSourceType}`")]
    pub source_type: Option<InstrumentSourceType>,
    /// Safe standalone identifier for the global coverage variable. Defaults
    /// to `__coverage__`. Names inherited from `Object.prototype` are rejected.
    pub coverage_variable: Option<String>,
    /// Generate a source map for the instrumented output. Defaults to `false`.
    pub source_map: Option<bool>,
    /// Input source map JSON string from a prior transformation.
    pub input_source_map: Option<String>,
    /// Compose `inputSourceMap` into the coverage map during instrumentation.
    ///
    /// The returned `coverageMap`, and the `__coverage__` object baked into the
    /// instrumented `code`, carry original-source positions, are keyed by the
    /// original source path, and embed no `inputSourceMap`. With
    /// `coverageMapStorage: 'external'`, the `__coverage__` object has the
    /// original path and the counters, and no positions.
    ///
    /// A coverage point whose positions have no mapping in `inputSourceMap` is
    /// not instrumented at all: it gets neither a `statementMap` / `fnMap` /
    /// `branchMap` entry nor a counter in the emitted `code`, so the runtime
    /// `__coverage__` object and the emitted counters always agree. Has no
    /// effect when `inputSourceMap` is unset or unusable.
    ///
    /// Defaults to `false`.
    pub compose_input_source_map: Option<bool>,
    /// Compose the output source map with `inputSourceMap`, so it maps the
    /// instrumented code to the original source. Set to `false` when the host
    /// chains source maps itself, as Vite and Rollup do.
    ///
    /// Defaults to `true`.
    pub compose_output_source_map: Option<bool>,
    /// Track truthy-value counts (`bT`) for logical expression operands.
    /// Defaults to `false`.
    pub report_logic: Option<bool>,
    /// Track receiver-safe optional-chaining (`?.`) links as branches.
    /// Receiver-bound optional calls stay native to preserve `this`.
    ///
    /// When `false`, optional chains are left native: no `_oc` helper is emitted
    /// and no `optional-chain` branches are registered. This matches
    /// `istanbul-lib-instrument`, which does not track `?.` as a branch, and
    /// avoids the per-operand helper call in optional-chain-dense hot paths.
    /// Statement and other branch coverage are unaffected.
    ///
    /// Defaults to `true`.
    pub track_optional_chain_branches: Option<bool>,
    /// Class method names to exclude from coverage instrumentation.
    pub ignore_class_methods: Option<Vec<String>>,
    /// Run the TypeScript-strip pass before instrumentation.
    ///
    /// Set this when passing raw TypeScript that has not been pre-transformed by
    /// Babel / tsc / esbuild. When `false`, raw TypeScript passes straight
    /// through: the output contains TypeScript syntax and is not executable as
    /// JavaScript, and no error is returned.
    ///
    /// Defaults to `false`, for callers that supply already-transformed
    /// JavaScript.
    pub strip_typescript: Option<bool>,
    /// Lower TypeScript `experimentalDecorators` syntax (`@Injectable()` /
    /// `@Controller()` style) into runtime `_decorate(...)` calls.
    ///
    /// Mirrors the `experimentalDecorators` flag in `tsconfig.json`. The
    /// instrumented output imports from `@oxc-project/runtime` at execution
    /// time. Has no effect unless `stripTypescript` is also `true`.
    ///
    /// Defaults to `false`.
    pub experimental_decorators: Option<bool>,
    /// Emit TypeScript decorator metadata (`design:type`, `design:paramtypes`,
    /// `design:returntype`) alongside each decorated class, method and property.
    ///
    /// Mirrors the `emitDecoratorMetadata` flag in `tsconfig.json`. Required by
    /// NestJS dependency injection, TypeORM column type inference and
    /// class-validator.
    ///
    /// Requires `experimentalDecorators: true`; the pair
    /// `(experimentalDecorators: false, emitDecoratorMetadata: true)` throws a
    /// JS `Error` rather than being silently promoted. The instrumented output
    /// imports from `@oxc-project/runtime` at execution time. Has no effect
    /// unless `stripTypescript` is also `true`.
    ///
    /// Defaults to `false`.
    pub emit_decorator_metadata: Option<bool>,
    /// Whether the source is compiled under `strictNullChecks`. Mirrors the
    /// `strictNullChecks` flag in `tsconfig.json`.
    ///
    /// Only consulted when `emitDecoratorMetadata` is `true`, where it decides
    /// how a nullable union is written into the emitted `design:type`. With
    /// `true`, `foo: string | null` emits `Object`, matching what `tsc` does
    /// under `strictNullChecks`. With `false`, `null` and `undefined` are elided
    /// from the union first, so the same property emits `String`.
    ///
    /// A mismatch is silent: the code still runs, but NestJS dependency
    /// injection, TypeORM column inference and class-validator read that
    /// metadata and see a different type than `tsc` produced. Set it to match
    /// the `tsconfig.json` the source is compiled with.
    ///
    /// Defaults to `true`, matching `tsc` under `strict`.
    pub strict_null_checks: Option<bool>,
    /// Name an otherwise-anonymous callback argument after its callee.
    ///
    /// `arr.map(cb)` -> `"map"`,
    /// `el.addEventListener("click", () => {})` -> `"addEventListener"`,
    /// `new Promise((res) => {})` -> `"Promise"`.
    ///
    /// `istanbul-lib-instrument` leaves these `(anonymous_N)`. Names inferred
    /// from a binding (variable declarator, property key, assignment target,
    /// default value) still win; this only replaces the `(anonymous_N)` fallback
    /// with a callee-derived name, which is also stable across rebuilds because
    /// the `(anonymous_N)` counter renumbers. Only the callee is used, never a
    /// sibling string argument.
    ///
    /// Defaults to `false`.
    pub name_callback_arguments: Option<bool>,
    /// Record the consequent as the location of arm 0 of an `if` branch.
    ///
    /// `istanbul-lib-instrument` records the whole `if` statement for arm 0.
    /// With this option, arm 0 of `if (a) { b(); } else { c(); }` is
    /// `{ b(); }`. Arm 1 is the alternate, or a zero-width location at the
    /// consequent end when there is no `else`, with or without this option.
    /// The `loc` of the branch stays the whole `if` statement, and no counter
    /// changes. `compat: 'istanbul'` ignores this option.
    ///
    /// Defaults to `false`.
    pub if_consequent_location: Option<bool>,
    /// The counters to add.
    ///
    /// - `'all'`: statement, function and branch counters.
    /// - `'functions'`: function counters only. `statementMap`, `branchMap`, `s`
    ///   and `b` of the coverage map are empty. `fnMap` is equal to that of
    ///   `'all'`, except for some input source maps with several sources that
    ///   `composeInputSourceMap` composes.
    ///
    /// `'functions'` with `reportLogic: true` or
    /// `trackOptionalChainBranches: true` is an error, because these options
    /// need branch counters.
    ///
    /// Defaults to `'all'`.
    #[napi(ts_type = "CounterSet | `${CounterSet}`")]
    pub counters: Option<CounterSet>,
    /// Where the code gets `statementMap`, `fnMap` and `branchMap`.
    ///
    /// - `'inline'`: the code has the full coverage map.
    /// - `'external'`: the code has the counters only, in arrays whose index is
    ///   the counter id. Keep `coverageMap` and `coverageHash` of the result. No
    ///   Istanbul tool can read the runtime object without them.
    ///
    /// Defaults to `'inline'`.
    #[napi(ts_type = "CoverageMapStorage | `${CoverageMapStorage}`")]
    pub coverage_map_storage: Option<CoverageMapStorage>,
    /// Opt-in per-function wall-time instrumentation.
    ///
    /// Pass `true` to enable with the default sample rate (`0.01`, 1 in 100
    /// calls), `{ sampleRate }` to configure the per-call sampling rate in
    /// `(0, 1]`, or `false` / unset to disable.
    ///
    /// Sampled timings are recorded on `globalThis.__fallow_wall_time__[path]`
    /// keyed by the same file path and `fnMap` ids as `globalThis.__coverage__`.
    ///
    /// Cannot be combined with `coverageMapStorage: 'external'`, because
    /// wall-time readers need `fnMap` at runtime.
    ///
    /// A sampled call of a non-async function that returns a plain `Promise`
    /// can return a new promise.
    ///
    /// Defaults to unset (disabled).
    #[serde(default, deserialize_with = "deserialize_wall_time_option")]
    pub wall_time: Option<Either<bool, WallTimeOptions>>,
}

/// Options for opt-in per-function wall-time instrumentation.
#[napi(object)]
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WallTimeOptions {
    /// Fraction of calls sampled per function, in `(0, 1]`.
    ///
    /// Defaults to `0.01` (1 in 100 calls). Set to `1` to sample every call.
    pub sample_rate: Option<f64>,
}

/// Per-function monotonic wall-time aggregates stored at
/// `globalThis.__fallow_wall_time__[path].f[fnId]`.
#[napi(object)]
#[derive(Debug, Clone)]
pub struct FunctionWallTime {
    /// Monotonic count of sampled calls that completed. A call that measures until
    /// a promise settles counts after the promise settles.
    pub samples: f64,
    /// Monotonic sum of sampled total wall time in milliseconds.
    pub total_ms: f64,
    /// Monotonic sum of sampled self time in milliseconds.
    pub self_ms: f64,
    /// Maximum single-call total wall time observed in milliseconds.
    pub max_total_ms: f64,
    /// Monotonic counts of sampled calls by total wall time, in 16 log2 buckets.
    ///
    /// Bucket `0` is below 0.25 ms, bucket `k` is `[2^(k-3), 2^(k-2))` ms, and
    /// bucket `15` is 4096 ms or more.
    pub histogram: Vec<f64>,
}

/// Per-file wall-time entry stored at `globalThis.__fallow_wall_time__[path]`.
#[napi(object)]
#[derive(Debug, Clone)]
pub struct FileWallTime {
    /// File path matching `globalThis.__coverage__[path].path`.
    pub path: String,
    /// Coverage map hash matching `globalThis.__coverage__[path].hash`.
    pub hash: String,
    /// Effective sampling rate in `(0, 1]`, equal to `1 / sampleEvery`.
    pub sample_rate: f64,
    /// Integer sampling stride (`1` samples every call, `100` samples 1 in 100).
    pub sample_every: u32,
    /// Per-function wall-time aggregates keyed by Istanbul `fnMap` id.
    #[napi(ts_type = "Record<string, FunctionWallTime>")]
    pub f: BTreeMap<String, FunctionWallTime>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum WallTimeOptionRaw {
    Bool(bool),
    Options(WallTimeOptions),
}

fn deserialize_wall_time_option<'de, D>(
    deserializer: D,
) -> Result<Option<Either<bool, WallTimeOptions>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<WallTimeOptionRaw> = serde::Deserialize::deserialize(deserializer)?;
    Ok(raw.map(|value| match value {
        WallTimeOptionRaw::Bool(enabled) => Either::A(enabled),
        WallTimeOptionRaw::Options(opts) => Either::B(opts),
    }))
}

/// Map the JS-facing decorator booleans onto [`DecoratorMode`].
///
/// `(experimental = false, metadata = true)` is rejected: the upstream
/// `oxc_transformer` decorator pass is gated on legacy mode, so metadata without
/// decorator lowering has no effect. `strict_null_checks` applies to metadata
/// only, and the other modes ignore it.
fn decorator_mode_from_flags(
    experimental: bool,
    metadata: bool,
    strict_null_checks: bool,
) -> napi::Result<DecoratorMode> {
    match (experimental, metadata) {
        (false, false) => Ok(DecoratorMode::PassThrough),
        (true, false) => Ok(DecoratorMode::Experimental),
        (true, true) => Ok(DecoratorMode::ExperimentalWithMetadata { strict_null_checks }),
        (false, true) => Err(napi::Error::new(
            napi::Status::InvalidArg,
            "emitDecoratorMetadata: true requires experimentalDecorators: true",
        )),
    }
}

/// Split the JavaScript options into those of the instrumenter and those of
/// the wall-time sampling.
pub fn core_instrument_options_from(
    options: Option<InstrumentOptions>,
) -> napi::Result<(
    oxc_coverage_instrument::InstrumentOptions,
    Option<CoreWallTimeOptions>,
)> {
    let Some(options) = options else {
        return Ok(Default::default());
    };

    let experimental = options.experimental_decorators.unwrap_or(false);
    let metadata = options.emit_decorator_metadata.unwrap_or(false);
    // The flags are checked also without `stripTypescript`, so an invalid pair
    // is an error in each call.
    let decorators = decorator_mode_from_flags(
        experimental,
        metadata,
        options.strict_null_checks.unwrap_or(true),
    )?;
    let counters = options.counters.map_or_default(CoreCounterSet::from);
    // The Rust option is `true` by default, so only this layer sees whether the
    // caller asked for these branches.
    if counters == CoreCounterSet::Functions && options.track_optional_chain_branches == Some(true)
    {
        return Err(napi::Error::new(
            napi::Status::InvalidArg,
            "trackOptionalChainBranches: true needs branch counters, and counters: 'functions' has none",
        ));
    }
    let coverage_map_storage = options
        .coverage_map_storage
        .map_or_default(CoreCoverageMapStorage::from);
    let wall_time = wall_time_options_from(options.wall_time)?;
    if wall_time.is_some() && coverage_map_storage == CoreCoverageMapStorage::External {
        return Err(napi::Error::new(
            napi::Status::InvalidArg,
            "wallTime cannot be combined with coverageMapStorage: 'external' because wall-time readers need fnMap at runtime",
        ));
    }
    let typescript = options
        .strip_typescript
        .unwrap_or(false)
        .then(|| TypeScriptOptions::new().with_decorators(decorators));
    let coverage = if options.compose_input_source_map.unwrap_or(false) {
        InputMapCoverage::Compose {
            range_ends: RangeEnds::default(),
        }
    } else {
        InputMapCoverage::Embed
    };
    let chain_output = options.compose_output_source_map.unwrap_or(true);
    let input_source_map = options.input_source_map.map(|json| {
        InputSourceMap::new(json)
            .with_coverage(coverage)
            .with_chain_output(chain_output)
    });
    let core = oxc_coverage_instrument::InstrumentOptions::default()
        .with_compat(options.compat.map(Into::into))
        .with_source_type(options.source_type.map(Into::into))
        .with_coverage_variable(
            options
                .coverage_variable
                .unwrap_or_else(|| "__coverage__".to_string()),
        )
        .with_source_map(options.source_map.unwrap_or(false))
        .with_input_source_map(input_source_map)
        .with_report_logic(options.report_logic.unwrap_or(false))
        .with_track_optional_chain(options.track_optional_chain_branches.unwrap_or(true))
        .with_ignore_class_methods(options.ignore_class_methods.unwrap_or_default())
        .with_typescript(typescript)
        .with_name_callback_arguments(options.name_callback_arguments.unwrap_or(false))
        .with_if_consequent_location(options.if_consequent_location.unwrap_or(false))
        .with_counters(counters)
        .with_coverage_map_storage(coverage_map_storage);
    Ok((core, wall_time))
}

fn wall_time_options_from(
    option: Option<Either<bool, WallTimeOptions>>,
) -> napi::Result<Option<CoreWallTimeOptions>> {
    let Some(option) = option else {
        return Ok(None);
    };
    let rate = match option {
        Either::A(false) => return Ok(None),
        Either::A(true) => CoreWallTimeOptions::DEFAULT_SAMPLE_RATE,
        Either::B(opts) => opts
            .sample_rate
            .unwrap_or(CoreWallTimeOptions::DEFAULT_SAMPLE_RATE),
    };
    let max_stride = f64::from(i32::MAX);
    if !rate.is_finite() || rate <= 0.0 || rate > 1.0 {
        return Err(napi::Error::new(
            napi::Status::InvalidArg,
            format!("wallTime.sampleRate must be a finite number in (0, 1], got {rate}"),
        ));
    }
    let stride = (1.0 / rate).round();
    if !stride.is_finite() || stride < 1.0 || stride > max_stride {
        return Err(napi::Error::new(
            napi::Status::InvalidArg,
            format!(
                "wallTime.sampleRate stride exceeds {}, got {rate}",
                i32::MAX
            ),
        ));
    }
    Ok(Some(CoreWallTimeOptions::new(rate)))
}

#[cfg(test)]
mod tests {
    use oxc_coverage_instrument::{
        CompatProfile as CoreCompatProfile, CounterSet as CoreCounterSet,
        CoverageMapStorage as CoreCoverageMapStorage, DecoratorMode, InputMapCoverage, RangeEnds,
    };

    use super::{
        CompatProfile, CounterSet, CoverageMapStorage, Either, InstrumentOptions,
        core_instrument_options_from, decorator_mode_from_flags,
    };

    fn empty_options() -> InstrumentOptions {
        InstrumentOptions {
            compat: None,
            source_type: None,
            coverage_variable: None,
            source_map: None,
            input_source_map: None,
            compose_input_source_map: None,
            compose_output_source_map: None,
            report_logic: None,
            track_optional_chain_branches: None,
            ignore_class_methods: None,
            strip_typescript: None,
            experimental_decorators: None,
            emit_decorator_metadata: None,
            strict_null_checks: None,
            name_callback_arguments: None,
            if_consequent_location: None,
            counters: None,
            coverage_map_storage: None,
            wall_time: None,
        }
    }

    #[test]
    fn decorator_flags_map_to_core_modes() {
        assert_eq!(
            decorator_mode_from_flags(false, false, true).expect("pass-through mode"),
            DecoratorMode::PassThrough,
        );
        assert_eq!(
            decorator_mode_from_flags(true, false, true).expect("experimental mode"),
            DecoratorMode::Experimental,
        );
        assert_eq!(
            decorator_mode_from_flags(true, true, false).expect("metadata mode"),
            DecoratorMode::ExperimentalWithMetadata {
                strict_null_checks: false
            },
        );
    }

    #[test]
    fn core_options_fill_defaults() {
        let (opts, wall_time) = core_instrument_options_from(None).expect("default options");
        assert_eq!(opts.compat, None);
        assert_eq!(opts.coverage_variable, "__coverage__");
        assert!(!opts.source_map);
        assert!(opts.input_source_map.is_none());
        assert!(!opts.report_logic);
        assert!(opts.track_optional_chain);
        assert_eq!(opts.ignore_class_methods, Vec::<String>::new());
        assert!(opts.typescript.is_none());
        assert!(wall_time.is_none());
        assert!(!opts.name_callback_arguments);
        assert!(!opts.if_consequent_location);
        assert_eq!(opts.counters, CoreCounterSet::All);
        assert_eq!(opts.coverage_map_storage, CoreCoverageMapStorage::Inline);
    }

    #[test]
    fn core_options_map_js_flags() {
        let mut input = empty_options();
        input.compat = Some(CompatProfile::Istanbul);
        input.coverage_variable = Some("__cov".to_string());
        input.source_map = Some(true);
        input.input_source_map = Some(r#"{"version":3}"#.to_string());
        input.compose_input_source_map = Some(true);
        input.compose_output_source_map = Some(false);
        input.report_logic = Some(true);
        input.track_optional_chain_branches = Some(false);
        input.ignore_class_methods = Some(vec!["render".to_string(), "toJSON".to_string()]);
        input.strip_typescript = Some(true);
        input.experimental_decorators = Some(true);
        input.emit_decorator_metadata = Some(true);
        input.strict_null_checks = Some(false);
        input.name_callback_arguments = Some(true);
        input.if_consequent_location = Some(true);

        let (opts, _) = core_instrument_options_from(Some(input)).expect("mapped options");
        assert_eq!(opts.compat, Some(CoreCompatProfile::Istanbul));
        assert_eq!(opts.coverage_variable, "__cov");
        assert!(opts.source_map);
        let input_map = opts.input_source_map.expect("the input source map is set");
        assert_eq!(input_map.json, r#"{"version":3}"#);
        assert_eq!(
            input_map.coverage,
            InputMapCoverage::Compose {
                range_ends: RangeEnds::NextToken
            },
        );
        assert!(!input_map.chain_output);
        assert!(opts.report_logic);
        assert!(!opts.track_optional_chain);
        assert_eq!(opts.ignore_class_methods, ["render", "toJSON"]);
        assert_eq!(
            opts.typescript.expect("the strip pass is on").decorators,
            DecoratorMode::ExperimentalWithMetadata {
                strict_null_checks: false
            },
        );
        assert!(opts.name_callback_arguments);
        assert!(opts.if_consequent_location);
    }

    #[test]
    fn absent_strict_null_checks_means_true() {
        let mut input = empty_options();
        input.strip_typescript = Some(true);
        input.experimental_decorators = Some(true);
        input.emit_decorator_metadata = Some(true);

        let (opts, _) = core_instrument_options_from(Some(input)).expect("mapped options");
        assert_eq!(
            opts.typescript.expect("the strip pass is on").decorators,
            DecoratorMode::ExperimentalWithMetadata {
                strict_null_checks: true
            },
        );
    }

    #[test]
    fn absent_compose_output_source_map_means_true() {
        let mut input = empty_options();
        input.input_source_map = Some(r#"{"version":3}"#.to_string());

        let (opts, _) = core_instrument_options_from(Some(input)).expect("mapped options");
        let input_map = opts.input_source_map.expect("the input source map is set");
        assert!(input_map.chain_output);
        assert_eq!(input_map.coverage, InputMapCoverage::Embed);
    }

    #[test]
    fn core_options_reject_metadata_without_experimental_decorators() {
        let mut input = empty_options();
        input.emit_decorator_metadata = Some(true);

        let err = core_instrument_options_from(Some(input)).expect_err("invalid decorator flags");
        assert_eq!(
            err.to_string(),
            "InvalidArg, emitDecoratorMetadata: true requires experimentalDecorators: true",
        );
    }

    #[test]
    fn core_options_map_compact_coverage_flags() {
        let mut input = empty_options();
        input.counters = Some(CounterSet::Functions);
        input.coverage_map_storage = Some(CoverageMapStorage::External);

        let (opts, wall_time) = core_instrument_options_from(Some(input)).expect("mapped options");
        assert_eq!(opts.counters, CoreCounterSet::Functions);
        assert_eq!(opts.coverage_map_storage, CoreCoverageMapStorage::External);
        assert!(wall_time.is_none());
    }

    #[test]
    fn core_options_reject_optional_chain_branches_with_function_counters() {
        let mut input = empty_options();
        input.counters = Some(CounterSet::Functions);
        input.track_optional_chain_branches = Some(true);

        let err = core_instrument_options_from(Some(input))
            .expect_err("optional-chain branches require branch counters");
        assert_eq!(
            err.to_string(),
            "InvalidArg, trackOptionalChainBranches: true needs branch counters, and counters: 'functions' has none",
        );
    }

    #[test]
    fn core_options_reject_wall_time_with_external_storage() {
        let mut input = empty_options();
        input.coverage_map_storage = Some(CoverageMapStorage::External);
        input.wall_time = Some(Either::A(true));

        let err = core_instrument_options_from(Some(input))
            .expect_err("wallTime requires inline coverageMapStorage");
        assert_eq!(
            err.to_string(),
            "InvalidArg, wallTime cannot be combined with coverageMapStorage: 'external' because wall-time readers need fnMap at runtime",
        );
    }

    #[test]
    fn core_options_allow_wall_time_with_function_counters_and_inline_storage() {
        let mut input = empty_options();
        input.counters = Some(CounterSet::Functions);
        input.coverage_map_storage = Some(CoverageMapStorage::Inline);
        input.wall_time = Some(Either::A(true));

        let (opts, wall_time) = core_instrument_options_from(Some(input)).expect("valid options");
        assert_eq!(opts.counters, CoreCounterSet::Functions);
        assert_eq!(opts.coverage_map_storage, CoreCoverageMapStorage::Inline);
        assert!(wall_time.is_some());
    }
}
