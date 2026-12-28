//! Parse dispatch using immutable session configuration and cache identity.
use super::*;
use fallow_types::discover::FileId;

/// The optional facts that a parse of `config` must give. A fact without a
/// reader in the run is not collected.
pub(super) fn parse_needs(
    config: &ResolvedConfig,
    need_complexity: bool,
) -> fallow_extract::ParseNeeds {
    fallow_types::flag_set!(fallow_extract::ParseNeeds {
        COMPLEXITY: need_complexity,
        CALL_FACTS: config.reads_call_facts(),
        FLAGS: config.reads_feature_flags(),
        COMPONENT_CONTRACTS: config.reads_component_contracts(),
        TEST_SIGNALS: config.reads_test_signals(),
        CHECKED_CREATES: config.reads_checked_creates(),
        SECURITY: config.reads_security_facts(),
    })
}

/// The metrics of a run that reuses parsed modules and parses no file.
pub fn reused_parse_metrics() -> core_backend::ParseMetrics {
    core_backend::ParseMetrics {
        parse_ms: 0.0,
        cache_ms: 0.0,
        cache_hits: 0,
        cache_misses: 0,
        parse_cpu_ms: 0.0,
        cache_rejection: None,
        files_read: 0,
        source_bytes_read: 0,
        parse_cache_bytes_read: 0,
        css_masked_bytes: 0,
        parse_cache_load_ms: 0.0,
    }
}

pub(super) fn parse_files_with_config(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    need_complexity: bool,
    cancellation: Option<&AtomicBool>,
) -> ParsedModules {
    parse_files_observed(config, files, need_complexity, cancellation, None)
}

/// Parse only the production-excluded files for the test-side import scan,
/// using `config`'s isolated cache directory and minimal extraction needs.
pub fn parse_files_for_test_side_scan(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
) -> Vec<ModuleInfo> {
    if files.is_empty() {
        return Vec::new();
    }
    let cache_max_size_bytes = crate::project_config::resolve_cache_max_size_bytes(config);
    let mut cache = if config.no_cache() {
        None
    } else {
        fallow_extract::cache::CacheStore::load(
            config.cache_target(),
            &config.root,
            config.cache_config_hash,
            cache_max_size_bytes,
        )
        .ok()
    };
    let read_started_ns = now_ns();
    let needs = fallow_extract::ParseNeeds::default();
    let parse_result = fallow_extract::parse_all_files_with_markdown(
        files,
        cache.as_ref(),
        &fallow_extract::ParseRequest {
            needs,
            cancellation: None,
            flag_patterns: &config.flags.patterns(),
            mode: config.extraction_mode,
            observer: None,
        },
        |path| config.markdown_sources.dialect(path),
    );
    let mut modules = parse_result.modules;
    for module in &mut modules {
        module.prepare_analysis_facts();
    }
    write_parse_cache(
        config,
        &mut cache,
        &ParseCacheWrite {
            modules: &modules,
            files,
            needs,
            metadata_hits: &parse_result.metadata_hits,
            fingerprint_of: &|file: &DiscoveredFile| {
                source_fingerprint(&file.path).for_content_read_at(read_started_ns)
            },
        },
    );
    modules
}

#[cfg(test)]
std::thread_local! {
    static SKIP_POST_RESOLUTION_RELEASE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static POST_RESOLUTION_RELEASE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Drop resolution-only and inactive-detector `ModuleInfo` payloads before
/// dead-code detectors allocate their working sets.
pub(super) fn release_dead_code_module_payloads(
    config: &ResolvedConfig,
    prelude: &core_backend::DeadCodeBackendPrelude<'_>,
    retain_modules: bool,
    modules: &mut Arc<[ModuleInfo]>,
) {
    #[cfg(test)]
    if SKIP_POST_RESOLUTION_RELEASE.with(std::cell::Cell::get) {
        return;
    }
    if retain_modules {
        return;
    }
    let Some(slice) = Arc::get_mut(modules) else {
        return;
    };
    #[cfg(test)]
    POST_RESOLUTION_RELEASE_COUNT.with(|count| count.set(count.get() + 1));
    let active_custom_rules = config.has_custom_rules()
        && !config
            .runtime
            .contains(fallow_config::ResolvedConfigFlags::SKIP_CUSTOM_RULES);
    let keep_policy_fields = (!config.rule_packs.is_empty()
        || !config.banned_dependencies.is_empty()
        || active_custom_rules)
        && (config.rules.policy_violation != fallow_config::Severity::Off
            || config.overrides.iter().any(|override_config| {
                override_config
                    .rules
                    .policy_violation
                    .is_some_and(|severity| severity != fallow_config::Severity::Off)
            }));
    let keep_complexity = (keep_policy_fields && active_custom_rules)
        || config.rules.thin_wrapper != fallow_config::Severity::Off
        || config.overrides.iter().any(|override_config| {
            override_config
                .rules
                .thin_wrapper
                .is_some_and(|severity| severity != fallow_config::Severity::Off)
        });
    let keep_constant_parameters = config.rules.constant_parameters != fallow_config::Severity::Off
        || config.overrides.iter().any(|override_config| {
            override_config
                .rules
                .constant_parameters
                .is_some_and(|severity| severity != fallow_config::Severity::Off)
        });
    let keep_security_facts = config.reads_security_facts();
    let has_virtual_module_providers = prelude.has_virtual_module_providers();
    let keep = fallow_types::flag_set!(fallow_types::extract::PostResolutionKeep {
        DYNAMIC_IMPORTS: keep_policy_fields || has_virtual_module_providers,
        REQUIRE_CALLS: keep_policy_fields || keep_security_facts || has_virtual_module_providers,
        PROOF_FACTS: keep_policy_fields,
        COMPLEXITY: keep_complexity,
        SECURITY_FACTS: keep_security_facts,
        IMPORT_BINDING_REFERENCES: keep_constant_parameters,
    });
    for module in slice.iter_mut() {
        module.release_post_resolution_payload(keep);
    }
}

impl AnalysisSession {
    /// Clear the one-shot fresh-discovery flag when a session refreshes.
    pub(super) fn clear_fresh_discovery(&mut self) {
        self.config.runtime = self
            .config
            .runtime
            .without(fallow_config::ResolvedConfigFlags::FRESH_DISCOVERY);
    }

    /// Collect per-file metadata fingerprints when this session needs them for
    /// incremental reparses or cross-session warm reuse.
    pub(super) fn parse_fingerprints(&self) -> Option<Vec<SourceFingerprint>> {
        let retain_in_session_cache = !self
            .config
            .runtime
            .contains(fallow_config::ResolvedConfigFlags::FRESH_DISCOVERY);
        let need_fingerprints = retain_in_session_cache
            || self.warm_parse.is_some()
            || self.parsed_cache.lock().is_ok_and(|cache| cache.is_some());
        need_fingerprints
            .then(|| source_fingerprints_for_files(self.files()))
            .flatten()
    }

    /// Drop cached parsed modules so an in-memory base replay can mutate its
    /// `Arc<[ModuleInfo]>` in place without waiting for background session drop.
    pub(crate) fn clear_parsed_cache(&self) {
        if let Ok(mut guard) = self.parsed_cache.lock() {
            *guard = None;
        }
    }

    /// Parse modules for a dead-code pass, including complexity metrics when
    /// requested or when active custom rules may query `facts.complexity`.
    pub(crate) fn parse_dead_code_modules(&self, need_complexity: bool) -> SharedParsedModules {
        let parse_complexity = self.needs_complexity_for_dead_code(need_complexity);
        self.parse_modules(parse_complexity, self.cancellation.as_deref())
    }

    /// Whether a dead-code parse should extract per-function complexity metrics.
    /// Active custom rules may query `facts.complexity`.
    pub(crate) fn needs_complexity_for_dead_code(&self, need_complexity: bool) -> bool {
        if need_complexity {
            return true;
        }
        if !self.config.has_custom_rules()
            || self
                .config
                .runtime
                .contains(fallow_config::ResolvedConfigFlags::SKIP_CUSTOM_RULES)
        {
            return false;
        }
        self.config.rules.policy_violation != fallow_config::Severity::Off
            || self.config.overrides.iter().any(|ov| {
                ov.rules
                    .policy_violation
                    .is_some_and(|sev| sev != fallow_config::Severity::Off)
            })
    }

    /// Run the dead-code analysis, and give the tokens of the duplication
    /// analysis to `tokens` from the same parse.
    ///
    /// `after_parse` runs once after the parse, on a helper thread beside the
    /// module graph and the detectors. The duplication analysis runs there,
    /// so its serial steps do not add to the wall time. Its tokens are then
    /// in memory during the graph build. When the helper thread cannot start,
    /// `after_parse` runs after the dead-code pipeline. A session that has a
    /// kept or a warm parse uses that parse and gives no tokens, and the
    /// duplication analysis then tokenizes the files itself. The session does
    /// not keep the modules of this parse for a later call.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing or analysis fails.
    pub(crate) fn analyze_dead_code_sharing_parse(
        &self,
        need_complexity: bool,
        retain_graph: bool,
        tokens: &crate::duplication::SharedParseTokens,
        after_parse: &(dyn Fn() + Sync),
    ) -> EngineResult<SharedDeadCodeAnalysisArtifacts> {
        self.ensure_not_cancelled("parsing")?;
        let cancellation = self.cancellation.as_deref();
        let parse_complexity = self.needs_complexity_for_dead_code(need_complexity);
        let parse = || self.parse_modules_sharing_parse(parse_complexity, cancellation, tokens);
        let read_scopes = core_backend::begin_analysis_read_scopes();
        let (parsed, prelude) = run_beside(parse, || self.prelude_beside(&read_scopes));
        let SharedParsedModules { modules, metrics } = parsed.unwrap_or_else(parse);
        self.ensure_not_cancelled("the dead-code pipeline")?;
        let pipeline = || {
            run_engine_owned_dead_code_pipeline(EngineDeadCodePipelineInput {
                read_scopes: &read_scopes,
                config: &self.config,
                discovery: &self.discovery,
                prelude: Some(prelude),
                modules,
                metrics,
                collect_usages: true,
                graph: retain_graph.into(),
                retain_modules: need_complexity,
                retain_files: need_complexity,
                cancellation: self.cancellation.as_ref(),
            })
        };
        let (ran_beside, result) = run_beside(after_parse, pipeline);
        if ran_beside.is_none() {
            after_parse();
        }
        result
    }

    /// The plugin and script stage of this session, for a run that parses the
    /// files at the same time.
    pub(crate) fn prelude_beside(
        &self,
        scopes: &core_backend::AnalysisReadScopes,
    ) -> EngineResult<core_backend::DeadCodeBackendPrelude<'_>> {
        core_backend::prepare_dead_code_backend_prelude_beside(
            scopes,
            &self.config,
            &self.discovery,
        )
    }

    pub(crate) fn parse_modules_sharing_parse(
        &self,
        need_complexity: bool,
        cancellation: Option<&AtomicBool>,
        tokens: &crate::duplication::SharedParseTokens,
    ) -> SharedParsedModules {
        let kept = self
            .parsed_cache
            .lock()
            .map_or(true, |cache| cache.is_some());
        if kept || self.warm_parse.is_some() {
            return self.parse_modules(need_complexity, cancellation);
        }
        let ParsedModules {
            modules, metrics, ..
        } = parse_files_observed(
            &self.config,
            self.files(),
            need_complexity,
            cancellation,
            Some(tokens as &dyn fallow_extract::ProgramObserver),
        );
        self.parse_counts.record(SessionParseCounts {
            modules_parsed: metrics.cache_misses,
            disk_cache_hits: metrics.cache_hits,
            modules_reused: 0,
        });
        if !token_is_set(cancellation) {
            self.disk_cache_stale.store(false, Ordering::SeqCst);
        }
        SharedParsedModules {
            modules: modules.into(),
            metrics,
        }
    }
}

pub(super) fn source_fingerprints_for_files(
    files: &[DiscoveredFile],
) -> Option<Vec<SourceFingerprint>> {
    files
        .iter()
        .map(|file| {
            std::fs::metadata(&file.path)
                .ok()
                .map(|metadata| SourceFingerprint::from_metadata(&metadata))
                .filter(|fingerprint| fingerprint.has_known_mtime())
        })
        .collect()
}

fn parse_files_observed(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    need_complexity: bool,
    cancellation: Option<&AtomicBool>,
    observer: Option<&dyn fallow_extract::ProgramObserver>,
) -> ParsedModules {
    let parse_start = Instant::now();
    let cache_max_size_bytes = crate::project_config::resolve_cache_max_size_bytes(config);
    let mut cache_rejection = None;
    let mut parse_cache_bytes_read = 0;
    let mut parse_cache_load_ms = 0.0;
    let mut cache = if config.no_cache() {
        None
    } else {
        let load_start = Instant::now();
        let (loaded, bytes_read) = fallow_extract::cache::CacheStore::load_counting_bytes(
            config.cache_target(),
            &config.root,
            config.cache_config_hash,
            cache_max_size_bytes,
        );
        parse_cache_bytes_read = bytes_read;
        parse_cache_load_ms = load_start.elapsed().as_secs_f64() * 1000.0;
        match loaded {
            Ok(store) => Some(store),
            Err(rejection) => {
                cache_rejection = Some(rejection);
                None
            }
        }
    };
    let read_started_ns = now_ns();
    let parse_result = fallow_extract::parse_all_files_with_markdown(
        files,
        cache.as_ref(),
        &fallow_extract::ParseRequest {
            needs: parse_needs(config, need_complexity),
            cancellation,
            flag_patterns: &config.flags.patterns(),
            mode: config.extraction_mode,
            observer,
        },
        |path| config.markdown_sources.dialect(path),
    );
    record_source_diagnostics(
        config,
        &parse_result.read_failures,
        &parse_result.parse_degradations,
    );
    let mut modules = parse_result.modules;
    for module in &mut modules {
        module.prepare_analysis_facts();
    }
    let parse_ms = parse_start.elapsed().as_secs_f64() * 1000.0;
    let cache_ms = if token_is_set(cancellation) {
        0.0
    } else {
        update_parse_cache_if_enabled(
            config,
            &mut cache,
            &ParseCacheWrite {
                modules: &modules,
                files,
                needs: parse_needs(config, need_complexity),
                metadata_hits: &parse_result.metadata_hits,
                fingerprint_of: &|file: &DiscoveredFile| {
                    source_fingerprint(&file.path).for_content_read_at(read_started_ns)
                },
            },
        )
    };
    let metrics = core_backend::ParseMetrics {
        parse_ms,
        cache_ms,
        cache_hits: parse_result.cache_hits,
        cache_misses: parse_result.cache_misses,
        parse_cpu_ms: parse_result.parse_cpu_ms,
        cache_rejection,
        files_read: parse_result.files_read,
        source_bytes_read: parse_result.source_bytes_read,
        parse_cache_bytes_read,
        css_masked_bytes: parse_result.css_masked_bytes,
        parse_cache_load_ms,
    };
    ParsedModules {
        modules,
        metrics,
        read_failures: parse_result.read_failures,
        parse_degradations: parse_result.parse_degradations,
    }
}

fn update_parse_cache_if_enabled(
    config: &ResolvedConfig,
    cache: &mut Option<fallow_extract::cache::CacheStore>,
    write: &ParseCacheWrite<'_>,
) -> f64 {
    let start = Instant::now();
    write_parse_cache(config, cache, write);
    start.elapsed().as_secs_f64() * 1000.0
}

/// Modules to store in the persisted parse cache, with the fingerprint that
/// each file gets in the cache.
pub(super) struct ParseCacheWrite<'a> {
    pub(super) modules: &'a [ModuleInfo],
    pub(super) files: &'a [DiscoveredFile],
    /// The optional facts that the modules hold.
    pub(super) needs: fallow_extract::ParseNeeds,
    /// Files that the parse served from cache metadata, sorted by id. Their
    /// entries keep the stored fingerprint, and `fingerprint_of` is not called
    /// for them.
    pub(super) metadata_hits: &'a [FileId],
    pub(super) fingerprint_of: &'a dyn Fn(&DiscoveredFile) -> SourceFingerprint,
}

pub(super) fn write_parse_cache(
    config: &ResolvedConfig,
    cache: &mut Option<fallow_extract::cache::CacheStore>,
    write: &ParseCacheWrite<'_>,
) {
    if config.no_cache() {
        return;
    }

    let cache_max_size_bytes = crate::project_config::resolve_cache_max_size_bytes(config);
    let store = cache.get_or_insert_with(|| fallow_extract::cache::CacheStore::new(&config.root));
    if update_parse_cache(store, write)
        && let Err(error) = store.save(
            config.cache_target(),
            config.cache_config_hash,
            cache_max_size_bytes,
        )
    {
        tracing::warn!("Failed to save cache: {error}");
    }
}

/// Mirror of `fallow_core`'s `update_cache` for session-owned parsing. See
/// [`fallow_extract::cache::CacheStore::record_module`] for the rules that keep
/// the complexity and the call facts of an earlier run.
fn update_parse_cache(
    store: &mut fallow_extract::cache::CacheStore,
    write: &ParseCacheWrite<'_>,
) -> bool {
    let ParseCacheWrite {
        modules,
        files,
        needs,
        metadata_hits,
        fingerprint_of,
    } = *write;
    let mut dirty = false;
    for module in modules {
        if fallow_extract::is_metadata_hit(metadata_hits, module.file_id) {
            continue;
        }
        if let Some(file) = files.get(module.file_id.0 as usize) {
            dirty |= store.record_module(&file.path, module, fingerprint_of(file), needs);
        }
    }
    store.retain_paths(files) || dirty
}

fn source_fingerprint(path: &Path) -> SourceFingerprint {
    std::fs::metadata(path).map_or_else(
        |_| SourceFingerprint::new(0, 0),
        |metadata| SourceFingerprint::from_metadata(&metadata),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::ResolvedConfigFlags;

    const SOURCE: &str = "export const alpha = 1;\n";
    const STORED: SourceFingerprint = SourceFingerprint::with_ctime(10, 20, 24);

    /// Store the module of a path that does not exist, then write that module
    /// again. A metadata read of the path gives an empty fingerprint, so a
    /// changed entry shows that the writer read the metadata. Returns whether
    /// the write changed the store, and the stored fingerprint.
    fn rewrite_missing_file(metadata_hits: &[FileId]) -> (bool, SourceFingerprint) {
        let root = std::env::temp_dir().join("fallow-session-cache-no-such-project");
        let path = root.join("api.ts");
        let module = fallow_extract::parse_source_to_module(FileId(0), &path, SOURCE, 0, false);
        let mut store = fallow_extract::cache::CacheStore::new(&root);
        store.record_module(
            &path,
            &module,
            STORED,
            fallow_extract::ParseNeeds::default(),
        );
        let files = [DiscoveredFile {
            id: FileId(0),
            path: path.clone(),
            size_bytes: STORED.file_size,
        }];
        let read_started_ns = now_ns();
        let changed = update_parse_cache(
            &mut store,
            &ParseCacheWrite {
                modules: std::slice::from_ref(&module),
                files: &files,
                needs: fallow_extract::ParseNeeds::default(),
                metadata_hits,
                fingerprint_of: &|file: &DiscoveredFile| {
                    source_fingerprint(&file.path).for_content_read_at(read_started_ns)
                },
            },
        );
        let stored = store
            .get_by_path_only(&path)
            .expect("entry stays in the store")
            .source_fingerprint();
        (changed, stored)
    }

    #[test]
    #[cfg_attr(miri, ignore = "the metadata read is blocked by Miri isolation")]
    fn the_cache_write_skips_the_stat_of_a_metadata_hit() {
        assert_eq!(rewrite_missing_file(&[FileId(0)]), (false, STORED));
    }

    #[test]
    #[cfg_attr(miri, ignore = "the metadata read is blocked by Miri isolation")]
    fn the_cache_write_reads_the_metadata_of_any_other_module() {
        let (changed, stored) = rewrite_missing_file(&[]);
        assert!(changed);
        assert_eq!(stored, SourceFingerprint::new(0, 0));
    }

    const SCANNED_SOURCE: &str = "export function Card({ flag }: { flag?: boolean }) { return <p>{String(flag)}</p>; }\n\
export const enabled = process.env.FEATURE_CHECKOUT === \"1\";\n";

    /// Resolve `config_json` for a project with one component file that also
    /// reads a feature flag.
    fn scanned_project_config(root: &Path, config_json: &str) -> ResolvedConfig {
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"app","private":true,"main":"src/index.tsx"}"#,
        )
        .expect("write package.json");
        std::fs::write(root.join("src/index.tsx"), SCANNED_SOURCE).expect("write source");
        serde_json::from_str::<fallow_config::FallowConfig>(config_json)
            .expect("config parses")
            .resolve(
                root.to_path_buf(),
                fallow_config::OutputFormat::Human,
                1,
                true,
                true,
                None,
            )
    }

    /// Whether the parsed module has flag facts and component contracts.
    fn scan_facts(config: ResolvedConfig) -> (bool, bool) {
        let session = AnalysisSession::from_resolved_config(config).expect("session");
        let modules = session.shared_parsed_modules(false);
        let module = modules.first().expect("one module");
        (
            !module.flag_uses.is_empty(),
            module.component_contracts.is_some(),
        )
    }

    const CLONE: &str = "export function total(items: Item[]): number {\n  let sum = 0;\n  for (const item of items) {\n    if (item.price > 0 && item.count > 0) {\n      sum += item.price * item.count;\n    } else {\n      sum -= item.discount ?? 0;\n    }\n  }\n  return Math.round(sum * 100) / 100;\n}\n";

    #[test]
    fn the_duplication_analysis_runs_on_a_helper_thread_beside_the_dead_code_pipeline() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let mut config = scanned_project_config(root, "{}");
        config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
        std::fs::write(root.join("src/a.ts"), CLONE).expect("write a");
        let session = AnalysisSession::from_resolved_config(config).expect("session");
        let tokens = crate::duplication::SharedParseTokens::new(
            root,
            &fallow_config::DuplicationConfig::default(),
        );
        let caller = std::thread::current().id();
        let ran_on = std::sync::Mutex::new(None);
        session
            .analyze_dead_code_sharing_parse(true, true, &tokens, &|| {
                *ran_on.lock().expect("thread") = Some(std::thread::current().id());
            })
            .expect("analysis");
        let ran_on = ran_on.into_inner().expect("thread");
        assert!(ran_on.is_some(), "the step after the parse must run");
        assert_ne!(ran_on, Some(caller), "the step must not block the pipeline");
    }

    #[test]
    fn the_duplication_analysis_reads_the_tokens_of_the_dead_code_parse() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let mut config = scanned_project_config(root, "{}");
        config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
        std::fs::write(root.join("src/a.ts"), CLONE).expect("write a");
        std::fs::write(root.join("src/b.ts"), CLONE).expect("write b");
        let session = AnalysisSession::from_resolved_config(config).expect("session");
        let duplication = fallow_config::DuplicationConfig::default();
        let tokens = crate::duplication::SharedParseTokens::new(root, &duplication);
        let runs = std::sync::atomic::AtomicUsize::new(0);
        let clone_groups = std::sync::Mutex::new(None);
        session
            .analyze_dead_code_sharing_parse(true, true, &tokens, &|| {
                runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // A file that changes after the parse keeps the tokens of the
                // parse, so the duplication analysis did not read it again.
                std::fs::write(root.join("src/b.ts"), "export const other = 1;\n")
                    .expect("rewrite b");
                let analysis = crate::duplication::find_duplication_sharing_parse(
                    root,
                    session.files(),
                    &duplication,
                    None,
                    None,
                    &tokens,
                );
                *clone_groups.lock().expect("clone groups") =
                    Some(analysis.report.clone_groups.len());
            })
            .expect("analysis");
        assert_eq!(runs.into_inner(), 1);
        assert_eq!(clone_groups.into_inner().expect("clone groups"), Some(1));
    }

    #[test]
    fn a_session_with_a_kept_parse_gives_no_tokens_and_the_duplication_analysis_reads_the_files() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let mut config = scanned_project_config(root, "{}");
        config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
        std::fs::write(root.join("src/a.ts"), CLONE).expect("write a");
        std::fs::write(root.join("src/b.ts"), CLONE).expect("write b");
        let session = AnalysisSession::from_resolved_config(config).expect("session");
        let _kept = session.shared_parsed_modules(true);
        let duplication = fallow_config::DuplicationConfig::default();
        let tokens = crate::duplication::SharedParseTokens::new(root, &duplication);
        let runs = std::sync::atomic::AtomicUsize::new(0);
        let clone_groups = std::sync::Mutex::new(None);
        session
            .analyze_dead_code_sharing_parse(true, true, &tokens, &|| {
                runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::fs::write(root.join("src/b.ts"), "export const other = 1;\n")
                    .expect("rewrite b");
                let analysis = crate::duplication::find_duplication_sharing_parse(
                    root,
                    session.files(),
                    &duplication,
                    None,
                    None,
                    &tokens,
                );
                *clone_groups.lock().expect("clone groups") =
                    Some(analysis.report.clone_groups.len());
            })
            .expect("analysis");
        assert_eq!(runs.into_inner(), 1);
        assert_eq!(clone_groups.into_inner().expect("clone groups"), Some(0));
    }

    #[test]
    fn a_default_run_does_not_collect_flag_facts_or_component_contracts() {
        let project = tempfile::tempdir().expect("project");
        let config = scanned_project_config(project.path(), "{}");
        assert_eq!(scan_facts(config), (false, false));
    }

    #[test]
    fn each_reader_turns_on_its_own_scan() {
        let project = tempfile::tempdir().expect("project");
        let mut flags = scanned_project_config(project.path(), "{}");
        flags.runtime = flags
            .runtime
            .with(ResolvedConfigFlags::FEATURE_FLAGS_REQUESTED);
        assert_eq!(scan_facts(flags), (true, false));

        let contracts = scanned_project_config(
            project.path(),
            r#"{"rules":{"absent-component-prop":"warn"}}"#,
        );
        assert_eq!(scan_facts(contracts), (false, true));

        let override_only = scanned_project_config(
            project.path(),
            r#"{"overrides":[{"files":["src/**"],"rules":{"absent-component-prop":"error"}}]}"#,
        );
        assert_eq!(scan_facts(override_only), (false, true));
    }
    #[test]
    fn session_parse_surfaces_source_read_failure_diagnostic() {
        let project = tempfile::tempdir().expect("create project");
        let root = project.path();
        let paths = ["a.ts", "b.ts", "c.ts"].map(|name| root.join(name));
        for (index, path) in paths.iter().enumerate() {
            std::fs::write(path, format!("export const value{index} = {index};\n"))
                .expect("write source");
        }
        let files: Vec<DiscoveredFile> = paths
            .iter()
            .enumerate()
            .map(|(index, path)| DiscoveredFile {
                id: FileId(u32::try_from(index).expect("test index fits u32")),
                path: path.clone(),
                size_bytes: std::fs::metadata(path).expect("source metadata").len(),
            })
            .collect();
        std::fs::remove_file(&paths[1]).expect("remove source after discovery");
        let config = scanned_project_config(root, "{}");

        let parsed = parse_files_with_config(&config, &files, false, None);

        assert_eq!(
            parsed
                .modules
                .iter()
                .map(|module| module.file_id)
                .collect::<Vec<_>>(),
            vec![FileId(0), FileId(2)]
        );
        let diagnostics = fallow_config::workspace_diagnostics_for(&config);
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.kind.id() == "source-read-failure")
            .expect("source read failure diagnostic");
        assert_eq!(diagnostic.path, paths[1]);
        assert!(matches!(
            diagnostic.kind,
            fallow_config::WorkspaceDiagnosticKind::SourceReadFailure { .. }
        ));
    }
    /// A same-length save that lands after the parse read the file, and before
    /// the run stored the cache, gives the stored module the fingerprint of the
    /// new content. A write in the same timestamp tick as the first write gives
    /// the same result. The next run must still parse the new content.
    #[test]
    fn a_rewrite_after_the_parse_read_misses_the_next_run() {
        use fallow_types::discover::{DiscoveredFile, FileId};

        let project = tempfile::tempdir().expect("create project");
        let path = project.path().join("api.ts");
        let before = "export const alpha = 1;\n";
        let after = "export const bravo = 1;\n";
        assert_eq!(before.len(), after.len());
        std::fs::write(&path, before).expect("write source");
        let discovered = [DiscoveredFile {
            id: FileId(0),
            path: path.clone(),
            size_bytes: u64::try_from(before.len()).expect("source length fits u64"),
        }];

        let read_started_ns = fallow_types::source_fingerprint::now_ns();
        let first = fallow_extract::parse_all_files(&discovered, None, false);
        std::fs::write(&path, after).expect("rewrite source with equal-length content");
        let mut store = fallow_extract::cache::CacheStore::new(project.path());
        update_parse_cache(
            &mut store,
            &ParseCacheWrite {
                modules: &first.modules,
                files: &discovered,
                metadata_hits: &first.metadata_hits,
                needs: fallow_extract::ParseNeeds::ALL
                    .without(fallow_extract::ParseNeeds::COMPLEXITY),
                fingerprint_of: &|file| {
                    source_fingerprint(&file.path).for_content_read_at(read_started_ns)
                },
            },
        );

        let second = fallow_extract::parse_all_files(&discovered, Some(&store), false);
        let exports: Vec<String> = second
            .modules
            .first()
            .expect("second parse produces module")
            .exports
            .iter()
            .map(|export| export.name.to_string())
            .collect();
        assert_eq!(exports, vec!["bravo".to_string()]);
    }
}

#[cfg(test)]
#[path = "session_parse_release_tests.rs"]
mod release_tests;
