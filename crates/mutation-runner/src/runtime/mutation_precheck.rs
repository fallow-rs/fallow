//! The wiring of the type check before the tests (`--typecheck=all`).

use std::sync::Arc;

use fallow_types::mutation_typecheck::TypecheckMode;

use super::mutation::Planned;
use crate::mutation::MutationRunOptions;
use crate::mutation::typecheck_precheck::TypecheckPrecheck;
use crate::type_aware::Typechecker;

/// The check of the mutants before their tests. `None` in each mode other
/// than [`TypecheckMode::All`].
pub(super) fn precheck_of(
    options: &MutationRunOptions,
    planned: &Planned,
    checker: &Arc<dyn Typechecker>,
) -> Option<Arc<TypecheckPrecheck>> {
    (options.typecheck == TypecheckMode::All).then(|| {
        Arc::new(TypecheckPrecheck::new(
            Arc::clone(checker),
            planned.resolved.root(),
            &planned.plan,
        ))
    })
}
