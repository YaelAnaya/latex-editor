//! `artifact` and `last_good_artifact` (BACKEND_SCHEMA §2, M4-05). Every
//! status change happens in one IMMEDIATE transaction that first checks the
//! Build is still `validating` with an un-acked Artifact, so an ack, a close
//! and a newer candidate racing for the same Build have exactly one winner.

use super::{Database, db_err};
use application::artifact::{ArtifactRecord, ArtifactRepository, NewArtifact};
use application::error::AppErrorKind;
use domain::build::Status;
use domain::ids::ProjectId;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use std::sync::Arc;

pub struct SqliteArtifacts {
    db: Arc<Database>,
}

impl SqliteArtifacts {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }
}

const SELECT: &str =
    "SELECT a.id, a.project_id, a.build_id, b.root_tex, a.pdf_key, a.synctex_key, a.pdf_sha256,
       a.byte_length, a.viewer_validated, a.created_at, b.status
     FROM artifact a JOIN build b ON b.project_id = a.project_id AND b.id = a.build_id";

fn parse_status(s: &str) -> Option<Status> {
    Some(match s {
        "preparing" => Status::Preparing,
        "running" => Status::Running,
        "validating" => Status::Validating,
        "succeeded" => Status::Succeeded,
        "failed" => Status::Failed,
        "canceled" => Status::Canceled,
        "interrupted" => Status::Interrupted,
        _ => return None,
    })
}

fn bad_column(i: usize, name: &str) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnType(i, name.into(), rusqlite::types::Type::Text)
}

fn row(r: &Row) -> rusqlite::Result<ArtifactRecord> {
    let project: String = r.get(1)?;
    let status: String = r.get(10)?;
    let len: i64 = r.get(7)?;
    Ok(ArtifactRecord {
        id: r.get(0)?,
        project_id: ProjectId::parse(&project).map_err(|_| bad_column(1, "project_id"))?,
        build_id: r.get(2)?,
        root_tex: r.get(3)?,
        pdf_key: r.get(4)?,
        synctex_key: r.get(5)?,
        pdf_sha256: r.get(6)?,
        byte_length: u64::try_from(len).map_err(|_| bad_column(7, "byte_length"))?,
        viewer_validated: r.get(8)?,
        created_at: r.get(9)?,
        build_status: parse_status(&status).ok_or_else(|| bad_column(10, "status"))?,
    })
}

fn one(
    c: &Connection,
    filter: &str,
    params: impl rusqlite::Params,
) -> Result<Option<ArtifactRecord>, AppErrorKind> {
    c.query_row(&format!("{SELECT} WHERE {filter}"), params, row)
        .optional()
        .map_err(db_err("read artifact"))
}

fn many(
    c: &Connection,
    filter: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<ArtifactRecord>, AppErrorKind> {
    let mut s = c
        .prepare(&format!("{SELECT} WHERE {filter}"))
        .map_err(db_err("read artifacts"))?;
    let rows = s.query_map(params, row).map_err(db_err("read artifacts"))?;
    rows.collect::<Result<_, _>>()
        .map_err(db_err("read artifacts"))
}

fn begin(c: &mut Connection) -> Result<Transaction<'_>, AppErrorKind> {
    c.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_err("begin artifact transaction"))
}

/// The un-acked candidate `artifact_id` of `project`, with its Build still `validating`.
fn active_candidate(
    tx: &Transaction,
    project: &ProjectId,
    artifact_id: &str,
) -> Result<Option<ArtifactRecord>, AppErrorKind> {
    let Some(a) = one(
        tx,
        "a.project_id = ?1 AND a.id = ?2",
        rusqlite::params![project.as_str(), artifact_id],
    )?
    .filter(|a| !a.viewer_validated && a.build_status == Status::Validating) else {
        return Ok(None);
    };
    // And still the newest un-acked candidate of its Main Document.
    let newest = one(
        tx,
        CANDIDATE,
        rusqlite::params![project.as_str(), a.root_tex],
    )?;
    Ok(newest.filter(|n| n.id == a.id).map(|_| a))
}

/// The newest un-acked candidate of `(?1 project, ?2 root_tex)`.
const CANDIDATE: &str =
    "a.project_id = ?1 AND b.root_tex = ?2 AND b.status = 'validating' AND a.viewer_validated = 0
     ORDER BY a.created_at DESC, a.rowid DESC LIMIT 1";

/// Ends un-acked candidates' Builds with `status` and deletes their rows; the
/// manifest goes with the files, so `manifest_key` is cleared.
fn end_candidates(
    tx: &Transaction,
    build_ids: &[String],
    status: Status,
    error_code: Option<&str>,
    now: &str,
) -> Result<(), AppErrorKind> {
    for b in build_ids {
        tx.execute(
            "UPDATE build SET status = ?2, error_code = COALESCE(?3, error_code), finished_at = ?4, manifest_key = NULL
             WHERE id = ?1 AND status = 'validating'",
            rusqlite::params![b, status.as_str(), error_code, now],
        )
        .map_err(db_err("end candidate build"))?;
        tx.execute("DELETE FROM artifact WHERE build_id = ?1", [b])
            .map_err(db_err("delete candidate"))?;
    }
    Ok(())
}

fn build_ids(
    c: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<String>, AppErrorKind> {
    let mut s = c.prepare(sql).map_err(db_err("read builds"))?;
    let rows = s
        .query_map(params, |r| r.get(0))
        .map_err(db_err("read builds"))?;
    rows.collect::<Result<_, _>>()
        .map_err(db_err("read builds"))
}

impl ArtifactRepository for SqliteArtifacts {
    fn insert_candidate(&self, a: &NewArtifact, now: &str) -> Result<Vec<String>, AppErrorKind> {
        self.db.write(|c| {
            let tx = begin(c)?;
            let build: Option<(String, String)> = tx
                .query_row(
                    "SELECT status, root_tex FROM build WHERE project_id = ?1 AND id = ?2",
                    rusqlite::params![a.project_id.as_str(), a.build_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(db_err("read build"))?;
            let Some((_, root_tex)) = build.filter(|(s, _)| s == "validating") else {
                return Err(AppErrorKind::Internal {
                    message: "an Artifact candidate needs a validating Build".into(),
                });
            };
            let older = build_ids(
                &tx,
                "SELECT a.build_id FROM artifact a JOIN build b ON b.project_id = a.project_id AND b.id = a.build_id
                 WHERE a.project_id = ?1 AND b.root_tex = ?2 AND b.status = 'validating'
                   AND a.viewer_validated = 0 AND a.build_id <> ?3",
                rusqlite::params![a.project_id.as_str(), root_tex, a.build_id],
            )?;
            end_candidates(&tx, &older, Status::Canceled, None, now)?;
            tx.execute(
                "INSERT INTO artifact (id, project_id, build_id, pdf_key, synctex_key, pdf_sha256, byte_length, viewer_validated, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
                rusqlite::params![
                    a.id,
                    a.project_id.as_str(),
                    a.build_id,
                    a.pdf_key,
                    a.synctex_key,
                    a.pdf_sha256,
                    i64::try_from(a.byte_length).unwrap_or(i64::MAX),
                    a.created_at
                ],
            )
            .map_err(db_err("insert artifact"))?;
            tx.commit().map_err(db_err("commit artifact"))?;
            Ok(older)
        })
    }

    fn get(
        &self,
        project: &ProjectId,
        artifact_id: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind> {
        self.db.read(|c| {
            one(
                c,
                "a.project_id = ?1 AND a.id = ?2",
                rusqlite::params![project.as_str(), artifact_id],
            )
        })
    }

    fn by_build(
        &self,
        project: &ProjectId,
        build_id: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind> {
        self.db.read(|c| {
            one(
                c,
                "a.project_id = ?1 AND a.build_id = ?2",
                rusqlite::params![project.as_str(), build_id],
            )
        })
    }

    fn candidate(
        &self,
        project: &ProjectId,
        root_tex: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind> {
        self.db
            .read(|c| one(c, CANDIDATE, rusqlite::params![project.as_str(), root_tex]))
    }

    fn last_good(
        &self,
        project: &ProjectId,
        root_tex: &str,
    ) -> Result<Option<ArtifactRecord>, AppErrorKind> {
        self.db.read(|c| {
            one(
                c,
                "a.id = (SELECT artifact_id FROM last_good_artifact WHERE project_id = ?1 AND root_tex = ?2)
                 AND a.project_id = ?1",
                rusqlite::params![project.as_str(), root_tex],
            )
        })
    }

    fn last_good_all(
        &self,
        project: Option<&ProjectId>,
    ) -> Result<Vec<ArtifactRecord>, AppErrorKind> {
        self.db.read(|c| {
            many(
                c,
                "EXISTS (SELECT 1 FROM last_good_artifact l WHERE l.project_id = a.project_id AND l.artifact_id = a.id)
                 AND (?1 IS NULL OR a.project_id = ?1) ORDER BY a.project_id, b.root_tex",
                [project.map(ProjectId::as_str)],
            )
        })
    }

    fn promote(
        &self,
        project: &ProjectId,
        artifact_id: &str,
        now: &str,
    ) -> Result<bool, AppErrorKind> {
        self.db.write(|c| {
            let tx = begin(c)?;
            let Some(a) = active_candidate(&tx, project, artifact_id)? else {
                return Ok(false);
            };
            tx.execute(
                "UPDATE artifact SET viewer_validated = 1 WHERE id = ?1",
                [&a.id],
            )
            .map_err(db_err("validate artifact"))?;
            tx.execute(
                "UPDATE build SET status = 'succeeded', finished_at = ?2 WHERE id = ?1 AND status = 'validating'",
                rusqlite::params![a.build_id, now],
            )
            .map_err(db_err("finish build"))?;
            // `root_tex` is the Build's own: one Main Document never moves another's pointer.
            tx.execute(
                "INSERT INTO last_good_artifact (project_id, root_tex, artifact_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT(project_id, root_tex) DO UPDATE SET artifact_id = excluded.artifact_id",
                rusqlite::params![project.as_str(), a.root_tex, a.id],
            )
            .map_err(db_err("promote artifact"))?;
            tx.commit().map_err(db_err("commit promotion"))?;
            Ok(true)
        })
    }

    fn reject(
        &self,
        project: &ProjectId,
        artifact_id: &str,
        now: &str,
    ) -> Result<bool, AppErrorKind> {
        self.db.write(|c| {
            let tx = begin(c)?;
            let Some(a) = active_candidate(&tx, project, artifact_id)? else {
                return Ok(false);
            };
            end_candidates(
                &tx,
                &[a.build_id],
                Status::Failed,
                Some("ARTIFACT_INVALID"),
                now,
            )?;
            tx.commit().map_err(db_err("commit rejection"))?;
            Ok(true)
        })
    }

    fn discard(
        &self,
        project: &ProjectId,
        build_id: Option<&str>,
        now: &str,
    ) -> Result<Vec<String>, AppErrorKind> {
        self.db.write(|c| {
            let tx = begin(c)?;
            let ids = build_ids(
                &tx,
                "SELECT a.build_id FROM artifact a JOIN build b ON b.project_id = a.project_id AND b.id = a.build_id
                 WHERE a.project_id = ?1 AND b.status = 'validating' AND a.viewer_validated = 0
                   AND (?2 IS NULL OR a.build_id = ?2)",
                rusqlite::params![project.as_str(), build_id],
            )?;
            end_candidates(&tx, &ids, Status::Canceled, None, now)?;
            tx.commit().map_err(db_err("commit discard"))?;
            Ok(ids)
        })
    }

    fn drop_unvalidated(
        &self,
        project: Option<&ProjectId>,
    ) -> Result<Vec<(ProjectId, String)>, AppErrorKind> {
        self.db.write(|c| {
            let tx = begin(c)?;
            let gone: Vec<(ProjectId, String)> = many(
                &tx,
                "a.viewer_validated = 0 AND b.status <> 'validating' AND (?1 IS NULL OR a.project_id = ?1)",
                [project.map(ProjectId::as_str)],
            )?
            .into_iter()
            .map(|a| (a.project_id, a.build_id))
            .collect();
            for (_, b) in &gone {
                tx.execute("DELETE FROM artifact WHERE build_id = ?1", [b])
                    .map_err(db_err("drop artifact"))?;
                tx.execute("UPDATE build SET manifest_key = NULL WHERE id = ?1", [b])
                    .map_err(db_err("drop artifact"))?;
            }
            tx.commit().map_err(db_err("commit drop"))?;
            Ok(gone)
        })
    }

    fn drop_artifact(&self, project: &ProjectId, artifact_id: &str) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            let tx = begin(c)?;
            let build: Option<String> = tx
                .query_row(
                    "SELECT build_id FROM artifact WHERE project_id = ?1 AND id = ?2",
                    rusqlite::params![project.as_str(), artifact_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err("drop artifact"))?;
            // The Last Good pointer goes with it (ON DELETE CASCADE).
            tx.execute(
                "DELETE FROM artifact WHERE project_id = ?1 AND id = ?2",
                rusqlite::params![project.as_str(), artifact_id],
            )
            .map_err(db_err("drop artifact"))?;
            if let Some(b) = build {
                tx.execute("UPDATE build SET manifest_key = NULL WHERE id = ?1", [b])
                    .map_err(db_err("drop artifact"))?;
            }
            tx.commit().map_err(db_err("commit drop"))
        })
    }

    fn clear_synctex(&self, project: &ProjectId, artifact_id: &str) -> Result<(), AppErrorKind> {
        self.db.write(|c| {
            c.execute(
                "UPDATE artifact SET synctex_key = NULL WHERE project_id = ?1 AND id = ?2",
                rusqlite::params![project.as_str(), artifact_id],
            )
            .map(|_| ())
            .map_err(db_err("clear SyncTeX"))
        })
    }

    fn protected_builds(&self, project: &ProjectId) -> Result<Vec<String>, AppErrorKind> {
        self.db.read(|c| {
            build_ids(
                c,
                "SELECT a.build_id FROM last_good_artifact l JOIN artifact a ON a.project_id = l.project_id AND a.id = l.artifact_id
                 WHERE l.project_id = ?1
                 UNION
                 SELECT id FROM build WHERE project_id = ?1 AND status IN ('preparing', 'running', 'validating')",
                [project.as_str()],
            )
        })
    }
}
