//! Trust use cases over the `TrustRepository` port.

use crate::error::AppErrorKind;
use crate::ports::TrustRepository;
use domain::ids::ProjectId;
use domain::trust::{Capabilities, Trust, TrustDenied, TrustEvent};

#[derive(Debug, PartialEq, Eq)]
pub enum TrustError {
    NotFound,
    Denied(TrustDenied),
    Storage(AppErrorKind),
}

pub fn capabilities(
    repo: &dyn TrustRepository,
    id: &ProjectId,
) -> Result<Capabilities, TrustError> {
    repo.get(id)
        .map_err(TrustError::Storage)?
        .map(Trust::capabilities)
        .ok_or(TrustError::NotFound)
}

pub fn apply(
    repo: &dyn TrustRepository,
    id: &ProjectId,
    event: TrustEvent,
) -> Result<Capabilities, TrustError> {
    let current = repo
        .get(id)
        .map_err(TrustError::Storage)?
        .ok_or(TrustError::NotFound)?;
    let next = current.apply(event).map_err(TrustError::Denied)?;
    repo.set(id, next).map_err(TrustError::Storage)?;
    Ok(next.capabilities())
}
