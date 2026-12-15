use super::{config_reach_copy, session};
use crate::mutation::MutationPlanRequestFlags;
use crate::mutation::{MutationPlanRequest, MutationScope, plan_mutations_for_session};

#[test]
fn vitest_global_setup_and_its_imports_enter_config_support_files() {
    let dir = config_reach_copy(&[
        (
            "test/global-setup.ts",
            "import { sharedFlag } from \"../src/shared\";\nexport default function setup() { return sharedFlag(); }\n",
        ),
        (
            "src/shared.ts",
            "export function sharedFlag() { return false; }\n",
        ),
    ]);
    std::fs::write(
        dir.path().join("vitest.config.ts"),
        "export default { test: { globalSetup: \"./test/global-setup.ts\" } };\n",
    )
    .expect("write vitest config");
    let root = dunce::canonicalize(dir.path()).expect("root");
    let sess = session(&root);
    let mut request = MutationPlanRequest::new(MutationScope::All);
    request.flags = request.flags.with(MutationPlanRequestFlags::PROBES);
    let plan = plan_mutations_for_session(&sess, &request).expect("plan");
    for expected in ["test/global-setup.ts", "src/shared.ts", "vitest.config.ts"] {
        assert!(
            plan.config_support_files
                .iter()
                .any(|path| path == expected),
            "expected {expected} in config_support_files: {:?}",
            plan.config_support_files
        );
    }

    // A custom `--runner-config` also contributes its `globalSetup` and `setupFiles`
    // (including excluded files outside the module graph) and their relative imports.
    let dir_alt = config_reach_copy(&[
        (
            ".fallowrc.json",
            "{\"ignorePatterns\": [\"excluded/**\"]}\n",
        ),
        (
            "excluded/alt.config.ts",
            "export default { test: { globalSetup: \"./excluded/gs.ts\", setupFiles: [\"./excluded/setup.ts\"] } };\n",
        ),
        (
            "excluded/gs.ts",
            "import { flag } from \"./gs-helper\";\nexport default function setup() { return flag; }\n",
        ),
        ("excluded/gs-helper.ts", "export const flag = false;\n"),
        (
            "excluded/setup.ts",
            "import { val } from \"./setup-helper\";\nglobalThis.v = val;\n",
        ),
        ("excluded/setup-helper.ts", "export const val = 1;\n"),
    ]);
    let root_alt = dunce::canonicalize(dir_alt.path()).expect("root");
    let session_alt = session(&root_alt);
    let mut req_alt = MutationPlanRequest::new(MutationScope::All);
    req_alt.flags = req_alt.flags.with(MutationPlanRequestFlags::PROBES);
    req_alt.runner_config = Some("excluded/alt.config.ts".to_owned());
    let plan_alt = plan_mutations_for_session(&session_alt, &req_alt).expect("plan");
    for expected in [
        "excluded/alt.config.ts",
        "excluded/gs.ts",
        "excluded/gs-helper.ts",
    ] {
        assert!(
            plan_alt
                .config_support_files
                .iter()
                .any(|path| path == expected),
            "expected {expected} in config_support_files: {:?}",
            plan_alt.config_support_files
        );
    }
    for expected in [
        "excluded/alt.config.ts",
        "excluded/gs.ts",
        "excluded/gs-helper.ts",
        "excluded/setup.ts",
        "excluded/setup-helper.ts",
    ] {
        assert!(
            plan_alt.support_files.iter().any(|path| path == expected),
            "expected {expected} in support_files: {:?}",
            plan_alt.support_files
        );
    }

    // Re-exported custom config (`cfg/entry.ts` -> `cfg/base.ts`) with
    // `globalSetup`, `envDir`, and an inline project with its own `root`.
    let dir_reexport = config_reach_copy(&[
        ("cfg/entry.ts", "export { default } from './base';\n"),
        (
            "cfg/base.ts",
            "export default {\n  envDir: 'config/env',\n  test: {\n    globalSetup: './gs.ts',\n    projects: [{\n      root: 'packages/web',\n      test: { name: 'web', globalSetup: './web-gs.ts', setupFiles: ['./web-setup.ts'] },\n    }],\n  },\n};\n",
        ),
        ("gs.ts", "export default function setup() {}\n"),
        (
            "packages/web/web-gs.ts",
            "export default function webSetup() {}\n",
        ),
        ("packages/web/web-setup.ts", "globalThis.webReady = true;\n"),
    ]);
    let root_re = dunce::canonicalize(dir_reexport.path()).expect("root");
    let sess_re = session(&root_re);
    let mut req_re = MutationPlanRequest::new(MutationScope::All);
    req_re.flags = req_re.flags.with(MutationPlanRequestFlags::PROBES);
    req_re.runner_config = Some("cfg/entry.ts".to_owned());
    let plan_re = plan_mutations_for_session(&sess_re, &req_re).expect("plan");
    for expected in [
        "cfg/entry.ts",
        "cfg/base.ts",
        "gs.ts",
        "packages/web/web-gs.ts",
        "config/env/.env",
        "config/env/.env.test",
        "packages/web/.env",
        "packages/web/.env.test",
    ] {
        assert!(
            plan_re
                .config_support_files
                .iter()
                .any(|path| path == expected),
            "expected {expected} in config_support_files: {:?}",
            plan_re.config_support_files
        );
        assert!(
            plan_re.support_files.iter().any(|path| path == expected),
            "expected {expected} in support_files: {:?}",
            plan_re.support_files
        );
    }
    assert!(
        plan_re
            .setup_support_files
            .iter()
            .any(|path| path == "packages/web/web-setup.ts"),
        "expected packages/web/web-setup.ts in setup_support_files: {:?}",
        plan_re.setup_support_files
    );
}
