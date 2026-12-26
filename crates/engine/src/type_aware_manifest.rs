//! Generated constants for the Fallow-owned type-aware protocol contract.

/// One type-checker backend from the protocol manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendSpec {
    /// Backend family name, the value of [`BACKEND_ENV`].
    pub family: &'static str,
    /// npm package that provides the backend.
    pub package: &'static str,
    /// Version that the repository tests and that install hints name.
    pub version: &'static str,
    /// Supported `major.minor.patch` ranges in ascending order. Each pair is
    /// an inclusive lowest version and the first unsupported version.
    pub supported_ranges: &'static [(&'static str, &'static str)],
}

impl BackendSpec {
    /// Whether a resolved backend version is in one of the supported ranges.
    /// Only `major.minor.patch` counts, so a tsrs build tag such as
    /// `-ts7.1.0-beta`, `-beta.tsrs3` or `-rc.1`, or a TypeScript prerelease,
    /// stays in range.
    pub fn supports(&self, version: &str) -> bool {
        let Some(core) = version_core(version) else {
            return false;
        };
        self.supported_ranges.iter().any(|&(minimum, below)| {
            matches!(
                (version_core(minimum), version_core(below)),
                (Some(minimum), Some(below)) if core >= minimum && core < below
            )
        })
    }

    /// Check the backend family and version that a companion response reports.
    ///
    /// # Errors
    ///
    /// Returns a message when the family differs or the version is outside
    /// the supported range.
    pub fn check_reported(&self, family: &str, version: &str) -> Result<(), String> {
        if family != self.family {
            return Err(format!(
                "unsupported type-aware backend {family}; expected {}",
                self.family
            ));
        }
        if !self.supports(version) {
            return Err(format!(
                "unsupported type-aware backend version {version}; {} supports {}",
                self.family,
                self.range()
            ));
        }
        Ok(())
    }

    /// Supported ranges in npm notation, for messages.
    pub fn range(&self) -> String {
        self.supported_ranges
            .iter()
            .map(|(minimum, below)| format!(">={minimum} <{below}"))
            .collect::<Vec<_>>()
            .join(" || ")
    }
}

/// Guarded-fix evidence comes only from the default backend at the version
/// that the corpus validates. Another version in the supported range still
/// refines findings, but it never makes a fix eligible.
pub fn supports_guarded_fix(family: &str, version: &str) -> bool {
    family == BACKEND_FAMILY && version == BACKEND_VERSION
}

/// Parse the three numeric components before any prerelease or build tag.
#[must_use]
pub(crate) fn version_core(version: &str) -> Option<(u64, u64, u64)> {
    let end = version.find(['-', '+']).unwrap_or(version.len());
    let mut parts = version[..end].split('.').map(str::parse::<u64>);
    let core = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    parts.next().is_none().then_some(core)
}

#[expect(missing_docs, reason = "generated protocol constants")]
mod generated {
    use super::BackendSpec;
    include!(concat!(env!("OUT_DIR"), "/type_aware_protocol.rs"));
}
pub use generated::*;

/// Environment variable that selects a type-checker backend from [`BACKENDS`].
pub const BACKEND_ENV: &str = "FALLOW_TYPE_AWARE_BACKEND";

/// Environment variable that opts a trusted run into TypeScript content
/// mappers (`runExternalCode`) on supported backends (`tsrs`).
pub const RUN_EXTERNAL_CODE_ENV: &str = "FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE";

/// Parse a raw [`RUN_EXTERNAL_CODE_ENV`] value. Unset or empty values disable
/// external code execution (`false`).
///
/// # Errors
///
/// Returns an error when the value is not valid UTF-8 or is not one of the
/// accepted boolean spellings (`true`, `false`, `1`, `0`, `yes`, `no`, `on`,
/// `off`).
pub fn parse_run_external_code_env(raw: Option<&std::ffi::OsStr>) -> Result<bool, String> {
    let Some(raw) = raw else {
        return Ok(false);
    };
    let text = raw
        .to_str()
        .ok_or_else(|| format!("{RUN_EXTERNAL_CODE_ENV} must be valid UTF-8"))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    fallow_config::bool_env_value(trimmed).ok_or_else(|| {
        format!(
            "unknown {RUN_EXTERNAL_CODE_ENV} value `{trimmed}`; expected one of: true, false, 1, 0, yes, no, on, off"
        )
    })
}

/// Resolve whether [`RUN_EXTERNAL_CODE_ENV`] opts the current process into
/// external TypeScript content mappers. Defaults to `false`.
///
/// # Errors
///
/// Returns an error when [`RUN_EXTERNAL_CODE_ENV`] is set to an invalid or
/// non-UTF-8 value.
pub fn run_external_code_from_env() -> Result<bool, String> {
    parse_run_external_code_env(std::env::var_os(RUN_EXTERNAL_CODE_ENV).as_deref())
}

/// Backend that [`BACKEND_ENV`] selects. An unset or empty value selects the
/// default backend. The process reads the variable once, so every request and
/// session in one process uses the same backend.
///
/// # Errors
///
/// Returns a message that names the known families when the value is unknown
/// or is not valid Unicode.
pub fn selected_backend() -> Result<BackendSpec, String> {
    static SELECTED: std::sync::OnceLock<Result<BackendSpec, String>> = std::sync::OnceLock::new();
    SELECTED
        .get_or_init(|| match std::env::var_os(BACKEND_ENV) {
            None => backend_for(""),
            Some(value) => value.to_str().map_or_else(
                || Err(format!("{BACKEND_ENV} is not valid Unicode")),
                |requested| backend_for(requested.trim()),
            ),
        })
        .clone()
}

fn backend_for(requested: &str) -> Result<BackendSpec, String> {
    let requested = if requested.is_empty() {
        BACKEND_FAMILY
    } else {
        requested
    };
    BACKENDS
        .iter()
        .find(|backend| backend.family == requested)
        .copied()
        .ok_or_else(|| {
            let known = BACKENDS
                .iter()
                .map(|backend| backend.family)
                .collect::<Vec<_>>();
            format!(
                "unknown {BACKEND_ENV} value `{requested}`; expected one of: {}",
                known.join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_selection_is_the_default_backend() {
        let backend = backend_for("").expect("default backend");
        assert_eq!(backend, BACKENDS[0]);
        assert_eq!(
            (backend.family, backend.version),
            (BACKEND_FAMILY, BACKEND_VERSION)
        );
    }

    #[test]
    fn known_family_selects_its_backend() {
        let last = BACKENDS[BACKENDS.len() - 1];
        assert_eq!(backend_for(last.family), Ok(last));
    }

    #[test]
    fn unknown_family_names_the_known_families() {
        let error = backend_for("tsc").expect_err("tsc is not a backend family");
        assert!(error.contains("`tsc`"), "{error}");
        assert!(error.contains(BACKEND_FAMILY), "{error}");
    }

    #[test]
    fn every_backend_supports_its_tested_version() {
        for backend in BACKENDS {
            assert!(backend.supports(backend.version), "{backend:?}");
        }
    }

    #[test]
    fn tsrs_accepts_newer_builds_in_its_range() {
        let tsrs = backend_for("tsrs").expect("tsrs backend");
        for version in [
            "0.18.0",
            "0.18.0-ts7.1.0-dev.20260929",
            "0.20.1-ts7.1.0-beta",
            "0.20.1+build",
            "0.99.0",
        ] {
            assert!(tsrs.supports(version), "{version}");
        }
        for version in [
            "0.17.0",
            "0.17.99",
            "1.0.0-ts8.0.0",
            "0.20",
            "0.20.1.2",
            "0.20.1foo",
            "garbage",
        ] {
            assert!(!tsrs.supports(version), "{version}");
        }
        assert_eq!(tsrs.range(), ">=0.18.0 <1.0.0 || >=7.1.0 <8.0.0");
    }

    /// tsrs 7.1.0-beta.tsrs2 and later use TypeScript-aligned versions. They
    /// port the same TypeScript 7.1 as the 0.x builds (#4803).
    #[test]
    fn tsrs_accepts_typescript_aligned_versions() {
        let tsrs = backend_for("tsrs").expect("tsrs backend");
        for version in [
            "7.1.0-beta.tsrs2",
            "7.1.0-beta.tsrs3",
            "7.1.0",
            "7.9.9-rc.tsrs1",
        ] {
            assert!(tsrs.supports(version), "{version}");
        }
        for version in ["1.0.0", "6.99.99", "7.0.9", "8.0.0-beta.tsrs1"] {
            assert!(!tsrs.supports(version), "{version}");
        }
    }

    /// From 7.1.0-rc.1, tsrs takes the TypeScript major and minor and keeps
    /// its own patch number (oxc-project/tsrs#1258, #5896).
    #[test]
    fn tsrs_accepts_major_minor_aligned_versions() {
        let tsrs = backend_for("tsrs").expect("tsrs backend");
        for version in [
            "7.1.0-rc.1",
            "7.1.0-rc.2",
            "7.1.1",
            "7.1.2+ts7.1.3",
            "7.2.0-beta.1",
        ] {
            assert!(tsrs.supports(version), "{version}");
        }
        for version in ["7.0.0-rc.1", "8.0.0-rc.1", "8.0.0+ts8.0.0"] {
            assert!(!tsrs.supports(version), "{version}");
        }
    }

    #[test]
    fn reported_backend_must_match_family_and_range() {
        let typescript = backend_for("").expect("default backend");
        assert_eq!(
            typescript.check_reported(BACKEND_FAMILY, "7.1.0-beta"),
            Ok(())
        );
        let error = typescript
            .check_reported(BACKEND_FAMILY, "8.0.0")
            .expect_err("8.0.0 is out of range");
        assert!(error.contains(">=7.0.0 <8.0.0"), "{error}");
        assert!(typescript.check_reported("tsrs", BACKEND_VERSION).is_err());
    }

    #[test]
    fn guarded_fixes_need_the_tested_default_backend_version() {
        assert!(supports_guarded_fix(BACKEND_FAMILY, BACKEND_VERSION));
        assert!(!supports_guarded_fix(BACKEND_FAMILY, "7.1.0-beta"));
        assert!(!supports_guarded_fix("tsrs", BACKEND_VERSION));
    }

    #[test]
    fn typescript_accepts_any_7x_release() {
        let typescript = backend_for("").expect("default backend");
        for version in [
            "7.0.0",
            "7.0.2",
            "7.1.0-beta",
            "7.1.0-dev.20261029.1",
            "7.99.99",
        ] {
            assert!(typescript.supports(version), "{version}");
        }
        for version in ["6.0.3", "8.0.0-beta"] {
            assert!(!typescript.supports(version), "{version}");
        }
    }

    #[test]
    fn run_external_code_env_defaults_to_false_and_validates_booleans() {
        use std::ffi::OsStr;

        assert_eq!(parse_run_external_code_env(None), Ok(false));
        assert_eq!(parse_run_external_code_env(Some(OsStr::new(""))), Ok(false));
        for value in ["0", "false", "FALSE", "no", "off", " off "] {
            assert_eq!(
                parse_run_external_code_env(Some(OsStr::new(value))),
                Ok(false),
                "{value}"
            );
        }
        for value in ["1", "true", "TRUE", "yes", "on", " True "] {
            assert_eq!(
                parse_run_external_code_env(Some(OsStr::new(value))),
                Ok(true),
                "{value}"
            );
        }
        let err = parse_run_external_code_env(Some(OsStr::new("maybe")))
            .expect_err("invalid boolean must fail");
        assert!(err.contains(RUN_EXTERNAL_CODE_ENV), "{err}");
        assert!(err.contains("`maybe`"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn run_external_code_env_rejects_non_utf8() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let raw = OsString::from_vec(vec![0x66, 0x80]);
        let err =
            parse_run_external_code_env(Some(raw.as_os_str())).expect_err("non-UTF-8 must fail");
        assert!(err.contains("valid UTF-8"), "{err}");
    }
}
