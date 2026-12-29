//! Share immutable facts across cache hits. Keep the base facts in memory
//! and decode the optional blocks that each pass requests.

use fallow_types::extract::ModuleFlags;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use super::types::CachedModule;
use bitcode::{Decode, Encode};

#[path = "rows.rs"]
mod rows;
#[cfg(test)]
pub(super) use rows::DecodedRows;
use rows::Rows;

/// Seconds-since-Unix-epoch from the wall clock, saturating to 0 if the
/// system clock is set before the epoch. Used as the LRU bookkeeping
/// timestamp on `CachedModule.last_seen_secs`. Wall-clock (not monotonic)
/// is the right source here because the value persists across process
/// invocations.
#[must_use]
pub fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Reconstruct a [`ModuleInfo`](crate::ModuleInfo) from a [`CachedModule`],
/// with its complexity and its call facts.
///
/// An entry that holds no usable call facts gives `function_contracts: None`,
/// the same as a module with no facts. A parse that must have the facts uses
/// [`cached_hit_to_module`], which treats such an entry as a miss.
#[must_use]
pub fn cached_to_module(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
) -> crate::ModuleInfo {
    cached_to_module_opts(cached, file_id, true, true)
}

// The encoder for a box accepts any pointer that dereferences to the same
// type. This view gives bitcode that pointer without a second allocation.
struct Borrowed<'a, T>(&'a T);

impl<T> std::ops::Deref for Borrowed<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}

impl<T: Encode> Encode for Borrowed<'_, T> {
    type Encoder = <Box<T> as Encode>::Encoder;
}

// Only the lists and sparse groups that ModuleInfo owns need separate
// storage. The cache and all readers share the immutable slices.
macro_rules! payload {
    (scalars { $($scalar:ident: $value:ty $(=> $flag:ident)?),* $(,)? }
     lists { $($list:ident: $item:ty),* $(,)? }
     facts { $($field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, Encode, Decode)]
        pub(super) struct Payload {
            pub(super) rows: Rows,
            $($scalar: $value,)*
            $($list: Box<[$item]>,)*
            $($field: $ty,)*
            jsx_runtime_from_config: bool,
        }

        impl From<&crate::ModuleInfo> for Payload {
            fn from(module: &crate::ModuleInfo) -> Self {
                Self {
                    rows: Rows::from(module),
                    $($scalar: payload!(@read module, $scalar $(, $flag)?),)*
                    $($list: module.$list.as_slice().into(),)*
                    $($field: Clone::clone(&module.$field),)*
                    jsx_runtime_from_config: module.jsx_runtime_from_config(),
                }
            }
        }
    };
    (@read $module:ident, $field:ident) => { $module.$field };
    (@read $module:ident, $field:ident, $flag:ident) => {
        $module.module_flags.contains(ModuleFlags::$flag)
    };
}

payload! {
    scalars {
        has_cjs_exports: bool => HAS_CJS_EXPORTS,
        has_angular_component_template_url: bool => HAS_ANGULAR_COMPONENT_TEMPLATE_URL,
        parse_error_count: u32,
        parse_panicked: bool => PARSE_PANICKED,
        parse_nesting_too_deep: bool => PARSE_NESTING_TOO_DEEP,
        has_opaque_module_load: bool => HAS_OPAQUE_MODULE_LOAD,
        has_generated_header: bool => HAS_GENERATED_HEADER,
        has_do_not_edit_directive: bool => HAS_DO_NOT_EDIT_DIRECTIVE,
        declaration_scope: fallow_types::extract::DeclarationScope,
    }
    lists {
        unused_import_bindings: String,
        type_referenced_import_bindings: String,
        value_referenced_import_bindings: String,
        class_heritage: fallow_types::extract::ClassHeritageInfo,
        callee_uses: fallow_types::extract::CalleeUse,
    }
    facts {
        proof_facts: Option<Box<fallow_types::extract::ProofFacts>>,
        triple_slash_reference_paths: Box<[String]>,
        effect_facts: Option<Box<fallow_types::extract::EffectFacts>>,
        boundary_facts: Option<Box<fallow_types::extract::BoundaryFacts>>,
        angular_facts: Option<Box<fallow_types::extract::AngularFacts>>,
        sfc_facts: Option<Box<fallow_types::extract::SfcComponentFacts>>,
        template_facts: Option<Box<fallow_types::extract::TemplateFacts>>,
        loader_facts: Option<Box<fallow_types::extract::RouteLoaderFacts>>,
        react_facts: Option<Box<fallow_types::extract::ReactFacts>>,
        resolver_facts: Option<Box<fallow_types::extract::ResolverExtras>>,
        package_facts: Option<Box<fallow_types::extract::PackageFacts>>,
    }
}

#[derive(Encode)]
struct FlagView<'a> {
    uses: Borrowed<'a, Vec<fallow_types::extract::FlagUse>>,
    registry: Borrowed<'a, Option<Box<fallow_types::extract::FlagRegistryFacts>>>,
}

#[derive(Decode)]
pub(super) struct FlagPayload {
    uses: Vec<fallow_types::extract::FlagUse>,
    registry: Option<Box<fallow_types::extract::FlagRegistryFacts>>,
}

// A separate buffer per worker reuses the encoders and decoders of nested
// rows. No borrow of a buffer escapes a cache operation.
thread_local! {
    static CODEC: RefCell<bitcode::Buffer> = RefCell::new(bitcode::Buffer::new());
}

fn encode<T: Encode>(value: &T) -> Box<[u8]> {
    CODEC.with_borrow_mut(|codec| Box::from(codec.encode(value)))
}

fn decode<T: bitcode::DecodeOwned>(bytes: &[u8]) -> Result<T, bitcode::Error> {
    CODEC.with_borrow_mut(|codec| codec.decode(bytes))
}

fn share_nonempty<T>(slice: &Arc<[T]>) -> Option<Arc<[T]>> {
    (!slice.is_empty()).then(|| Arc::clone(slice))
}

fn shared_or_empty<T>(slice: Option<&Arc<[T]>>) -> Arc<[T]> {
    slice.map_or_default(Arc::clone)
}

/// Restore an entry for a caller that can accept missing optional facts.
#[must_use]
pub fn cached_to_module_opts(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    need_complexity: bool,
    need_call_facts: bool,
) -> crate::ModuleInfo {
    let needs = crate::ParseNeeds::ALL
        .with_value(crate::ParseNeeds::COMPLEXITY, need_complexity)
        .without(crate::ParseNeeds::CALL_FACTS);
    let mut module =
        restore(cached, file_id, needs).unwrap_or_else(|_| crate::ModuleInfo::empty(file_id));
    if need_call_facts {
        module.function_contracts =
            decode_optional(cached.call_facts.as_deref(), true).unwrap_or_default();
    }
    module
}

/// Restore a cache hit. The parser must supply missing or unreadable facts.
#[must_use]
pub fn cached_hit_to_module(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    needs: crate::ParseNeeds,
) -> Option<crate::ModuleInfo> {
    if !cached.extracted().covers(needs) {
        return None;
    }
    restore(cached, file_id, needs).map_err(|error| {
        cached.rejected.get_or_init(|| ());
        tracing::warn!(%error, "Cannot decode cached module facts. Fallow will parse the file again.");
    }).ok()
}

fn decode_optional<T: bitcode::DecodeOwned>(
    blob: Option<&[u8]>,
    requested: bool,
) -> Result<Option<T>, &'static str> {
    blob.filter(|bytes| requested && !bytes.is_empty())
        .map(decode)
        .transpose()
        .map_err(|_| "invalid optional facts")
}

// The cache rejects damaged flag and component blocks even when a run
// skips these scans. A checksum lets the reader check them without a decode.
fn encode_scan<T: Encode>(facts: Option<&T>) -> Box<[u8]> {
    let Some(facts) = facts else {
        return Box::default();
    };
    CODEC.with_borrow_mut(|codec| {
        let bytes = codec.encode(facts);
        let checksum = xxhash_rust::xxh3::xxh3_64(bytes).to_le_bytes();
        [checksum.as_slice(), bytes].concat().into_boxed_slice()
    })
}

fn decode_scan<T: bitcode::DecodeOwned>(
    block: Option<&[u8]>,
    requested: bool,
) -> Result<Option<T>, &'static str> {
    let Some(block) = block.filter(|bytes| !bytes.is_empty()) else {
        return Ok(None);
    };
    let (checksum, bytes) = block.split_first_chunk::<8>().ok_or("truncated scan")?;
    if *checksum != xxhash_rust::xxh3::xxh3_64(bytes).to_le_bytes() {
        return Err("invalid scan checksum");
    }
    decode_optional(Some(bytes), requested)
}

fn restore(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    needs: crate::ParseNeeds,
) -> Result<crate::ModuleInfo, &'static str> {
    let flags: Option<FlagPayload> = decode_scan(
        cached.flags.as_deref(),
        needs.contains(crate::ParseNeeds::FLAGS),
    )?;
    let (flag_uses, flag_registry_facts) =
        flags.map_or_default(|flags| (flags.uses, flags.registry));
    let component_contracts = decode_scan(
        cached.component_contracts.as_deref(),
        needs.contains(crate::ParseNeeds::COMPONENT_CONTRACTS),
    )?;
    let test_signals = decode_optional(
        cached.test_signals.as_deref(),
        needs.contains(crate::ParseNeeds::TEST_SIGNALS),
    )?;
    let checked_creates = decode_optional(
        cached.checked_creates.as_deref(),
        needs.contains(crate::ParseNeeds::CHECKED_CREATES),
    )?;
    let complexity = decode_optional(
        cached.complexity.as_deref(),
        needs.contains(crate::ParseNeeds::COMPLEXITY),
    )?
    .unwrap_or_default();
    let security_facts = decode_optional(
        cached.security.as_deref(),
        needs.contains(crate::ParseNeeds::SECURITY),
    )?;
    let function_contracts = decode_optional(
        cached.call_facts.as_deref(),
        needs.contains(crate::ParseNeeds::CALL_FACTS),
    )?;

    // Each reader owns its mutable lists and sparse groups. The store
    // retains the originals for other readers and the next save.
    let payload = Payload::clone(&cached.payload);
    let module_flags = module_flags(&payload);
    Ok(crate::ModuleInfo {
        file_id,
        content_hash: cached.content_hash,
        exports: payload.rows.exports,
        imports: payload.rows.imports.into_vec(),
        re_exports: payload.rows.re_exports.into_vec(),
        dynamic_imports: payload.rows.dynamic_imports.into_vec(),
        dynamic_import_patterns: payload.rows.dynamic_import_patterns.into_vec(),
        require_calls: payload.rows.require_calls.into_vec(),
        suppressions: payload.rows.suppressions.into_vec(),
        local_type_declarations: payload.rows.local_type_declarations.into_vec(),
        public_signature_type_references: payload.rows.public_signature_type_references.into_vec(),
        namespace_object_aliases: payload.rows.namespace_object_aliases.into_vec(),
        suppression_extras: payload.rows.suppression_extras,
        referenced_import_bindings: Vec::new(),
        flag_uses,
        flag_registry_facts,
        complexity,
        security_facts,
        component_contracts,
        test_signals,
        checked_creates,
        function_contracts,
        module_flags,
        parse_error_count: payload.parse_error_count,
        unused_import_bindings: payload.unused_import_bindings.into_vec(),
        type_referenced_import_bindings: payload.type_referenced_import_bindings.into_vec(),
        value_referenced_import_bindings: payload.value_referenced_import_bindings.into_vec(),
        class_heritage: payload.class_heritage.into_vec(),
        callee_uses: payload.callee_uses.into_vec(),
        proof_facts: payload.proof_facts,
        declaration_scope: payload.declaration_scope,
        triple_slash_reference_paths: payload.triple_slash_reference_paths,
        effect_facts: payload.effect_facts,
        boundary_facts: payload.boundary_facts,
        angular_facts: payload.angular_facts,
        sfc_facts: payload.sfc_facts,
        template_facts: payload.template_facts,
        loader_facts: payload.loader_facts,
        react_facts: payload.react_facts,
        resolver_facts: payload.resolver_facts,
        package_facts: payload.package_facts,
        line_offsets: Arc::clone(&cached.line_offsets),
        member_accesses: Arc::clone(&cached.member_accesses),
        semantic_facts: shared_or_empty(cached.semantic_facts.as_ref()),
        whole_object_uses: Arc::clone(&cached.whole_object_uses),
        exported_factory_returns: shared_or_empty(cached.exported_factory_returns.as_ref()),
        exported_factory_return_object_shapes: shared_or_empty(
            cached.exported_factory_return_object_shapes.as_ref(),
        ),
        type_member_types: shared_or_empty(cached.type_member_types.as_ref()),
        imported_call_sites: Arc::clone(&cached.imported_call_sites),
        import_binding_references: Arc::clone(&cached.import_binding_references),
    })
}

fn module_flags(payload: &Payload) -> ModuleFlags {
    ModuleFlags::from_script(payload.jsx_runtime_from_config)
        .with_value(ModuleFlags::HAS_CJS_EXPORTS, payload.has_cjs_exports)
        .with_value(
            ModuleFlags::HAS_ANGULAR_COMPONENT_TEMPLATE_URL,
            payload.has_angular_component_template_url,
        )
        .with_value(ModuleFlags::PARSE_PANICKED, payload.parse_panicked)
        .with_value(
            ModuleFlags::PARSE_NESTING_TOO_DEEP,
            payload.parse_nesting_too_deep,
        )
        .with_value(
            ModuleFlags::HAS_OPAQUE_MODULE_LOAD,
            payload.has_opaque_module_load,
        )
        .with_value(
            ModuleFlags::HAS_GENERATED_HEADER,
            payload.has_generated_header,
        )
        .with_value(
            ModuleFlags::HAS_DO_NOT_EDIT_DIRECTIVE,
            payload.has_do_not_edit_directive,
        )
}

fn encode_block<T: Encode>(facts: Option<&T>) -> Box<[u8]> {
    facts.map_or_else(Box::default, encode)
}

/// Record a module for the store. A skipped pass has no block. An empty
/// block records a completed pass that found no facts.
#[must_use]
pub fn module_to_cached(
    module: &crate::ModuleInfo,
    fingerprint: fallow_types::source_fingerprint::SourceFingerprint,
    extracted: crate::ParseNeeds,
) -> CachedModule {
    let flags = FlagView {
        uses: Borrowed(&module.flag_uses),
        registry: Borrowed(&module.flag_registry_facts),
    };
    CachedModule {
        content_hash: module.content_hash,
        mtime_ns: fingerprint.mtime_ns,
        ctime_ns: fingerprint.ctime_ns,
        file_size: fingerprint.file_size,
        last_seen_secs: current_unix_seconds(),
        rejected: std::sync::OnceLock::new(),
        payload: Arc::new(Payload::from(module)),
        complexity: extracted
            .contains(crate::ParseNeeds::COMPLEXITY)
            .then(|| encode_block((!module.complexity.is_empty()).then_some(&module.complexity))),
        flags: extracted.contains(crate::ParseNeeds::FLAGS).then(|| {
            encode_scan(
                (!module.flag_uses.is_empty() || module.flag_registry_facts.is_some())
                    .then_some(&flags),
            )
        }),
        call_facts: extracted
            .contains(crate::ParseNeeds::CALL_FACTS)
            .then(|| encode_block(module.function_contracts.as_deref())),
        security: extracted
            .contains(crate::ParseNeeds::SECURITY)
            .then(|| encode_block(module.security_facts.as_deref())),
        component_contracts: extracted
            .contains(crate::ParseNeeds::COMPONENT_CONTRACTS)
            .then(|| encode_scan(module.component_contracts.as_deref())),
        test_signals: extracted
            .contains(crate::ParseNeeds::TEST_SIGNALS)
            .then(|| encode_block(module.test_signals.as_deref())),
        checked_creates: extracted
            .contains(crate::ParseNeeds::CHECKED_CREATES)
            .then(|| encode_block(module.checked_creates.as_ref())),
        line_offsets: Arc::clone(&module.line_offsets),
        member_accesses: Arc::clone(&module.member_accesses),
        semantic_facts: share_nonempty(&module.semantic_facts),
        whole_object_uses: Arc::clone(&module.whole_object_uses),
        exported_factory_returns: share_nonempty(&module.exported_factory_returns),
        exported_factory_return_object_shapes: share_nonempty(
            &module.exported_factory_return_object_shapes,
        ),
        type_member_types: share_nonempty(&module.type_member_types),
        imported_call_sites: Arc::clone(&module.imported_call_sites),
        import_binding_references: Arc::clone(&module.import_binding_references),
    }
}

/// Build a cache entry from literal timestamps for tests.
#[cfg(test)]
#[must_use]
pub fn module_to_cached_from_parts(
    module: &crate::ModuleInfo,
    mtime_ns: u64,
    file_size: u64,
) -> CachedModule {
    module_to_cached(
        module,
        fallow_types::source_fingerprint::SourceFingerprint::new(mtime_ns, file_size),
        crate::ParseNeeds::ALL
            .with_value(crate::ParseNeeds::COMPLEXITY, !module.complexity.is_empty()),
    )
}
