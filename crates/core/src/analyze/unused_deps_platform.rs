use crate::results::DependencyLocation;

/// Return `true` when `dep` is a platform-specific native binary package in
/// `optionalDependencies`.
#[must_use]
pub(super) fn is_optional_platform_binary(location: &DependencyLocation, dep: &str) -> bool {
    matches!(location, DependencyLocation::OptionalDependencies) && is_platform_binary_package(dep)
}

/// Return `true` when `name` matches a platform-specific native binary package.
///
/// Native packages list OS, CPU, and ABI companion packages in
/// `optionalDependencies` so package managers install only the matching binary.
/// Source code does not import these companion packages directly.
///
/// Matches scoped target packages (such as `@esbuild/darwin-arm64`) and
/// suffixed packages with a non-empty stem (such as `@rollup/rollup-linux-x64-gnu`
/// or `esbuild-darwin-arm64`).
#[must_use]
pub(super) fn is_platform_binary_package(name: &str) -> bool {
    let (is_scoped, basename) = if let Some(rest) = name.strip_prefix('@') {
        let Some((scope, pkg)) = rest.split_once('/') else {
            return false;
        };
        if scope.is_empty() || pkg.is_empty() || pkg.contains('/') {
            return false;
        }
        (true, pkg)
    } else {
        if name.is_empty() || name.contains('/') {
            return false;
        }
        (false, name)
    };

    let Some(tuple_len) = platform_tuple_suffix_len(basename) else {
        return false;
    };

    if tuple_len == basename.len() {
        return is_scoped;
    }

    let stem = &basename[..basename.len() - tuple_len - 1];
    stem.bytes().any(|b| b != b'-')
}

fn platform_tuple_suffix_len(basename: &str) -> Option<usize> {
    let mut segments = basename.rsplit('-');
    let last = segments.next()?;
    let second = segments.next()?;

    if second == "wasm32" && last == "wasi" {
        return Some(second.len() + 1 + last.len());
    }
    if is_platform_os(second) && is_platform_arch(last) {
        return Some(second.len() + 1 + last.len());
    }
    if is_platform_abi(last) {
        let third = segments.next()?;
        if is_platform_os(third) && is_platform_arch(second) {
            return Some(third.len() + 1 + second.len() + 1 + last.len());
        }
    }
    None
}

fn is_platform_os(segment: &str) -> bool {
    matches!(
        segment,
        "darwin"
            | "linux"
            | "linuxmusl"
            | "win32"
            | "freebsd"
            | "netbsd"
            | "openbsd"
            | "sunos"
            | "aix"
            | "android"
            | "openharmony"
            | "haiku"
            | "cygwin"
    )
}

fn is_platform_arch(segment: &str) -> bool {
    matches!(
        segment,
        "x64"
            | "arm64"
            | "arm"
            | "ia32"
            | "ppc"
            | "ppc64"
            | "s390"
            | "s390x"
            | "riscv64"
            | "mips"
            | "mipsel"
            | "mips64el"
            | "loong64"
            | "wasm32"
            | "universal"
    )
}

fn is_platform_abi(segment: &str) -> bool {
    matches!(
        segment,
        "gnu"
            | "glibc"
            | "musl"
            | "msvc"
            | "gnueabihf"
            | "gnueabi"
            | "musleabihf"
            | "eabi"
            | "gnux32"
    )
}
