use super::{ComponentProp, FxHashMap};

fallow_types::flag_set! {
    /// Flags for [`DefinePropsHarvest`].
    pub struct PropFlags {
        /// `defineProps` had a type-reference type argument (names unharvestable).
        HAS_UNHARVESTABLE_PROPS,
        /// The `defineProps` return is rest-destructured (`const { ...rest } = ...`).
        HAS_PROPS_ATTRS_FALLTHROUGH,
        /// `defineExpose(...)` was called.
        HAS_DEFINE_EXPOSE,
        /// `defineModel(...)` was called.
        HAS_DEFINE_MODEL,
    }
}

/// Result of harvesting `defineProps` from a `<script setup>` program.
#[derive(Debug, Default)]
pub struct DefinePropsHarvest {
    /// Declared props with their span and `used_in_script` flag. The
    /// `used_in_template` flag is left `false` here and set in `apply_template_usage`.
    pub props: Vec<ComponentProp>,
    /// Vue prop, model and exposure declarations.
    pub flags: PropFlags,
    /// The `defineProps` return binding name (`const props = defineProps(...)`),
    /// used by the template scanner to credit `props.<name>` member accesses in
    /// the template. `None` for the destructure form.
    pub props_return_binding: Option<String>,
    /// Prop fields whose declared type is an array of a non-builtin class,
    /// keyed by prop field name -> element class name (`items` -> `Util` for
    /// `defineProps<{ items: Util[] }>()`). Consumed in `sfc.rs` to record
    /// `props.<field>` -> element class into the visitor's
    /// `array_binding_element_types` map so a Vue `v-for="(util) of props.items"`
    /// types the loop item to the element class (issue #1711). Only the inline
    /// TS literal form is harvested; only non-builtin array element types are
    /// recorded (over-credit only, never a false positive).
    pub props_array_element_types: FxHashMap<String, String>,
}
