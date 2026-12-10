//! Persisted facts for proof producer rules: the provers that a module can
//! hold and the sites that can forge a proof type.

/// The facts that proof producer rules read from one module. The extractor
/// stores `None` on the module when every list is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct ProofFacts {
    /// Top-level declarators whose whole initializer is a call, such as
    /// `const Admin = defineProof("Admin")`. Parentheses and TypeScript
    /// expression wrappers around the call do not change the fact. A call
    /// on the result of another call, such as `defineProof("A").prove(x)`,
    /// is not recorded: it starts at the same byte as the inner call.
    pub call_declarators: Vec<CallDeclarator>,
    /// Start byte of the call that `export default <call>` exports, with
    /// the same limit as `call_declarators`.
    pub default_export_call: Option<u32>,
    /// The type references in positions that can forge a proof type, and
    /// the module augmentations. Sorted by `span_start`.
    pub type_sites: Vec<ProofTypeSite>,
    /// The module-scope type aliases whose body names a type in a position
    /// that makes a value of that type, such as `type Copy = Admin`.
    pub type_aliases: Vec<ProofTypeAlias>,
}

impl ProofFacts {
    /// Whether the module has no proof facts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.call_declarators.is_empty()
            && self.default_export_call.is_none()
            && self.type_sites.is_empty()
            && self.type_aliases.is_empty()
    }
}

/// A top-level declarator whose whole initializer is a call.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct CallDeclarator {
    /// The declared binding name.
    pub name: Box<str>,
    /// Start byte of the call expression.
    pub call_span_start: u32,
    /// `true` for a `const` declaration. Code can assign a `let` or `var`
    /// binding again, so only a `const` binding keeps the call result.
    pub is_const: bool,
}

/// The syntax that holds a [`ProofTypeSite`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, bitcode::Encode, bitcode::Decode)]
pub enum ProofTypeForm {
    /// The target type of `x as T`.
    As,
    /// The target type of `<T>x`.
    TypeAssertion,
    /// The type of a definite assignment: `let x!: T`.
    DefiniteAssignment,
    /// The type of an ambient variable: `declare const x: T`, also `let`
    /// and `var`.
    DeclareVariable,
    /// The return type of a function declaration without a body:
    /// `declare function f(): T`, a function in a declaration file, or an
    /// overload signature.
    DeclareFunction,
    /// A module augmentation: `declare module "specifier" { ... }` in a
    /// module file.
    ModuleAugmentation,
}

/// The type that a proof type site or a type alias names.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum ProofTypeTarget {
    /// A type name such as `Admin` or `Proofs.Admin`. The root resolves to
    /// a module-scope binding: the extractor drops a root that a type
    /// parameter or an inner declaration shadows.
    Name {
        /// The root identifier, such as `Proofs` in `Proofs.Admin`.
        root: Box<str>,
        /// Dot-separated qualified members after the root, empty for a
        /// plain name.
        member_path: Box<str>,
        /// Start byte of the root identifier.
        root_start: u32,
    },
    /// An import type such as `import("./proofs").Admin`.
    Import {
        /// The module specifier.
        specifier: Box<str>,
        /// Dot-separated qualified members after the import, empty when the
        /// import type has no qualifier.
        member_path: Box<str>,
    },
    /// The module that a module augmentation names, and the types that the
    /// augmentation declares.
    Augmentation {
        /// The module specifier.
        specifier: Box<str>,
        /// The dot-separated qualified name of each interface, type alias
        /// and namespace that the augmentation body declares, also inside
        /// its namespaces, such as `Brand` or `Vocabulary.Nested`.
        declared: Vec<Box<str>>,
    },
}

/// One type reference in a position that can forge a proof type, or one
/// module augmentation.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct ProofTypeSite {
    /// The syntax that holds the reference.
    pub form: ProofTypeForm,
    /// The type that the site names.
    pub target: ProofTypeTarget,
    /// Start byte of the type name, of the import type, or of the module
    /// augmentation.
    pub span_start: u32,
}

impl ProofTypeSite {
    /// The written type name: the root and its member path, the import
    /// type, or the specifier of a module augmentation.
    #[must_use]
    pub fn written_name(&self) -> String {
        match &self.target {
            ProofTypeTarget::Name {
                root, member_path, ..
            } if member_path.is_empty() => root.to_string(),
            ProofTypeTarget::Name {
                root, member_path, ..
            } => format!("{root}.{member_path}"),
            ProofTypeTarget::Augmentation { specifier, .. } => specifier.to_string(),
            ProofTypeTarget::Import {
                specifier,
                member_path,
            } if member_path.is_empty() => format!("import('{specifier}')"),
            ProofTypeTarget::Import {
                specifier,
                member_path,
            } => format!("import('{specifier}').{member_path}"),
        }
    }
}

/// A module-scope type alias whose body names other types in positions that
/// make a value of those types.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct ProofTypeAlias {
    /// The alias name.
    pub name: Box<str>,
    /// The types that the alias body names in those positions.
    pub targets: Vec<ProofTypeTarget>,
}
