//! Env var-name predicates that decide whether an env read is public by
//! convention. `crate::extract` re-exports every public item.

/// Env var-name prefixes that frameworks inline into the client bundle by
/// convention. A read of one of these is normal and safe, so it does NOT count
/// as a secret source (issue #890). Shared by the extract layer (so public env
/// vars never become source signals) and the bespoke `client-server-leak` rule.
pub const PUBLIC_ENV_PREFIXES: &[&str] = &[
    "NEXT_PUBLIC_",
    "VITE_",
    "NUXT_PUBLIC_",
    "REACT_APP_",
    "PUBLIC_",
    "GATSBY_",
    "EXPO_PUBLIC_",
    "STORYBOOK_",
];

/// Exact env var names that are public by convention (no prefix).
pub const PUBLIC_ENV_EXACT: &[&str] = &["NODE_ENV"];

/// The env vars that Vite always defines on `import.meta.env` and inlines into
/// the client bundle. `MODE` is public through [`PUBLIC_ENV_METADATA_TOKENS`].
pub const VITE_BUILT_IN_ENV: &[&str] = &["BASE_URL", "DEV", "PROD", "SSR"];

/// Env var-name tokens that usually describe public build or deployment
/// metadata rather than secrets. Secret-shaped names win over these tokens.
pub const PUBLIC_ENV_METADATA_TOKENS: &[&str] =
    &["BRANCH", "ENVIRONMENT", "MODE", "REF", "SHA", "TAG"];

/// Env var-name tokens that should keep a variable source-backed even when the
/// name also contains public metadata tokens such as `REF` or `SHA`.
pub const SECRET_ENV_TOKENS: &[&str] = &[
    "AUTH",
    "CREDENTIAL",
    "CREDENTIALS",
    "KEY",
    "PASS",
    "PASSWORD",
    "PRIVATE",
    "SECRET",
    "TOKEN",
];

fn env_name_has_token(name: &str, tokens: &[&str]) -> bool {
    name.split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .any(|part| tokens.contains(&part))
}

/// Whether an env var name is public-by-convention (build-inlined into the
/// client bundle), and therefore not a secret.
///
/// `false` says only that no convention covers the name. The value can still
/// be harmless, for example a package version that a bundler `define` inlines.
/// A consumer must report such a read as a candidate, not as a secret.
#[must_use]
pub fn is_public_env_var(name: &str) -> bool {
    if PUBLIC_ENV_EXACT.contains(&name) || PUBLIC_ENV_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return true;
    }
    env_name_has_token(name, PUBLIC_ENV_METADATA_TOKENS)
        && !env_name_has_token(name, SECRET_ENV_TOKENS)
}

/// Whether a read of `var` on `object` (`process.env` or `import.meta.env`) is
/// public: a public-by-convention name, or a Vite built-in on `import.meta.env`.
#[must_use]
pub fn is_public_env_read(object: &str, var: &str) -> bool {
    is_public_env_var(var) || (object == "import.meta.env" && VITE_BUILT_IN_ENV.contains(&var))
}

/// Whether a flattened member path is a PUBLIC env-secret read
/// (`process.env.NEXT_PUBLIC_X`, `import.meta.env.VITE_Y`), which must not be
/// recorded as a secret source. Non-env paths (`req.query.id`) are never public.
#[must_use]
pub fn is_public_env_path(path: &str) -> bool {
    for object in ["process.env", "import.meta.env"] {
        if let Some(var) = path
            .strip_prefix(object)
            .and_then(|rest| rest.strip_prefix('.'))
        {
            return is_public_env_read(object, var);
        }
    }
    false
}

/// The syntax that reads an env var.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
)]
pub enum EnvReadForm {
    /// `process.env.X` or `import.meta.env.X`.
    Dotted,
    /// `process.env['X']` with a static key.
    Computed,
    /// `const { X } = process.env`, also with a rename or a default value.
    Destructured,
}

/// One read of a non-public env var (`process.env.X`, `import.meta.env.X`).
///
/// Extraction records the read where it happens, so the `client-server-leak`
/// rule can report the line of the read and can tell whether the read is in
/// client code of a React Router route module. A public var
/// ([`is_public_env_var`]) is not recorded.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
)]
pub struct EnvRead {
    /// The full read path, for example `process.env.SESSION_SECRET`.
    pub name: String,
    /// The byte offset of the var name in the source: the property of a
    /// member read, or the key of a destructured property.
    pub span_start: u32,
    /// The syntax of the read.
    pub form: EnvReadForm,
}
