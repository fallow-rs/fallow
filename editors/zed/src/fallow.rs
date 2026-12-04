use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65};
use std::fs;
use std::path::{Path, PathBuf};

use zed_extension_api::{
    self as zed, DownloadedFileType, LanguageServerId,
    LanguageServerInstallationStatus as InstallStatus, Result, make_file_executable,
    set_language_server_installation_status, settings::LspSettings,
};

const LANGUAGE_SERVER_ID: &str = "fallow";
const RELEASE_REPOSITORY: &str = "fallow-rs/fallow";
const BINARY_BASENAME: &str = "fallow-lsp";
const MANAGED_DIR_PREFIX: &str = "fallow-";
const SIGNATURE_SUFFIX: &str = ".sig";
const MLDSA65_SIGNATURE_SUFFIX: &str = ".mldsa65.sig";
const MLDSA65_PUBLIC_KEY_BYTES: usize = 1952;
/// Last release without ML-DSA-65 signatures. A binary of a later release
/// must carry a `.mldsa65.sig` file.
const MLDSA_REQUIRED_AFTER_VERSION: &str = "3.53.0";
/// Raw ML-DSA-65 public key of the release signatures, as hex.
/// `scripts/signing-key-parity.mjs` checks that every verifier holds the same
/// key.
const MLDSA65_PUBLIC_KEY_HEX: &str = concat!(
    "4c48de0f1acf20ada796c8ab150711c85fe6bc6150700f3351a0954b120decce",
    "df3313f1ed909ab7e777f8e04737ac0e545728aea7caf36567efcf6896a56b0d",
    "4e0eb58eb3763066b80ec5d150de68bd8d970930d956552966062a7a8e71c218",
    "e680760d983ebcf29e2343b235d9c0ea0715538b30d4d01988d47082542b8645",
    "a61701ba8ef754e83381093b3c3c05922918fd09e6714ec7acbf5b3cf0d2da9e",
    "87f800c5e9094b11c7e189fe13f0dcb81c2121d870065a7e1ea3d060aa598428",
    "0873fa7726e4bbd4930b7724f87b3881469d84ed3c36fa6485492e663f92fed9",
    "95b7b87feabb654f5f481a41152bf74c78c18e05d7c91c569abe16179baba0ea",
    "cd96778236ea5b39a23d576012417fd3c02688396ffc0b9da9f572ab7ee66fa1",
    "eb8f19ab1dd8be3cb2bf3c40ce90495aa5b233dc37fe02c949bdc834c9ecfe1b",
    "d238531449354c78f44ff57d755d7cd6b679962994811fd319657f87e41bc4eb",
    "c4f253907f8c128e7e5c02d221b3121eeef70248fa415038bcdfe27bdf728282",
    "8db6a78682b08cfd7329040166479831cd6f01309f623a1413e969886d3fbccf",
    "b8f219cb2c30a2dac8a053f16608b6c371b1fcf7434658daf93a36c21bc95c8c",
    "34663e38689105313fe19e7af8da7fe365f8af794495700744fa3568ad0193bd",
    "ff8d5e5cf9a0876204dd0e27f05d11b8ec1365fdca938d97647fee413e4c94d6",
    "21ce28ab7f7d7c66adb56a626b01af005131142080c1aa82e629081b9e8bb2d0",
    "1982d9671ab9f4e31a5f624aeefdcda143e94d4582da8a6435f817dd2c03f20e",
    "8b1f462631e4fc82f6dcd0146d7365d4ed7611bd3b5e541d8f989f9693c98dbe",
    "1492960908bfa9f03ebf1af5244af44a537bc80f8bfd7d18acc4177a7b736f81",
    "6b035e2f20f9494fc9025ae0e9034b3010c9293fccbd7da4c8f5add8e1e3a7cf",
    "3ac3df9fa049e4201fd7a85a24992e4a5de268f89f4cae9f9f15b78f798eb5e3",
    "aa5c89561ae4a294da473d7454881a6333faf6855f4248e95accfce40b9ca8ff",
    "8cfc725ada938df53140c9c653e5221864b6551676f156365c619ead85520459",
    "f83a83c6044c1741d85855375eeab48193a90b3f726369deaa49b83107ed7e6c",
    "4852162c9f54e67cadd9dbc245b9794f1d65ba0f2d706fbd5eee034dcd37bbd0",
    "6d2028bd30795d564a50ef993a9eed3a2735182c73820bfafa9944a607c88c5b",
    "c69e27e31a6b7f4d4a804c7df1d1cea0968aa1ade59b69d38239e8fcdba466ea",
    "805ef10af3909b6671b3b6387d89d463e7e14700163e03f8e3a62573bb94af43",
    "2f1dabdb346fc2ef879afec074d89f02e8dea509e754f5436da51a773510ec87",
    "377e864f54034f3ee45430803f0215a746bd23ea6a7369fb8ec39cdefc7a79d5",
    "d6236bd0721139b289c6ea445963e9301403ed730203155156e00b56df4ca632",
    "0e8bde8bda8160d9fa48927013838e70cb4bd8ba55ed5ecbaeec118cbbac42bf",
    "efbf5ee5e631bcc0ffbcfbe1c2a6b317fe4ac4d19a18f02485a8745072c24b2b",
    "a59387a4cd49b4566bd552755cabdfa1c81d962eea7194270ddd0a4f89e014f4",
    "37ea18fcabb332676b305ae4ea023aa4bfbf49b76d666f611df9c66869e485d0",
    "ea6aa5c7de0bd02739022fc03e0a1178966bbe08506ced844685c05682b63ba8",
    "1efc7fc2e9167a8b163b2bd68085803928e9cf0db08c2032dc865d763a22bc93",
    "768b6046621ffcf5a79c1bf61b8fd39c9d6554edd3d1df89008f38967feee52b",
    "c91f573f3497cb0d3ea783388d583cf40807f315bbd30cf11589e764c9f66dbb",
    "acd537088be5d7233eaef5b629b7dda513173a321160db4237c0747bc3cb1b3e",
    "2ea6b3af60de4d2cbf7755a7063b79063ce850ab2aed158c9e0ab24d446f3fe8",
    "08076044e7913d2a8b81232f6ddd60d200a4122de028c372cb59ccd553b8d2ee",
    "430d47a39b5eb8f64288e4e6661518f7be79c00ecd73b9cb88bb907221af96f7",
    "ebad12a438a027a869ace3859a299bad8ad234b5a0bf5a7de50e0240a7db63fb",
    "ca9374087031fff30a10ab0c73d77e7acc262e3e1e5eeea7573374901d9700cb",
    "7a8acff745ea7229a7bc85b3fa2e7dff006e189b20d8e8046c09d6dc8362c82f",
    "c6a4dab850ce308789aaa8d472c74011f2e4d36b596e03804b58f020833d1beb",
    "a34cc7d1c01048ac27adc36e0d00da9f1d0109cae726b77cb0a96646fed2f4f5",
    "b9d4aaf33392f01167d762f380af298279345eee66df697cb1cc3fdb96fdc578",
    "94ae744bb03f68843bf0925c683061c486724e246241ea6b7b21787c3ce5304f",
    "30b3af3b5bb30921c630ad3691c02a67d70b7a1ad0bf03b740325f67632d1f36",
    "dc2fbf880f0c50a2906a8beea98214e20953eaeb35823b94514e1c3cc34c2a48",
    "9bc0a1f014a4d87519e1bb36ffeafecb1bc47081b4b96f771c3d700d9ef44c59",
    "7635ab3dbaa1f0fb43397166d7e6ab0abfafe4a731cab9c2f1c666bf663882b5",
    "ae70a8b6f29dcb5f8f62a383c2e294c186b6ebaa4f148e348de578fb1e611573",
    "d1bbb2474313b66ba4a0755095eb716e3f486fd771dce3d3f780d6ac01be7fa7",
    "24f3ae5576b1fb0a306a1cddf1a5b92c98041fd199ee541b73814d2d18aad8b8",
    "79167820f92944e3f2e34e5f331cfea5cb17a88b5d06d2adfb53413d7fc1886c",
    "050bb39b367313f0e0a3c9d2db819149e03b71d0240ee8a33e2bf2c32e3ab089",
    "4d05c50d941edcf18aef5298603326c0fa91521e08a0044948486bd5db9bf2e6",
);
const BINARY_SIGNING_VERIFY_KEY: [u8; 32] = [
    131, 78, 111, 215, 115, 51, 230, 238, 223, 119, 147, 71, 199, 16, 172, 180, 3, 210, 216, 35,
    77, 85, 159, 94, 215, 200, 126, 85, 42, 222, 11, 209,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Platform {
    DarwinAarch64,
    DarwinX8664,
    LinuxAarch64Gnu,
    LinuxX8664Gnu,
    WindowsX8664,
}

impl Platform {
    fn current() -> Result<Self> {
        Self::from_parts(zed::current_platform().0, zed::current_platform().1)
    }

    fn from_parts(os: zed::Os, arch: zed::Architecture) -> Result<Self> {
        match (os, arch) {
            (zed::Os::Mac, zed::Architecture::Aarch64) => Ok(Self::DarwinAarch64),
            (zed::Os::Mac, zed::Architecture::X8664) => Ok(Self::DarwinX8664),
            (zed::Os::Linux, zed::Architecture::Aarch64) => Ok(Self::LinuxAarch64Gnu),
            (zed::Os::Linux, zed::Architecture::X8664) => Ok(Self::LinuxX8664Gnu),
            (zed::Os::Windows, zed::Architecture::X8664) => Ok(Self::WindowsX8664),
            (_, zed::Architecture::X86) => {
                Err("32-bit x86 is not supported by Fallow release binaries".to_string())
            }
            _ => Err("This platform is not supported by the Fallow Zed extension".to_string()),
        }
    }

    fn release_asset_name(self) -> &'static str {
        match self {
            Self::DarwinAarch64 => "fallow-lsp-darwin-arm64",
            Self::DarwinX8664 => "fallow-lsp-darwin-x64",
            Self::LinuxAarch64Gnu => "fallow-lsp-linux-arm64-gnu",
            Self::LinuxX8664Gnu => "fallow-lsp-linux-x64-gnu",
            Self::WindowsX8664 => "fallow-lsp-win32-x64-msvc.exe",
        }
    }

    fn executable_name(self) -> &'static str {
        match self {
            Self::WindowsX8664 => "fallow-lsp.exe",
            _ => BINARY_BASENAME,
        }
    }

    fn local_binary_candidates(self) -> &'static [&'static str] {
        match self {
            Self::WindowsX8664 => &["fallow-lsp.cmd", "fallow-lsp.exe"],
            _ => &[BINARY_BASENAME],
        }
    }

    fn needs_executable_bit(self) -> bool {
        !matches!(self, Self::WindowsX8664)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct ResolvedBinary {
    path: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

#[derive(Default)]
struct FallowExtension {
    cached_binary_path: Option<String>,
}

impl FallowExtension {
    fn resolve_binary(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<ResolvedBinary> {
        let settings = LspSettings::for_worktree(language_server_id.as_ref(), worktree).ok();
        let args = settings
            .as_ref()
            .and_then(|value| value.binary.as_ref())
            .and_then(|value| value.arguments.clone())
            .unwrap_or_default();
        let env = settings
            .as_ref()
            .and_then(|value| value.binary.as_ref())
            .and_then(|value| value.env.clone())
            .map(|items| items.into_iter().collect())
            .unwrap_or_default();

        let path = if let Some(path) = settings
            .as_ref()
            .and_then(|value| value.binary.as_ref())
            .and_then(|value| value.path.clone())
        {
            ensure_binary_exists(&path)?;
            path
        } else if let Some(path) = find_local_workspace_binary(worktree, Platform::current()?) {
            path
        } else if let Some(path) = worktree.which(BINARY_BASENAME) {
            path
        } else {
            self.managed_binary_path(language_server_id)?
        };

        Ok(ResolvedBinary { path, args, env })
    }

    fn managed_binary_path(&mut self, language_server_id: &LanguageServerId) -> Result<String> {
        if let Some(path) = &self.cached_binary_path {
            let binary_path = Path::new(path);
            if fs::metadata(binary_path).is_ok_and(|metadata| metadata.is_file())
                && verify_binary_signature(binary_path, managed_version(binary_path).as_deref())
                    .is_ok()
            {
                return Ok(path.clone());
            }
        }

        let platform = Platform::current()?;

        set_language_server_installation_status(
            language_server_id,
            &InstallStatus::CheckingForUpdate,
        );

        let release = zed::latest_github_release(
            RELEASE_REPOSITORY,
            zed::GithubReleaseOptions {
                require_assets: true,
                pre_release: false,
            },
        )?;

        let asset = release
            .assets
            .iter()
            .find(|asset| asset.name == platform.release_asset_name())
            .ok_or_else(|| {
                format!(
                    "No fallow-lsp asset found for {} in release {}",
                    platform.release_asset_name(),
                    release.version
                )
            })?;
        let signature_asset_name = format!("{}{}", platform.release_asset_name(), SIGNATURE_SUFFIX);
        let signature_asset = release
            .assets
            .iter()
            .find(|asset| asset.name == signature_asset_name)
            .ok_or_else(|| {
                format!(
                    "No fallow-lsp signature asset found for {} in release {}",
                    signature_asset_name, release.version
                )
            })?;
        let mldsa_asset_name = format!(
            "{}{}",
            platform.release_asset_name(),
            MLDSA65_SIGNATURE_SUFFIX
        );
        let mldsa_asset = release
            .assets
            .iter()
            .find(|asset| asset.name == mldsa_asset_name);
        if mldsa_asset.is_none() && mldsa_required(Some(&release.version)) {
            return Err(format!(
                "No fallow-lsp ML-DSA-65 signature asset found for {} in release {}",
                mldsa_asset_name, release.version
            ));
        }

        let base_dir = extension_dir()?;
        let version_dir_name = managed_dir_name(&release.version);
        let version_dir = base_dir.join(&version_dir_name);
        let binary_path = managed_binary_path_for(&base_dir, &release.version, platform);
        let signature_path = binary_signature_path(&binary_path);
        let mldsa_signature_path = sibling_path(&binary_path, MLDSA65_SIGNATURE_SUFFIX);
        let binary_path_string = path_to_string(binary_path.clone());
        let signature_path_string = path_to_string(signature_path.clone());

        if fs::metadata(&binary_path).is_ok_and(|metadata| metadata.is_file())
            && verify_binary_signature(&binary_path, Some(&release.version)).is_ok()
        {
            self.cached_binary_path = Some(binary_path_string.clone());
            return Ok(binary_path_string);
        }

        remove_file_if_exists(&binary_path);
        remove_file_if_exists(&signature_path);
        remove_file_if_exists(&mldsa_signature_path);

        fs::create_dir_all(&version_dir)
            .map_err(|error| format!("Failed to create managed binary directory: {error}"))?;

        set_language_server_installation_status(language_server_id, &InstallStatus::Downloading);
        zed::download_file(
            &asset.download_url,
            &binary_path_string,
            DownloadedFileType::Uncompressed,
        )
        .map_err(|error| format!("Failed to download fallow-lsp: {error}"))?;
        zed::download_file(
            &signature_asset.download_url,
            &signature_path_string,
            DownloadedFileType::Uncompressed,
        )
        .map_err(|error| format!("Failed to download fallow-lsp signature: {error}"))?;
        if let Some(mldsa_asset) = mldsa_asset {
            zed::download_file(
                &mldsa_asset.download_url,
                &path_to_string(mldsa_signature_path),
                DownloadedFileType::Uncompressed,
            )
            .map_err(|error| {
                format!("Failed to download fallow-lsp ML-DSA-65 signature: {error}")
            })?;
        }

        verify_binary_signature(&binary_path, Some(&release.version))
            .map_err(|error| format!("Failed to verify downloaded fallow-lsp: {error}"))?;

        if platform.needs_executable_bit() {
            make_file_executable(&binary_path_string)
                .map_err(|error| format!("Failed to make fallow-lsp executable: {error}"))?;
        }

        cleanup_stale_managed_dirs(&base_dir, &version_dir_name);

        self.cached_binary_path = Some(binary_path_string.clone());
        Ok(binary_path_string)
    }
}

impl zed::Extension for FallowExtension {
    fn new() -> Self {
        Self::default()
    }

    fn language_server_command(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        if language_server_id.as_ref() != LANGUAGE_SERVER_ID {
            return Err(format!(
                "Unrecognized language server for Fallow: {language_server_id}"
            ));
        }

        let binary = self.resolve_binary(language_server_id, worktree)?;
        Ok(zed::Command {
            command: binary.path,
            args: binary.args,
            env: binary.env,
        })
    }

    fn language_server_initialization_options(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<Option<zed::serde_json::Value>> {
        let options = LspSettings::for_worktree(language_server_id.as_ref(), worktree)
            .ok()
            .and_then(|settings| settings.initialization_options.clone())
            .unwrap_or_default();
        Ok(Some(options))
    }
}

fn ensure_binary_exists(path: &str) -> Result<()> {
    if fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        Ok(())
    } else {
        Err(format!(
            "Configured fallow-lsp binary does not exist: {path}"
        ))
    }
}

fn find_local_workspace_binary(worktree: &zed::Worktree, platform: Platform) -> Option<String> {
    let root_path = worktree.root_path();
    let root = Path::new(&root_path);
    find_local_workspace_binary_path(root, platform).map(path_to_string)
}

fn find_local_workspace_binary_path(root: &Path, platform: Platform) -> Option<PathBuf> {
    let bin_dir = root.join("node_modules").join(".bin");
    for candidate in platform.local_binary_candidates() {
        let path = bin_dir.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn extension_dir() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| format!("Failed to resolve the Zed extension directory: {error}"))
}

fn managed_dir_name(version: &str) -> String {
    format!("{MANAGED_DIR_PREFIX}{version}")
}

fn managed_binary_path_for(base_dir: &Path, version: &str, platform: Platform) -> PathBuf {
    base_dir
        .join(managed_dir_name(version))
        .join(platform.executable_name())
}

fn binary_signature_path(binary_path: &Path) -> PathBuf {
    sibling_path(binary_path, SIGNATURE_SUFFIX)
}

fn sibling_path(binary_path: &Path, suffix: &str) -> PathBuf {
    let mut path = binary_path.as_os_str().to_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

/// The release version of a managed binary, from its `fallow-<version>`
/// directory.
fn managed_version(binary_path: &Path) -> Option<String> {
    binary_path
        .parent()?
        .file_name()?
        .to_str()?
        .strip_prefix(MANAGED_DIR_PREFIX)
        .map(str::to_owned)
}

fn mldsa65_release_key() -> Result<[u8; MLDSA65_PUBLIC_KEY_BYTES]> {
    let hex = MLDSA65_PUBLIC_KEY_HEX.as_bytes();
    if hex.len() != MLDSA65_PUBLIC_KEY_BYTES * 2 {
        return Err("compiled-in ML-DSA-65 key has the wrong length (build-time bug)".to_owned());
    }
    let mut key = [0_u8; MLDSA65_PUBLIC_KEY_BYTES];
    let (pairs, _) = hex.as_chunks::<2>();
    for (byte, pair) in key.iter_mut().zip(pairs) {
        let text = std::str::from_utf8(pair).map_err(|error| error.to_string())?;
        *byte = u8::from_str_radix(text, 16)
            .map_err(|error| format!("compiled-in ML-DSA-65 key is invalid: {error}"))?;
    }
    Ok(key)
}

/// Parse a plain `major.minor.patch` release version, with an optional `v`
/// prefix. A pre-release or build suffix does not parse.
fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let mut parts = version.split('.');
    let mut next = || -> Option<u64> {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let parsed = (next()?, next()?, next()?);
    if parts.next().is_some() {
        return None;
    }
    Some(parsed)
}

/// True when a binary of `version` must carry an ML-DSA-65 signature. An
/// unknown version does not require one. Only a plain `major.minor.patch`
/// version at or below `MLDSA_REQUIRED_AFTER_VERSION` is exempt, so a crafted
/// pre-release or build label cannot skip the check.
fn mldsa_required(version: Option<&str>) -> bool {
    let Some(version) = version else {
        return false;
    };
    match (
        parse_version(version),
        parse_version(MLDSA_REQUIRED_AFTER_VERSION),
    ) {
        (Some(parsed), Some(threshold)) => parsed > threshold,
        _ => true,
    }
}

/// Check both signatures against one read of the binary, so a file that
/// changes between the checks cannot pass with two different contents.
fn verify_binary_signature(binary_path: &Path, version: Option<&str>) -> Result<()> {
    let binary_bytes = read_binary_for_verification(binary_path)?;
    verify_binary_signature_with_key(binary_path, &binary_bytes, &BINARY_SIGNING_VERIFY_KEY)?;
    verify_mldsa65_signature_with_key(binary_path, &binary_bytes, &mldsa65_release_key()?, version)
}

fn read_binary_for_verification(binary_path: &Path) -> Result<Vec<u8>> {
    fs::read(binary_path).map_err(|error| {
        format!(
            "Failed to read managed binary at {} for signature verification: {error}",
            binary_path.display()
        )
    })
}

/// Check the `.mldsa65.sig` sibling of a binary: pure ML-DSA-65 (FIPS 204)
/// with an empty context. A missing file passes only when
/// [`mldsa_required`] is false for `version`.
fn verify_mldsa65_signature_with_key(
    binary_path: &Path,
    binary_bytes: &[u8],
    key_bytes: &[u8; MLDSA65_PUBLIC_KEY_BYTES],
    version: Option<&str>,
) -> Result<()> {
    let signature_path = sibling_path(binary_path, MLDSA65_SIGNATURE_SUFFIX);
    let signature_bytes = match fs::read(&signature_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if mldsa_required(version) {
                return Err(format!(
                    "Managed binary at {} is missing its ML-DSA-65 signature file {}",
                    binary_path.display(),
                    signature_path.display()
                ));
            }
            return Ok(());
        }
        Err(error) => {
            return Err(format!(
                "Failed to read ML-DSA-65 signature file {}: {error}",
                signature_path.display()
            ));
        }
    };
    let encoded =
        EncodedSignature::<MlDsa65>::try_from(signature_bytes.as_slice()).map_err(|_| {
            format!(
                "Managed ML-DSA-65 signature file at {} is {} bytes; expected 3309",
                signature_path.display(),
                signature_bytes.len()
            )
        })?;
    let failed = || {
        format!(
            "Managed binary at {} failed ML-DSA-65 signature verification",
            binary_path.display()
        )
    };
    let signature = ml_dsa::Signature::<MlDsa65>::decode(&encoded).ok_or_else(failed)?;
    let key =
        ml_dsa::VerifyingKey::<MlDsa65>::decode(&EncodedVerifyingKey::<MlDsa65>::from(*key_bytes));
    if key.verify_with_context(binary_bytes, &[], &signature) {
        Ok(())
    } else {
        Err(failed())
    }
}

fn verify_binary_signature_with_key(
    binary_path: &Path,
    binary_bytes: &[u8],
    key_bytes: &[u8; 32],
) -> Result<()> {
    let signature_path = binary_signature_path(binary_path);
    let signature_bytes = fs::read(&signature_path).map_err(|error| {
        format!(
            "Managed binary at {} is missing its signature file {}: {error}",
            binary_path.display(),
            signature_path.display()
        )
    })?;
    let signature_array: [u8; 64] = signature_bytes.as_slice().try_into().map_err(|_| {
        format!(
            "Managed signature file at {} is {} bytes; expected 64",
            signature_path.display(),
            signature_bytes.len()
        )
    })?;
    let signature = Signature::from_bytes(&signature_array);

    let key = VerifyingKey::from_bytes(key_bytes).map_err(|error| {
        format!("compiled-in binary-signing key is invalid: {error} (build-time bug)")
    })?;

    key.verify(binary_bytes, &signature).map_err(|error| {
        format!(
            "Managed binary at {} failed Ed25519 signature verification: {error}",
            binary_path.display()
        )
    })?;

    Ok(())
}

fn remove_file_if_exists(path: &Path) {
    if fs::metadata(path).is_ok() {
        let _ = fs::remove_file(path);
    }
}

fn cleanup_stale_managed_dirs(base_dir: &Path, keep_dir: &str) {
    let Ok(entries) = fs::read_dir(base_dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };

        if !should_remove_stale_managed_entry(&name, keep_dir) {
            continue;
        }

        if path.is_dir() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

fn should_remove_stale_managed_entry(name: &str, keep_dir: &str) -> bool {
    name.starts_with(MANAGED_DIR_PREFIX) && name != keep_dir
}

fn path_to_string(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

zed::register_extension!(FallowExtension);

#[cfg(test)]
mod tests {
    use super::{
        MLDSA65_PUBLIC_KEY_BYTES, MLDSA65_PUBLIC_KEY_HEX, MLDSA65_SIGNATURE_SUFFIX, Platform,
        binary_signature_path, find_local_workspace_binary_path, managed_binary_path_for,
        managed_version, mldsa_required, mldsa65_release_key, should_remove_stale_managed_entry,
        sibling_path, verify_binary_signature_with_key, verify_mldsa65_signature_with_key,
    };
    use ed25519_dalek::{Signer, SigningKey};
    use ml_dsa::{KeyExport as _, Keypair as _, MlDsa65};
    use std::fs;
    use std::path::PathBuf;
    use zed_extension_api::{Architecture, Os};

    #[test]
    fn maps_release_asset_names() {
        assert_eq!(
            Platform::from_parts(Os::Mac, Architecture::Aarch64)
                .expect("mac arm64 platform should resolve")
                .release_asset_name(),
            "fallow-lsp-darwin-arm64"
        );
        assert_eq!(
            Platform::from_parts(Os::Mac, Architecture::X8664)
                .expect("mac x64 platform should resolve")
                .release_asset_name(),
            "fallow-lsp-darwin-x64"
        );
        assert_eq!(
            Platform::from_parts(Os::Linux, Architecture::X8664)
                .expect("linux x64 platform should resolve")
                .release_asset_name(),
            "fallow-lsp-linux-x64-gnu"
        );
        assert_eq!(
            Platform::from_parts(Os::Windows, Architecture::X8664)
                .expect("windows x64 platform should resolve")
                .release_asset_name(),
            "fallow-lsp-win32-x64-msvc.exe"
        );
    }

    #[test]
    fn rejects_unsupported_x86() {
        let error = Platform::from_parts(Os::Linux, Architecture::X86)
            .expect_err("32-bit x86 should not be supported");
        assert!(error.contains("32-bit x86"), "unexpected error: {error}");
    }

    #[test]
    fn finds_local_workspace_binary_for_unix_and_windows() {
        let root = unique_temp_dir("fallow-zed-local-binary");
        let bin_dir = root.join("node_modules").join(".bin");
        fs::create_dir_all(&bin_dir).expect("failed to create node_modules/.bin");

        let unix_binary = bin_dir.join("fallow-lsp");
        fs::write(&unix_binary, "#!/bin/sh\n").expect("failed to write unix binary");
        assert_eq!(
            find_local_workspace_binary_path(&root, Platform::DarwinAarch64),
            Some(unix_binary)
        );

        let windows_binary = bin_dir.join("fallow-lsp.cmd");
        fs::write(&windows_binary, "@echo off\r\n").expect("failed to write windows binary");
        assert_eq!(
            find_local_workspace_binary_path(&root, Platform::WindowsX8664),
            Some(windows_binary)
        );

        fs::remove_dir_all(&root).expect("failed to clean temp dir");
    }

    #[test]
    fn stale_cleanup_only_targets_managed_dirs() {
        assert!(should_remove_stale_managed_entry(
            "fallow-v2.44.0",
            "fallow-v2.45.0"
        ));
        assert!(!should_remove_stale_managed_entry(
            "fallow-v2.45.0",
            "fallow-v2.45.0"
        ));
        assert!(!should_remove_stale_managed_entry(
            "other-extension",
            "fallow-v2.45.0"
        ));
    }

    #[test]
    fn managed_binary_path_is_absolute() {
        let base_dir = unique_temp_dir("fallow-zed-managed");
        let binary_path = managed_binary_path_for(&base_dir, "v2.45.0", Platform::WindowsX8664);

        assert!(
            binary_path.is_absolute(),
            "managed binary path should stay absolute so Zed can launch it from any worktree"
        );
        assert_eq!(
            binary_path.file_name().and_then(|name| name.to_str()),
            Some("fallow-lsp.exe")
        );
        assert_eq!(
            binary_path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str()),
            Some("fallow-v2.45.0")
        );

        fs::remove_dir_all(&base_dir).expect("failed to clean temp dir");
    }

    #[test]
    fn verifies_valid_managed_binary_signature() {
        let root = unique_temp_dir("fallow-zed-signature-ok");
        let binary_path = root.join("fallow-lsp");
        fs::write(&binary_path, b"hello from fallow").expect("failed to write binary");

        let signing_key = SigningKey::from_bytes(&[7; 32]);
        let signature = signing_key.sign(b"hello from fallow");
        fs::write(binary_signature_path(&binary_path), signature.to_bytes())
            .expect("failed to write signature");

        let verifying_key = signing_key.verifying_key().to_bytes();
        verify_binary_signature_with_key(
            &binary_path,
            &fs::read(&binary_path).expect("read binary"),
            &verifying_key,
        )
        .expect("signature should verify");

        fs::remove_dir_all(&root).expect("failed to clean temp dir");
    }

    #[test]
    fn rejects_invalid_managed_binary_signature() {
        let root = unique_temp_dir("fallow-zed-signature-bad");
        let binary_path = root.join("fallow-lsp");
        fs::write(&binary_path, b"hello from fallow").expect("failed to write binary");
        fs::write(binary_signature_path(&binary_path), [0_u8; 64])
            .expect("failed to write signature");

        let error = verify_binary_signature_with_key(
            &binary_path,
            &fs::read(&binary_path).expect("read binary"),
            &[9; 32],
        )
        .expect_err("invalid signature should be rejected");
        assert!(
            error.contains("failed Ed25519 signature verification"),
            "unexpected error: {error}"
        );

        fs::remove_dir_all(&root).expect("failed to clean temp dir");
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos()
        ));
        fs::create_dir_all(&path).expect("failed to create temp dir");
        path
    }

    fn mldsa_key(seed: u8) -> ml_dsa::SigningKey<MlDsa65> {
        ml_dsa::SigningKey::<MlDsa65>::from_seed(&[seed; 32].into())
    }

    fn mldsa_public(seed: u8) -> [u8; MLDSA65_PUBLIC_KEY_BYTES] {
        mldsa_key(seed)
            .verifying_key()
            .to_bytes()
            .as_slice()
            .try_into()
            .expect("an ML-DSA-65 public key has 1952 bytes")
    }

    fn mldsa_sign(seed: u8, data: &[u8]) -> Vec<u8> {
        mldsa_key(seed)
            .expanded_key()
            .sign_deterministic(data, &[])
            .expect("deterministic ML-DSA-65 signature")
            .encode()
            .to_vec()
    }

    fn binary_with_mldsa(prefix: &str, signature: Option<&[u8]>) -> (PathBuf, PathBuf) {
        let root = unique_temp_dir(prefix);
        let binary_path = root.join("fallow-lsp");
        fs::write(&binary_path, b"hello from fallow").expect("failed to write binary");
        if let Some(signature) = signature {
            fs::write(
                sibling_path(&binary_path, MLDSA65_SIGNATURE_SUFFIX),
                signature,
            )
            .expect("failed to write signature");
        }
        (root, binary_path)
    }

    #[test]
    fn compiled_in_mldsa65_key_decodes() {
        let key = mldsa65_release_key().expect("valid key");
        let hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, MLDSA65_PUBLIC_KEY_HEX);
    }

    #[test]
    fn verifies_valid_mldsa65_signature() {
        let signature = mldsa_sign(7, b"hello from fallow");
        let (root, binary_path) = binary_with_mldsa("fallow-zed-mldsa-ok", Some(&signature));
        for version in [None, Some("3.53.0"), Some("3.54.0")] {
            verify_mldsa65_signature_with_key(
                &binary_path,
                &fs::read(&binary_path).expect("read binary"),
                &mldsa_public(7),
                version,
            )
            .expect("signature should verify");
        }
        fs::remove_dir_all(&root).expect("failed to clean temp dir");
    }

    #[test]
    fn rejects_mldsa65_signature_of_another_key_or_changed_bytes() {
        let signature = mldsa_sign(8, b"hello from fallow");
        let (root, binary_path) = binary_with_mldsa("fallow-zed-mldsa-key", Some(&signature));
        let error = verify_mldsa65_signature_with_key(
            &binary_path,
            &fs::read(&binary_path).expect("read binary"),
            &mldsa_public(7),
            None,
        )
        .expect_err("another key is rejected");
        assert!(
            error.contains("failed ML-DSA-65"),
            "unexpected error: {error}"
        );
        fs::write(&binary_path, b"changed").expect("failed to write binary");
        assert!(
            verify_mldsa65_signature_with_key(
                &binary_path,
                &fs::read(&binary_path).expect("read binary"),
                &mldsa_public(8),
                None
            )
            .is_err()
        );
        fs::remove_dir_all(&root).expect("failed to clean temp dir");
    }

    #[test]
    fn rejects_mldsa65_signature_with_wrong_length() {
        let (root, binary_path) = binary_with_mldsa("fallow-zed-mldsa-len", Some(&[0_u8; 64]));
        let error = verify_mldsa65_signature_with_key(
            &binary_path,
            &fs::read(&binary_path).expect("read binary"),
            &mldsa_public(7),
            None,
        )
        .expect_err("a short signature is rejected");
        assert!(error.contains("expected 3309"), "unexpected error: {error}");
        fs::remove_dir_all(&root).expect("failed to clean temp dir");
    }

    #[test]
    fn missing_mldsa65_signature_follows_the_version_policy() {
        let (root, binary_path) = binary_with_mldsa("fallow-zed-mldsa-missing", None);
        for version in [None, Some("3.53.0"), Some("3.40.0")] {
            verify_mldsa65_signature_with_key(
                &binary_path,
                &fs::read(&binary_path).expect("read binary"),
                &mldsa_public(7),
                version,
            )
            .expect("an older or unknown release needs no ML-DSA-65 signature");
        }
        let error = verify_mldsa65_signature_with_key(
            &binary_path,
            &fs::read(&binary_path).expect("read binary"),
            &mldsa_public(7),
            Some("3.54.0"),
        )
        .expect_err("a later release needs an ML-DSA-65 signature");
        assert!(
            error.contains("missing its ML-DSA-65"),
            "unexpected error: {error}"
        );
        fs::remove_dir_all(&root).expect("failed to clean temp dir");
    }

    #[test]
    fn mldsa_requirement_and_managed_version() {
        assert!(!mldsa_required(None));
        assert!(!mldsa_required(Some("3.53.0")));
        assert!(!mldsa_required(Some("v3.53.0")));
        assert!(mldsa_required(Some("3.53.0-rc.1")));
        assert!(mldsa_required(Some("3.52.0-x")));
        assert!(mldsa_required(Some("3.53.0+build")));
        assert!(mldsa_required(Some("3.53.1")));
        assert!(mldsa_required(Some("v3.54.0")));
        assert!(mldsa_required(Some("latest")));
        let path = PathBuf::from("/ext")
            .join("fallow-v3.54.0")
            .join("fallow-lsp");
        assert_eq!(managed_version(&path).as_deref(), Some("v3.54.0"));
        assert_eq!(
            managed_version(&PathBuf::from("/ext/other/fallow-lsp")),
            None
        );
    }

    /// `tests/fixtures/release-signing/mldsa65-node-vector.json` holds a
    /// signature that the release signing script made with `node:crypto`.
    /// The extension must accept it, so both sides use pure ML-DSA-65 with
    /// an empty context.
    #[test]
    fn the_node_signed_vector_verifies() {
        let vector =
            include_str!("../../../tests/fixtures/release-signing/mldsa65-node-vector.json");
        let field = |name: &str| -> String {
            let start = vector.find(&format!("\"{name}\": \"")).expect("field") + name.len() + 5;
            let end = start + vector[start..].find('"').expect("field end");
            vector[start..end].replace("\\n", "\n")
        };
        let decode = |hex: &str| -> Vec<u8> {
            (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("hex byte"))
                .collect()
        };
        let root = std::env::temp_dir().join(format!("fallow-zed-vector-{}", std::process::id()));
        fs::create_dir_all(&root).expect("create temp dir");
        let binary_path = root.join("fallow-lsp");
        let message = field("message_utf8");
        fs::write(&binary_path, message.as_bytes()).expect("write binary");
        let mut signature = decode(&field("signature_hex"));
        fs::write(
            sibling_path(&binary_path, MLDSA65_SIGNATURE_SUFFIX),
            &signature,
        )
        .expect("write signature");
        let key: [u8; MLDSA65_PUBLIC_KEY_BYTES] = decode(&field("public_key_hex"))
            .try_into()
            .expect("raw ML-DSA-65 public key");

        let check = |key: &[u8; MLDSA65_PUBLIC_KEY_BYTES]| {
            verify_mldsa65_signature_with_key(
                &binary_path,
                &fs::read(&binary_path).expect("read binary"),
                key,
                Some("3.54.0"),
            )
        };
        assert!(check(&key).is_ok());
        signature[0] ^= 1;
        fs::write(
            sibling_path(&binary_path, MLDSA65_SIGNATURE_SUFFIX),
            &signature,
        )
        .expect("write signature");
        assert!(check(&key).is_err());
        fs::remove_dir_all(&root).expect("clean temp dir");
    }
}
