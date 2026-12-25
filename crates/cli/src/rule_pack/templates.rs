//! Built-in rule-pack templates for `fallow config rule-pack init`.

pub struct Template {
    pub name: &'static str,
    pub body: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template {
        name: "starter",
        body: include_str!("../../data/rule-pack-templates/starter.jsonc"),
    },
    Template {
        name: "ai-safe-repo",
        body: include_str!("../../data/rule-pack-templates/ai-safe-repo.jsonc"),
    },
    Template {
        name: "side-effect-free-domain",
        body: include_str!("../../data/rule-pack-templates/side-effect-free-domain.jsonc"),
    },
    Template {
        name: "clean-architecture",
        body: include_str!("../../data/rule-pack-templates/clean-architecture.jsonc"),
    },
    Template {
        name: "next-app-router",
        body: include_str!("../../data/rule-pack-templates/next-app-router.jsonc"),
    },
];

pub fn by_name(name: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|template| template.name == name)
}

/// The text of a pack file. The globs of a pack are relative to the config
/// directory, and `package` is the folder below it that the pack describes,
/// empty for the config directory itself.
pub fn render(template: &Template, pack_name: &str, package: &std::path::Path) -> String {
    let mut base = package.to_string_lossy().replace('\\', "/");
    if !base.is_empty() {
        base = globset::escape(&base);
        base.push('/');
    }
    template
        .body
        .replace("__PACK_NAME__", pack_name)
        .replace("__BASE__", &base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_loads_through_the_real_pack_loader() {
        for template in TEMPLATES {
            let dir = tempfile::tempdir().expect("create temp dir");
            let rel = format!("{}.jsonc", template.name);
            std::fs::write(
                dir.path().join(&rel),
                render(
                    template,
                    template.name,
                    std::path::Path::new("packages/[web]"),
                ),
            )
            .expect("write template");
            let pack_ref = fallow_config::RulePackRef::from(rel);
            let loaded =
                fallow_config::load_rule_packs(dir.path(), std::slice::from_ref(&pack_ref))
                    .unwrap_or_else(|errs| panic!("template {} invalid: {errs:?}", template.name));

            assert_eq!(loaded.len(), 1, "template {}", template.name);
            assert!(!loaded[0].rules.is_empty(), "template {}", template.name);
        }
    }
}
