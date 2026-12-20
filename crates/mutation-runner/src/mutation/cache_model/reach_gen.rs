//! The generator of the reach differential test: small Vitest projects and
//! one change of each.
//!
//! Each project has a changed module `src/core.ts`, a second module
//! `src/other.ts`, a barrel, and test files that each read one export of
//! `core.ts` in one way (a shape). Each change keeps the value that each
//! test asserts, so each test passes before and after the change. No test
//! file changes. The setup file changes only for a change of its mock
//! factory. Each export holds code that a mutant can change, and
//! the mutant changes the value that a reader of the export asserts. So a
//! test file that the reach record drops in error is the only killer of a
//! mutant, or covers it.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::sequences::SeqRng;

/// The kind of one export of a source module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `export const NAME = true;`. A reader asserts that the value is not
    /// `false`, so a missing export reads as the value of the export.
    Flag,
    /// `export const NAME = N;`.
    Num(i32),
    /// `export function NAME(x) { return x + K; }`.
    Func(i32),
    /// `export const NAME = (x) => x + K;`, a binding with a function value.
    Arrow(i32),
    /// An exported function that reads the flag of the payload from the
    /// module object that it gets as `this`.
    ThisFunc(&'static str),
    /// `export const NAME = { get value() { ... } }`, module code with a
    /// getter that reads a local flag.
    Getter,
    /// `export class NAME { static base = K; static { ... } }`.
    Klass(i32),
    /// `export function NAME(x, k = NUM) { return x + k; }` with the default
    /// value from the number export `NUM` of the same module.
    DefaultParam(&'static str, i32),
}

/// One export of a source module, before and after the change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub kind: Kind,
    /// The form of the export in each version. `None` means no export.
    pub forms: [Option<Form>; 2],
}

/// The text form of an export. Each form gives the same value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Plain,
    /// The changed text of a function body or of a constant value.
    Rewritten,
    /// A function with a new parameter that has a default value.
    NewParam,
    /// A function body that adds the `zero` import of `other.ts`.
    UsesImport,
}

/// The way a test file gets the module object or the binding of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shape {
    Named,
    Namespace,
    /// `(m?.NAME)(2)` on a namespace import.
    NamespaceOptionalCall,
    DynamicDestructured,
    DynamicWhole,
    /// `import().then(function () { arguments[0].NAME })`.
    DynamicArguments,
    /// `(all?.NAME)(2)` on the module object of an awaited `import()`.
    DynamicOptionalCall,
    /// `import all = require()`, which loads the module through the
    /// `require` of Node.
    ImportEquals,
    /// A helper module gets the namespace as an argument.
    PassedAsValue,
    /// A helper module returns the namespace from a function.
    ReturnedFromFunction,
    /// A helper module returns `import()` from a function.
    ReturnedImport,
    /// `vi.mock` with a factory that spreads the original module. The
    /// factory parameter has the name of [`MOCK_PARAMS`] at the index.
    MockSpread(usize),
    /// A mock factory that holds the original module in a local and returns
    /// a function that reads the export from it. The factory parameter has
    /// the name of [`MOCK_PARAMS`] at the index.
    MockHeld(usize),
    /// A mock factory that returns a getter that reads `this.NAME`.
    MockGetterThis,
    /// A mock factory that puts a getter that reads `this.NAME` on
    /// `__proto__`.
    MockProtoGetter,
    /// `vi.mock` with a factory that does not load the original module.
    MockPlain,
    /// `vi.mock` with no factory.
    Automock,
    ImportActual,
    /// A decorated class whose property type names the export, so the
    /// decorator metadata reads it.
    DecoratorMetadata,
    /// The setup file reads the export and stores the value on
    /// `globalThis`. The test file imports no module of the project.
    Setup,
    /// A static import for the side effect of `core.ts` only.
    SideEffect,
    /// The whole test file is the `item` text of the reader. Only a named
    /// project uses it.
    Text,
}

/// The first properties of the object that a mock factory returns. A
/// Vitest mock throws on a read of a name that it does not hold, and a
/// flag of `core.ts` can be absent in one version.
const MOCK_DEFAULTS: &str =
    "ready: undefined, enabled: undefined, strict: undefined, extra: undefined, ";

/// The names of the parameter of a mock factory.
pub const MOCK_PARAMS: [&str; 3] = ["importOriginal", "load", "original"];

/// The module that a test file imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Core,
    /// `src/index.ts`, the barrel.
    Barrel,
    /// `src/outer.ts`, which forwards each name of the barrel.
    Chain,
}

impl Source {
    const fn path(self) -> &'static str {
        match self {
            Self::Core => "../src/core",
            Self::Barrel => "../src/index",
            Self::Chain => "../src/outer",
        }
    }

    const fn file(self) -> &'static str {
        match self {
            Self::Core => "../src/core.ts",
            Self::Barrel => "../src/index.ts",
            Self::Chain => "../src/outer.ts",
        }
    }
}

/// The barrel `src/index.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Barrel {
    /// `export * from "./core"; export * from "./other";`. A name of both
    /// modules is a clash, and the first statement gives it.
    Stars,
    /// `export * from "./core"; export { twice, zero } from "./other";`.
    OneStar,
    /// `export { ... } from "./core"` with the names of each version, and
    /// `export * from "./other"`.
    ByName,
}

/// One test file: a shape, a source module, and the export that it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    pub shape: Shape,
    pub source: Source,
    /// The name of the read export. `other.ts` holds a [`Kind::ThisFunc`]
    /// reader of a flag of `core.ts`.
    pub item: &'static str,
    /// The sort key of the file name, so the order of the files varies.
    pub order: u8,
}

/// A generated project and its change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub core: Vec<Item>,
    /// The exports of `other.ts`. They do not change.
    pub other: Vec<Item>,
    pub barrel: Barrel,
    pub readers: Vec<Reader>,
    /// The module code of `core.ts` sets a global in each version, from the
    /// form of each version.
    pub effect: [Option<Form>; 2],
    /// The text that the change describes, for the failure report.
    pub change: String,
    /// True when the change makes a test fail, so the oracle compares the
    /// failing test files.
    pub breaks: bool,
    /// The value of `zero` in the mock of `other.ts` that the setup file
    /// gives, in each version. `None` means no such mock.
    pub setup_mock: [Option<&'static str>; 2],
    /// The text at the end of `core.ts` in each version.
    pub core_text: [&'static str; 2],
    /// More files of the project, the same in each version.
    pub extra_files: Vec<(&'static str, &'static str)>,
}

/// The value that a reader of each kind asserts.
const fn expected(kind: Kind) -> i32 {
    match kind {
        Kind::Flag | Kind::Getter => 1,
        Kind::Num(n) | Kind::Klass(n) => n,
        Kind::Func(k) | Kind::Arrow(k) => 2 + k,
        Kind::ThisFunc(_) => 4,
        Kind::DefaultParam(_, n) => 2 + n,
    }
}

/// The expression that a test asserts, for the value `access` of an export
/// of `kind`. `access` must be a member expression for a [`Kind::ThisFunc`]
/// read through a module object, so the call keeps `this`.
fn observe(kind: Kind, access: &str) -> String {
    match kind {
        Kind::Flag => format!("(({access}) === false ? -1 : 1)"),
        Kind::Num(_) => format!("({access})"),
        Kind::Func(k) | Kind::Arrow(k) | Kind::DefaultParam(_, k) => format!(
            "(typeof ({access}) === \"function\" ? ({access})(2) : {})",
            2 + k
        ),
        Kind::ThisFunc(_) => format!("{access}(2)"),
        Kind::Getter => format!("({access}).value"),
        Kind::Klass(_) => format!("({access}).base"),
    }
}

/// The text of one export in one form, or `None` for no export.
fn render_item(item: &Item, version: usize) -> Option<String> {
    let form = item.forms[version]?;
    let name = item.name;
    Some(match (item.kind, form) {
        (Kind::Flag, Form::Rewritten) => format!("export const {name} = !false;\n"),
        (Kind::Flag, _) => format!("export const {name} = true;\n"),
        (Kind::Num(n), Form::Rewritten) => format!("export const {name} = +{n};\n"),
        (Kind::Num(n), _) => format!("export const {name} = {n};\n"),
        (Kind::Func(k) | Kind::Arrow(k), form) => {
            let (params, body) = match form {
                Form::Plain => ("x: number".to_owned(), format!("x + {k}")),
                Form::Rewritten => ("x: number".to_owned(), format!("x + ({k} + 1) - 1")),
                Form::NewParam => (
                    "x: number, y: number = 0".to_owned(),
                    format!("x + {k} + y"),
                ),
                Form::UsesImport => ("x: number".to_owned(), format!("x + {k} + zero")),
            };
            if matches!(item.kind, Kind::Arrow(_)) {
                format!("export const {name} = ({params}): number => {body};\n")
            } else {
                format!("export function {name}({params}): number {{\n  return {body};\n}}\n")
            }
        }
        (Kind::ThisFunc(flag), _) => format!(
            "export function {name}(this: unknown, x: number): number {{\n  return (this as Record<string, unknown> | undefined)?.{flag} === false ? -1 : x * 2;\n}}\n"
        ),
        (Kind::Getter, _) => format!(
            "const {name}Ready = true;\nlet {name}Last = 0;\nexport const {name} = {{\n  get value(): number {{\n    return {name}Ready === false ? -1 : 1;\n  }},\n  set value(next: number) {{\n    {name}Last = next;\n  }},\n}};\n"
        ),
        (Kind::Klass(k), _) => format!(
            "export class {name} {{\n  static base = {k};\n  static ready = false;\n  static {{\n    {name}.ready = true;\n  }}\n}}\n"
        ),
        (Kind::DefaultParam(num, _), _) => format!(
            "export function {name}(x: number, k: number = {num}): number {{\n  return x + k;\n}}\n"
        ),
    })
}

fn render_module(items: &[Item], version: usize, header: &str) -> String {
    let mut text = header.to_owned();
    for item in items {
        if let Some(export) = render_item(item, version) {
            text.push_str(&export);
        }
    }
    text
}

const READER_TYPE: &str = "type Module = Record<string, any>;\n";

/// The lines of a test file that read `access` from the module `module`,
/// and the extra helper files that it needs.
struct Read {
    imports: String,
    /// The statements in the test body before the assertion.
    body: String,
    /// The asserted expression.
    value: String,
    /// The `vi.mock` call of the test file.
    mock: Option<String>,
    helpers: Vec<(String, String)>,
}

impl Spec {
    /// The item of `core.ts` or `other.ts` with `name`.
    pub fn item(&self, name: &str) -> Option<&Item> {
        self.core
            .iter()
            .chain(&self.other)
            .find(|item| item.name == name)
    }

    fn uses_import(&self, version: usize) -> bool {
        self.core
            .iter()
            .any(|item| item.forms[version] == Some(Form::UsesImport))
    }

    /// The files of the project in `version` (0 before the change, 1 after).
    pub fn files(&self, version: usize) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        let mut put = |path: &str, text: String| {
            files.insert(path.to_owned(), text);
        };
        put(
            "package.json",
            r#"{"name":"reach-differential","private":true,"type":"module","devDependencies":{"vitest":"*"}}
"#
            .to_owned(),
        );
        put(".gitignore", "node_modules\n.fallow\n".to_owned());
        put(
            "tsconfig.json",
            "{ \"compilerOptions\": { \"experimentalDecorators\": true, \"emitDecoratorMetadata\": true } }\n"
                .to_owned(),
        );
        let setup = self
            .readers
            .iter()
            .any(|reader| reader.shape == Shape::Setup)
            || self.setup_mock[version].is_some();
        let setup_line = if setup {
            ", setupFiles: [\"./test/setup.ts\"]"
        } else {
            ""
        };
        put(
            "vitest.config.ts",
            format!(
                "export default {{ test: {{ include: [\"test/**/*.test.ts\"]{setup_line} }} }};\n"
            ),
        );
        let mut header = String::new();
        if self.uses_import(version) {
            header.push_str("import { zero } from \"./other.ts\";\n");
        }
        if let Some(form) = self.effect[version] {
            let value = if form == Form::Rewritten {
                "(3 + 1) - 1"
            } else {
                "3"
            };
            let _ = writeln!(
                header,
                "(globalThis as Record<string, unknown>).coreEffect = {value};"
            );
        }
        put(
            "src/core.ts",
            format!(
                "{}{}",
                render_module(&self.core, version, &header),
                self.core_text[version]
            ),
        );
        for (path, text) in &self.extra_files {
            put(path, (*text).to_owned());
        }
        put(
            "src/other.ts",
            render_module(&self.other, version, "export const zero = 0;\n"),
        );
        let barrel = match self.barrel {
            Barrel::Stars => "export * from \"./core\";\nexport * from \"./other\";\n".to_owned(),
            Barrel::OneStar => {
                "export * from \"./core\";\nexport { twice, zero } from \"./other\";\n".to_owned()
            }
            Barrel::ByName => {
                let names: Vec<&str> = self
                    .core
                    .iter()
                    .filter(|item| item.forms[version].is_some())
                    .map(|item| item.name)
                    .collect();
                format!(
                    "export {{ {} }} from \"./core\";\nexport * from \"./other\";\n",
                    names.join(", ")
                )
            }
        };
        put("src/index.ts", barrel);
        put("src/outer.ts", "export * from \"./index\";\n".to_owned());
        self.put_tests(version, setup, &mut files);
        files
    }

    /// Adds the test files, their helper files and the setup file of
    /// `version` to `files`.
    fn put_tests(&self, version: usize, setup: bool, files: &mut BTreeMap<String, String>) {
        let mut put = |path: &str, text: String| {
            files.insert(path.to_owned(), text);
        };
        let mut setup_text = String::new();
        if let Some(zero) = self.setup_mock[version] {
            let _ = writeln!(
                setup_text,
                "import {{ vi }} from \"vitest\";\nvi.mock(\"../src/other\", async (importOriginal: () => Promise<Record<string, unknown>>) => ({{\n  ...(await importOriginal()),\n  zero: {zero},\n}}));"
            );
        }
        for (index, reader) in self.readers.iter().enumerate() {
            let name = format!(
                "test/t{}{}-{}.test.ts",
                reader.order,
                index,
                shape_slug(reader.shape)
            );
            if reader.shape == Shape::Text {
                put(&name, reader.item.to_owned());
                continue;
            }
            let read = self.read(reader, index);
            let mut text = String::from("import { expect, test, vi } from \"vitest\";\n");
            text.push_str(&read.imports);
            text.push_str(READER_TYPE);
            if let Some(mock) = &read.mock {
                text.push_str(mock);
            }
            let _ = write!(
                text,
                "\ntest(\"reads {}\", async () => {{\n{}  expect({}).toBe({});\n}});\n",
                reader.item,
                read.body,
                read.value,
                self.expected_of(reader)
            );
            put(&name, text);
            for (path, helper) in read.helpers {
                if path == "test/setup.ts" {
                    setup_text.push_str(&helper);
                } else {
                    put(&path, helper);
                }
            }
        }
        if setup {
            put("test/setup.ts", setup_text);
        }
    }

    fn expected_of(&self, reader: &Reader) -> i32 {
        match reader.shape {
            Shape::SideEffect => 3,
            Shape::MockGetterThis | Shape::MockProtoGetter => 1,
            _ => self.item(reader.item).map_or(0, |item| expected(item.kind)),
        }
    }

    /// The read of `reader`, the test file at `index`.
    #[expect(clippy::too_many_lines, reason = "one arm for each shape")]
    fn read(&self, reader: &Reader, index: usize) -> Read {
        let kind = self.item(reader.item).map_or(Kind::Flag, |item| item.kind);
        let name = reader.item;
        let path = reader.source.path();
        let mut read = Read {
            imports: String::new(),
            body: String::new(),
            value: String::new(),
            mock: None,
            helpers: Vec::new(),
        };
        match reader.shape {
            Shape::Named => {
                read.imports = format!("import {{ {name} as value }} from \"{path}\";\n");
                read.value = observe(kind, "value");
            }
            Shape::Namespace => {
                read.imports = format!("import * as all from \"{path}\";\n");
                read.value = observe(kind, &format!("all.{name}"));
            }
            Shape::NamespaceOptionalCall => {
                read.imports = format!("import * as all from \"{path}\";\n");
                read.value = observe(kind, &format!("(all?.{name})"));
            }
            Shape::DynamicDestructured => {
                read.body = format!("  const {{ {name}: value }} = await import(\"{path}\");\n");
                read.value = observe(kind, "value");
            }
            Shape::DynamicWhole => {
                read.body = format!("  const all: Module = await import(\"{path}\");\n");
                read.value = observe(kind, &format!("all.{name}"));
            }
            Shape::DynamicArguments => {
                read.body = format!(
                    "  const value = await import(\"{path}\").then(function () {{\n    return {};\n  }});\n",
                    observe(kind, &format!("(arguments[0] as Module).{name}"))
                );
                read.value = String::from("value");
            }
            Shape::DynamicOptionalCall => {
                read.body = format!("  const all: Module = await import(\"{path}\");\n");
                read.value = observe(kind, &format!("(all?.{name})"));
            }
            Shape::ImportEquals => {
                read.imports = format!("import all = require(\"{}\");\n", reader.source.file());
                read.value = observe(kind, &format!("all.{name}"));
            }
            Shape::PassedAsValue => {
                let helper = format!("test/read{index}.ts");
                read.imports = format!(
                    "import * as all from \"{path}\";\nimport {{ readFrom }} from \"./read{index}\";\n"
                );
                read.value = String::from("readFrom(all)");
                read.helpers.push((
                    helper,
                    format!(
                        "export function readFrom(all: Record<string, any>): number {{\n  return {};\n}}\n",
                        observe(kind, &format!("all.{name}"))
                    ),
                ));
            }
            Shape::ReturnedFromFunction => {
                read.imports = format!("import {{ moduleOf }} from \"./get{index}\";\n");
                read.value = observe(kind, &format!("moduleOf().{name}"));
                read.helpers.push((
                    format!("test/get{index}.ts"),
                    format!(
                        "import * as all from \"{path}\";\nexport const moduleOf = (): Record<string, any> => all;\n"
                    ),
                ));
            }
            Shape::ReturnedImport => {
                read.imports = format!("import {{ load }} from \"./load{index}\";\n");
                read.body = String::from("  const all: Module = await load();\n");
                read.value = observe(kind, &format!("all.{name}"));
                read.helpers.push((
                    format!("test/load{index}.ts"),
                    format!("export const load = () => import(\"{path}\");\n"),
                ));
            }
            Shape::ImportActual => {
                read.body = format!("  const all: Module = await vi.importActual(\"{path}\");\n");
                read.value = observe(kind, &format!("all.{name}"));
            }
            Shape::Setup => {
                read.value = format!("(globalThis as Module).setupValue{index}");
                read.helpers.push((
                    "test/setup.ts".to_owned(),
                    format!(
                        "import * as all{index} from \"{path}\";\n(globalThis as Record<string, unknown>).setupValue{index} = {};\n",
                        observe(kind, &format!("all{index}.{name}"))
                    ),
                ));
            }
            Shape::MockSpread(_)
            | Shape::MockHeld(_)
            | Shape::MockGetterThis
            | Shape::MockProtoGetter
            | Shape::MockPlain
            | Shape::Automock
            | Shape::DecoratorMetadata => Self::read_mock(reader, kind, &mut read),
            Shape::Text => {}
            Shape::SideEffect => {
                read.imports = String::from("import \"../src/core\";\n");
                read.value = String::from("((globalThis as Module).coreEffect ?? 3)");
            }
        }
        read
    }

    /// The read of `reader` for a shape with a `vi.mock` call or code before
    /// the test: a mock or decorator metadata.
    fn read_mock(reader: &Reader, kind: Kind, read: &mut Read) {
        let name = reader.item;
        let path = reader.source.path();
        match reader.shape {
            Shape::MockHeld(param) => {
                let param = MOCK_PARAMS[param % MOCK_PARAMS.len()];
                read.imports = format!("import * as all from \"{path}\";\n");
                read.mock = Some(format!(
                    "vi.mock(\"{path}\", async ({param}: () => Promise<Record<string, any>>) => {{\n  const read = (module: Record<string, any>): number => {};\n  const actual = await {param}();\n  return {{ {MOCK_DEFAULTS}probe: (): number => read(actual) }};\n}});\n",
                    observe(kind, &format!("module.{name}"))
                ));
                read.value = String::from("all.probe()");
            }
            Shape::MockSpread(param) => {
                let param = MOCK_PARAMS[param % MOCK_PARAMS.len()];
                read.imports = format!("import * as all from \"{path}\";\n");
                read.mock = Some(format!(
                    "vi.mock(\"{path}\", async ({param}: () => Promise<Record<string, unknown>>) => ({{ {MOCK_DEFAULTS}...(await {param}()), mocked: true }}));\n"
                ));
                read.value = observe(kind, &format!("all.{name}"));
            }
            Shape::MockGetterThis | Shape::MockProtoGetter => {
                read.imports = format!("import * as all from \"{path}\";\n");
                let getter = format!(
                    "get probe(): number {{\n      return this.{name} === false ? -1 : 1;\n    }}"
                );
                let object = if reader.shape == Shape::MockGetterThis {
                    format!("{{\n    {MOCK_DEFAULTS}\n    ...actual,\n    {getter},\n  }}")
                } else {
                    format!(
                        "{{\n    {MOCK_DEFAULTS}\n    ...actual,\n    __proto__: {{\n      {getter},\n    }},\n  }}"
                    )
                };
                read.mock = Some(format!(
                    "vi.mock(\"{path}\", async (importOriginal: () => Promise<Record<string, unknown>>) => {{\n  const actual = await importOriginal();\n  return {object};\n}});\n"
                ));
                read.value = String::from("all.probe");
            }
            Shape::MockPlain => {
                read.imports = format!("import * as all from \"{path}\";\n");
                read.mock = Some(format!(
                    "vi.mock(\"{path}\", () => ({{ {name}: {} }}));\n",
                    mock_value(kind)
                ));
                read.value = observe(kind, &format!("all.{name}"));
            }
            Shape::Automock => {
                read.imports = format!("import * as all from \"{path}\";\n");
                read.mock = Some(format!("vi.mock(\"{path}\");\n"));
                read.value = match kind {
                    Kind::Flag | Kind::Num(_) => format!(
                        "(\"{name}\" in all ? {} : {})",
                        observe(kind, &format!("all.{name}")),
                        expected(kind)
                    ),
                    _ => format!("(\"{name}\" in all ? {0} : {0})", expected(kind)),
                };
            }
            Shape::DecoratorMetadata => {
                read.imports = format!("import * as all from \"{path}\";\n");
                read.body = String::new();
                read.mock = Some(format!(
                    "const seen: unknown[] = [];\n(Reflect as unknown as Record<string, unknown>).metadata = (_key: string, value: unknown) => () => {{\n  seen.push(value);\n}};\nconst mark = (_target: object, _key: string): void => {{}};\nclass Holder {{\n  @mark\n  value!: all.{name};\n}}\nvoid Holder;\n"
                ));
                read.value = match kind {
                    Kind::Flag | Kind::Num(_) | Kind::Getter => expected(kind).to_string(),
                    _ => format!(
                        "(seen[0] === Object ? {} : {})",
                        expected(kind),
                        observe(kind, "(seen[0] as any)")
                    ),
                };
            }
            _ => {}
        }
    }
}

/// The value of an export of `kind` in a plain mock.
fn mock_value(kind: Kind) -> String {
    match kind {
        Kind::Flag => "true".to_owned(),
        Kind::Num(n) => n.to_string(),
        Kind::Func(k) | Kind::Arrow(k) | Kind::DefaultParam(_, k) => {
            format!("(x: number) => x + {k}")
        }
        Kind::ThisFunc(_) => "(x: number) => x * 2".to_owned(),
        Kind::Getter => "{ value: 1 }".to_owned(),
        Kind::Klass(k) => format!("{{ base: {k} }}"),
    }
}

pub const fn shape_slug(shape: Shape) -> &'static str {
    match shape {
        Shape::Named => "named",
        Shape::Namespace => "namespace",
        Shape::NamespaceOptionalCall => "optional-call",
        Shape::DynamicDestructured => "dynamic-destructured",
        Shape::DynamicWhole => "dynamic-whole",
        Shape::DynamicArguments => "dynamic-arguments",
        Shape::DynamicOptionalCall => "dynamic-optional-call",
        Shape::MockHeld(_) => "mock-held",
        Shape::ImportEquals => "import-equals",
        Shape::PassedAsValue => "passed-as-value",
        Shape::ReturnedFromFunction => "returned-module",
        Shape::ReturnedImport => "returned-import",
        Shape::MockSpread(_) => "mock-spread",
        Shape::MockGetterThis => "mock-getter-this",
        Shape::MockProtoGetter => "mock-proto-getter",
        Shape::MockPlain => "mock-plain",
        Shape::Automock => "automock",
        Shape::ImportActual => "import-actual",
        Shape::DecoratorMetadata => "decorator-metadata",
        Shape::Setup => "setup",
        Shape::SideEffect => "side-effect",
        Shape::Text => "text",
    }
}

/// The change of one project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// A new body of a function with the same value.
    Body,
    NewExport,
    RemovedExport,
    RenamedExport,
    /// A new text of an exported constant with the same value.
    ConstValue,
    /// A new parameter with a default value.
    Params,
    /// A new import of `zero` that a function body adds.
    NewImport,
    RemovedImport,
    /// A new text of the top-level statement that sets a global.
    TopLevel,
    /// A new text of the factory of the mock of `other.ts` in the setup
    /// file, with the same value.
    MockFactory,
}

/// The changes, each change of a binding twice as often as a change of
/// module code or of an import. Such a change keeps each test file that
/// loads `core.ts`, so it cannot show a wrong drop.
pub const CHANGES: [Change; 17] = [
    Change::Body,
    Change::Body,
    Change::NewExport,
    Change::NewExport,
    Change::RemovedExport,
    Change::RemovedExport,
    Change::RenamedExport,
    Change::RenamedExport,
    Change::ConstValue,
    Change::ConstValue,
    Change::Params,
    Change::Params,
    Change::NewImport,
    Change::RemovedImport,
    Change::TopLevel,
    Change::MockFactory,
    Change::MockFactory,
];

const SHAPES: [Shape; 24] = [
    Shape::Named,
    Shape::Namespace,
    Shape::NamespaceOptionalCall,
    Shape::DynamicDestructured,
    Shape::DynamicWhole,
    Shape::DynamicArguments,
    Shape::DynamicOptionalCall,
    Shape::PassedAsValue,
    Shape::ReturnedFromFunction,
    Shape::ReturnedImport,
    Shape::MockSpread(0),
    Shape::MockSpread(1),
    Shape::MockSpread(2),
    Shape::MockHeld(0),
    Shape::MockHeld(1),
    Shape::MockHeld(2),
    Shape::MockGetterThis,
    Shape::MockProtoGetter,
    Shape::MockPlain,
    Shape::Automock,
    Shape::ImportActual,
    Shape::DecoratorMetadata,
    Shape::Setup,
    Shape::SideEffect,
];

/// The names of the flags of `core.ts`.
const FLAGS: [&str; 3] = ["ready", "enabled", "strict"];

const PLAIN: [Option<Form>; 2] = [Some(Form::Plain), Some(Form::Plain)];

/// The exports of `core.ts` before the change.
fn core_items(rng: &mut SeqRng) -> Vec<Item> {
    let mut core = vec![
        Item {
            name: "addOne",
            kind: if rng.below(2) == 0 {
                Kind::Func(i32::from(rng.below(8) as u8) + 1)
            } else {
                Kind::Arrow(i32::from(rng.below(8) as u8) + 1)
            },
            forms: PLAIN,
        },
        Item {
            name: "limit",
            kind: Kind::Num(i32::from(rng.below(8) as u8) + 2),
            forms: PLAIN,
        },
    ];
    for flag in FLAGS {
        if rng.below(2) == 0 {
            core.push(Item {
                name: flag,
                kind: Kind::Flag,
                forms: PLAIN,
            });
        }
    }
    let extras = [
        Item {
            name: "box",
            kind: Kind::Getter,
            forms: PLAIN,
        },
        Item {
            name: "Counter",
            kind: Kind::Klass(5),
            forms: PLAIN,
        },
        Item {
            name: "withDefault",
            kind: Kind::DefaultParam("limit", 0),
            forms: PLAIN,
        },
        Item {
            name: "selfCheck",
            kind: Kind::ThisFunc(FLAGS[0]),
            forms: PLAIN,
        },
    ];
    for extra in extras {
        if rng.below(4) == 0 {
            core.push(extra);
        }
    }
    let limit = match core[1].kind {
        Kind::Num(n) => n,
        _ => 0,
    };
    for item in &mut core {
        if let Kind::DefaultParam(num, _) = item.kind {
            item.kind = Kind::DefaultParam(num, limit);
        }
    }
    core
}

/// The project and the change of `seed`.
pub fn generate(seed: u64) -> Spec {
    let mut rng = SeqRng::new(seed);
    let core = core_items(&mut rng);
    let this_flag = rng.pick(&FLAGS);
    let mut other = vec![Item {
        name: "twice",
        kind: Kind::ThisFunc(this_flag),
        forms: PLAIN,
    }];
    // With the barrel of two `export *`, a flag of both modules is a name
    // clash, and `core.ts` gives the value.
    if rng.below(3) == 0 {
        other.push(Item {
            name: this_flag,
            kind: Kind::Flag,
            forms: PLAIN,
        });
    }
    let barrel = match rng.below(4) {
        0 => Barrel::ByName,
        1 => Barrel::Stars,
        _ => Barrel::OneStar,
    };
    let effect = if rng.below(4) == 0 {
        PLAIN
    } else {
        [None, None]
    };
    let mut spec = Spec {
        core,
        other,
        barrel,
        readers: Vec::new(),
        effect,
        change: String::new(),
        breaks: false,
        core_text: ["", ""],
        extra_files: Vec::new(),
        setup_mock: [None, None],
    };
    let change = rng.pick(&CHANGES);
    apply_change(&mut spec, change, &mut rng);
    add_readers(&mut spec, &mut rng);
    spec
}

/// Adds three to six test files, each with a random shape and a random
/// export, mostly a flag.
fn add_readers(spec: &mut Spec, rng: &mut SeqRng) {
    let count = 3 + rng.below(4) as usize;
    let mut names: Vec<&'static str> = spec.core.iter().map(|item| item.name).collect();
    names.push("twice");
    let flags: Vec<&'static str> = spec
        .core
        .iter()
        .filter(|item| item.kind == Kind::Flag)
        .map(|item| item.name)
        .collect();
    for _ in 0..count {
        let item = if !flags.is_empty() && rng.below(2) == 0 {
            rng.pick(&flags)
        } else {
            rng.pick(&names)
        };
        let shape = match rng.pick(&SHAPES) {
            Shape::ImportEquals if item == "twice" => Shape::Namespace,
            shape => shape,
        };
        // Node loads a required file without the resolver of Vitest, so
        // the file must import no other module without an extension.
        let native = shape == Shape::ImportEquals;
        let source = match rng.below(4) {
            _ if native => Source::Core,
            0 => Source::Core,
            1 => Source::Chain,
            _ => Source::Barrel,
        };
        spec.readers.push(Reader {
            shape,
            source: if item == "twice" && source == Source::Core {
                Source::Barrel
            } else {
                source
            },
            item,
            order: rng.below(10) as u8,
        });
    }
}

/// Applies `change` to `spec` and writes its description.
fn apply_change(spec: &mut Spec, change: Change, rng: &mut SeqRng) {
    let flags: Vec<usize> = (0..spec.core.len())
        .filter(|&index| spec.core[index].kind == Kind::Flag)
        .collect();
    let absent: Vec<&'static str> = FLAGS
        .into_iter()
        .filter(|flag| spec.core.iter().all(|item| item.name != *flag))
        .collect();
    let description = match change {
        Change::Body => {
            spec.core[0].forms[1] = Some(Form::Rewritten);
            "a new body of addOne".to_owned()
        }
        Change::Params => {
            spec.core[0].forms[1] = Some(Form::NewParam);
            "a new parameter of addOne".to_owned()
        }
        Change::NewImport => {
            spec.core[0].forms[1] = Some(Form::UsesImport);
            "a new import of zero in core.ts".to_owned()
        }
        Change::RemovedImport => {
            spec.core[0].forms[0] = Some(Form::UsesImport);
            "a removed import of zero in core.ts".to_owned()
        }
        Change::ConstValue => {
            if let Some(&index) = flags.first().filter(|_| rng.below(2) == 0) {
                spec.core[index].forms[1] = Some(Form::Rewritten);
                format!("a new value text of {}", spec.core[index].name)
            } else {
                spec.core[1].forms[1] = Some(Form::Rewritten);
                "a new value text of limit".to_owned()
            }
        }
        Change::MockFactory => {
            spec.setup_mock = [Some("0"), Some("1 - 1")];
            "a new text of the mock factory of other.ts in the setup file".to_owned()
        }
        Change::TopLevel => {
            spec.effect = [Some(Form::Plain), Some(Form::Rewritten)];
            "a new text of the top-level statement of core.ts".to_owned()
        }
        Change::NewExport | Change::RemovedExport if rng.below(3) == 0 => {
            // A removed export exists only before the change (version 0), a new
            // or renamed one only after it (version 1).
            let version = usize::from(change != Change::RemovedExport);
            let mut forms = [None, None];
            forms[version] = Some(Form::Plain);
            spec.core.push(Item {
                name: "extra",
                kind: Kind::Func(i32::from(rng.below(8) as u8) + 1),
                forms,
            });
            if change == Change::NewExport {
                "a new export extra".to_owned()
            } else {
                "a removed export extra".to_owned()
            }
        }
        Change::NewExport | Change::RemovedExport | Change::RenamedExport => {
            let version = usize::from(change != Change::RemovedExport);
            let name = if let Some(&free) = absent.first() {
                spec.core.push(Item {
                    name: free,
                    kind: Kind::Flag,
                    forms: [None, None],
                });
                free
            } else {
                let index = rng.pick(&flags);
                spec.core[index].forms = [None, None];
                spec.core[index].name
            };
            let item = spec
                .core
                .iter_mut()
                .find(|item| item.name == name)
                .expect("the new flag");
            item.forms[version] = Some(Form::Plain);
            if change == Change::RenamedExport {
                let old = spec
                    .core
                    .iter()
                    .position(|item| item.kind == Kind::Flag && item.forms == PLAIN);
                match old {
                    Some(old) => {
                        spec.core[old].forms[1] = None;
                        format!("a rename of the export {} to {name}", spec.core[old].name)
                    }
                    None => format!("a new export {name}"),
                }
            } else if change == Change::NewExport {
                format!("a new export {name}")
            } else {
                format!("a removed export {name}")
            }
        }
    };
    spec.change = description;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_gives_the_same_project() {
        assert_eq!(generate(7), generate(7));
        assert_ne!(generate(7).files(0), generate(8).files(0));
    }

    /// True when `core.ts` of `spec` exports `name` in `version`.
    fn exports(spec: &Spec, version: usize, name: &str) -> bool {
        let core = &spec.files(version)["src/core.ts"];
        core.contains(&format!("export const {name} ="))
            || core.contains(&format!("export function {name}("))
    }

    #[test]
    fn a_new_export_exists_only_after_the_change_and_a_removed_one_only_before() {
        let mut seen = [0; 3];
        for seed in 0..300 {
            let spec = generate(seed);
            let words: Vec<&str> = spec.change.split(' ').collect();
            match words.as_slice() {
                ["a", "new", "export", name] => {
                    assert!(
                        !exports(&spec, 0, name) && exports(&spec, 1, name),
                        "{seed}"
                    );
                    seen[0] += 1;
                }
                ["a", "removed", "export", name] => {
                    assert!(
                        exports(&spec, 0, name) && !exports(&spec, 1, name),
                        "{seed}"
                    );
                    seen[1] += 1;
                }
                ["a", "rename", "of", "the", "export", old, "to", name] => {
                    assert!(exports(&spec, 0, old) && !exports(&spec, 1, old), "{seed}");
                    assert!(
                        !exports(&spec, 0, name) && exports(&spec, 1, name),
                        "{seed}"
                    );
                    seen[2] += 1;
                }
                _ => {}
            }
        }
        assert!(seen.iter().all(|&count| count > 0), "{seen:?}");
    }

    /// The first cast of a namespace import in `text`: `(all as T)` or
    /// `(all0 as T)`. Each shape names its namespace import `all`, and the
    /// setup file names it `all` with the index of its reader.
    fn module_cast(text: &str) -> Option<&str> {
        text.match_indices("(all").find_map(|(start, _)| {
            let rest = &text[start + 4..];
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            rest[digits..]
                .starts_with(" as ")
                .then(|| &text[start..(start + 4 + digits + 4).min(text.len())])
        })
    }

    /// The outline records a namespace import in a cast as a use of the
    /// whole namespace (`*`), and the rule counts that use as a read of each
    /// export. So the rule keeps the test file for each change, and the
    /// shape cannot show a wrong drop of the rule that it tests.
    #[test]
    fn no_generated_file_reads_a_namespace_import_through_a_cast() {
        assert_eq!(module_cast("x((all as Module).ready)"), Some("(all as "));
        assert_eq!(
            module_cast("(all0 as Record<string, any>)"),
            Some("(all0 as ")
        );
        assert_eq!(module_cast("all.ready; (allowed as T)"), None);
        for seed in 0..300 {
            let spec = generate(seed);
            for version in 0..2 {
                for (path, text) in spec.files(version) {
                    if path.starts_with("test/") {
                        assert_eq!(module_cast(&text), None, "seed {seed}: {path}\n{text}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_change_keeps_the_test_files() {
        for seed in 0..50 {
            let spec = generate(seed);
            let (before, after) = (spec.files(0), spec.files(1));
            for (path, text) in &before {
                if path.starts_with("test/") && path != "test/setup.ts" {
                    assert_eq!(after.get(path), Some(text), "seed {seed}: {path}");
                }
            }
            assert_ne!(
                before, after,
                "seed {seed} changes nothing: {}",
                spec.change
            );
        }
    }
}
