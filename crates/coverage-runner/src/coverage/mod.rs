//! `fallow coverage` - runtime coverage onboarding and inventory upload.
//!
//! Runtime coverage commands:
//!
//! - `setup`: resumable license, sidecar, recipe and first-analysis setup.
//! - `analyze`: focused runtime coverage analysis. Local mode reads a coverage
//!   artifact; cloud mode explicitly fetches runtime facts from Fallow Cloud.
//! - `upload-inventory`: push a static function inventory to Fallow Cloud,
//!   pairing runtime coverage with the complete static function list.
//! - `upload-source-maps`: push build source maps so bundled runtime coverage
//!   can resolve back to original source files. Each map also carries the
//!   line starts of its generated script (`x_fallow_line_starts`).
//! - `review-packet`: read the production facts of changed files or functions
//!   from Fallow Cloud in one small request.
//! - `deployment-changes`: read how production behavior changed between two
//!   deployments.

use std::ffi::OsStr;
use std::fmt::Write as FmtWrite;
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use fallow_config::{OutputFormat, PackageJson, WorkspaceInfo, atomic_write};
use fallow_license::{DEFAULT_HARD_FAIL_DAYS, LicenseError, LicenseStatus};
use fallow_types::serde_path;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::exit_codes::{
    ErrorExitCode, INVALID_INPUT, RUNTIME_COVERAGE_SIDECAR, exit_invalid_input,
};
use crate::health::coverage as runtime_coverage;
use crate::license;
use setup_recipe::{RecipeOutcome, final_recipe_line, run_setup_recipe_step};

pub use analyze::benchmark_local_json;
pub use analyze::{AnalyzeArgs, AnalyzeArgsFlags};
pub use cloud_reads::{DeploymentChangesArgs, ReviewPacketArgs};
pub use setup_cloud::CloudSetupArgs;
pub use test_cost_report::TestCostReportArgs;
pub use upload_inventory::{UploadInventoryArgs, UploadInventoryArgsFlags};
pub use upload_source_maps::UploadSourceMapsArgs;
pub use upload_static_findings::UploadStaticFindingsArgs;
pub use upload_test_intelligence::UploadTestIntelligenceArgs;

mod analyze;
use fallow_connect::cloud::cloud_client;
pub use fallow_engine::health::runtime_inventory::caller_attribution;
mod cloud_context_ids;
mod cloud_join;
mod cloud_reads;
mod cloud_rows;
mod cloud_safety;
use fallow_connect::cloud::cloud_transport;
pub use fallow_connect::cloud::credentials;
mod generated_line_starts;
use fallow_connect::cloud::partial_capture;
pub mod risk_band;
pub mod setup_cloud;
mod setup_recipe;
mod source_map_sources;
mod test_cost_report;
mod test_timings;
pub mod upload_common;
mod upload_inventory;
mod upload_source_maps;
mod upload_static_findings;
mod upload_test_intelligence;
use fallow_connect::cloud::vercel_upload;

const COVERAGE_DOCS_URL: &str = "https://fallow.tools/docs/analysis/runtime-coverage/";
pub use crate::exit_codes::RUNTIME_COVERAGE_SIDECAR_EXIT_CODE as COVERAGE_SETUP_FAILED_EXIT_CODE;
const SETUP_STATE_SCHEMA_VERSION: u8 = 1;

/// Subcommands for `fallow coverage`.
#[derive(Debug, Clone)]
pub enum CoverageSubcommand {
    /// Resumable first-run setup flow.
    Setup(SetupArgs),
    /// Fallow Cloud setup plan, with an optional wait for the first data.
    SetupCloud(CloudSetupArgs),
    /// Analyze runtime coverage from a local artifact or explicit cloud source.
    Analyze(AnalyzeArgs),
    /// Upload a static function inventory to Fallow Cloud.
    UploadInventory(UploadInventoryArgs),
    /// Upload JavaScript source maps to Fallow Cloud.
    UploadSourceMaps(UploadSourceMapsArgs),
    /// Upload static dead-code findings to Fallow Cloud.
    UploadStaticFindings(UploadStaticFindingsArgs),
    /// Upload test timings, static reach, and mutation outcomes to Fallow Cloud.
    UploadTestIntelligence(UploadTestIntelligenceArgs),
    /// Read the production facts of changed functions from Fallow Cloud.
    ReviewPacket(ReviewPacketArgs),
    /// Read the deployment change report from Fallow Cloud.
    DeploymentChanges(DeploymentChangesArgs),
    /// Read the Test Cost vs Protection report from Fallow Cloud.
    TestCostReport(TestCostReportArgs),
}

fallow_types::flag_set! {
    /// Flags for [`RunContext`].
    pub(crate) struct RunContextFlags {
        QUIET,
        NO_CACHE,
        EXPLAIN,
        ALLOW_REMOTE_EXTENDS,
    }
}

/// Context shared by `fallow coverage` subcommands.
pub struct RunContext<'a> {
    pub root: &'a Path,
    pub config_path: &'a Option<PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    pub(crate) flags: RunContextFlags,

    pub threads: usize,

    /// The run inputs of the command line. `None` in a benchmark hook and a
    /// unit test, which resolve the inputs of
    /// [`crate::cli_production::benchmark_inputs`].
    pub run_inputs: Option<&'a fallow_config::RunInputs>,
}

#[path = "run_context.rs"]
mod run_context;

fallow_types::flag_set! {
    /// Arguments for `fallow coverage setup`.
    pub struct SetupArgs {
        /// Accept all prompts automatically.
        YES,
        /// Print instructions instead of prompting.
        NON_INTERACTIVE,
        /// Emit deterministic JSON instructions without prompts, writes, installs, or network calls.
        JSON,
        /// Include field definitions and warning semantics in JSON output.
        EXPLAIN,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameworkKind {
    NextJs,
    NestJs,
    Nuxt,
    SvelteKit,
    Astro,
    Remix,
    ViteBrowser,
    PlainNode,
    Other,
}

impl FrameworkKind {
    const fn label(self) -> &'static str {
        match self {
            Self::NextJs => "Next.js project",
            Self::NestJs => "NestJS project",
            Self::Nuxt => "Nuxt app",
            Self::SvelteKit => "SvelteKit app",
            Self::Astro => "Astro app",
            Self::Remix => "Remix app",
            Self::ViteBrowser => "Vite browser app",
            Self::PlainNode => "Node service",
            Self::Other => "custom project",
        }
    }

    const fn runtime_targets(self) -> &'static [&'static str] {
        match self {
            Self::NextJs | Self::Nuxt | Self::SvelteKit | Self::Astro | Self::Remix => {
                &["node", "browser"]
            }
            Self::ViteBrowser => &["browser"],
            Self::NestJs | Self::PlainNode | Self::Other => &["node"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageManager {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

impl PackageManager {
    const fn label(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
        }
    }

    /// The command that adds a runtime dependency when the user runs it in
    /// `root`. At the root of a Yarn 1 workspace project, Yarn 1 refuses
    /// `add` without `-W`.
    fn add_runtime_package_command(self, root: &Path, package: &str) -> String {
        match self {
            Self::Npm => format!("npm install {package}"),
            Self::Pnpm => format!("pnpm add {package}"),
            Self::Yarn if fallow_config::PackageManager::Yarn.needs_workspace_root_flag(root) => {
                format!("yarn add -W {package}")
            }
            Self::Yarn => format!("yarn add {package}"),
            Self::Bun => format!("bun add {package}"),
        }
    }

    /// The sidecar install command that runs in `root`. At the root of a
    /// Yarn 1 workspace project, Yarn 1 refuses `add` without `-W`.
    fn install_args(self, root: &Path) -> (&'static str, Vec<&'static str>) {
        const SIDECAR: &str = "@fallow-cli/fallow-cov";
        match self {
            Self::Npm => ("npm", vec!["install", "--save-dev", SIDECAR]),
            Self::Pnpm => ("pnpm", vec!["add", "-D", SIDECAR]),
            Self::Yarn if fallow_config::PackageManager::Yarn.needs_workspace_root_flag(root) => {
                ("yarn", vec!["add", "-D", "-W", SIDECAR])
            }
            Self::Yarn => ("yarn", vec!["add", "-D", SIDECAR]),
            Self::Bun => ("bun", vec!["add", "-d", SIDECAR]),
        }
    }

    fn install_command(self, root: &Path) -> String {
        let (program, args) = self.install_args(root);
        format!("{program} {}", args.join(" "))
    }

    fn run_script(self, script: &str) -> String {
        match self {
            Self::Npm => format!("npm run {script}"),
            Self::Pnpm => format!("pnpm {script}"),
            Self::Yarn => format!("yarn {script}"),
            Self::Bun => format!("bun run {script}"),
        }
    }

    fn exec_binary(self, binary: &str, args: &[&str]) -> String {
        let suffix = if args.is_empty() {
            String::new()
        } else {
            format!(" {}", args.join(" "))
        };
        match self {
            Self::Npm => format!("npx {binary}{suffix}"),
            Self::Pnpm => format!("pnpm exec {binary}{suffix}"),
            Self::Yarn => format!("yarn {binary}{suffix}"),
            Self::Bun => format!("bunx {binary}{suffix}"),
        }
    }
}

#[derive(Debug, Clone)]
struct CoverageSetupContext {
    framework: FrameworkKind,
    package_manager: Option<PackageManager>,
    has_build_script: bool,
    has_start_script: bool,
    has_preview_script: bool,
    node_entry_path: String,
}

#[derive(Debug, Clone)]
struct CoverageSetupMember {
    name: String,
    root: PathBuf,
    context: CoverageSetupContext,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct CoverageSetupState {
    schema_version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    license: Option<SetupLicenseState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sidecar: Option<SetupSidecarState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recipe: Option<SetupRecipeState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completed_at: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct SetupLicenseState {
    fingerprint: String,
    updated_at: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct SetupSidecarState {
    #[serde(serialize_with = "serde_path::serialize")]
    path: PathBuf,
    checksum: String,
    updated_at: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct SetupRecipeState {
    #[serde(serialize_with = "serde_path::serialize")]
    path: PathBuf,
    checksum: String,
    context_fingerprint: String,
    updated_at: i64,
}

#[derive(Debug)]
struct CoverageSetupLock {
    file: File,
}

impl Drop for CoverageSetupLock {
    /// Unlocks the file, because a close alone can keep the lock. A child that
    /// another thread forks holds a copy of the descriptor until it calls
    /// exec, and the lock stays until each copy is closed (issue #6742).
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl Default for CoverageSetupState {
    fn default() -> Self {
        Self {
            schema_version: SETUP_STATE_SCHEMA_VERSION,
            license: None,
            sidecar: None,
            recipe: None,
            completed_at: None,
        }
    }
}

impl CoverageSetupLock {
    fn try_acquire(root: &Path) -> Result<Self, String> {
        let lock_path = setup_lock_path(root);
        ensure_fallow_dir(root, &lock_path)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|err| format!("failed to open {}: {err}", lock_path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(std::fs::TryLockError::WouldBlock) => Err(format!(
                "another fallow coverage setup is already running for this project. \
                 The advisory lock is at {}; retry after that process finishes.",
                display_relative(root, &lock_path)
            )),
            Err(std::fs::TryLockError::Error(err)) => {
                Err(format!("failed to lock {}: {err}", lock_path.display()))
            }
        }
    }
}

impl CoverageSetupContext {
    fn script_runner(&self) -> PackageManager {
        self.package_manager.unwrap_or(PackageManager::Npm)
    }

    fn build_command(&self) -> Option<String> {
        if self.has_build_script {
            return Some(self.script_runner().run_script("build"));
        }
        match self.framework {
            FrameworkKind::NextJs => Some(self.script_runner().exec_binary("next", &["build"])),
            FrameworkKind::Nuxt => Some(self.script_runner().exec_binary("nuxi", &["build"])),
            FrameworkKind::Astro => Some(self.script_runner().exec_binary("astro", &["build"])),
            FrameworkKind::Remix => Some(self.script_runner().exec_binary("remix", &["build"])),
            FrameworkKind::SvelteKit => Some(self.script_runner().exec_binary("vite", &["build"])),
            FrameworkKind::ViteBrowser => {
                Some(self.script_runner().exec_binary("vite", &["build"]))
            }
            FrameworkKind::NestJs | FrameworkKind::PlainNode | FrameworkKind::Other => None,
        }
    }

    fn run_command(&self) -> String {
        if self.has_preview_script
            && matches!(
                self.framework,
                FrameworkKind::Nuxt | FrameworkKind::SvelteKit | FrameworkKind::Astro
            )
        {
            return self.script_runner().run_script("preview");
        }
        if self.has_start_script {
            return self.script_runner().run_script("start");
        }
        match self.framework {
            FrameworkKind::NextJs => self.script_runner().exec_binary("next", &["start"]),
            FrameworkKind::Nuxt => self.script_runner().exec_binary("nuxi", &["preview"]),
            FrameworkKind::Astro => self.script_runner().exec_binary("astro", &["preview"]),
            FrameworkKind::SvelteKit | FrameworkKind::ViteBrowser => {
                self.script_runner().exec_binary("vite", &["preview"])
            }
            FrameworkKind::Remix => "node ./build/index.js".to_owned(),
            FrameworkKind::NestJs => "node dist/main.js".to_owned(),
            FrameworkKind::PlainNode | FrameworkKind::Other => "node dist/server.js".to_owned(),
        }
    }
}

/// Dispatch a `fallow coverage <sub>` invocation.
pub fn run(subcommand: CoverageSubcommand, ctx: &RunContext<'_>) -> ExitCode {
    match subcommand {
        CoverageSubcommand::Setup(args) => run_setup(
            args,
            ctx.root,
            ctx.json_style,
            &runtime_coverage::SidecarSearch::from_process(),
        ),
        CoverageSubcommand::SetupCloud(args) => setup_cloud::run(&args, ctx.root, ctx.json_style),
        CoverageSubcommand::Analyze(args) => analyze::run(&args, ctx),
        CoverageSubcommand::UploadInventory(args) => {
            upload_inventory::run(&args, ctx.root, &|| ctx.upload_run())
        }
        CoverageSubcommand::UploadSourceMaps(args) => upload_source_maps::run(&args, ctx.root),
        CoverageSubcommand::UploadStaticFindings(args) => {
            upload_static_findings::run(&args, ctx.root, &|| ctx.upload_run())
        }
        CoverageSubcommand::UploadTestIntelligence(args) => {
            upload_test_intelligence::run(&args, ctx)
        }
        CoverageSubcommand::ReviewPacket(args) => cloud_reads::run_review_packet(&args, ctx),
        CoverageSubcommand::DeploymentChanges(args) => {
            cloud_reads::run_deployment_changes(&args, ctx)
        }
        CoverageSubcommand::TestCostReport(args) => test_cost_report::run(&args, ctx),
    }
}

fn setup_state_path(root: &Path) -> PathBuf {
    root.join(".fallow").join("setup.json")
}

fn setup_lock_path(root: &Path) -> PathBuf {
    root.join(".fallow").join("setup.lock")
}

/// Create `<root>/.fallow` for `file`, unless `file` or a directory on the
/// way to it is a symlink that resolves outside the project.
fn ensure_fallow_dir(root: &Path, file: &Path) -> Result<(), String> {
    refuse_outside_link(root, file)?;
    let dir = root.join(".fallow");
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create {}: {err}", dir.display()))
}

fn load_setup_state(root: &Path) -> CoverageSetupState {
    let path = setup_state_path(root);
    let Ok(content) = fallow_engine::saved_file::read_saved_file(root, &path) else {
        return CoverageSetupState::default();
    };
    match serde_json::from_str::<CoverageSetupState>(&content) {
        Ok(state) if state.schema_version == SETUP_STATE_SCHEMA_VERSION => state,
        Ok(_) => {
            errln!(
                "fallow coverage setup: ignoring incompatible setup state at {}",
                display_relative(root, &path)
            );
            CoverageSetupState::default()
        }
        Err(err) => {
            errln!(
                "fallow coverage setup: ignoring unreadable setup state at {}: {}",
                display_relative(root, &path),
                fallow_engine::saved_file::json_error_position(&err)
            );
            CoverageSetupState::default()
        }
    }
}

fn save_setup_state(root: &Path, state: &CoverageSetupState) -> Result<(), String> {
    let path = setup_state_path(root);
    ensure_fallow_dir(root, &path)?;
    let content = serde_json::to_vec_pretty(state)
        .map_err(|err| format!("failed to serialize {}: {err}", path.display()))?;
    atomic_write(&path, &content)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))
}

fn mark_setup_completed(state: &mut CoverageSetupState) {
    state.completed_at = Some(fallow_license::current_unix_seconds());
}

fn license_status_is_setup_acceptable(status: &Result<LicenseStatus, LicenseError>) -> bool {
    matches!(
        status,
        Ok(LicenseStatus::Valid { .. }
            | LicenseStatus::ExpiredWarning { .. }
            | LicenseStatus::ExpiredWatermark { .. })
    )
}

/// The state of the active license, and the fingerprint of the JWT it is for.
fn active_license(
    key: &ed25519_dalek::VerifyingKey,
) -> (Result<LicenseStatus, LicenseError>, Option<String>) {
    match fallow_license::load_and_verify_with_raw(key, DEFAULT_HARD_FAIL_DAYS) {
        Ok((jwt, status)) => (Ok(status), jwt.map(|jwt| hash_bytes(jwt.as_bytes()))),
        Err(error) => (Err(error), None),
    }
}

fn license_state_is_current(
    state: &CoverageSetupState,
    status: &Result<LicenseStatus, LicenseError>,
    fingerprint: Option<&str>,
) -> bool {
    if !license_status_is_setup_acceptable(status) {
        return false;
    }
    let Some(recorded) = state.license.as_ref() else {
        return false;
    };
    fingerprint == Some(recorded.fingerprint.as_str())
}

fn record_current_license_state(state: &mut CoverageSetupState, fingerprint: Option<String>) {
    state.license = fingerprint.map(|fingerprint| SetupLicenseState {
        fingerprint,
        updated_at: fallow_license::current_unix_seconds(),
    });
}

fn sidecar_state_is_current(
    state: &CoverageSetupState,
    root: &Path,
    search: &runtime_coverage::SidecarSearch,
) -> bool {
    let Some(recorded) = state.sidecar.as_ref() else {
        return false;
    };
    if search.has_env_override() || !recorded.path.is_file() {
        return false;
    }
    if runtime_coverage::discover_sidecar_with(Some(root), search)
        .ok()
        .as_deref()
        != Some(recorded.path.as_path())
    {
        return false;
    }
    hash_file(&recorded.path).as_deref() == Some(recorded.checksum.as_str())
}

fn record_sidecar_state(state: &mut CoverageSetupState, path: PathBuf) -> Result<(), String> {
    let checksum =
        hash_file(&path).ok_or_else(|| format!("failed to hash sidecar {}", path.display()))?;
    state.sidecar = Some(SetupSidecarState {
        path,
        checksum,
        updated_at: fallow_license::current_unix_seconds(),
    });
    Ok(())
}

fn recipe_state_is_current(
    state: &CoverageSetupState,
    root: &Path,
    context: &CoverageSetupContext,
    expected_contents: &str,
) -> bool {
    let Some(recorded) = state.recipe.as_ref() else {
        return false;
    };
    if recorded.context_fingerprint != setup_context_fingerprint(context) {
        return false;
    }
    if recorded.path != recipe_path(root) || !recorded.path.is_file() {
        return false;
    }
    let expected_checksum = hash_bytes(expected_contents.as_bytes());
    recorded.checksum == expected_checksum
        && hash_file(&recorded.path).as_deref() == Some(expected_checksum.as_str())
}

fn record_recipe_state(
    state: &mut CoverageSetupState,
    path: PathBuf,
    context: &CoverageSetupContext,
    contents: &str,
) {
    state.recipe = Some(SetupRecipeState {
        path,
        checksum: hash_bytes(contents.as_bytes()),
        context_fingerprint: setup_context_fingerprint(context),
        updated_at: fallow_license::current_unix_seconds(),
    });
}

fn setup_context_fingerprint(context: &CoverageSetupContext) -> String {
    hash_bytes(setup_context_key(context).as_bytes())
}

fn setup_context_key(context: &CoverageSetupContext) -> String {
    format!(
        "{:?}|{:?}|{}|{}|{}|{}|{}|{}",
        context.framework,
        context.package_manager,
        context.has_build_script,
        context.has_start_script,
        context.has_preview_script,
        context.node_entry_path,
        context.build_command().unwrap_or_default(),
        context.run_command()
    )
}

fn hash_file(path: &Path) -> Option<String> {
    let bytes = fallow_io::read_guard::read_regular_file(path).ok()?;
    Some(hash_bytes(&bytes))
}

fn hash_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity("sha256:".len() + digest.len() * 2);
    output.push_str("sha256:");
    for byte in digest {
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

fn run_setup(
    args: SetupArgs,
    root: &Path,
    json_style: crate::json_style::JsonStyle,
    search: &runtime_coverage::SidecarSearch,
) -> ExitCode {
    if args.contains(SetupArgs::JSON) {
        return run_setup_json(root, args.contains(SetupArgs::EXPLAIN), json_style);
    }

    let _lock = match CoverageSetupLock::try_acquire(root) {
        Ok(lock) => lock,
        Err(message) => {
            errln!("fallow coverage setup: {message}");
            return exit_invalid_input();
        }
    };
    let mut setup_state = load_setup_state(root);

    print_setup_intro(root);

    if let Err(exit) = run_setup_license_step(root, args, &mut setup_state) {
        return exit;
    }

    let context = detect_setup_context(root);
    if let Err(exit) = run_setup_sidecar_step(root, args, &context, &mut setup_state, search) {
        return exit;
    }

    let recipe = match run_setup_recipe_step(root, &context, &mut setup_state) {
        Ok(recipe) => recipe,
        Err(exit) => return exit,
    };

    mark_setup_completed(&mut setup_state);
    if let Err(message) = save_setup_state(root, &setup_state) {
        errln!("fallow coverage setup: {message}");
        return exit_invalid_input();
    }

    run_setup_final_step(root, &context, &recipe)
}

fn print_setup_intro(root: &Path) {
    fallow_output::stdoutln!("fallow coverage setup");
    fallow_output::stdoutln!("");
    fallow_output::stdoutln!(
        "What \"runtime coverage\" means: fallow looks at which functions actually"
    );
    fallow_output::stdoutln!(
        "ran in your deployed app, so it can say \"this code is never called\" with"
    );
    fallow_output::stdoutln!("proof, not just \"this code has no static references.\"");
    fallow_output::stdoutln!(
        "Setup progress is saved at {} so interrupted runs can resume.",
        display_relative(root, &setup_state_path(root))
    );
    fallow_output::stdoutln!("");
}

fn run_setup_license_step(
    root: &Path,
    args: SetupArgs,
    setup_state: &mut CoverageSetupState,
) -> Result<(), ExitCode> {
    let key =
        license::verifying_key().map_err(|message| setup_error_exit(&message, INVALID_INPUT))?;
    let (license_state, fingerprint) = active_license(&key);
    if license_state_is_current(setup_state, &license_state, fingerprint.as_deref()) {
        fallow_output::stdoutln!("Step 1/4: License check... ok (resumed).");
        return Ok(());
    }

    if let Some(exit) = handle_license_step(root, args, &license_state) {
        return Err(exit);
    }
    let (license_state, fingerprint) = active_license(&key);
    if license_status_is_setup_acceptable(&license_state) {
        record_current_license_state(setup_state, fingerprint);
        save_setup_state(root, setup_state)
            .map_err(|message| setup_error_exit(&message, INVALID_INPUT))?;
    } else {
        setup_state.license = None;
    }
    Ok(())
}

fn run_setup_sidecar_step(
    root: &Path,
    args: SetupArgs,
    context: &CoverageSetupContext,
    setup_state: &mut CoverageSetupState,
    search: &runtime_coverage::SidecarSearch,
) -> Result<(), ExitCode> {
    if sidecar_state_is_current(setup_state, root, search) {
        print_resumed_sidecar_step(setup_state);
        return Ok(());
    }

    if let Some(exit) = handle_sidecar_step(root, args, context.package_manager, search) {
        return Err(exit);
    }
    let path = runtime_coverage::discover_sidecar_with(Some(root), search)
        .map_err(|message| setup_error_exit(&message, RUNTIME_COVERAGE_SIDECAR))?;
    record_sidecar_state(setup_state, path)
        .and_then(|()| save_setup_state(root, setup_state))
        .map_err(|message| setup_error_exit(&message, INVALID_INPUT))
}

fn print_resumed_sidecar_step(setup_state: &CoverageSetupState) {
    if let Some(sidecar) = setup_state.sidecar.as_ref() {
        fallow_output::stdoutln!(
            "Step 2/4: Sidecar check... ok ({}) (resumed).",
            sidecar.path.to_string_lossy()
        );
    }
}

fn run_setup_final_step(
    root: &Path,
    context: &CoverageSetupContext,
    recipe: &RecipeOutcome,
) -> ExitCode {
    if let Some(coverage_path) = detect_coverage_artifact(root) {
        fallow_output::stdoutln!(
            "Step 4/4: Coverage found at {}",
            display_relative(root, &coverage_path)
        );
        fallow_output::stdoutln!(
            "Running fallow health --runtime-coverage {} ...",
            display_relative(root, &coverage_path)
        );
        let exit = run_health_analysis(root, &coverage_path);
        print_upload_inventory_hint();
        return exit;
    }

    fallow_output::stdoutln!("Step 4/4: Collecting coverage for your app.");
    fallow_output::stdoutln!("  -> Detected: {}.", context.framework.label());
    fallow_output::stdoutln!(
        "{}",
        final_recipe_line(root, recipe, context.framework.label())
    );
    fallow_output::stdoutln!(
        "  -> Run your app with the instrumentation on, then re-run this command."
    );
    print_upload_inventory_hint();
    ExitCode::SUCCESS
}

fn setup_error_exit(message: &str, code: ErrorExitCode) -> ExitCode {
    errln!("fallow coverage setup: {message}");
    ExitCode::from(code)
}

fn run_setup_json(
    root: &Path,
    explain: bool,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let payload = build_setup_json(root, explain);
    match render_setup_json(&payload, json_style) {
        Ok(json) => {
            fallow_output::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            errln!("fallow coverage setup: failed to write JSON output: {err}");
            exit_invalid_input()
        }
    }
}

fn render_setup_json(
    payload: &serde_json::Value,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, serde_json::Error> {
    json_style.serialize(payload)
}

#[expect(
    clippy::expect_used,
    reason = "coverage setup envelope contains only infallibly serializable fields"
)]
fn build_setup_json(root: &Path, explain: bool) -> serde_json::Value {
    let envelope = build_setup_envelope(root, explain, SetupTarget::Local);
    fallow_output::serialize_coverage_setup_json_output(
        envelope,
        fallow_output::host::telemetry_analysis_run_id().as_deref(),
    )
    .expect("CoverageSetupOutput serializes infallibly")
}

/// Where the emitted beacon snippets send coverage.
#[derive(Debug, Clone, Copy)]
enum SetupTarget<'a> {
    /// Local capture: the file-system transport or the sidecar.
    Local,
    /// Fallow Cloud: HTTP transport, the deployed commit SHA and the
    /// production origin. `surface` tags the runtime of one workspace member,
    /// so the members of one project stay apart in the cloud.
    Cloud {
        project_id: &'a str,
        surface: Option<&'a str>,
    },
}

impl<'a> SetupTarget<'a> {
    /// This target with the runtime surface of one member.
    const fn with_surface(self, surface: Option<&'a str>) -> Self {
        match self {
            Self::Local => Self::Local,
            Self::Cloud { project_id, .. } => Self::Cloud {
                project_id,
                surface,
            },
        }
    }
}

fn build_setup_envelope(
    root: &Path,
    explain: bool,
    target: SetupTarget<'_>,
) -> fallow_output::CoverageSetupOutput {
    use fallow_output::{CoverageSetupFramework, CoverageSetupOutput, CoverageSetupSchemaVersion};

    let members = detect_setup_members(root);
    let primary_member = members.first();
    let fallback = detect_setup_context(root);
    let primary = primary_member.map_or_else(|| fallback.clone(), |member| member.context.clone());
    let package_manager = primary.script_runner();
    let primary_prefix = primary_member
        .map_or_default(|member| member_path_prefix(&display_member_path(root, &member.root)));
    let primary_surface =
        primary_member.and_then(|member| setup_cloud::member_surface(root, member, members.len()));
    let primary_target = target.with_surface(primary_surface.as_deref());
    let snippets =
        primary_member.map_or_else(Vec::new, |_| setup_snippets(&primary, primary_target));
    let files_to_edit = snippets_to_files(&snippets, &primary_prefix);
    let snippet_values = snippets_to_typed(&snippets, &primary_prefix);
    let runtime_targets = union_setup_runtime_targets(&members);
    let member_values: Vec<fallow_output::CoverageSetupMember> = members
        .iter()
        .map(|member| setup_member_typed(root, member, target, members.len()))
        .collect();
    let framework_detected = primary_member.map_or(CoverageSetupFramework::Unknown, |_| {
        framework_to_typed(primary.framework)
    });
    let dockerfile = primary_member.and_then(|_| dockerfile_snippet_string(&primary, target));
    let warnings = build_setup_envelope_warnings(root, primary_member, &fallback, &primary, target);

    CoverageSetupOutput {
        schema_version: CoverageSetupSchemaVersion::V1,
        framework_detected,
        package_manager: primary.package_manager.map(package_manager_to_typed),
        runtime_targets,
        members: member_values,
        config_written: None,
        commands: vec![
            package_manager.add_runtime_package_command(root, "@fallow-cli/beacon"),
            package_manager.install_command(root),
        ],
        files_to_edit,
        snippets: snippet_values,
        dockerfile_snippet: dockerfile,
        next_steps: vec![
            "Add the snippets to your application.".to_owned(),
            "Deploy with the beacon enabled.".to_owned(),
            "Run fallow health --runtime-coverage ./coverage --format json after collecting a local capture.".to_owned(),
            "Set FALLOW_API_KEY in CI before running fallow coverage upload-inventory.".to_owned(),
        ],
        warnings,
        cloud: None,
        meta: if explain {
            Some(fallow_output::coverage_setup_meta())
        } else {
            None
        },
    }
}

/// Collect the union of runtime targets across all detected setup members.
fn union_setup_runtime_targets(
    members: &[CoverageSetupMember],
) -> Vec<fallow_output::CoverageSetupRuntimeTarget> {
    union_runtime_targets(members.iter().map(|member| &member.context))
        .into_iter()
        .map(runtime_target_from_str)
        .collect()
}

/// Derive the setup-envelope warnings, appending a no-members notice when no
/// runtime workspace member was detected.
fn build_setup_envelope_warnings(
    root: &Path,
    primary_member: Option<&CoverageSetupMember>,
    fallback: &CoverageSetupContext,
    primary: &CoverageSetupContext,
    target: SetupTarget<'_>,
) -> Vec<String> {
    let mut warnings = primary_member.map_or_else(
        || setup_json_warnings(root, fallback, target),
        |_| setup_json_warnings(root, primary, target),
    );
    if primary_member.is_none() {
        warnings.push(
            "No runtime workspace members were detected; emitted install commands only.".to_owned(),
        );
    }
    warnings
}

fn framework_to_typed(kind: FrameworkKind) -> fallow_output::CoverageSetupFramework {
    use fallow_output::CoverageSetupFramework as F;
    match kind {
        FrameworkKind::NextJs => F::NextJs,
        FrameworkKind::NestJs => F::NestJs,
        FrameworkKind::Nuxt => F::Nuxt,
        FrameworkKind::SvelteKit => F::SvelteKit,
        FrameworkKind::Astro => F::Astro,
        FrameworkKind::Remix => F::Remix,
        FrameworkKind::ViteBrowser => F::Vite,
        FrameworkKind::PlainNode => F::PlainNode,
        FrameworkKind::Other => F::Unknown,
    }
}

fn package_manager_to_typed(pm: PackageManager) -> fallow_output::CoverageSetupPackageManager {
    use fallow_output::CoverageSetupPackageManager as P;
    match pm {
        PackageManager::Npm => P::Npm,
        PackageManager::Pnpm => P::Pnpm,
        PackageManager::Yarn => P::Yarn,
        PackageManager::Bun => P::Bun,
    }
}

fn runtime_target_from_str(target: &str) -> fallow_output::CoverageSetupRuntimeTarget {
    use fallow_output::CoverageSetupRuntimeTarget as T;
    match target {
        "browser" => T::Browser,
        _ => T::Node,
    }
}

struct SetupSnippet {
    label: &'static str,
    path: String,
    reason: &'static str,
    content: String,
}

fn setup_member_typed(
    root: &Path,
    member: &CoverageSetupMember,
    target: SetupTarget<'_>,
    member_count: usize,
) -> fallow_output::CoverageSetupMember {
    let member_path = display_member_path(root, &member.root);
    let prefix = member_path_prefix(&member_path);
    let surface = setup_cloud::member_surface(root, member, member_count);
    let target = target.with_surface(surface.as_deref());
    let snippets = setup_snippets(&member.context, target);
    fallow_output::CoverageSetupMember {
        name: member.name.clone(),
        path: member_path,
        framework_detected: framework_to_typed(member.context.framework),
        package_manager: member.context.package_manager.map(package_manager_to_typed),
        runtime_targets: member
            .context
            .framework
            .runtime_targets()
            .iter()
            .map(|t| runtime_target_from_str(t))
            .collect(),
        files_to_edit: snippets_to_files(&snippets, &prefix),
        snippets: snippets_to_typed(&snippets, &prefix),
        dockerfile_snippet: dockerfile_snippet_string(&member.context, target),
        warnings: setup_json_warnings(&member.root, &member.context, target),
    }
}

fn snippets_to_files(
    snippets: &[SetupSnippet],
    prefix: &str,
) -> Vec<fallow_output::CoverageSetupFileToEdit> {
    snippets
        .iter()
        .map(|snippet| fallow_output::CoverageSetupFileToEdit {
            path: prefixed_member_path(prefix, &snippet.path),
            reason: snippet.reason.to_owned(),
        })
        .collect()
}

fn snippets_to_typed(
    snippets: &[SetupSnippet],
    prefix: &str,
) -> Vec<fallow_output::CoverageSetupSnippet> {
    snippets
        .iter()
        .map(|snippet| fallow_output::CoverageSetupSnippet {
            label: snippet.label.to_owned(),
            path: prefixed_member_path(prefix, &snippet.path),
            content: snippet.content.clone(),
        })
        .collect()
}

const NEXT_INSTRUMENTATION_SNIPPET: &str = r#"export async function register() {
  if (process.env.NEXT_RUNTIME === "nodejs") {
    const { createNodeBeacon } = await import("@fallow-cli/beacon");
    const beacon = createNodeBeacon({
      apiKey: process.env.FALLOW_API_KEY,
      projectId: process.env.FALLOW_PROJECT_ID ?? "my-app",
      endpoint: process.env.FALLOW_API_URL ?? "https://api.fallow.cloud",
      transport: process.env.FALLOW_TRANSPORT === "fs" ? "fs" : "http",
      writeToDir: process.env.FALLOW_WRITE_TO_DIR,
    });
    beacon.start();
  }
}
"#;

const NODE_BEACON_SNIPPET: &str = r#"import { createNodeBeacon } from "@fallow-cli/beacon";

const fallowBeacon = createNodeBeacon({
  apiKey: process.env.FALLOW_API_KEY,
  projectId: process.env.FALLOW_PROJECT_ID ?? "my-app",
  endpoint: process.env.FALLOW_API_URL ?? "https://api.fallow.cloud",
  transport: process.env.FALLOW_TRANSPORT === "fs" ? "fs" : "http",
  writeToDir: process.env.FALLOW_WRITE_TO_DIR,
});

fallowBeacon.start();
"#;

const NUXT_SERVER_PLUGIN_SNIPPET: &str = r#"export default defineNitroPlugin(async () => {
  const { createNodeBeacon } = await import("@fallow-cli/beacon");
  const beacon = createNodeBeacon({
    apiKey: process.env.FALLOW_API_KEY,
    projectId: process.env.FALLOW_PROJECT_ID ?? "my-app",
    endpoint: process.env.FALLOW_API_URL ?? "https://api.fallow.cloud",
    transport: process.env.FALLOW_TRANSPORT === "fs" ? "fs" : "http",
    writeToDir: process.env.FALLOW_WRITE_TO_DIR,
  });
  beacon.start();
});
"#;

const BROWSER_BEACON_SNIPPET: &str = r#"import { createBrowserBeacon } from "@fallow-cli/beacon/browser";

const fallowBeacon = createBrowserBeacon({
  apiKey: import.meta.env.VITE_FALLOW_API_KEY,
  projectId: import.meta.env.VITE_FALLOW_PROJECT_ID ?? "my-app",
  endpoint: import.meta.env.VITE_FALLOW_API_URL ?? "https://api.fallow.cloud",
  sampleRate: 0.01,
});

fallowBeacon.start();
"#;

fn setup_snippet(
    label: &'static str,
    path: impl Into<String>,
    reason: &'static str,
    content: &'static str,
) -> SetupSnippet {
    SetupSnippet {
        label,
        path: path.into(),
        reason,
        content: content.to_owned(),
    }
}

fn setup_snippets(context: &CoverageSetupContext, target: SetupTarget<'_>) -> Vec<SetupSnippet> {
    if let SetupTarget::Cloud {
        project_id,
        surface,
    } = target
    {
        return setup_cloud::cloud_snippets(context, project_id, surface);
    }
    match context.framework {
        FrameworkKind::NextJs => vec![setup_snippet(
            "Next.js instrumentation",
            "instrumentation.ts",
            "Initialize the Node runtime beacon during Next.js startup.",
            NEXT_INSTRUMENTATION_SNIPPET,
        )],
        FrameworkKind::NestJs => vec![setup_snippet(
            "NestJS bootstrap",
            "src/main.ts",
            "Start the Node runtime beacon before creating the Nest app.",
            NODE_BEACON_SNIPPET,
        )],
        FrameworkKind::Nuxt => vec![setup_snippet(
            "Nuxt server plugin",
            "server/plugins/fallow.ts",
            "Start the Node runtime beacon when the Nuxt server boots.",
            NUXT_SERVER_PLUGIN_SNIPPET,
        )],
        FrameworkKind::SvelteKit => vec![setup_snippet(
            "SvelteKit server hook",
            "src/hooks.server.ts",
            "Start the Node runtime beacon before handling server requests.",
            NODE_BEACON_SNIPPET,
        )],
        FrameworkKind::Astro => vec![setup_snippet(
            "Astro middleware",
            "src/middleware.ts",
            "Start the Node runtime beacon from the server middleware module.",
            NODE_BEACON_SNIPPET,
        )],
        FrameworkKind::Remix => vec![setup_snippet(
            "Remix server entry",
            "app/entry.server.tsx",
            "Start the Node runtime beacon from the server entry module.",
            NODE_BEACON_SNIPPET,
        )],
        FrameworkKind::ViteBrowser => vec![setup_snippet(
            "Vite browser entry",
            "src/main.ts",
            "Start the browser runtime beacon from the client entry module.",
            BROWSER_BEACON_SNIPPET,
        )],
        FrameworkKind::PlainNode | FrameworkKind::Other => vec![setup_snippet(
            "Node entrypoint",
            context.node_entry_path.clone(),
            "Start the Node runtime beacon before application code handles traffic.",
            NODE_BEACON_SNIPPET,
        )],
    }
}

fn dockerfile_snippet_string(
    context: &CoverageSetupContext,
    target: SetupTarget<'_>,
) -> Option<String> {
    if let SetupTarget::Cloud { .. } = target {
        return setup_cloud::cloud_dockerfile_snippet(context);
    }
    if context.framework.runtime_targets().contains(&"node") {
        Some("ENV FALLOW_TRANSPORT=fs\nENV FALLOW_WRITE_TO_DIR=/tmp/fallow-coverage".to_owned())
    } else {
        None
    }
}

fn setup_json_warnings(
    root: &Path,
    context: &CoverageSetupContext,
    target: SetupTarget<'_>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if context.framework == FrameworkKind::Other {
        warnings.push(
            "Framework was not detected; emitted the plain Node fallback snippet.".to_owned(),
        );
    }
    if context.package_manager.is_none() {
        warnings.push("Package manager was not detected; npm commands were emitted.".to_owned());
    }
    match target {
        SetupTarget::Local => {
            if detect_coverage_artifact(root).is_none() {
                warnings.push("No local coverage artifact was detected yet.".to_owned());
            }
        }
        SetupTarget::Cloud { .. } => warnings.extend(setup_cloud::cloud_warnings(context)),
    }
    warnings
}

/// Nudge the user toward `fallow coverage upload-inventory`. The runtime
/// beacon gives the dashboard `called` / `never_called`; the static inventory
/// upload gives it `untracked` (functions that exist but runtime never parsed).
/// Without this hint, trial users finish setup with no signal that the
/// dashboard's Untracked filter needs a second CI step to light up.
fn print_upload_inventory_hint() {
    fallow_output::stdoutln!("");
    for line in upload_inventory_hint_lines() {
        fallow_output::stdoutln!("{line}");
    }
}

fn upload_inventory_hint_lines() -> Vec<String> {
    vec![
        "Next, in CI, upload the static function inventory so the dashboard's".to_owned(),
        "Untracked filter lights up:".to_owned(),
        "  fallow coverage upload-inventory".to_owned(),
        "Set FALLOW_API_KEY on the runner. The full CI snippet is in the docs:".to_owned(),
        format!("  {COVERAGE_DOCS_URL}"),
    ]
}

fn handle_license_step(
    root: &Path,
    args: SetupArgs,
    license_state: &Result<LicenseStatus, LicenseError>,
) -> Option<ExitCode> {
    match license_state {
        Ok(
            LicenseStatus::Valid { .. }
            | LicenseStatus::ExpiredWarning { .. }
            | LicenseStatus::ExpiredWatermark { .. },
        ) => {
            fallow_output::stdoutln!("Step 1/4: License check... ok.");
            None
        }
        Ok(LicenseStatus::Missing) => {
            fallow_output::stdoutln!("Step 1/4: License check... none found.");
            offer_trial_if_needed(root, args)
        }
        Ok(LicenseStatus::HardFail {
            days_since_expiry, ..
        }) => {
            fallow_output::stdoutln!(
                "Step 1/4: License check... expired {days_since_expiry} days ago."
            );
            offer_trial_if_needed(root, args)
        }
        Err(err) => {
            fallow_output::stdoutln!(
                "Step 1/4: License check... existing token is invalid ({err})."
            );
            offer_trial_if_needed(root, args)
        }
    }
}

fn offer_trial_if_needed(root: &Path, args: SetupArgs) -> Option<ExitCode> {
    fallow_output::stdoutln!("  -> Single local captures work without a license.");
    let prompt = "  -> Start a 30-day trial for continuous/multi-capture monitoring? [y/N] ";
    let accepted = match confirm_default_no(prompt, args) {
        Ok(accepted) => accepted,
        Err(message) => {
            errln!("fallow coverage setup: {message}");
            return Some(exit_invalid_input());
        }
    };
    if !accepted {
        fallow_output::stdoutln!(
            "  -> For continuous monitoring, run: fallow license activate --trial --email you@company.com"
        );
        return None;
    }

    let email = match prompt_email(args) {
        Ok(Some(email)) => email,
        Ok(None) => return None,
        Err(message) => {
            errln!("fallow coverage setup: {message}");
            return Some(exit_invalid_input());
        }
    };

    // `coverage setup` is the interactive human first-run flow, so it always
    // wants the human-readable "stored at" line regardless of `--format`.
    match license::activate_trial(&email, false) {
        Ok(status) => {
            fallow_output::stdoutln!(
                "  -> This license is machine-scoped (stored at {}).",
                default_license_display(root)
            );
            fallow_output::stdoutln!("     Your teammates each start their own trial.");
            print_trial_status(&status);
            None
        }
        Err(message) => {
            errln!("fallow coverage setup: {message}");
            Some(ExitCode::from(fallow_connect::http::NETWORK_EXIT_CODE))
        }
    }
}

fn handle_sidecar_step(
    root: &Path,
    args: SetupArgs,
    package_manager: Option<PackageManager>,
    search: &runtime_coverage::SidecarSearch,
) -> Option<ExitCode> {
    match runtime_coverage::discover_sidecar_with(Some(root), search) {
        Ok(path) => {
            fallow_output::stdoutln!("Step 2/4: Sidecar check... ok ({})", path.to_string_lossy());
            None
        }
        Err(message) => {
            fallow_output::stdoutln!("Step 2/4: Sidecar check... not installed.");
            fallow_output::stdoutln!("  -> {message}");
            let install_command = package_manager.map_or_else(
                || "npm install -g @fallow-cli/fallow-cov".to_owned(),
                |package_manager| package_manager.install_command(root),
            );
            let prompt = if let Some(package_manager) = package_manager {
                format!(
                    "  -> Install @fallow-cli/fallow-cov with {}? [Y/n] ",
                    package_manager.label()
                )
            } else {
                "  -> Install @fallow-cli/fallow-cov globally via npm? [Y/n] ".to_owned()
            };
            if package_manager.is_some() {
                fallow_output::stdoutln!(
                    "  -> This runs `{install_command}` in {}. The package manager reads the project's config and can run its install scripts.",
                    root.display()
                );
            }
            let accepted = match confirm(prompt, args) {
                Ok(accepted) => accepted,
                Err(message) => {
                    errln!("fallow coverage setup: {message}");
                    return Some(exit_invalid_input());
                }
            };
            if !accepted {
                fallow_output::stdoutln!("  -> Run: {install_command}");
                fallow_output::stdoutln!(
                    "  -> Manual fallback: install a signed binary and place it at {}",
                    search.canonical_sidecar_path().display()
                );
                return Some(ExitCode::SUCCESS);
            }

            match install_sidecar(root, package_manager, search) {
                Ok(path) => {
                    fallow_output::stdoutln!("  -> Installed at {}", path.display());
                    None
                }
                Err(message) => {
                    errln!("fallow coverage setup: {message}");
                    Some(ExitCode::from(COVERAGE_SETUP_FAILED_EXIT_CODE))
                }
            }
        }
    }
}

fn confirm_default_no(prompt: impl AsRef<str>, args: SetupArgs) -> Result<bool, String> {
    confirm_with_default(prompt, args, false)
}

fn confirm(prompt: impl AsRef<str>, args: SetupArgs) -> Result<bool, String> {
    confirm_with_default(prompt, args, true)
}

fn confirm_with_default(
    prompt: impl AsRef<str>,
    args: SetupArgs,
    default: bool,
) -> Result<bool, String> {
    let prompt = prompt.as_ref();
    if args.contains(SetupArgs::NON_INTERACTIVE) {
        fallow_output::stdoutln!("{prompt}skipped (--non-interactive)");
        return Ok(false);
    }
    if args.contains(SetupArgs::YES) {
        fallow_output::stdoutln!("{prompt}Y");
        return Ok(true);
    }

    if !io::stdin().is_terminal() {
        return Err(
            "stdin is not a terminal, so setup cannot ask for confirmation; pass --yes to accept every prompt or --non-interactive to skip them".to_owned(),
        );
    }

    fallow_output::host::sink::write_stdout_str(prompt);
    read_confirmation(&mut io::stdin().lock(), default)
}

/// Read one answer to a yes/no prompt. An empty line takes `default`. End of
/// input is `no`, so a closed stdin never accepts a `[Y/n]` prompt.
fn read_confirmation(input: &mut impl io::BufRead, default: bool) -> Result<bool, String> {
    let mut answer = String::new();
    let read = input
        .read_line(&mut answer)
        .map_err(|err| format!("failed to read stdin: {err}"))?;
    if read == 0 {
        return Ok(false);
    }
    let trimmed = answer.trim().to_ascii_lowercase();
    Ok(if trimmed.is_empty() {
        default
    } else {
        trimmed == "y" || trimmed == "yes"
    })
}

fn prompt_email(args: SetupArgs) -> Result<Option<String>, String> {
    if args.contains(SetupArgs::NON_INTERACTIVE) {
        fallow_output::stdoutln!(
            "  -> Run: fallow license activate --trial --email you@company.com"
        );
        return Ok(None);
    }
    if args.contains(SetupArgs::YES) {
        let Some(email) = default_trial_email() else {
            fallow_output::stdoutln!(
                "  -> Unable to infer an email address for --yes. Run: fallow license activate --trial --email <addr>"
            );
            return Ok(None);
        };
        fallow_output::stdoutln!("  -> Email: {email}");
        return Ok(Some(email));
    }

    fallow_output::host::sink::write_stdout_str("  -> Email: ");

    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| format!("failed to read stdin: {err}"))?;
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        return Err("email is required to start a trial".to_owned());
    }
    Ok(Some(trimmed.to_owned()))
}

fn default_trial_email() -> Option<String> {
    std::env::var("EMAIL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(git_config_email)
}

fn git_config_email() -> Option<String> {
    let output = fallow_engine::changed_files::git_command_in(std::path::Path::new("."))
        .args(["config", "user.email"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let email = String::from_utf8(output.stdout).ok()?;
    let trimmed = email.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn print_trial_status(status: &LicenseStatus) {
    match status {
        LicenseStatus::Valid {
            days_until_expiry, ..
        } => {
            fallow_output::stdoutln!("  -> Trial active. {days_until_expiry} days remaining.");
        }
        LicenseStatus::ExpiredWarning {
            days_since_expiry, ..
        }
        | LicenseStatus::ExpiredWatermark {
            days_since_expiry, ..
        }
        | LicenseStatus::HardFail {
            days_since_expiry, ..
        } => {
            fallow_output::stdoutln!(
                "  -> Trial activated, but it is already expired by {days_since_expiry} days."
            );
        }
        LicenseStatus::Missing => {
            fallow_output::stdoutln!("  -> Trial request completed, but no license was stored.");
        }
    }
}

fn default_license_display(root: &Path) -> String {
    let path = license::configured_license_file_path()
        .unwrap_or_else(|_| fallow_license::default_license_path());
    display_relative(root, &path)
}

fn install_sidecar(
    root: &Path,
    package_manager: Option<PackageManager>,
    search: &runtime_coverage::SidecarSearch,
) -> Result<PathBuf, String> {
    let (program, args, current_dir, display_command) =
        if let Some(package_manager) = package_manager {
            let (program, args) = package_manager.install_args(root);
            (program, args, root, package_manager.install_command(root))
        } else {
            (
                "npm",
                vec!["install", "-g", "@fallow-cli/fallow-cov"],
                root,
                "npm install -g @fallow-cli/fallow-cov".to_owned(),
            )
        };

    let mut command = Command::new(program);
    command.args(args).current_dir(current_dir);
    let status = fallow_process::status(&mut command)
        .map_err(|err| format!("failed to run {display_command}: {err}"))?;

    if !status.success() {
        return Err(format!(
            "{display_command} failed. Install it manually or place the binary in {}",
            search.canonical_sidecar_path().display()
        ));
    }

    runtime_coverage::discover_sidecar_with(Some(root), search).map_err(|message| {
        format!("sidecar install finished but fallow still could not find fallow-cov. {message}")
    })
}

fn detect_setup_context(root: &Path) -> CoverageSetupContext {
    detect_setup_context_with_package_manager(root, None)
}

fn detect_setup_members(root: &Path) -> Vec<CoverageSetupMember> {
    let root_package_manager = detect_package_manager(root);
    let root_package_json = PackageJson::load(&root.join("package.json")).ok();
    let mut workspaces = fallow_engine::discover::discover_workspace_packages(root);
    workspaces.sort_by(|a, b| a.root.cmp(&b.root));
    let has_workspaces = !workspaces.is_empty();
    let mut members = Vec::new();

    if should_include_root_setup_member(root_package_json.as_ref(), has_workspaces, root) {
        members.push(CoverageSetupMember {
            name: root_package_json
                .as_ref()
                .and_then(|package_json| package_json.name.clone())
                .unwrap_or_else(|| "(root)".to_owned()),
            root: root.to_path_buf(),
            context: detect_setup_context_with_package_manager(root, root_package_manager),
        });
    }

    members.extend(workspaces.into_iter().filter_map(|workspace| {
        setup_member_from_workspace(root, workspace, root_package_manager)
    }));
    members
}

fn setup_member_from_workspace(
    project_root: &Path,
    workspace: WorkspaceInfo,
    root_package_manager: Option<PackageManager>,
) -> Option<CoverageSetupMember> {
    if same_path(project_root, &workspace.root) {
        return None;
    }
    let package_json = PackageJson::load(&workspace.root.join("package.json")).ok()?;
    if !is_runtime_workspace_package(&workspace.root, &package_json) {
        return None;
    }
    Some(CoverageSetupMember {
        name: workspace.name,
        context: detect_setup_context_with_package_manager(&workspace.root, root_package_manager),
        root: workspace.root,
    })
}

fn detect_setup_context_with_package_manager(
    root: &Path,
    fallback_package_manager: Option<PackageManager>,
) -> CoverageSetupContext {
    let package_json = PackageJson::load(&root.join("package.json")).ok();
    let framework = detect_framework(package_json.as_ref());
    let package_manager = detect_package_manager(root).or(fallback_package_manager);
    let scripts = package_json.as_ref().and_then(|pkg| pkg.scripts.as_ref());
    CoverageSetupContext {
        framework,
        package_manager,
        has_build_script: scripts.is_some_and(|scripts| scripts.contains_key("build")),
        has_start_script: scripts.is_some_and(|scripts| scripts.contains_key("start")),
        has_preview_script: scripts.is_some_and(|scripts| scripts.contains_key("preview")),
        node_entry_path: detect_node_entry_path(root, package_json.as_ref()),
    }
}

fn detect_framework(package_json: Option<&PackageJson>) -> FrameworkKind {
    let Some(package_json) = package_json else {
        return FrameworkKind::Other;
    };
    let dependencies = package_json.all_dependency_names();
    if dependencies.iter().any(|name| name == "next") {
        FrameworkKind::NextJs
    } else if dependencies.iter().any(|name| name.starts_with("@nestjs/")) {
        FrameworkKind::NestJs
    } else if dependencies
        .iter()
        .any(|name| name == "nuxt" || name == "nuxi")
    {
        FrameworkKind::Nuxt
    } else if dependencies.iter().any(|name| name == "@sveltejs/kit") {
        FrameworkKind::SvelteKit
    } else if dependencies.iter().any(|name| name == "astro") {
        FrameworkKind::Astro
    } else if dependencies
        .iter()
        .any(|name| name == "remix" || name.starts_with("@remix-run/"))
    {
        FrameworkKind::Remix
    } else if dependencies
        .iter()
        .any(|name| is_node_server_framework(name))
    {
        FrameworkKind::PlainNode
    } else if dependencies.iter().any(|name| name == "vite") {
        FrameworkKind::ViteBrowser
    } else if package_json.name.is_some() {
        FrameworkKind::PlainNode
    } else {
        FrameworkKind::Other
    }
}

fn is_node_server_framework(name: &str) -> bool {
    matches!(
        name,
        "elysia" | "express" | "fastify" | "hono" | "koa" | "@koa/router" | "@trpc/server"
    )
}

fn should_include_root_setup_member(
    package_json: Option<&PackageJson>,
    has_workspaces: bool,
    root: &Path,
) -> bool {
    if !has_workspaces {
        return true;
    }

    package_json.is_some_and(|package_json| is_runtime_workspace_package(root, package_json))
}

fn is_runtime_workspace_package(root: &Path, package_json: &PackageJson) -> bool {
    match detect_framework(Some(package_json)) {
        FrameworkKind::ViteBrowser => is_vite_browser_app(root, package_json),
        FrameworkKind::PlainNode | FrameworkKind::Other => {
            has_node_server_dependency(package_json) || has_runtime_script(package_json)
        }
        FrameworkKind::NextJs
        | FrameworkKind::NestJs
        | FrameworkKind::Nuxt
        | FrameworkKind::SvelteKit
        | FrameworkKind::Astro
        | FrameworkKind::Remix => true,
    }
}

fn has_node_server_dependency(package_json: &PackageJson) -> bool {
    package_json
        .all_dependency_names()
        .iter()
        .any(|name| is_node_server_framework(name))
}

fn has_runtime_script(package_json: &PackageJson) -> bool {
    package_json.scripts.as_ref().is_some_and(|scripts| {
        scripts.contains_key("start")
            || scripts.contains_key("preview")
            || scripts.contains_key("dev")
    })
}

fn is_vite_browser_app(root: &Path, package_json: &PackageJson) -> bool {
    let has_vite_dependency = package_json
        .all_dependency_names()
        .iter()
        .any(|name| name == "vite");
    if !has_vite_dependency {
        return false;
    }

    package_json.scripts.as_ref().is_some_and(|scripts| {
        ["dev", "preview"]
            .iter()
            .filter_map(|script_name| scripts.get(*script_name))
            .any(|script| script_invokes_vite_app(script))
    }) || [
        "index.html",
        "src/main.ts",
        "src/main.tsx",
        "src/main.js",
        "src/main.jsx",
        "src/main.mts",
        "src/main.mjs",
    ]
    .iter()
    .any(|candidate| root.join(candidate).is_file())
}

fn script_invokes_vite_app(script: &str) -> bool {
    script
        .split(|character: char| {
            character.is_whitespace()
                || matches!(character, '"' | '\'' | ':' | ';' | '&' | '|' | '(' | ')')
        })
        .any(|token| matches!(token, "vite" | "vite-preview" | "vite-plus" | "vp"))
}

fn detect_node_entry_path(root: &Path, package_json: Option<&PackageJson>) -> String {
    // The scope check comes before the probe, so a path out of the project
    // is skipped whether its file exists or not.
    let is_project_file = |relative: &Path| {
        fallow_config::may_probe_project_path(root, relative)
            && fallow_io::read_guard::is_inside_root(root, relative)
            && root.join(relative).is_file()
    };
    for candidate in [
        "src/index.ts",
        "src/server.ts",
        "src/main.ts",
        "src/app.ts",
        "index.ts",
        "server.ts",
    ] {
        if is_project_file(Path::new(candidate)) {
            return candidate.to_owned();
        }
    }

    if let Some(package_json) = package_json {
        for entry in package_json.entry_points() {
            let normalized = entry.trim_start_matches("./");
            if is_project_file(Path::new(normalized)) {
                return path_to_json_string(Path::new(normalized));
            }
        }
        if package_json
            .all_dependency_names()
            .iter()
            .any(|name| is_node_server_framework(name))
        {
            return "src/index.ts".to_owned();
        }
    }

    "src/server.ts".to_owned()
}

fn union_runtime_targets<'a>(
    contexts: impl IntoIterator<Item = &'a CoverageSetupContext>,
) -> Vec<&'static str> {
    let mut has_node = false;
    let mut has_browser = false;
    for context in contexts {
        for target in context.framework.runtime_targets() {
            match *target {
                "node" => has_node = true,
                "browser" => has_browser = true,
                _ => {}
            }
        }
    }

    let mut targets = Vec::new();
    if has_node {
        targets.push("node");
    }
    if has_browser {
        targets.push("browser");
    }
    targets
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = dunce::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = dunce::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    left == right
}

fn detect_package_manager(root: &Path) -> Option<PackageManager> {
    fallow_config::PackageManager::detect(root).map(|manager| match manager {
        fallow_config::PackageManager::Npm => PackageManager::Npm,
        fallow_config::PackageManager::Pnpm => PackageManager::Pnpm,
        fallow_config::PackageManager::Yarn => PackageManager::Yarn,
        fallow_config::PackageManager::Bun => PackageManager::Bun,
    })
}

fn recipe_path(root: &Path) -> PathBuf {
    root.join("docs").join("collect-coverage.md")
}

/// Refuse a project path when it, or a directory on the way to it, is a
/// symlink that resolves outside `root`. A cloned repository can commit such
/// a link to make setup write a file outside the project.
fn refuse_outside_link(root: &Path, path: &Path) -> Result<(), String> {
    match fallow_io::path_guard::outside_link(root, path) {
        Some(link) => Err(fallow_output::host::refusal_message(
            &display_relative(root, path),
            &display_relative(root, &link),
        )),
        None => Ok(()),
    }
}

fn write_recipe(root: &Path, contents: &str) -> Result<PathBuf, String> {
    refuse_outside_link(root, &recipe_path(root))?;
    let docs_dir = root.join("docs");
    std::fs::create_dir_all(&docs_dir)
        .map_err(|err| format!("failed to create {}: {err}", docs_dir.display()))?;
    let path = recipe_path(root);
    atomic_write(&path, contents.as_bytes())
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(path)
}

fn recipe_contents(context: &CoverageSetupContext) -> String {
    let title = match context.framework {
        FrameworkKind::NextJs => "Next.js",
        FrameworkKind::NestJs => "NestJS",
        FrameworkKind::Nuxt => "Nuxt",
        FrameworkKind::SvelteKit => "SvelteKit",
        FrameworkKind::Astro => "Astro",
        FrameworkKind::Remix => "Remix",
        FrameworkKind::ViteBrowser => "Vite",
        FrameworkKind::PlainNode => "Node service",
        FrameworkKind::Other => {
            return format!(
                "# Collect runtime coverage\n\nThis project was not matched to a built-in recipe.\nSee {COVERAGE_DOCS_URL} for framework-specific instructions.\n"
            );
        }
    };

    let mut lines = vec![
        format!("# Collect runtime coverage for {title}"),
        String::new(),
    ];
    lines.push("1. Remove any old dump directory: `rm -rf ./coverage`".to_owned());
    let final_step = if context.has_build_script || context.build_command().is_some() {
        if let Some(build_command) = context.build_command() {
            lines.push(format!("2. Build the app: `{build_command}`"));
        }
        lines.push(format!(
            "3. Start the app with V8 coverage enabled: `NODE_V8_COVERAGE=./coverage {}`",
            context.run_command()
        ));
        lines.push("4. Exercise the routes or jobs you care about.".to_owned());
        lines.push("5. Stop the app and run: `fallow coverage setup`".to_owned());
        "6"
    } else {
        lines.push(format!(
            "2. Start the app with V8 coverage enabled: `NODE_V8_COVERAGE=./coverage {}`",
            context.run_command()
        ));
        lines.push("3. Exercise the app traffic you want to analyze.".to_owned());
        lines.push("4. Stop the process and run: `fallow coverage setup`".to_owned());
        "5"
    };
    lines.push(format!(
        "{final_step}. In CI, after the build, run \
         `fallow coverage upload-inventory` with `FALLOW_API_KEY` set. The \
         upload is what enables the dashboard's Untracked filter (functions \
         that exist but runtime coverage never parsed). Runtime coverage alone \
         only answers `called` vs `never_called`; the static inventory adds \
         the third state."
    ));
    lines.push(String::new());
    lines.join("\n")
}

/// The first coverage file or directory in a common location that resolves
/// inside `root`.
fn detect_coverage_artifact(root: &Path) -> Option<PathBuf> {
    let inside = |path: &Path| fallow_io::read_guard::is_inside_root(root, path);
    for file in [
        root.join("coverage/coverage-final.json"),
        root.join(".nyc_output/coverage-final.json"),
    ] {
        if file.is_file() && inside(&file) {
            return Some(file);
        }
    }

    [root.join("coverage"), root.join(".nyc_output")]
        .into_iter()
        .find(|dir| dir.is_dir() && inside(dir) && directory_has_json(dir))
}

fn directory_has_json(path: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };

    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .any(|entry| entry.extension() == Some(OsStr::new("json")))
}

fn run_health_analysis(root: &Path, coverage_path: &Path) -> ExitCode {
    let current_exe = match crate::callbacks::core_path() {
        Ok(path) => path,
        Err(err) => {
            errln!("fallow coverage setup: failed to resolve current executable: {err}");
            return exit_invalid_input();
        }
    };

    let mut command = Command::new(current_exe);
    command
        .arg("health")
        .arg("--root")
        .arg(root)
        .arg("--runtime-coverage")
        .arg(coverage_path);
    let status = match fallow_process::status(&mut command) {
        Ok(status) => status,
        Err(err) => {
            errln!("fallow coverage setup: failed to run health analysis: {err}");
            return exit_invalid_input();
        }
    };

    match status.code() {
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(2)),
        None => exit_invalid_input(),
    }
}

fn display_relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).map_or_else(
        |_| path.to_string_lossy().into_owned(),
        |relative| format!("./{}", relative.to_string_lossy()),
    )
}

fn display_member_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    if relative.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        path_to_json_string(relative)
    }
}

fn member_path_prefix(member_path: &str) -> String {
    if member_path == "." {
        String::new()
    } else {
        member_path.to_owned()
    }
}

fn prefixed_member_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty() {
        path.to_owned()
    } else {
        format!("{prefix}/{path}")
    }
}

fn path_to_json_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
