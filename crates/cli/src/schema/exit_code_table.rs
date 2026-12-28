//! The exit code tables of `fallow schema`: the shared table and the codes
//! whose meaning only one command gives.

use serde_json::{Value, json};

use crate::exit_codes::{
    COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE, COVERAGE_UPLOAD_PAYLOAD_TOO_LARGE_EXIT_CODE,
    COVERAGE_UPLOAD_SERVER_ERROR_EXIT_CODE, COVERAGE_UPLOAD_VALIDATION_EXIT_CODE,
    NETWORK_EXIT_CODE, RESOURCE_UNAVAILABLE_EXIT_CODE, RUNTIME_COVERAGE_INPUT_EXIT_CODE,
    RUNTIME_COVERAGE_INTERNAL_EXIT_CODE, RUNTIME_COVERAGE_SIDECAR_EXIT_CODE,
    SECURITY_GATE_EXIT_CODE,
};

/// One process exit code: the number, a stable name and what it means.
pub(super) struct ExitCodeDef {
    pub code: u8,
    pub name: &'static str,
    pub description: &'static str,
}

/// The exit codes that every command shares. A command that gives a code a
/// meaning of its own lists it in [`COMMAND_EXIT_CODES`].
pub(super) const EXIT_CODES: &[ExitCodeDef] = &[
    ExitCodeDef {
        code: 0,
        name: "success",
        description: "Success. No enforced gate failed. In every format, --report-only keeps gate verdicts in gate_outcomes with enforced: false and exits 0 on findings.",
    },
    ExitCodeDef {
        code: 1,
        name: "gate-failed",
        description: "An enforced gate failed in any output format, such as error-severity findings from the rules configuration (or warnings promoted by --fail-on-findings). Exit code 1 means the analysis succeeded and a gate failed. Tool errors use exit code 2.",
    },
    ExitCodeDef {
        code: 2,
        name: "invalid-input",
        description: "Invalid input, execution error or incomplete required comparison, even with --report-only. JSON errors contain `error: true`, `message` and `exit_code`. An incomplete comparison can return a report with a skipped gate or an unapplied request.",
    },
    ExitCodeDef {
        code: RESOURCE_UNAVAILABLE_EXIT_CODE,
        name: "resource-unavailable",
        description: "Requested resource unavailable. For example, `fallow config show --path` found no config file, or a license is missing, invalid, or past its offline hard-fail window.",
    },
    ExitCodeDef {
        code: RUNTIME_COVERAGE_SIDECAR_EXIT_CODE,
        name: "runtime-coverage-sidecar",
        description: "The runtime coverage binary is unavailable, failed verification, uses an incompatible protocol, or exited unexpectedly.",
    },
    ExitCodeDef {
        code: RUNTIME_COVERAGE_INPUT_EXIT_CODE,
        name: "runtime-coverage-input",
        description: "Runtime coverage input could not be prepared or parsed.",
    },
    ExitCodeDef {
        code: RUNTIME_COVERAGE_INTERNAL_EXIT_CODE,
        name: "runtime-coverage-internal",
        description: "The runtime coverage binary reported an internal error.",
    },
    ExitCodeDef {
        code: NETWORK_EXIT_CODE,
        name: "network-failure",
        description: "Network or cloud request failed during a license, coverage, or CI operation.",
    },
    ExitCodeDef {
        code: SECURITY_GATE_EXIT_CODE,
        name: "security-gate",
        description: "Security gate matched a candidate selected by --gate.",
    },
    ExitCodeDef {
        code: COVERAGE_UPLOAD_VALIDATION_EXIT_CODE,
        name: "coverage-upload-validation",
        description: "Input or project validation failed during a coverage inventory or static-findings upload.",
    },
    ExitCodeDef {
        code: COVERAGE_UPLOAD_PAYLOAD_TOO_LARGE_EXIT_CODE,
        name: "coverage-upload-payload-too-large",
        description: "Coverage inventory or static-findings upload exceeded the server payload limit.",
    },
    ExitCodeDef {
        code: COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE,
        name: "coverage-upload-auth-rejected",
        description: "Authentication or authorization was rejected during a coverage inventory or static-findings upload.",
    },
    ExitCodeDef {
        code: COVERAGE_UPLOAD_SERVER_ERROR_EXIT_CODE,
        name: "coverage-upload-server-error",
        description: "A coverage inventory or static-findings upload failed with a server error (5xx), request timeout (408), rate limit (429), or unreadable response.",
    },
];

/// The exit codes that one command gives a meaning of its own.
///
/// A command table holds only a code whose meaning is specific to the
/// command, or a code that the shared [`EXIT_CODES`] table does not have. A
/// code that keeps its shared meaning stays out, so the shared text is never
/// repeated. Each `code` is the constant that the command returns.
pub(super) struct CommandExitCodes {
    pub path: &'static str,
    pub codes: &'static [ExitCodeDef],
}

pub(super) const COMMAND_EXIT_CODES: &[CommandExitCodes] = &[
    CommandExitCodes {
        path: "mutation",
        codes: &[
            ExitCodeDef {
                code: crate::mutation_cli::MIN_SCORE_EXIT_CODE,
                name: "min-score",
                description: "The mutation score fell below `--min-score` / `mutation.minScore`, or mutant coverage fell below `--min-coverage` / `mutation.minCoverage`, or `--compare` with `--fail-on-regression` found a mutant that the saved report detects and this run does not. Surviving mutants alone do not fail a run.",
            },
            ExitCodeDef {
                code: crate::mutation_cli::INPUT_EXIT_CODE,
                name: "invalid-input",
                description: "Invalid input or an execution error, such as a dirty worktree without --allow-dirty, a missing test runner, or baseline test failures that prevent evaluating mutants.",
            },
        ],
    },
    CommandExitCodes {
        path: "coverage setup",
        codes: &[ExitCodeDef {
            code: crate::exit_codes::WAIT_TIMEOUT_EXIT_CODE,
            name: "wait-timeout",
            description: "`--cloud --wait` timed out before all setup steps finished.",
        }],
    },
    CommandExitCodes {
        path: "coverage upload-source-maps",
        codes: &[ExitCodeDef {
            code: crate::exit_codes::UPLOAD_INCOMPLETE_EXIT_CODE,
            name: "upload-incomplete",
            description: "One or more source maps failed to upload. The stderr summary lists each failed map. With --fail-fast, the command stops after the first failure.",
        }],
    },
];

pub(super) fn exit_code_json(def: &ExitCodeDef) -> Value {
    json!({ "code": def.code, "name": def.name, "description": def.description })
}

/// The command-specific exit codes of the command at `path`.
pub(super) fn command_exit_codes(path: &str) -> Value {
    COMMAND_EXIT_CODES
        .iter()
        .find(|entry| entry.path == path)
        .map_or_else(
            || json!([]),
            |entry| Value::Array(entry.codes.iter().map(exit_code_json).collect()),
        )
}
