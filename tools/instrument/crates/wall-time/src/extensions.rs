//! The extensions of one run as one [`InstrumentExtension`].

use oxc_allocator::Allocator;
use oxc_ast::ast::{ArrowFunctionExpression, FunctionBody, Program};
use oxc_coverage_instrument::{
    CoverageMapFacts, FileCoverage, InstrumentExtension, SetupSite, TransformSite,
};
use oxc_coverage_transform::CoverageState;
use oxc_traverse::TraverseCtx;

use crate::function_identity::add_overlay;
use crate::options::{ExtensionError, ExtensionOptions};
use crate::wall_time::WallTimePass;

/// Each part is absent unless its option is set. One type serves every set of
/// options, so the compiler builds the transform for the extensions one time.
pub struct Extensions<'a> {
    wall_time: Option<WallTimePass<'a>>,
    function_identity_overlay: bool,
}

impl Extensions<'_> {
    /// # Errors
    ///
    /// Returns [`ExtensionError::InvalidWallTimeSampleRate`] when `options` has
    /// an invalid sample rate.
    pub fn new(options: &ExtensionOptions) -> Result<Self, ExtensionError> {
        Ok(Self {
            wall_time: options.wall_time.map(WallTimePass::new).transpose()?,
            function_identity_overlay: options.function_identity_overlay,
        })
    }
}

impl<'a> InstrumentExtension<'a> for Extensions<'a> {
    fn reserved_binding_suffixes(&self) -> &'static [&'static str] {
        self.wall_time
            .as_ref()
            .map_or(&[], WallTimePass::reserved_binding_suffixes)
    }

    fn begin(&mut self, allocator: &'a Allocator, site: &TransformSite<'_>) {
        if let Some(wall_time) = &mut self.wall_time {
            wall_time.begin(allocator, site);
        }
    }

    fn enter_function_body(&mut self, function_id: Option<usize>) {
        if let Some(wall_time) = &mut self.wall_time {
            wall_time.enter_function_body(function_id);
        }
    }

    fn exit_function_body(
        &mut self,
        body: &mut FunctionBody<'a>,
        ctx: &mut TraverseCtx<'a, CoverageState>,
    ) {
        if let Some(wall_time) = &mut self.wall_time {
            wall_time.exit_function_body(body, ctx);
        }
    }

    fn exit_arrow_function_expression(
        &mut self,
        arrow: &mut ArrowFunctionExpression<'a>,
        ctx: &mut TraverseCtx<'a, CoverageState>,
    ) {
        if let Some(wall_time) = &mut self.wall_time {
            wall_time.exit_arrow_function_expression(arrow, ctx);
        }
    }

    fn coverage_map(&mut self, coverage_map: &mut FileCoverage, facts: CoverageMapFacts) {
        if self.function_identity_overlay {
            add_overlay(coverage_map, facts);
        }
    }

    fn after_setup(
        &mut self,
        allocator: &'a Allocator,
        program: &mut Program<'a>,
        site: &SetupSite<'_>,
    ) -> bool {
        self.wall_time
            .as_mut()
            .is_some_and(|wall_time| wall_time.after_setup(allocator, program, site))
    }
}
