use crate::cli_args::CoverageCli;
use crate::coverage::UploadInventoryArgsFlags;

use crate::coverage;

pub fn map_coverage_upload_inventory(
    args: &crate::cli_args::UploadInventoryArgs,
) -> coverage::CoverageSubcommand {
    let crate::cli_args::UploadInventoryArgs {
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
    } = args;
    coverage::CoverageSubcommand::UploadInventory(coverage::UploadInventoryArgs {
        api_key: api_key.clone(),
        api_endpoint: api_endpoint.clone(),
        project_id: project_id.clone(),
        git_sha: git_sha.clone(),
        vercel_deployment_id: vercel_deployment_id.clone(),
        flags: fallow_types::flag_set!(UploadInventoryArgsFlags {
            ALLOW_DIRTY: *allow_dirty,
            DRY_RUN: *dry_run,
            WITH_CALLERS: *with_callers,
            IGNORE_UPLOAD_ERRORS: *ignore_upload_errors,
        }),
        include_paths: include_paths.clone(),
        exclude_paths: exclude_paths.clone(),
        path_prefix: path_prefix.clone(),
    })
}

pub fn map_coverage_upload_source_maps(
    args: &crate::cli_args::UploadSourceMapsArgs,
) -> coverage::CoverageSubcommand {
    let crate::cli_args::UploadSourceMapsArgs {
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
    } = args;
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

pub fn map_coverage_upload_static_findings(sub: &CoverageCli) -> coverage::CoverageSubcommand {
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

pub fn map_coverage_upload_test_intelligence(
    args: &crate::cli_args::UploadTestIntelligenceArgs,
) -> coverage::CoverageSubcommand {
    let crate::cli_args::UploadTestIntelligenceArgs {
        timings,
        mutation_report,
        api_key,
        api_endpoint,
        repo,
        commit_sha,
        allow_dirty,
        dry_run,
        ignore_upload_errors,
    } = args;
    coverage::CoverageSubcommand::UploadTestIntelligence(coverage::UploadTestIntelligenceArgs {
        timings: timings.clone(),
        mutation_report: mutation_report.clone(),
        api_key: api_key.clone(),
        api_endpoint: api_endpoint.clone(),
        repo: repo.clone(),
        commit_sha: commit_sha.clone(),
        allow_dirty: *allow_dirty,
        dry_run: *dry_run,
        ignore_upload_errors: *ignore_upload_errors,
    })
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;
    #[test]
    fn upload_inventory_include_paths_need_a_value_and_reach_the_args() {
        let bare = crate::Cli::try_parse_from([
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

        let cli = crate::Cli::try_parse_from([
            "fallow",
            "coverage",
            "upload-inventory",
            "--include-paths",
            "services/api/**",
            "--include-paths",
            "packages/shared/**",
        ])
        .expect("argv parses");
        let crate::CoverageCommand::Coverage { subcommand } = &cli.command else {
            panic!("coverage command");
        };
        let crate::cli_args::CoverageCli::UploadInventory(parsed) = subcommand else {
            panic!("upload-inventory arguments");
        };
        assert_eq!(
            parsed.include_paths,
            &["services/api/**", "packages/shared/**"]
        );

        {
            let crate::coverage::CoverageSubcommand::UploadInventory(args) =
                super::map_coverage_upload_inventory(parsed)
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
