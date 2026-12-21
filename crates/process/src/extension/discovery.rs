use std::ffi::OsString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use rustc_hash::FxHashSet;
use sha2::{Digest, Sha256};

use super::{
    ExtensionManifest, ExtensionTrustError as TrustError, ManifestSignatureVerifier, digest_hex,
};

const MANIFEST_SUFFIX: &str = ".fallow-extension.json";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// Host variables selected by the caller. Project configuration cannot add entries.
#[derive(Clone, Default)]
pub struct ExtensionEnv(Vec<(OsString, OsString)>);

impl std::fmt::Debug for ExtensionEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtensionEnv")
            .field("count", &self.0.len())
            .finish()
    }
}

impl ExtensionEnv {
    /// Select names from a host-owned allowlist. Keep values as OS strings.
    #[must_use]
    pub fn from_host(exact: &[&str], prefixes: &[&str]) -> Self {
        Self(crate::host_paths::extension_env(exact, prefixes))
    }

    /// Resolve file overrides before the peer changes its working directory.
    pub fn absolute_paths(mut self, names: &[&str]) -> std::io::Result<Self> {
        for (key, value) in &mut self.0 {
            if names
                .iter()
                .any(|name| key.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
                && let Some(path) = value
                    .to_str()
                    .map(str::trim)
                    .filter(|path| !path.is_empty())
            {
                *value = std::path::absolute(path)?.into_os_string();
            }
        }
        Ok(self)
    }

    /// Build an isolated child command for a bundled provider executable with
    /// only the selected host variables.
    #[must_use]
    pub fn command(&self, program: &Path, prefix_args: &[OsString], argv: &[OsString]) -> Command {
        let mut command = Command::new(program);
        command.args(prefix_args).args(argv).env_clear();
        command.envs(self.0.iter().map(|(key, value)| (key, value)));
        command
    }

    pub(super) fn into_vars(self) -> Vec<(OsString, OsString)> {
        self.0
    }
}

/// A signed manifest and its verified installation folder.
#[derive(Debug)]
pub struct VerifiedExtension {
    root: PathBuf,
    manifest: ExtensionManifest,
}

impl VerifiedExtension {
    /// Path of the installed binary for diagnostics. Launch it through the checked command.
    pub fn binary_path(&self) -> PathBuf {
        self.root.join(&self.manifest.binary_rel_path)
    }

    pub fn manifest(&self) -> &ExtensionManifest {
        &self.manifest
    }

    /// Check the binary again and preserve each argument as an OS string.
    /// Run the command immediately. The OS resolves its path at spawn time.
    pub fn interactive_command(&self, args: &[OsString]) -> Result<Command, TrustError> {
        let mut command = self.command(args)?;
        command
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        Ok(command)
    }

    /// Inherit the terminal and pass only the selected host variables.
    pub fn interactive_command_with_env(
        &self,
        args: &[OsString],
        env: &ExtensionEnv,
    ) -> Result<Command, TrustError> {
        let mut command = self.interactive_command(args)?;
        command.envs(env.0.iter().map(|(key, value)| (key, value)));
        Ok(command)
    }

    pub(super) fn command(&self, args: &[OsString]) -> Result<Command, TrustError> {
        let mut command = Command::new(self.check_binary()?);
        command.args(args).env_clear();
        Ok(command)
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    fn check_binary(&self) -> Result<PathBuf, TrustError> {
        let mut path = self.root.clone();
        let parts = Path::new(&self.manifest.binary_rel_path).iter();
        for part in parts {
            check_directory(&path)?;
            path.push(part);
        }
        let mut file = open_file(&self.root, &path)?;
        check_executable(&path, &file.metadata()?)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 8192];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        if digest_hex(digest) != self.manifest.binary_sha256 {
            return Err(TrustError::DigestMismatch);
        }
        Ok(path)
    }
}

/// Search for `*.fallow-extension.json` beside the verified host executable,
/// then in the optional trusted user folder. Both inputs must be absolute.
/// The host must supply installation paths independent of the project and environment.
/// Each folder must exist. Discovery never descends into subfolders.
pub fn discover(
    verified_host_executable: &Path,
    trusted_user_dir: Option<&Path>,
    verifier: &dyn ManifestSignatureVerifier,
) -> Result<Vec<VerifiedExtension>, TrustError> {
    check_location(verified_host_executable)?;
    let host = fs::symlink_metadata(verified_host_executable)?;
    check_executable(verified_host_executable, &host)?;
    let sibling = verified_host_executable
        .parent()
        .ok_or(TrustError::InvalidPath)?;
    let mut extensions = Vec::new();
    let mut names = FxHashSet::default();
    let mut commands = FxHashSet::default();

    for directory in [Some(sibling), trusted_user_dir].into_iter().flatten() {
        check_directory(directory)?;
        let root = directory.canonicalize()?;
        check_directory(&root)?;
        for path in manifest_paths(&root)? {
            let manifest = read_manifest(&root, &path)?;
            manifest.verify(verifier)?;
            if !names.insert(manifest.extension_name.clone()) {
                return Err(TrustError::ShadowedCommand(manifest.extension_name));
            }
            for command in &manifest.reserved_commands {
                if !commands.insert(command.clone()) {
                    return Err(TrustError::ShadowedCommand(command.clone()));
                }
            }
            let extension = VerifiedExtension {
                root: root.clone(),
                manifest,
            };
            extension.check_binary()?;
            extensions.push(extension);
        }
    }
    Ok(extensions)
}

fn manifest_paths(root: &Path) -> Result<Vec<PathBuf>, TrustError> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry
            .file_name()
            .as_encoded_bytes()
            .ends_with(MANIFEST_SUFFIX.as_bytes())
        {
            paths.push(entry.path());
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

fn read_manifest(root: &Path, path: &Path) -> Result<ExtensionManifest, TrustError> {
    let file = open_file(root, path)?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(TrustError::InvalidManifest("manifest too large"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn check_location(path: &Path) -> Result<(), TrustError> {
    if !path.is_absolute()
        || path.components().any(|part| {
            matches!(part, Component::ParentDir)
                || part.as_os_str().eq_ignore_ascii_case("node_modules")
        })
    {
        return Err(TrustError::InvalidPath);
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(TrustError::InvalidPath);
    }
    Ok(())
}

fn check_directory(path: &Path) -> Result<(), TrustError> {
    check_location(path)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(TrustError::InvalidPath);
    }
    check_permissions(&meta)
}

fn open_file(root: &Path, path: &Path) -> Result<File, TrustError> {
    let meta = fs::symlink_metadata(path)?;
    check_file(&meta)?;
    if !path.canonicalize()?.starts_with(root) {
        return Err(TrustError::InvalidPath);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A replacement link or FIFO must not redirect or block the open.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    check_file(&file.metadata()?)?;
    Ok(file)
}

fn check_file(meta: &Metadata) -> Result<(), TrustError> {
    if !meta.is_file() {
        return Err(TrustError::InvalidPath);
    }
    check_permissions(meta)
}

fn check_executable(path: &Path, meta: &Metadata) -> Result<(), TrustError> {
    check_file(meta)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o111 == 0 {
            return Err(TrustError::InsecurePermissions);
        }
    }
    // Windows can append an extension or start a command interpreter for a script.
    if cfg!(windows)
        && !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(TrustError::InvalidPath);
    }
    Ok(())
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "The standard library does not expose the effective UID"
)]
fn check_permissions(meta: &Metadata) -> Result<(), TrustError> {
    use std::os::unix::fs::MetadataExt;

    // SAFETY: geteuid has no arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    if (meta.uid() != 0 && meta.uid() != uid) || meta.mode() & 0o022 != 0 {
        return Err(TrustError::InsecurePermissions);
    }
    Ok(())
}

#[cfg(windows)]
fn check_permissions(meta: &Metadata) -> Result<(), TrustError> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(TrustError::InvalidPath);
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn check_permissions(_: &Metadata) -> Result<(), TrustError> {
    Err(TrustError::InvalidPath)
}
