//! `NamedPkgDep` for each dependency finding type that the human report
//! renders with its owning `package.json` path.

use std::path::{Path, PathBuf};

use fallow_types::output_dead_code::{
    DevDependencyInProductionFinding, ReachabilityCaveat, TestOnlyDependencyFinding,
    TypeOnlyDependencyFinding, UnusedDependencyFinding, UnusedDevDependencyFinding,
    UnusedOptionalDependencyFinding,
};
use fallow_types::results::{TestOnlyDependency, TypeOnlyDependency, UnusedDependency};

use super::{NamedPkgDep, WorkspaceClause, unused_dependency_context};

impl NamedPkgDep for UnusedDependency {
    fn pkg_name(&self) -> &str {
        &self.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.path
    }
    fn workspace_context(&self) -> (WorkspaceClause, &[PathBuf]) {
        unused_dependency_context(self)
    }
}

impl NamedPkgDep for TypeOnlyDependency {
    fn pkg_name(&self) -> &str {
        &self.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.path
    }
    fn workspace_context(&self) -> (WorkspaceClause, &[PathBuf]) {
        (
            WorkspaceClause::DeclaredAndImportedIn,
            &self.declared_and_imported_in,
        )
    }
}

impl NamedPkgDep for TestOnlyDependency {
    fn pkg_name(&self) -> &str {
        &self.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.path
    }
}

impl NamedPkgDep for UnusedDependencyFinding {
    fn pkg_name(&self) -> &str {
        &self.dep.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.dep.path
    }
    fn workspace_context(&self) -> (WorkspaceClause, &[PathBuf]) {
        unused_dependency_context(&self.dep)
    }
    fn caveats(&self) -> &[ReachabilityCaveat] {
        &self.reachability_caveats
    }
}

impl NamedPkgDep for UnusedDevDependencyFinding {
    fn pkg_name(&self) -> &str {
        &self.dep.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.dep.path
    }
    fn workspace_context(&self) -> (WorkspaceClause, &[PathBuf]) {
        unused_dependency_context(&self.dep)
    }
    fn caveats(&self) -> &[ReachabilityCaveat] {
        &self.reachability_caveats
    }
}

impl NamedPkgDep for UnusedOptionalDependencyFinding {
    fn pkg_name(&self) -> &str {
        &self.dep.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.dep.path
    }
    fn workspace_context(&self) -> (WorkspaceClause, &[PathBuf]) {
        unused_dependency_context(&self.dep)
    }
    fn caveats(&self) -> &[ReachabilityCaveat] {
        &self.reachability_caveats
    }
}

impl NamedPkgDep for TypeOnlyDependencyFinding {
    fn pkg_name(&self) -> &str {
        &self.dep.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.dep.path
    }
    fn workspace_context(&self) -> (WorkspaceClause, &[PathBuf]) {
        (
            WorkspaceClause::DeclaredAndImportedIn,
            &self.dep.declared_and_imported_in,
        )
    }
}

impl NamedPkgDep for TestOnlyDependencyFinding {
    fn pkg_name(&self) -> &str {
        &self.dep.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.dep.path
    }
}

impl NamedPkgDep for DevDependencyInProductionFinding {
    fn pkg_name(&self) -> &str {
        &self.dep.package_name
    }
    fn pkg_path(&self) -> &Path {
        &self.dep.path
    }
}
