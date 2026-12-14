#[cfg(feature = "coverage")]
use crate::cli_args::CoverageCli;
#[cfg(feature = "coverage")]
use crate::coverage;

#[cfg(feature = "coverage")]
pub(super) fn map_coverage_upload_inventory(sub: &CoverageCli) -> coverage::CoverageSubcommand {
    let CoverageCli::UploadInventory {
        api_key,
        api_endpoint,
        project_id,
        git_sha,
        vercel_deployment_id,
        allow_dirty,
        include_paths,
        exclude_paths,
        path_prefix,
        dry_run,
        with_callers,
        ignore_upload_errors,
    } = sub
    else {
        unreachable!("coverage inventory mapper called with non-inventory variant");
    };
    coverage::CoverageSubcommand::UploadInventory(coverage::UploadInventoryArgs {
        api_key: api_key.clone(),
        api_endpoint: api_endpoint.clone(),
        project_id: project_id.clone(),
        git_sha: git_sha.clone(),
        vercel_deployment_id: vercel_deployment_id.clone(),
        allow_dirty: *allow_dirty,
        include_paths: include_paths.clone(),
        exclude_paths: exclude_paths.clone(),
        path_prefix: path_prefix.clone(),
        dry_run: *dry_run,
        with_callers: *with_callers,
        ignore_upload_errors: *ignore_upload_errors,
    })
}

#[cfg(feature = "coverage")]
pub(super) fn map_coverage_upload_source_maps(sub: &CoverageCli) -> coverage::CoverageSubcommand {
    let CoverageCli::UploadSourceMaps {
        dir,
        include,
        exclude,
        repo,
        git_sha,
        vercel_deployment_id,
        endpoint,
        strip_path,
        dry_run,
        concurrency,
        fail_fast,
    } = sub
    else {
        unreachable!("coverage source-map mapper called with non-source-map variant");
    };
    coverage::CoverageSubcommand::UploadSourceMaps(coverage::UploadSourceMapsArgs {
        dir: dir.clone(),
        include: include.clone(),
        exclude: exclude.clone(),
        repo: repo.clone(),
        git_sha: git_sha.clone(),
        vercel_deployment_id: vercel_deployment_id.clone(),
        endpoint: endpoint.clone(),
        strip_path: *strip_path,
        dry_run: *dry_run,
        concurrency: *concurrency,
        fail_fast: *fail_fast,
    })
}

#[cfg(feature = "coverage")]
pub(super) fn map_coverage_upload_static_findings(
    sub: &CoverageCli,
) -> coverage::CoverageSubcommand {
    let CoverageCli::UploadStaticFindings {
        api_key,
        api_endpoint,
        project_id,
        git_sha,
        allow_dirty,
        dry_run,
        ignore_upload_errors,
    } = sub
    else {
        unreachable!("coverage static-findings mapper called with non-static variant");
    };
    coverage::CoverageSubcommand::UploadStaticFindings(coverage::UploadStaticFindingsArgs {
        api_key: api_key.clone(),
        api_endpoint: api_endpoint.clone(),
        project_id: project_id.clone(),
        git_sha: git_sha.clone(),
        allow_dirty: *allow_dirty,
        dry_run: *dry_run,
        ignore_upload_errors: *ignore_upload_errors,
    })
}

/// The path in the environment variable `name`, when it is set and not empty.
pub(super) fn path_from_env(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;
    #[test]
    fn upload_inventory_include_paths_need_a_value_and_reach_the_args() {
        let bare = crate::cli_args::Cli::try_parse_from([
            "fallow",
            "coverage",
            "upload-inventory",
            "--include-paths",
            "--with-callers",
        ]);
        assert!(
            bare.is_err(),
            "a bare --include-paths must not mean every file"
        );

        let cli = crate::cli_args::Cli::try_parse_from([
            "fallow",
            "coverage",
            "upload-inventory",
            "--include-paths",
            "services/api/**",
            "--include-paths",
            "packages/shared/**",
        ])
        .expect("argv parses");
        let Some(crate::cli_args::Command::Coverage { subcommand }) = &cli.command else {
            panic!("coverage command");
        };
        let crate::cli_args::CoverageCli::UploadInventory { include_paths, .. } = subcommand else {
            panic!("upload-inventory arguments");
        };
        assert_eq!(include_paths, &["services/api/**", "packages/shared/**"]);
        #[cfg(feature = "coverage")]
        {
            let crate::coverage::CoverageSubcommand::UploadInventory(args) =
                super::map_coverage_upload_inventory(subcommand)
            else {
                panic!("upload-inventory args");
            };
            assert_eq!(
                args.include_paths,
                ["services/api/**", "packages/shared/**"]
            );
        }
    }
}
