//! Send a request to the companion and accept its response.

use std::path::{Path, PathBuf};

use fallow_config::TypeAwareUnresolvedTypes;

use super::super::transport::{self, TypeAwareError};
use super::{
    EVIDENCE_LIMIT, OPERATION, PROTOCOL_VERSION, SemanticQuery, SemanticRequest, SemanticResponse,
    accept_response,
};

pub(super) enum SemanticRequestTransport<'a> {
    OneShot,
    Session(
        &'a mut transport::TypeAwareSession,
        Option<&'a transport::TypeAwareFileChanges>,
    ),
}

impl SemanticRequestTransport<'_> {
    pub(super) fn serialized_byte_len(
        &self,
        request: &SemanticRequest,
    ) -> Result<usize, TypeAwareError> {
        match self {
            Self::OneShot => serde_json::to_vec(request)
                .map(|bytes| bytes.len())
                .map_err(|error| {
                    TypeAwareError::from(format!("failed to serialize type-aware request: {error}"))
                }),
            Self::Session(_, changes) => {
                transport::TypeAwareSession::serialized_request_byte_len(request, *changes)
            }
        }
    }

    pub(super) fn send(
        &mut self,
        root: &Path,
        request: &SemanticRequest,
        unresolved_types: TypeAwareUnresolvedTypes,
    ) -> Result<SemanticResponse, TypeAwareError> {
        let response: SemanticResponse = match self {
            Self::OneShot => transport::run_semantic_request(root, request)?,
            Self::Session(session, changes) => {
                session.run_semantic_request(root, request, *changes)?
            }
        };
        accept_response(request, response, unresolved_types)
    }
}

pub(super) fn run_single_query(
    root: &Path,
    projects: &[PathBuf],
    query: SemanticQuery,
    unresolved_types: TypeAwareUnresolvedTypes,
) -> Result<(SemanticRequest, SemanticResponse), TypeAwareError> {
    let canonical_root = dunce::canonicalize(root).map_err(|error| {
        TypeAwareError::from(format!(
            "failed to resolve project root {}: {error}",
            root.display()
        ))
    })?;
    let request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: canonical_root.to_string_lossy().into_owned(),
        projects: projects
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: None,
        queries: vec![query],
    };
    let response = accept_response(
        &request,
        transport::run_semantic_request(&canonical_root, &request)?,
        unresolved_types,
    )?;
    Ok((request, response))
}
