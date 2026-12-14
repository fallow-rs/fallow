//! Plan catalog removals against one YAML document.

use fallow_config::CatalogPrecedingCommentPolicy;
use fallow_config::pnpm_catalog_edit::{
    CatalogEditPlan, CatalogEditRefusal, CatalogRemoval, CatalogRemovalOutcome,
    PlannedCatalogRemoval, plan_catalog_edits,
};
use fallow_types::catalog_source::is_pnpm_catalog_source;
use fallow_types::results::{EmptyCatalogGroup, UnusedCatalogEntry};

/// A catalog finding that can request a removal.
#[derive(Clone, Copy)]
pub enum CatalogTarget<'a> {
    /// An unused package entry.
    Entry(&'a UnusedCatalogEntry),
    /// An empty named catalog.
    Group(&'a EmptyCatalogGroup),
}

/// Why a catalog removal has no edit.
#[derive(Clone, Copy)]
pub enum CatalogSkip {
    /// The file is not a pnpm workspace file.
    UnsupportedSource,
    /// A workspace package still uses the entry.
    HardcodedConsumers,
    /// An earlier request covers the same key.
    Duplicate,
    /// The YAML check refused this removal.
    Refused(CatalogEditRefusal),
}

impl<'a> CatalogTarget<'a> {
    /// The project-relative path and zero-based line of the reported key.
    pub fn location(self) -> (&'a std::path::Path, u32) {
        let (path, line) = match self {
            Self::Entry(entry) => (&entry.path, entry.line),
            Self::Group(group) => (&group.path, group.line),
        };
        (path, line.saturating_sub(1))
    }

    fn removal(self) -> Result<CatalogRemoval<'a>, CatalogSkip> {
        if !is_pnpm_catalog_source(self.location().0) {
            return Err(CatalogSkip::UnsupportedSource);
        }
        match self {
            Self::Entry(entry) if entry.hardcoded_consumers.is_empty() => {
                Ok(CatalogRemoval::Entry {
                    catalog: &entry.catalog_name,
                    entry: &entry.entry_name,
                })
            }
            Self::Entry(_) => Err(CatalogSkip::HardcodedConsumers),
            Self::Group(group) => Ok(CatalogRemoval::Group {
                catalog: &group.catalog_name,
            }),
        }
    }

    /// Plan a single removal only if the key still occupies its reported line.
    /// Keep all comments above the key.
    pub fn plan_at(self, lines: &[&str]) -> Option<CatalogEditPlan> {
        let removal = self.removal().ok()?;
        let line = self.location().1 as usize;
        lines.get(line)?;
        let plan = plan_catalog_edits(
            &lines.join("\n"),
            &[removal],
            CatalogPrecedingCommentPolicy::Never,
        )
        .ok()?;
        match plan.outcomes.first()? {
            CatalogRemovalOutcome::Planned(planned) if planned.key_line == line => Some(plan),
            _ => None,
        }
    }
}

/// A batch of edits and the outcome of each request.
pub struct CatalogPlan {
    edits: Result<CatalogEditPlan, CatalogEditRefusal>,
    slots: Vec<Result<usize, CatalogSkip>>,
}

impl CatalogPlan {
    /// Plan each distinct removal once. All targets must belong to the same file.
    pub fn new<'a>(
        source: &str,
        targets: impl IntoIterator<Item = CatalogTarget<'a>>,
        policy: CatalogPrecedingCommentPolicy,
    ) -> Self {
        let mut removals = Vec::new();
        let slots = targets
            .into_iter()
            .map(|target| {
                let removal = target.removal()?;
                if removals.contains(&removal) {
                    return Err(CatalogSkip::Duplicate);
                }
                removals.push(removal);
                Ok(removals.len() - 1)
            })
            .collect();
        Self {
            edits: plan_catalog_edits(source, &removals, policy),
            slots,
        }
    }

    /// The edits for the entire file if the YAML check succeeds.
    pub fn edits(&self) -> Option<&CatalogEditPlan> {
        self.edits.as_ref().ok()
    }

    /// The decisions for all targets, including duplicates and refusals.
    pub fn decisions(&self) -> impl Iterator<Item = Result<&PlannedCatalogRemoval, CatalogSkip>> {
        self.slots.iter().map(|slot| {
            let index = (*slot)?;
            let plan = self
                .edits
                .as_ref()
                .map_err(|reason| CatalogSkip::Refused(*reason))?;
            match &plan.outcomes[index] {
                CatalogRemovalOutcome::Planned(planned) => Ok(planned),
                CatalogRemovalOutcome::Refused(reason) => Err(CatalogSkip::Refused(*reason)),
            }
        })
    }
}
