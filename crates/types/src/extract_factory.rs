//! Persisted facts of free-function factories: the class that an exported
//! factory returns, and the member reads on the result of an imported one.

/// What a factory or a property of a factory result holds. The names are local
/// to the module of the factory.
#[derive(
    Debug,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
    PartialEq,
    Eq,
    Hash,
)]
pub enum FactoryValue {
    /// An instance of this class.
    Class(String),
    /// The result of a call that another module resolves.
    Call(FactoryCallee),
}

impl FactoryValue {
    /// The class name, when the module of the factory shows the class.
    #[must_use]
    pub fn class_name(&self) -> Option<&str> {
        match self {
            Self::Class(name) => Some(name),
            Self::Call(_) => None,
        }
    }
}

/// A call whose result can be a class instance.
#[derive(
    Debug,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
    PartialEq,
    Eq,
    Hash,
)]
pub struct FactoryCallee {
    /// The local name of the callee: a function (`make`), a function of a
    /// module namespace (`ns.make`), a static method (`Store.create`), or the
    /// read of a typed context (`Ctx.get`, `Ctx.useContext`, `Key.inject`).
    pub name: String,
    /// The module awaits the call.
    pub awaited: bool,
}

/// An exported free-function factory proven to return one class instance, or
/// one that declares an array of a class as its return type.
///
/// `export function useApi() { return new RESTApi() }` records
/// `FactoryReturnExport { export_name: "useApi", value: Class("RESTApi") }`.
/// The class name is the factory module's own LOCAL name, resolved at
/// analyze time through that module's imports/exports to the real class export,
/// so a cross-module `const x = useApi(); x.member` consumer credits the class
/// across the boundary. See issue #1441 (Part A). A wrapper of an imported
/// factory (`export const useStore = () => makeStore()`) records
/// `Call("makeStore")` instead (issue #7318).
#[derive(
    Debug,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
    PartialEq,
    Eq,
)]
pub struct FactoryReturnExport {
    /// Public export name (honors `export { useApi as useRestApi }`).
    pub export_name: String,
    /// What the factory returns.
    pub value: FactoryValue,
    /// The factory returns a promise of the class (an `async` function, or a
    /// `Promise<Class>` return type). Only an awaited call result is the class.
    #[serde(default)]
    pub is_async: bool,
    /// The factory declares an array return type (`make(): Sheet[]`), so an
    /// element of the call result is the class, not the result itself.
    #[serde(default)]
    pub returns_array: bool,
}

/// A member access on a value returned by an imported free-function factory.
///
/// `const x = importedFactory(); x.member` emits one fact per first-level read
/// on `x`. The analyze layer resolves `callee_name` through the consumer's
/// imports to the factory's origin module, reads that module's
/// `exported_factory_returns` to learn the returned class's local name, resolves
/// THAT through the factory module's own imports to the class export, and
/// credits `member` on the class. See issue #1441 (Part A).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FactoryFnMemberAccessFact {
    /// Local imported function used as the factory callee.
    pub callee_name: String,
    /// Member accessed on the returned instance-like object.
    pub member: String,
    /// The local holds the awaited call result (`const x = await factory()`).
    pub awaited: bool,
    /// The member is read on an element of the call result: an iteration
    /// callback parameter, a `for...of` variable, or an index
    /// (`make().forEach((sheet) => sheet.member)`).
    #[serde(default)]
    pub element: bool,
}
