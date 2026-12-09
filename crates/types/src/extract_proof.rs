//! Persisted facts for proof producer rules: the provers that a module can
//! hold and the sites that can forge a proof type.

/// The facts that proof producer rules read from one module. The extractor
/// stores `None` on the module when every list is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct ProofFacts {
    /// Top-level declarators whose whole initializer is a call, such as
    /// `const Admin = defineProof("Admin")`. Parentheses and TypeScript
    /// expression wrappers around the call do not change the fact.
    pub call_declarators: Vec<CallDeclarator>,
    /// Start byte of the call that `export default <call>` exports.
    pub default_export_call: Option<u32>,
    /// The type references in positions that can forge a proof type, and
    /// the module augmentations. Sorted by `span_start`.
    pub type_sites: Vec<ProofTypeSite>,
}

impl ProofFacts {
    /// Whether the module has no proof facts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.call_declarators.is_empty()
            && self.default_export_call.is_none()
            && self.type_sites.is_empty()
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
    /// The return type of an ambient function: `declare function f(): T`.
    DeclareFunction,
    /// A module augmentation: `declare module "specifier" { ... }`.
    ModuleAugmentation,
}

/// One type reference in a position that can forge a proof type, or one
/// module augmentation.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct ProofTypeSite {
    /// The syntax that holds the reference.
    pub form: ProofTypeForm,
    /// The root identifier of the type name, such as `Proofs` in
    /// `Proofs.Admin`. For [`ProofTypeForm::ModuleAugmentation`], the module
    /// specifier.
    pub root_name: Box<str>,
    /// Dot-separated qualified members after the root, empty for a plain
    /// name.
    pub member_path: Box<str>,
    /// Start byte of the type name, or of the module augmentation.
    pub span_start: u32,
}

impl ProofTypeSite {
    /// The written type name: the root and its member path.
    #[must_use]
    pub fn written_name(&self) -> String {
        if self.member_path.is_empty() {
            self.root_name.to_string()
        } else {
            format!("{}.{}", self.root_name, self.member_path)
        }
    }
}
