//! The files that `mixinsDir` and `mixinsFiles` of `postcss-mixins` load.

use crate::tests::parse_ts as parse_source;

const FILES: &str = "*.{js,cjs,mjs,json,css,sss,pcss}";

fn globs(source: &str) -> Vec<String> {
    parse_source(source)
        .dynamic_import_patterns
        .iter()
        .map(|pattern| pattern.prefix.clone())
        .collect()
}

#[test]
fn a_config_loads_the_mixin_files() {
    let folder = format!("./mixins/{FILES}");
    for source in [
        "module.exports = { plugins: [require('postcss-mixins')({ mixinsDir: './mixins' })] };",
        "export default { plugins: { 'postcss-mixins': { mixinsDir: 'mixins/' } } };",
        "import mixins from 'postcss-mixins';\n\
         export default { plugins: [mixins({ mixinsDir: [`./mixins`] })] };",
        "const options = { mixinsDir: './mixins' };\n\
         const mixins = require('postcss-mixins');\n\
         function docs() { const options = { mixinsDir: './docs' }; return options; }\n\
         module.exports = () => ({ plugins: [mixins(options)] });",
        "export default { plugins: [['postcss-mixins', { mixinsDir: './mixins' }]] };",
        "import path from 'node:path';\nimport { fileURLToPath } from 'node:url';\n\
         import mixins from 'postcss-mixins';\n\
         const filepath = fileURLToPath(import.meta.url);\n\
         export const preset = () => ({ plugins: [\n\
           mixins({ mixinsDir: path.join(path.dirname(filepath), 'mixins') }),\n\
         ] });",
    ] {
        assert_eq!(globs(source), [folder.as_str()], "{source}");
    }
    assert_eq!(
        globs(
            "import mixins from 'postcss-mixins';\n\
             export default mixins({ mixinsFiles: ['./a/*.css', '../b/c.js'] });"
        ),
        ["./a/*.css", "../b/{c.js}"]
    );
}

#[test]
fn an_unknown_folder_or_another_package_loads_no_files() {
    for source in [
        "import mixins from 'postcss-mixins';\n\
         export const docs = { mixinsDir: './mixins' };\n\
         export default other({ mixinsDir: './mixins' }, mixins());",
        "export default { plugins: { 'postcss-mixins': { mixinsDir: '' } } };",
        "// postcss-mixins\nexport default { mixinsDir: './mixins' };",
        "import mixins from 'postcss-mixins';\n\
         export default (dir) => mixins({ mixinsDir: dir });",
        "import mixins from 'postcss-mixins';\n\
         export default mixins({ mixinsDir: '/abs/mixins', silent: true });",
    ] {
        assert!(globs(source).is_empty(), "{source}");
    }
}
