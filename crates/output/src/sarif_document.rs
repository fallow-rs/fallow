//! A SARIF document that writes its results one at a time.
//!
//! The document keeps everything except the results as a small JSON tree.
//! Each run has a function that gives its results to a sink. The serializer
//! calls that function at the `results` array, so no list of all results
//! exists in memory.

use std::rc::Rc;

use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

use crate::SarifFindingInput;
use crate::sarif::{FingerprintOccurrences, FingerprintedFinding, set_default_sarif_category};

/// Receives the results of one SARIF run in document order.
pub struct SarifResultSink<'a>(&'a mut dyn FnMut(SarifFindingInput<'_>));

impl<'a> SarifResultSink<'a> {
    pub(crate) fn new(receive: &'a mut dyn FnMut(SarifFindingInput<'_>)) -> Self {
        Self(receive)
    }

    /// Add one result to the run.
    pub(crate) fn push(&mut self, finding: SarifFindingInput<'_>) {
        (self.0)(finding);
    }
}

type RunResults<'a> = Box<dyn Fn(&mut SarifResultSink<'_>) + 'a>;

/// A SARIF 2.1.0 document that produces its results during serialization.
///
/// Serialize it to write the report, or call [`Self::to_value`] for a tree.
pub struct SarifDocument<'a> {
    /// The document with an empty `results` array in each run.
    envelope: Value,
    /// `results[i]` gives the results of `envelope.runs[i]`.
    results: Vec<RunResults<'a>>,
}

impl<'a> SarifDocument<'a> {
    /// A document without runs.
    #[must_use]
    pub fn without_runs() -> Self {
        Self {
            envelope: serde_json::json!({
                "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
                "version": "2.1.0",
                "runs": []
            }),
            results: Vec::new(),
        }
    }

    pub(crate) fn single_run(run: Value, results: impl Fn(&mut SarifResultSink<'_>) + 'a) -> Self {
        let mut document = Self::without_runs();
        document.envelope["runs"] = Value::Array(vec![run]);
        document.results.push(Box::new(results));
        document
    }

    /// Move the runs of `other` to the end of this document. A run without an
    /// `automationDetails.id` gets `category`, as in
    /// [`crate::extend_sarif_runs_with_category`].
    pub fn append_runs(&mut self, mut other: SarifDocument<'a>, category: &str) {
        let Some(runs) = self.envelope["runs"].as_array_mut() else {
            return;
        };
        let Some(other_runs) = other.envelope["runs"].as_array_mut() else {
            return;
        };
        for run in other_runs.iter_mut() {
            set_default_sarif_category(run, category);
        }
        runs.append(other_runs);
        self.results.append(&mut other.results);
    }

    /// The document with an empty `results` array in each run. Use it to add
    /// run members. Do not add or remove a run.
    pub const fn envelope_mut(&mut self) -> &mut Value {
        &mut self.envelope
    }

    /// Set the result property `property` of each result from its URI. The
    /// URI is empty for a result without a location.
    #[must_use]
    pub fn with_result_property(
        mut self,
        property: &'static str,
        value_for_uri: impl Fn(&str) -> String + 'a,
    ) -> Self {
        let value_for_uri = Rc::new(value_for_uri);
        self.results = self
            .results
            .into_iter()
            .map(|results| -> RunResults<'a> {
                let value_for_uri = Rc::clone(&value_for_uri);
                Box::new(move |sink| {
                    results(&mut SarifResultSink::new(&mut |mut finding| {
                        finding.set_property(property, value_for_uri(finding.uri));
                        sink.push(finding);
                    }));
                })
            })
            .collect();
        self
    }

    /// Give each result of each run to `receive`, before the fingerprint pass.
    #[cfg(test)]
    pub(crate) fn for_each_result(&self, receive: &mut dyn FnMut(SarifFindingInput<'_>)) {
        for results in &self.results {
            results(&mut SarifResultSink::new(receive));
        }
    }

    /// The whole document as a JSON tree.
    ///
    /// # Panics
    ///
    /// Does not panic in practice: a document holds only strings, integers,
    /// arrays and JSON values.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "a SARIF document contains only infallibly serializable fields"
    )]
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a SARIF document serializes infallibly")
    }
}

impl Serialize for SarifDocument<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_object(serializer, self.envelope.as_object(), "runs", |runs| {
            RunList {
                runs: runs.as_array().map_or(&[][..], Vec::as_slice),
                results: &self.results,
            }
        })
    }
}

/// Serialize `object` in key order, with `replace(value)` as the value of `key`.
fn serialize_object<'v, S: Serializer, T: Serialize>(
    serializer: S,
    object: Option<&'v Map<String, Value>>,
    key: &str,
    replace: impl Fn(&'v Value) -> T,
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(None)?;
    for (name, value) in object.into_iter().flatten() {
        if name == key {
            map.serialize_entry(name, &replace(value))?;
        } else {
            map.serialize_entry(name, value)?;
        }
    }
    map.end()
}

struct RunList<'a> {
    runs: &'a [Value],
    results: &'a [RunResults<'a>],
}

impl Serialize for RunList<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            self.runs
                .iter()
                .zip(self.results)
                .map(|(run, results)| Run { run, results }),
        )
    }
}

struct Run<'a> {
    run: &'a Value,
    results: &'a RunResults<'a>,
}

impl Serialize for Run<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_object(serializer, self.run.as_object(), "results", |_| {
            ResultList(self.results)
        })
    }
}

/// The `results` array of one run. Each result gets its own fingerprint.
struct ResultList<'a>(&'a RunResults<'a>);

impl Serialize for ResultList<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut list = serializer.serialize_seq(None)?;
        let mut occurrences = FingerprintOccurrences::default();
        let mut outcome = Ok(());
        (self.0)(&mut SarifResultSink::new(&mut |finding| {
            if outcome.is_ok() {
                let finding = FingerprintedFinding::new(&finding).unique_in(&mut occurrences);
                outcome = list.serialize_element(&finding);
            }
        }));
        outcome?;
        list.end()
    }
}
