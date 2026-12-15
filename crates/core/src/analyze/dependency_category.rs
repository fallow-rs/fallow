use super::DependencyLocation;

fallow_types::flag_set! {
    /// Flags for [`DepCategoryConfig`].
    pub struct DepCategoryConfigFlags {
        /// Whether to check `is_implicit_dependency` (prod + optional = true, dev = false).
        CHECK_IMPLICIT,
        /// Whether to check `is_known_tooling_dependency` (dev = true, others = false).
        CHECK_KNOWN_TOOLING,
        /// Whether to check `plugin_tooling` set (prod + dev = true, optional = false).
        CHECK_PLUGIN_TOOLING,
        /// Whether a plugin tooling dependency needs evidence that the project
        /// uses the plugin (dev = true): the plugin found its own config file, or
        /// a script, CI workflow or git hook invokes its tool. When true, the
        /// check reads `credited_plugin_tooling` instead of `plugin_tooling`.
        PLUGIN_TOOLING_NEEDS_EVIDENCE,
    }
}

/// Per-category configuration for unused dependency detection.
///
/// Each dependency category (prod, dev, optional) has slightly different
/// filter rules. This struct captures those differences so a single helper
/// can handle all three categories.
pub struct DepCategoryConfig {
    /// Which `DependencyLocation` variant to tag results with.
    pub location: DependencyLocation,
    pub flags: DepCategoryConfigFlags,
}
