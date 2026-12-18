//! Streaming key extractor for `pnpm-lock.yaml` documents.
//!
//! Avoids building a `deser_value::Value` DOM for multi-megabyte lockfiles
//! while preserving multi-document environment-lockfile filtering, alias
//! budget enforcement, and YAML syntax validation.

use deser_core::de::{Deserialize, Sink, SinkHandle};
use deser_core::{Atom, Error, State};
use rustc_hash::FxHashSet;

use super::{YamlError, alias_budget};

/// Importer sections that appear in a pnpm 12 environment lockfile document.
const PNPM_ENV_IMPORTER_SECTIONS: &[&str] = &["packageManagerDependencies", "configDependencies"];

/// Mapping keys whose child mapping keys are dependency package names.
const LOCKFILE_DEPENDENCY_SECTIONS: &[&str] = &[
    "dependencies",
    "optionalDependencies",
    "devDependencies",
    "peerDependencies",
];

/// Extracted raw lock-section keys (`packages`, `snapshots`) and dependency
/// map keys from all non-environment documents in a `pnpm-lock.yaml` stream.
#[derive(Debug, Default)]
pub struct PnpmLockScan {
    /// Raw keys from top-level `packages` and `snapshots` mappings.
    pub lock_keys: Vec<String>,
    /// Package names from nested dependency mappings.
    pub dependency_names: FxHashSet<String>,
}

/// Stream-scan every YAML document in `source` and return the raw lock keys
/// and dependency names from non-environment documents.
///
/// # Errors
///
/// Returns an error when `source` is not valid YAML or exceeds the alias
/// expansion budget.
pub fn scan_pnpm_lock(source: &str) -> Result<PnpmLockScan, YamlError> {
    alias_budget::within_alias_budget(source, |alias_limit| {
        let config = deser_yaml::DeserializerConfig::builder()
            .alias_limit(alias_limit)
            .build();
        let mut scan = PnpmLockScan::default();
        let mut deserializer = deser_yaml::Deserializer::from_str_with_config(source, config);
        for doc in deserializer.iter::<PnpmLockDoc>() {
            let doc = doc?;
            if !doc.is_env_document() {
                scan.lock_keys.extend(doc.lock_keys);
                scan.dependency_names.extend(doc.dependency_names);
            }
        }
        Ok(scan)
    })
    .map_err(YamlError)
}

#[derive(Default)]
struct PnpmLockDoc {
    lock_keys: Vec<String>,
    dependency_names: FxHashSet<String>,
    importers_is_map: bool,
    importer_count: usize,
    importers_all_env: bool,
}

impl PnpmLockDoc {
    const fn is_env_document(&self) -> bool {
        self.importers_is_map && self.importer_count > 0 && self.importers_all_env
    }
}

impl<'de> Deserialize<'de> for PnpmLockDoc {
    fn deserialize_into<'a>(out: &'a mut Option<Self>, state: &mut State) -> SinkHandle<'a, 'de> {
        SinkHandle::arena(
            PnpmLockSink {
                out,
                doc: PnpmLockDoc {
                    importers_all_env: true,
                    ..PnpmLockDoc::default()
                },
                stack: Vec::new(),
                expecting_key: false,
                last_was_atom: false,
                pending_key: PendingKey::Other,
            },
            state,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingKey {
    Other,
    LockSection,
    Importers,
    DepSection,
}

enum Frame {
    RootMap,
    LockSectionMap,
    ImportersMap,
    ImporterEntryMap { section_count: usize, all_env: bool },
    DepSectionMap,
    OtherMap,
    Seq,
}

struct PnpmLockSink<'a> {
    out: &'a mut Option<PnpmLockDoc>,
    doc: PnpmLockDoc,
    stack: Vec<Frame>,
    expecting_key: bool,
    last_was_atom: bool,
    pending_key: PendingKey,
}

impl PnpmLockSink<'_> {
    fn note_non_map_value(&mut self) {
        if self.expecting_key {
            return;
        }
        if matches!(self.stack.last(), Some(Frame::ImportersMap)) {
            self.doc.importer_count += 1;
            self.doc.importers_all_env = false;
        }
        self.pending_key = PendingKey::Other;
    }

    fn note_key_atom(&mut self, text: Option<&str>) {
        self.pending_key = PendingKey::Other;
        let Some(top) = self.stack.last_mut() else {
            return;
        };
        match top {
            Frame::RootMap => match text {
                Some("packages" | "snapshots") => self.pending_key = PendingKey::LockSection,
                Some("importers") => self.pending_key = PendingKey::Importers,
                Some(k) if LOCKFILE_DEPENDENCY_SECTIONS.contains(&k) => {
                    self.pending_key = PendingKey::DepSection;
                }
                _ => {}
            },
            Frame::LockSectionMap => {
                if let Some(k) = text {
                    self.doc.lock_keys.push(k.to_owned());
                    if LOCKFILE_DEPENDENCY_SECTIONS.contains(&k) {
                        self.pending_key = PendingKey::DepSection;
                    }
                }
            }
            Frame::ImportersMap | Frame::Seq => {}
            Frame::ImporterEntryMap {
                section_count,
                all_env,
            } => {
                *section_count += 1;
                if !text.is_some_and(|k| PNPM_ENV_IMPORTER_SECTIONS.contains(&k)) {
                    *all_env = false;
                }
                if text.is_some_and(|k| LOCKFILE_DEPENDENCY_SECTIONS.contains(&k)) {
                    self.pending_key = PendingKey::DepSection;
                }
            }
            Frame::DepSectionMap => {
                if let Some(k) = text {
                    self.doc.dependency_names.insert(k.to_owned());
                    if LOCKFILE_DEPENDENCY_SECTIONS.contains(&k) {
                        self.pending_key = PendingKey::DepSection;
                    }
                }
            }
            Frame::OtherMap => {
                if text.is_some_and(|k| LOCKFILE_DEPENDENCY_SECTIONS.contains(&k)) {
                    self.pending_key = PendingKey::DepSection;
                }
            }
        }
    }
}

impl<'de> Sink<'de> for PnpmLockSink<'_> {
    fn atom(&mut self, atom: Atom, _state: &mut State) -> Result<(), Error> {
        self.last_was_atom = true;
        if self.expecting_key {
            let text = match &atom {
                Atom::Str(v) | Atom::Lexical(v) => Some(v.as_str()),
                Atom::Ext(ext) => match ext.fallback() {
                    Atom::Str(v) | Atom::Lexical(v) => v.borrowed_str(),
                    _ => None,
                },
                _ => None,
            };
            self.note_key_atom(text);
        } else {
            self.note_non_map_value();
        }
        Ok(())
    }

    fn map(&mut self, _state: &mut State) -> Result<(), Error> {
        self.last_was_atom = false;
        if self.expecting_key {
            self.note_key_atom(None);
            self.stack.push(Frame::OtherMap);
            return Ok(());
        }
        let next_frame = if self.stack.is_empty() {
            Frame::RootMap
        } else if matches!(self.stack.last(), Some(Frame::ImportersMap)) {
            self.doc.importer_count += 1;
            Frame::ImporterEntryMap {
                section_count: 0,
                all_env: true,
            }
        } else {
            match self.pending_key {
                PendingKey::LockSection => Frame::LockSectionMap,
                PendingKey::Importers => {
                    self.doc.importers_is_map = true;
                    Frame::ImportersMap
                }
                PendingKey::DepSection => Frame::DepSectionMap,
                PendingKey::Other => Frame::OtherMap,
            }
        };
        self.pending_key = PendingKey::Other;
        self.stack.push(next_frame);
        Ok(())
    }

    fn seq(&mut self, _state: &mut State) -> Result<(), Error> {
        self.last_was_atom = false;
        if self.expecting_key {
            self.note_key_atom(None);
        } else {
            self.note_non_map_value();
        }
        self.stack.push(Frame::Seq);
        Ok(())
    }

    fn next_key(&mut self, _state: &mut State) -> Result<SinkHandle<'_, 'de>, Error> {
        self.expecting_key = true;
        Ok(SinkHandle::to(self))
    }

    fn next_value(&mut self, _state: &mut State) -> Result<SinkHandle<'_, 'de>, Error> {
        self.expecting_key = false;
        Ok(SinkHandle::to(self))
    }

    fn finish(&mut self, _state: &mut State) -> Result<(), Error> {
        if self.last_was_atom {
            self.last_was_atom = false;
            if self.stack.is_empty() {
                *self.out = Some(std::mem::take(&mut self.doc));
            }
            return Ok(());
        }
        if let Some(frame) = self.stack.pop() {
            if let Frame::ImporterEntryMap {
                section_count,
                all_env,
            } = frame
                && (section_count == 0 || !all_env)
            {
                self.doc.importers_all_env = false;
            }
            if self.stack.is_empty() {
                *self.out = Some(std::mem::take(&mut self.doc));
            }
        } else {
            *self.out = Some(std::mem::take(&mut self.doc));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml::{self, YamlNode};

    fn reference_scan(source: &str) -> Result<(FxHashSet<String>, FxHashSet<String>), YamlError> {
        let docs = yaml::parse_documents(source)?;
        let mut lock_keys = FxHashSet::default();
        let mut dep_names = FxHashSet::default();
        for doc in docs.iter().map(yaml::YamlDocument::root) {
            if is_env_doc(doc) {
                continue;
            }
            if let Some(root) = doc.as_mapping() {
                for section in ["packages", "snapshots"] {
                    if let Some(map) = root.get(section).and_then(YamlNode::as_mapping) {
                        for key in map.str_keys() {
                            lock_keys.insert(key.to_owned());
                        }
                    }
                }
            }
            collect_dep_names(doc, &mut dep_names);
        }
        Ok((lock_keys, dep_names))
    }

    fn is_env_doc(doc: YamlNode<'_>) -> bool {
        let Some(importers) = doc.get("importers").and_then(YamlNode::as_mapping) else {
            return false;
        };
        !importers.is_empty()
            && importers.values().all(|importer| {
                importer.as_mapping().is_some_and(|sections| {
                    !sections.is_empty()
                        && sections.keys().all(|k| {
                            k.as_str()
                                .is_some_and(|n| PNPM_ENV_IMPORTER_SECTIONS.contains(&n))
                        })
                })
            })
    }

    fn collect_dep_names(root: YamlNode<'_>, out: &mut FxHashSet<String>) {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if let Some(map) = node.as_mapping() {
                for (k, v) in map.iter() {
                    if k.as_str()
                        .is_some_and(|n| LOCKFILE_DEPENDENCY_SECTIONS.contains(&n))
                        && let Some(deps) = v.as_mapping()
                    {
                        for pkg in deps.str_keys() {
                            out.insert(pkg.to_owned());
                        }
                    }
                    stack.push(v);
                }
            } else if let Some(seq) = node.as_sequence() {
                stack.extend(seq);
            }
        }
    }

    fn assert_matches_reference(name: &str, source: &str) {
        let expected = reference_scan(source);
        let actual = scan_pnpm_lock(source);
        match (expected, actual) {
            (Ok((exp_locks, exp_deps)), Ok(scan)) => {
                let act_locks: FxHashSet<String> = scan.lock_keys.into_iter().collect();
                assert_eq!(act_locks, exp_locks, "{name}: lock_keys mismatch");
                assert_eq!(
                    scan.dependency_names, exp_deps,
                    "{name}: dependency_names mismatch"
                );
            }
            (Err(_), Err(_)) => {}
            (exp, act) => panic!(
                "{name}: error parity mismatch: expected Ok={}, actual Ok={}",
                exp.is_ok(),
                act.is_ok()
            ),
        }
    }

    const V5_DOC: &str = "\
lockfileVersion: 5.4
dependencies:
  react: 18.2.0
devDependencies:
  typescript: 5.0.0
packages:
  /react/18.2.0:
    resolution: {integrity: sha512-abc}
    dependencies:
      loose-envify: 1.4.0
  /@scope/pkg/1.0.0_react@18.2.0:
    resolution: {integrity: sha512-def}
    peerDependencies:
      react: '>=16'
";

    const V6_DOC: &str = "\
lockfileVersion: '6.0'
importers:
  .:
    dependencies:
      react:
        specifier: ^18.2.0
        version: 18.2.0
    optionalDependencies:
      fsevents:
        specifier: ^2.3.2
        version: 2.3.2
packages:
  /@babel/core@7.24.0:
    resolution: {integrity: sha512-xyz}
    dependencies:
      '@babel/helper-compilation-targets': 7.23.6
";

    const V9_QUOTED_AND_ANCHORS: &str = "\
lockfileVersion: '9.0'
settings:
  autoInstallPeers: true
common_deps: &common
  lodash: 4.17.21
  '@types/node': 20.11.0
importers:
  .:
    dependencies: *common
  \"packages/app\":
    devDependencies:
      vitest:
        specifier: ^1.0.0
        version: 1.6.0
packages:
  'react@18.3.1':
    resolution: {integrity: sha512-111}
  \"@scope/quoted@2.0.0\":
    resolution: {integrity: sha512-222}
snapshots:
  react@18.3.1:
    dependencies:
      loose-envify: 1.4.0
  '@scope/quoted@2.0.0(react@18.3.1)':
    optionalDependencies:
      esbuild: 0.21.0
";

    const MULTI_DOC_ENV_AND_PROJECT: &str = "\
---
lockfileVersion: '9.0'
importers:
  .:
    packageManagerDependencies:
      pnpm: 10.0.0
    configDependencies:
      '@pnpm/plugin': 1.0.0
packages:
  pnpm@10.0.0: {}
---
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      zod:
        specifier: ^3.0.0
        version: 3.23.0
packages:
  zod@3.23.0: {}
";

    const NON_STRING_KEYS: &str = "\
lockfileVersion: 9
packages:
  123: {}
  true: {}
  null: {}
  valid-pkg@1.0.0:
    dependencies:
      456: 1.0.0
      nested-dep: 1.0.0
";

    #[test]
    fn differential_pnpm_lockfile_v5_v6_v9_and_edge_cases() {
        let long_integrity = format!("sha512-{}", "A".repeat(70_000));
        let long_line_doc = format!(
            "lockfileVersion: '9.0'\npackages:\n  'long-pkg@1.0.0':\n    resolution: {{integrity: '{long_integrity}'}}\nsnapshots:\n  long-pkg@1.0.0:\n    dependencies:\n      sub-dep: 2.0.0\n"
        );
        let crlf_doc = V9_QUOTED_AND_ANCHORS.replace('\n', "\r\n");

        let cases: &[(&str, &str)] = &[
            ("v5", V5_DOC),
            ("v6", V6_DOC),
            ("v9_quoted_and_anchors", V9_QUOTED_AND_ANCHORS),
            ("multi_doc_env_and_project", MULTI_DOC_ENV_AND_PROJECT),
            ("crlf", &crlf_doc),
            ("long_line", &long_line_doc),
            ("non_string_keys", NON_STRING_KEYS),
            ("empty", ""),
            ("scalar_doc", "just-a-string\n"),
            ("seq_doc", "- a\n- b\n"),
            ("invalid_yaml", "packages:\n  foo: [unclosed\n"),
        ];

        for (name, source) in cases {
            assert_matches_reference(name, source);
        }
    }
}
