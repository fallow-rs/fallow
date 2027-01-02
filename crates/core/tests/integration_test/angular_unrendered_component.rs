//! `unrendered-component` (Angular arm): an `@Component` whose element selector
//! is used in no template project-wide and that is not routed, bootstrapped, or
//! dynamically rendered. Covers the FP-safety abstains: a selector rendered via
//! `<app-used>` is NOT flagged, a routed (`component:`) and a lazy
//! (`loadComponent`) component are NOT flagged, the bootstrapped `AppComponent`
//! is NOT flagged, an attribute-selector component is out of first-cut scope, and
//! a project containing any dynamic-render API abstains entirely.

use super::common::{create_config, fixture_path};

#[test]
fn flags_orphan_angular_component_and_abstains_on_rendered_routed_bootstrapped() {
    let root = fixture_path("angular-unrendered-component");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");
    let flagged: Vec<String> = results
        .unrendered_components
        .iter()
        .filter(|u| u.component.framework == "angular")
        .map(|u| u.component.component_name.clone())
        .collect();

    // The orphan component's selector is used in no template and it is not
    // routed/bootstrapped/dynamically-rendered: flagged.
    assert!(
        flagged.iter().any(|c| c == "OrphanComponent"),
        "a truly-unrendered Angular component should be flagged: {flagged:?}"
    );
    // Rendered via <app-used>, routed, lazy-loaded (both `.then(m => m.X)` and
    // the bare `loadComponent: () => import('./x')` default-export form),
    // bootstrapped, and the attribute-selector component (out of first-cut
    // scope) must NOT be flagged.
    for not_flagged in [
        "UsedComponent",
        "RoutedComponent",
        "LazyComponent",
        "BareLazyComponent",
        "AppComponent",
        "ShellComponent",
        "AttrComponent",
    ] {
        assert!(
            !flagged.iter().any(|c| c == not_flagged),
            "{not_flagged} must not be flagged (rendered/routed/bootstrapped/out-of-scope): {flagged:?}"
        );
    }
    assert_eq!(
        flagged.len(),
        1,
        "exactly one Angular unrendered component (OrphanComponent): {flagged:?}"
    );
}

#[test]
fn dynamic_component_render_abstains_entire_project() {
    let root = fixture_path("angular-unrendered-component-dynamic");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");
    let flagged: Vec<String> = results
        .unrendered_components
        .iter()
        .filter(|u| u.component.framework == "angular")
        .map(|u| u.component.component_name.clone())
        .collect();

    // The project uses a dynamic component-render API (ViewContainerRef
    // .createComponent / *ngComponentOutlet), so a component could be rendered
    // by a non-literal class reference: abstain project-wide, OrphanComponent
    // is NOT flagged.
    assert!(
        flagged.is_empty(),
        "a project with dynamic component render must abstain entirely: {flagged:?}"
    );
}

fn write_files(root: &std::path::Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(path, content).expect("write fixture file");
    }
}

const DIALOG_VALUE_USE_FIXTURE: &[(&str, &str)] = &[
    (
        "package.json",
        r#"{"name":"angular-dialog-value-use","private":true,"dependencies":{"@angular/core":"^19.0.0","@angular/platform-browser":"^19.0.0"},"devDependencies":{"vitest":"^3.0.0"}}"#,
    ),
    (
        "src/add-issue-modal.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "add-issue-modal", template: "<div>add</div>" })
export class AddIssueModalComponent {}
"#,
    ),
    (
        "src/search-drawer.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "search-drawer", template: "<div>search</div>" })
export class SearchDrawerComponent {}
"#,
    ),
    (
        "src/dialog.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-dialog", template: "<div>dialog</div>" })
export class DialogComponent {}
"#,
    ),
    (
        "src/same-file-host-modal.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-same-file-host-modal", template: "<div>modal</div>" })
export class SameFileHostModalComponent {}
"#,
    ),
    (
        "src/orphan-ngmodule.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-orphan-ngmodule", template: "<div>orphan</div>" })
export class OrphanNgModuleComponent {}
"#,
    ),
    (
        "src/orphan-typed.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-orphan-typed", template: "<div>orphan typed</div>" })
export class OrphanTypedComponent {}
"#,
    ),
    (
        "src/orphan-barrel.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-orphan-barrel", template: "<div>orphan barrel</div>" })
export class OrphanBarrelComponent {}
"#,
    ),
    (
        "src/orphan-const-list.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-orphan-const-list", template: "" })
export class OrphanConstListComponent {}
"#,
    ),
    (
        "src/orphan-implements.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-orphan-implements", template: "" })
export class OrphanImplementsComponent {}
"#,
    ),
    (
        "src/orphan-spec-only.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-orphan-spec-only", template: "" })
export class OrphanSpecOnlyComponent {}
"#,
    ),
    (
        "src/toast.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-toast", template: "" })
export class ToastComponent {}
"#,
    ),
    (
        "src/sibling/orphan-confirm.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-orphan-confirm", template: "" })
export class ConfirmComponent {}
"#,
    ),
    (
        "src/orphan-spec-only.component.spec.ts",
        r#"import { TestBed } from "@angular/core/testing";
import { it } from "vitest";
import { OrphanSpecOnlyComponent } from "./orphan-spec-only.component";
it("configures", () => {
  TestBed.configureTestingModule({ imports: [OrphanSpecOnlyComponent] });
});
"#,
    ),
    (
        "src/confirm.component.ts",
        r#"import { Component } from "@angular/core";
@Component({ selector: "app-confirm", template: "" })
export class ConfirmComponent {}
export const confirm = (dialog: any) => dialog.open(ConfirmComponent);
"#,
    ),
    (
        "src/barrel.ts",
        r#"export { OrphanBarrelComponent } from "./orphan-barrel.component";"#,
    ),
    (
        "src/project.module.ts",
        r#"import { NgModule } from "@angular/core";
import { AddIssueModalComponent } from "./add-issue-modal.component";
import { SearchDrawerComponent } from "./search-drawer.component";
import { DialogComponent } from "./dialog.component";
import { OrphanNgModuleComponent } from "./orphan-ngmodule.component";
import { OrphanBarrelComponent } from "./barrel";
import { OrphanConstListComponent } from "./orphan-const-list.component";
import { OrphanImplementsComponent } from "./orphan-implements.component";
import { OrphanSpecOnlyComponent } from "./orphan-spec-only.component";
import { ConfirmComponent } from "./sibling/orphan-confirm.component";
import { ToastComponent } from "./toast.component";
import { ToastModule } from "toast-library";
const COMPONENTS = [OrphanConstListComponent, OrphanSpecOnlyComponent];
@NgModule({
  imports: [ToastModule.forRoot({ toast: ToastComponent })],
  declarations: [...COMPONENTS, AddIssueModalComponent, SearchDrawerComponent, DialogComponent, OrphanNgModuleComponent, OrphanBarrelComponent, OrphanImplementsComponent, ConfirmComponent, ToastComponent],
  exports: [OrphanNgModuleComponent],
})
export class ProjectModule implements OrphanImplementsComponent {}
"#,
    ),
    (
        "src/navbar-left.component.ts",
        r#"import { Component } from "@angular/core";
import { AddIssueModalComponent } from "./add-issue-modal.component";
import { SearchDrawerComponent as Drawer } from "./search-drawer.component";
import { DialogComponent } from "./dialog.component";
import { SameFileHostModalComponent } from "./same-file-host-modal.component";
import { OrphanTypedComponent } from "./orphan-typed.component";
import { confirm } from "./confirm.component";
@Component({ selector: "app-local-modal", template: "<div>local</div>" })
class LocalModalComponent {}
@Component({
  selector: "navbar-left",
  imports: [SameFileHostModalComponent, OrphanTypedComponent],
  template: `<button (click)="open()">Open</button>`,
})
export class NavbarLeftComponent {
  typedOnly?: OrphanTypedComponent;
  private _modalService: any;
  private _drawerService: any;
  private _dialog: any;
  open() {
    this._modalService.create({ nzContent: AddIssueModalComponent, nzClosable: false });
    this._drawerService.create({ nzContent: Drawer });
    this._dialog.open(DialogComponent);
    this._modalService.create({ nzContent: SameFileHostModalComponent });
    this._dialog.open(LocalModalComponent);
    confirm(this._dialog);
  }
}
"#,
    ),
    (
        "src/app.component.ts",
        r#"import { Component } from "@angular/core";
import { NavbarLeftComponent } from "./navbar-left.component";
import { ProjectModule } from "./project.module";
@Component({ selector: "app-root", imports: [NavbarLeftComponent, ProjectModule], template: `<navbar-left />` })
export class AppComponent {}
"#,
    ),
    (
        "src/main.ts",
        r#"import { bootstrapApplication } from "@angular/platform-browser";
import { AppComponent } from "./app.component";
bootstrapApplication(AppComponent);
"#,
    ),
];

#[test]
fn abstains_on_angular_components_used_as_values_outside_metadata() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    write_files(root, DIALOG_VALUE_USE_FIXTURE);

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let mut flagged: Vec<String> = results
        .unrendered_components
        .iter()
        .filter(|u| u.component.framework == "angular")
        .filter_map(|u| u.component.path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    flagged.sort();

    assert_eq!(
        flagged,
        [
            "orphan-barrel.component.ts",
            "orphan-confirm.component.ts",
            "orphan-const-list.component.ts",
            "orphan-implements.component.ts",
            "orphan-ngmodule.component.ts",
            "orphan-spec-only.component.ts",
            "orphan-typed.component.ts",
        ],
        "only components without a run-time use outside Angular metadata are reported"
    );
}
