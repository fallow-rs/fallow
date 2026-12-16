use std::collections::BTreeSet;

use super::*;

fn strings(
    schema: &Value,
    node: &Value,
    path: &str,
    stack: &mut Vec<String>,
    found: &mut BTreeSet<String>,
) {
    if let Some(reference) = node["$ref"].as_str()
        && !stack.iter().any(|name| name == reference)
    {
        stack.push(reference.to_owned());
        strings(
            schema,
            schema.pointer(&reference[1..]).unwrap(),
            path,
            stack,
            found,
        );
        stack.pop();
    }
    let ty = &node["type"];
    if (ty == "string"
        || ty
            .as_array()
            .is_some_and(|types| types.iter().any(|t| t == "string")))
        && node.get("enum").is_none()
        && node.get("const").is_none()
    {
        found.insert(path.into());
    }
    if let Some(properties) = node["properties"].as_object() {
        for (key, child) in properties {
            let name = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            strings(schema, child, &name, stack, found);
        }
    }
    if node["additionalProperties"].is_object() {
        found.insert(path.into());
        strings(
            schema,
            &node["additionalProperties"],
            &format!("{path}.*"),
            stack,
            found,
        );
    }
    if let Some(items) = node.get("items") {
        strings(schema, items, path, stack, found);
    }
    for key in ["oneOf", "allOf", "anyOf", "prefixItems"] {
        for child in node[key].as_array().into_iter().flatten() {
            strings(schema, child, path, stack, found);
        }
    }
}

// Enumerate non-path fields explicitly. Even an undocumented new string
// field or map must get a classification before this test can pass.
#[test]
fn every_schema_path_has_a_base() {
    let non_paths = [
        "$schema",
        "audit.approvedDependencies.package",
        "audit.approvedDependencies.reason",
        "bannedDependencies",
        "bannedDependencies.*",
        "bannedDependencies.*.reason",
        "bannedDependencies.*.replacement",
        "bannedDependencies.*.zones",
        "boundaries.calls.forbidden.callee",
        "boundaries.calls.forbidden.from",
        "boundaries.rules.allow",
        "boundaries.rules.allowTypeOnly",
        "boundaries.rules.from",
        "boundaries.zones.name",
        "duplication.ignoredClones",
        "flags.envPrefixes",
        "flags.sdkPatterns.function",
        "flags.sdkPatterns.provider",
        "flags.vendorKeyPrefix",
        "framework.detection.package",
        "framework.enablers",
        "framework.manifestEntries.entries.when",
        "framework.manifestEntries.when",
        "framework.name",
        "framework.toolingDependencies",
        "framework.usedClassMembers",
        "framework.usedClassMembers.extends",
        "framework.usedClassMembers.implements",
        "framework.usedClassMembers.members",
        "framework.usedExports.exports",
        "health.ownership.botPatterns",
        "health.tailwindIgnorePatterns",
        "health.thresholdOverrides.functions",
        "health.thresholdOverrides.reason",
        "ignoreBinaries",
        "ignoreCatalogReferences.catalog",
        "ignoreCatalogReferences.package",
        "ignoreCommandEntries",
        "ignoreDecorators",
        "ignoreDependencies",
        "ignoreDependencyOverrides.package",
        "ignoreDependencyOverrides.source",
        "ignoreExports.exports",
        "ignoreUnresolvedImports",
        "markupExtensions",
        "minimumVersion",
        "mutation.mutantTimeCap",
        "mutation.runnerProjects",
        "mutation.setupTimeout",
        "publicPackages",
        "resolve.conditions",
        "security.candidates",
        "security.requestReceivers",
        "sharedStateAllowlist",
        "unusedComponentProps.ignorePattern",
        "usedClassMembers",
        "usedClassMembers.extends",
        "usedClassMembers.implements",
        "usedClassMembers.members",
        "workspaces.changedSince.*",
        "workspaces.settings.*.ignoreDependencies",
        "workspaces.settings.*.ignorePluginEntries",
    ];
    let schema = FallowConfig::json_schema();
    let mut fields = BTreeSet::new();
    strings(&schema, &schema, "", &mut Vec::new(), &mut fields);
    for name in non_paths {
        assert!(fields.remove(name), "{name}");
    }
    assert_eq!(
        fields,
        PATHS.iter().map(|(name, _)| (*name).to_owned()).collect()
    );
}

#[test]
fn merged_paths_use_the_top_file_and_preserve_local_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let top = dunce::canonicalize(dir.path()).unwrap();
    let app = top.join("packages/app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir(top.join("presets")).unwrap();
    let file = top.join(".fallowrc.json");
    std::fs::write(
        top.join("presets/base.json"),
        r#"{"entry":["**/*.test.ts","packages/*/index.ts","src/main.ts"]}"#,
    )
    .unwrap();
    std::fs::write(&file, r#"{
        "extends":"./presets/base.json",
        "ignorePatterns":["/packages/{app,other}/src/**","!packages/app/src/keep.ts","{other/a,packages/app/b}/**"],
        "ignoreExports":[{"file":"packages/app/src/a.ts","exports":["a"]},{"file":"lib/**","exports":["*"]}],
        "codeowners":".github/CODEOWNERS","cache":{"dir":"cache"},
        "baselines":{"health":"packages/app/health.json"},
        "boundaries":{"zones":[{"name":"app","root":"packages/app/src","patterns":["lib/**"]}]},
        "workspaces":{"settings":{"packages/app/sub":{"includeEntryExports":true},"other":{}}},
        "circularDependencies":{"allow":[["packages/app/a.ts","packages/app/b.ts"],["packages/app/a.ts","other/a.ts"]]}
    }"#).unwrap();
    let (config, _) = FallowConfig::find_and_load(&app).unwrap().unwrap();
    assert_eq!(config.entry, ["**/*.test.ts", "index.ts"]);
    assert_eq!(config.ignore_patterns, ["src/**", "!src/keep.ts", "b/**"]);
    assert_eq!(config.ignore_exports.len(), 1);
    assert_eq!(config.ignore_exports[0].file, "src/a.ts");
    assert_eq!(
        Path::new(config.codeowners.as_ref().unwrap()),
        top.join(".github/CODEOWNERS")
    );
    assert_eq!(config.cache.dir, Some(PathBuf::from("cache")));
    assert_eq!(
        config.baselines.health.as_deref(),
        Some("packages/app/health.json")
    );
    assert_eq!(config.boundaries.zones[0].root.as_deref(), Some("src"));
    assert_eq!(config.boundaries.zones[0].patterns, ["lib/**"]);
    assert_eq!(
        config
            .workspaces
            .unwrap()
            .settings
            .into_keys()
            .collect::<Vec<_>>(),
        ["sub"]
    );
    assert_eq!(config.circular_dependencies.allow, [vec!["a.ts", "b.ts"]]);
    assert!(config.paths.dropped.contains(&"lib/**".into()));
    let shared = top.join("presets/base.json");
    let config =
        FallowConfig::load_for_root(&shared, &app, crate::ConfigLoadOptions::default()).unwrap();
    assert_eq!(
        config.entry,
        ["**/*.test.ts", "packages/*/index.ts", "src/main.ts"]
    );
    assert!(config.paths.config_root.is_none());
}

#[test]
fn glob_projection_preserves_the_unconsumed_suffix() {
    let root = Path::new("packages/app");
    for (pattern, expected) in [
        ("!packages/{app,lib}/**/*.{ts,tsx}", Some("!**/*.{ts,tsx}")),
        ("{packages/app/src,packages/lib/src}/**", Some("src/**")),
        ("packages/**/index.ts", Some("**/index.ts")),
        ("packages/app2/src/**", None),
        ("packages/a??/foo.{ts,js}", Some("foo.{ts,js}")),
        ("**/src/**", Some("**/src/**")),
    ] {
        assert_eq!(
            project_glob(pattern, root, false).as_deref(),
            expected,
            "{pattern}"
        );
    }
}
