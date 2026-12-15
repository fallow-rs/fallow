//! Worked examples and fix texts for the structure, styling, runtime coverage
//! and coverage intelligence rules of [`crate::explain`].

use crate::explain::RuleGuide;

const STRUCTURE_RULES: &[&str] = &[
    "fallow/re-export-cycle",
    "fallow/package-cycle",
    "fallow/route-collision",
    "fallow/dynamic-segment-name-conflict",
    "fallow/invalid-client-export",
    "fallow/mixed-client-server-barrel",
    "fallow/misplaced-directive",
];

/// Whether [`structure_rule_guide`] has a guide for `id`.
pub fn is_structure_rule(id: &str) -> bool {
    STRUCTURE_RULES.contains(&id)
}

/// The guide of a module-graph, package or route-structure rule.
pub fn structure_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/re-export-cycle" => RuleGuide {
            example: "`src/ui/index.ts` has `export * from './forms'` and `src/ui/forms/index.ts` has `export * from '..'`, creating a re-export loop between the two barrel files.",
            how_to_fix: "Remove one `export ... from` statement that points back into the cycle. For a self-loop, remove the statement that re-exports the file itself.",
        },
        "fallow/package-cycle" => RuleGuide {
            example: "`packages/api` imports `@acme/db`, and `packages/db` imports a type from `@acme/api`.",
            how_to_fix: "Break one hop in the cycle by moving shared code into a third workspace package that both packages import.",
        },
        "fallow/route-collision" => RuleGuide {
            example: "`app/(marketing)/about/page.tsx` and `app/(shop)/about/page.tsx` both resolve to `/about`.",
            how_to_fix: "Move or merge one of the files so each URL maps to a single page or route handler.",
        },
        "fallow/dynamic-segment-name-conflict" => RuleGuide {
            example: "`app/blog/[id]/page.tsx` and `app/blog/[slug]/edit/page.tsx` use different names for the dynamic segment at the same position.",
            how_to_fix: "Rename the conflicting segments to use the same parameter name, such as `[slug]` in both paths.",
        },
        "fallow/invalid-client-export" => RuleGuide {
            example: "`app/page.tsx` starts with `\"use client\"` and exports `metadata`.",
            how_to_fix: "Move the server-only export to a module without `\"use client\"`, such as a server component or `layout.tsx`, or remove the directive if the module does not need to be a client boundary.",
        },
        "fallow/mixed-client-server-barrel" => RuleGuide {
            example: "`components/index.ts` re-exports `Button` from a `\"use client\"` module and `getUser` from a module that imports `server-only`.",
            how_to_fix: "Split the barrel file so client modules and server-only modules are re-exported from separate files.",
        },
        "fallow/misplaced-directive" => RuleGuide {
            example: "A file has `import { useState } from 'react';` on line 1 and `\"use client\";` on line 2.",
            how_to_fix: "Move the directive to the first line of the file, above every import.",
        },
        _ => return None,
    })
}

/// The guide of a styling, runtime coverage or coverage intelligence rule.
pub fn health_rule_guide(id: &str) -> Option<RuleGuide> {
    styling_rule_guide(id)
        .or_else(|| runtime_rule_guide(id))
        .or_else(|| coverage_intelligence_rule_guide(id))
}

fn styling_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/css-token-drift" => RuleGuide {
            example: "Markup uses Tailwind arbitrary values like `class=\"w-[13px] bg-[#1a2b3c]\"`, or a stylesheet sets `color: #1a2b3c` when the project defines color tokens.",
            how_to_fix: "Replace the hardcoded value with the nearest scale token, or keep it if the one-off value is intentional.",
        },
        "fallow/css-duplicate-block" => RuleGuide {
            example: "`.card` in `src/card.css` and `.panel` in `src/panel.css` repeat four or more identical declarations.",
            how_to_fix: "Extract the shared declarations into a single class or mixin and reuse it in both places.",
        },
        "fallow/css-selector-complexity" => RuleGuide {
            example: "`.sidebar nav ul li a.active` is nested four levels deep in SCSS and uses `!important` on most declarations.",
            how_to_fix: "Flatten the nesting, add a dedicated class to the target element instead of a long descendant chain, and drop `!important` where cascade order is enough.",
        },
        "fallow/css-dead-surface" => RuleGuide {
            example: "`Card.vue` defines `.card__badge` in `<style scoped>`, but nothing in the component uses it.",
            how_to_fix: "Delete the unused class after verifying nothing applies it dynamically at runtime, such as via a computed class name.",
        },
        "fallow/css-broken-reference" => RuleGuide {
            example: "`src/app.css` sets `animation: fade-in 1s` without a matching `@keyframes fade-in`, or markup uses `class=\"nav-item\"` when only `.nav-items` exists.",
            how_to_fix: "Fix the typo or add the missing definition. Keep the reference if a CSS-in-JS library or external stylesheet defines it.",
        },
        _ => return None,
    })
}

fn runtime_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/runtime-safe-to-delete" => RuleGuide {
            example: "No module references `formatLegacyInvoice` in `src/billing/legacy.ts`, and production coverage recorded zero calls to it.",
            how_to_fix: "Verify the capture window covers infrequent paths like monthly jobs, then delete the function.",
        },
        "fallow/runtime-review-required" => RuleGuide {
            example: "`src/reports/page.tsx` imports `exportCsv`, but production coverage recorded zero calls to it.",
            how_to_fix: "Check with the owner whether this is a seasonal path, an error handler, or dead code. If it is unused, remove the function and its call sites.",
        },
        "fallow/runtime-low-traffic" => RuleGuide {
            example: "`legacyLogin` ran 3 times out of 2 million recorded calls, falling below `--low-traffic-threshold`.",
            how_to_fix: "Locate the remaining callers, migrate them to the current path, and remove the function. Keep it if those rare callers still matter.",
        },
        "fallow/runtime-coverage-unavailable" => RuleGuide {
            example: "`renderChart` runs in a worker thread, so the main-process capture has no coverage entry for it.",
            how_to_fix: "Capture coverage in the worker as well, or verify that source maps map the bundle back to this source file. Do not delete code based on this finding.",
        },
        "fallow/runtime-coverage" => RuleGuide {
            example: "Runtime coverage returned a verdict for `syncInventory` that this version of fallow does not recognize, so it falls back to `unknown`.",
            how_to_fix: "Update fallow and rerun the analysis. Until then, do not use this finding as evidence to keep or delete the function.",
        },
        _ => return None,
    })
}

fn coverage_intelligence_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/coverage-intelligence-risky-change" => RuleGuide {
            example: "The change edits `applyDiscount`, a hot production path with under 70% test coverage and a CRAP score above the threshold.",
            how_to_fix: "Add tests for the changed function before merging, or split the change to limit edits to the hot path.",
        },
        "fallow/coverage-intelligence-delete" => RuleGuide {
            example: "No module references `oldExport`, production coverage recorded zero calls to it, and no test reaches it.",
            how_to_fix: "Confirm with the file owner, then delete the code.",
        },
        "fallow/coverage-intelligence-review" => RuleGuide {
            example: "`syncLegacy` is reachable in the module graph, never ran in production, has no test coverage, and belongs to a file with no active owner.",
            how_to_fix: "Assign an owner to the file so they can decide whether to maintain or delete the code.",
        },
        "fallow/coverage-intelligence-refactor" => RuleGuide {
            example: "`calculateTax` runs frequently in production with at least 70% test coverage, yet its CRAP score still exceeds the threshold.",
            how_to_fix: "Refactor the function in small steps and run the test suite after each step.",
        },
        _ => return None,
    })
}
