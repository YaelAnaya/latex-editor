//! Ports implemented by infrastructure adapters.

use crate::error::AppErrorKind;
use domain::ids::ProjectId;
use domain::project::{Project, Session};

pub trait Clock: Send + Sync {
    /// Current time, UTC ISO 8601 (`2026-12-05T10:00:00Z`).
    fn now_utc(&self) -> String;
}

pub trait ProjectRepository: Send + Sync {
    fn upsert(&self, project: &Project) -> Result<(), AppErrorKind>;
    fn get(&self, id: &ProjectId) -> Result<Option<Project>, AppErrorKind>;
    fn find_by_root_key(&self, root_key: &str) -> Result<Option<Project>, AppErrorKind>;
    /// Most recently opened first.
    fn list_recent(&self, limit: u32) -> Result<Vec<Project>, AppErrorKind>;
    fn set_trusted(&self, id: &ProjectId, trusted: bool) -> Result<(), AppErrorKind>;
    fn delete(&self, id: &ProjectId) -> Result<(), AppErrorKind>;
}

pub trait SessionRepository: Send + Sync {
    /// Replaces the session and its tabs atomically.
    fn put(&self, session: &Session, updated_at: &str) -> Result<(), AppErrorKind>;
    fn get(&self, project_id: &ProjectId) -> Result<Option<Session>, AppErrorKind>;
}
