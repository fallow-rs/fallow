//! The font packages of an Astro config.
//!
//! Two providers read installed packages. `fontProviders.local()` resolves
//! each `src` as a path from the root or as a package import.
//! `fontProviders.npm()` reads `options.package`, or finds the package by the
//! `name` of the font.

use std::path::Path;

use fallow_extract::JsText;
use oxc_ast::ast::{
    Expression, ObjectExpression, ObjectProperty, Program, StringLiteral, TemplateLiteral,
};
use oxc_ast_visit::{Visit, walk};

use super::super::PluginResult;
use super::super::config_parser::{self, ParsedConfigAst};
use super::super::paraglide::node_modules_package;

const FONT_EXTENSIONS: &[&str] = &["woff2", "woff", "ttf", "otf", "eot", "ttc", "otc"];

/// The `fontProviders` that read no installed package by the font name.
const OTHER_PROVIDERS: &[&str] = &[
    "adobe",
    "bunny",
    "fontshare",
    "fontsource",
    "google",
    "googleicons",
    "local",
];

/// Credit the packages that the fonts of the config load.
///
/// A config often builds its fonts with `map`, a helper or a condition. So
/// this reads each object of the file, not only the `fonts` list. Each Astro
/// font has a `cssVariable`, and a file without one has no fonts. A `src` can
/// be in another object than the font, so a path with
/// the extension of another file type does not count.
pub(super) fn credit(result: &mut PluginResult, ast: &ParsedConfigAst<'_, '_>) {
    let packages = ast.read(|program| {
        let mut fonts = FontPackages {
            program,
            has_font: false,
            packages: Vec::new(),
        };
        fonts.visit_program(program);
        fonts.has_font.then_some(fonts.packages)
    });
    result
        .referenced_dependencies
        .extend(packages.unwrap_or_default());
}

struct FontPackages<'p, 'a> {
    program: &'p Program<'a>,
    has_font: bool,
    packages: Vec<String>,
}

impl<'a> Visit<'a> for FontPackages<'_, 'a> {
    fn visit_object_expression(&mut self, object: &ObjectExpression<'a>) {
        if config_parser::property_expr(object, "cssVariable").is_some() {
            self.has_font = true;
            self.credit_font(object);
        }
        walk::walk_object_expression(self, object);
    }

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        if config_parser::property_key_to_string(&property.key).as_deref() == Some("src") {
            let sources = strings_in(&property.value);
            self.packages.extend(
                sources
                    .iter()
                    .filter_map(|source| package_of_source(source)),
            );
        }
        walk::walk_object_property(self, property);
    }
}

impl FontPackages<'_, '_> {
    /// Credit `options.package`, or else the packages of the font `name`, unless
    /// another provider selects the font.
    fn credit_font(&mut self, font: &ObjectExpression<'_>) {
        if let Some(package) = config_parser::property_object(font, "options")
            .and_then(|options| config_parser::property_expr(options, "package"))
        {
            self.packages.extend(
                strings_in(package)
                    .iter()
                    .filter_map(|name| config_parser::config_string_package_name(name)),
            );
            return;
        }
        let provider = config_parser::property_expr(font, "provider");
        if provider.is_some_and(|provider| self.is_other_provider(provider)) {
            return;
        }
        if let Some(name) = config_parser::property_string(font, "name") {
            self.packages.extend(packages_of_family(&name));
        }
    }

    /// True when the provider is known and is not the npm provider. A wrapped
    /// or imported provider can be the npm provider.
    fn is_other_provider(&self, provider: &Expression<'_>) -> bool {
        let provider = match provider.get_inner_expression() {
            Expression::Identifier(name) => {
                match config_parser::find_stable_binding_init(self.program, &name.name, false) {
                    Some(init) => init.get_inner_expression(),
                    None => return false,
                }
            }
            provider => provider,
        };
        match provider {
            Expression::CallExpression(call) => {
                matches!(
                    call.callee.get_inner_expression(),
                    Expression::StaticMemberExpression(member)
                        if OTHER_PROVIDERS.contains(&member.property.name.as_str())
                )
            }
            // Astro 5 names the local provider with a string.
            Expression::StringLiteral(_) => true,
            _ => false,
        }
    }
}

/// Each string in an expression. A `*` stands for each value in a template.
fn strings_in(expression: &Expression<'_>) -> Vec<String> {
    struct Strings(Vec<String>);
    impl<'a> Visit<'a> for Strings {
        fn visit_string_literal(&mut self, literal: &StringLiteral<'a>) {
            self.0.push(literal.value.text().into_owned());
        }

        fn visit_template_literal(&mut self, template: &TemplateLiteral<'a>) {
            let parts: Vec<String> = template
                .quasis
                .iter()
                .filter_map(|part| part.value.cooked)
                .map(|part| part.text().into_owned())
                .collect();
            self.0.push(parts.join("*"));
        }
    }
    let mut strings = Strings(Vec::new());
    strings.visit_expression(expression);
    strings.0
}

/// The package of a font file, as `<package>/<file>` or a path below
/// `node_modules`.
fn package_of_source(source: &str) -> Option<String> {
    if Path::new(source)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(is_other_file_type)
    {
        return None;
    }
    node_modules_package(source)
        .or_else(|| {
            let package = config_parser::config_string_package_name(source)?;
            let file = source.strip_prefix(package.as_str())?;
            file.starts_with('/').then_some(package)
        })
        .filter(|package| !package.contains('*'))
}

/// True for a complete extension that is not one of a font file. The first part
/// of a path that `+` joins can end with a dot, and a template can supply the
/// extension.
fn is_other_file_type(extension: &str) -> bool {
    !extension.is_empty()
        && !extension.contains('*')
        && !FONT_EXTENSIONS
            .iter()
            .any(|font| extension.eq_ignore_ascii_case(font))
}

/// The packages that the npm provider accepts for a font family. It compares
/// the family with the names of the installed packages without case.
fn packages_of_family(family: &str) -> Vec<String> {
    let family = family.to_ascii_lowercase();
    let slug = |name: &str| name.split_whitespace().collect::<Vec<_>>().join("-");
    let mut packages = vec![match family.strip_suffix(" variable") {
        Some(variable) => format!("@fontsource-variable/{}", slug(variable)),
        None => format!("@fontsource/{}", slug(&family)),
    }];
    if let Some(plex) = family.strip_prefix("ibm plex ") {
        packages.push(format!("@ibm/plex-{}", slug(plex)));
    }
    match family.as_str() {
        "cal sans" => packages.push("cal-sans".to_string()),
        "allo" => packages.push("allo-font".to_string()),
        _ => {}
    }
    packages
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::AstroPlugin;
    use crate::plugins::Plugin;

    /// The credited packages, without the default image service of Astro.
    fn packages(source: &str) -> Vec<String> {
        let root = Path::new("/project");
        AstroPlugin
            .resolve_fixture(&root.join("astro.config.mjs"), source, root)
            .referenced_dependencies
            .into_iter()
            .filter(|package| package != "sharp")
            .collect()
    }

    #[test]
    fn local_font_sources_name_packages() {
        assert_eq!(
            packages(
                r#"
                const weights = [400, 700];
                const geist = "geist/dist/geist.woff2";
                export default defineConfig({
                    fonts: [{
                        provider: fontProviders.local(),
                        name: "Inter",
                        cssVariable: "--font-inter",
                        options: { variants: [
                            { src: ["@fontsource/inter/files/inter.woff2"] },
                            { src: [{ url: geist, tech: "variations" }] },
                            { src: ["./node_modules/@ibm/plex-serif/fonts/regular.woff2"] },
                            { src: ["./src/fonts/own.woff2", "https://example.com/a.woff2"] },
                            { src: [`@fontsource/${name}/files/a.woff2`] },
                            { src: ["@fontsource/roboto/files/roboto-" + weight + ".woff2"] },
                            { src: ["@fontsource/arimo/files/arimo." + extension] },
                            { src: [`@fontsource/tinos/files/tinos.${extension}`] },
                            { src: ["@fontsource/cousine/files/COUSINE.TTF"] },
                            ...weights.map((weight) => ({
                                weight,
                                src: [`@fontsource/lato/files/lato-${weight}.woff2`],
                            })),
                        ] },
                    }],
                });
                "#,
            ),
            [
                "@fontsource/inter",
                "geist",
                "@ibm/plex-serif",
                "@fontsource/roboto",
                "@fontsource/arimo",
                "@fontsource/tinos",
                "@fontsource/cousine",
                "@fontsource/lato"
            ]
        );
    }

    #[test]
    fn astro_5_names_the_local_provider_with_a_string() {
        assert_eq!(
            packages(
                r#"
                export default {
                    experimental: { fonts: [{
                        provider: "local",
                        name: "Lato",
                        cssVariable: "--font-lato",
                        variants: [{ src: ["@fontsource/inter/files/inter.woff2"] }],
                    }] },
                };
                "#,
            ),
            ["@fontsource/inter"]
        );
    }

    #[test]
    fn npm_fonts_name_a_package_or_a_family() {
        assert_eq!(
            packages(
                r#"
                export default {
                    fonts: process.env.FONTS ? [
                        {
                            provider: fontProviders.npm(),
                            cssVariable: "--font-inter",
                            name: "Inter",
                            options: { package: cond ? "font-a" : "@acme/font-b" },
                        },
                        { cssVariable: "--a", provider: fontProviders.npm(), name: "Alegreya Sans" },
                        { cssVariable: "--b", provider: fontProviders.npm(), name: "Geist Mono Variable" },
                        { cssVariable: "--c", provider: fontProviders.npm(), name: "IBM Plex Sans JP" },
                        { cssVariable: "--f", provider: fontProviders.npm(), name: "IBM Plex Sans Variable" },
                        { cssVariable: "--d", provider: fontProviders.npm(), name: "Cal Sans" },
                        { cssVariable: "--e", provider: fontProviders.npm(), name: "Allo" },
                    ] : [],
                };
                "#,
            ),
            [
                "font-a",
                "@acme/font-b",
                "@fontsource/alegreya-sans",
                "@fontsource-variable/geist-mono",
                "@fontsource/ibm-plex-sans-jp",
                "@ibm/plex-sans-jp",
                "@fontsource-variable/ibm-plex-sans",
                "@ibm/plex-sans-variable",
                "@fontsource/cal-sans",
                "cal-sans",
                "@fontsource/allo",
                "allo-font",
            ]
        );
    }

    #[test]
    fn only_a_known_other_provider_ignores_the_family() {
        assert_eq!(
            packages(
                r#"
                const { npm: renamed } = fontProviders;
                const npm = fontProviders.npm({ remote: false });
                const wrapped = { ...npm, resolveFont: (options) => npm.resolveFont(options) };
                const google = fontProviders.google();
                export default { fonts: [
                    { cssVariable: "--a", provider: fromAnotherFile, name: "A" },
                    { cssVariable: "--b", provider: renamed(), name: "B" },
                    { cssVariable: "--c", provider: npm, name: "C" },
                    { cssVariable: "--d", provider: wrapped, name: "D" },
                    { cssVariable: "--e", provider: google, name: "E" },
                    { cssVariable: "--f", provider: fontProviders.fontsource(), name: "F" },
                ] };
                "#,
            ),
            [
                "@fontsource/a",
                "@fontsource/b",
                "@fontsource/c",
                "@fontsource/d"
            ]
        );
    }

    #[test]
    fn an_object_that_is_no_font_names_no_font_package() {
        let logo = r#"integrations: [logo({ package: "geist", name: "Inter" })]"#;
        let google = r#"{ provider: fontProviders.google(), name: "Lato", cssVariable: "--a" }"#;
        for config in [
            format!("export default {{ {logo}, image: {{ src: \"geist/a.woff2\" }} }};"),
            format!(
                "export default {{ {logo}, image: {{ src: \"geist/a.svg\" }}, fonts: [{google}] }};"
            ),
            format!(
                "export default {{ other: {{ options: {{ package: \"geist\" }} }}, fonts: [{google}] }};"
            ),
        ] {
            assert!(packages(&config).is_empty(), "{config}");
        }
    }
}
