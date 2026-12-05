//! Build bookkeeping needed at startup (BACKEND_SCHEMA §6).

use super::{Database, db_err};
use application::error::AppErrorKind;

/// Builds left preparing/running/validating by a crash or kill become `interrupted`.
pub fn mark_interrupted(db: &Database, now: &str) -> Result<usize, AppErrorKind> {
    db.write(|c| {
        c.execute(
            "UPDATE build SET status = 'interrupted', finished_at = ?1 WHERE status IN ('preparing', 'running', 'validating')",
            [now],
        )
        .map_err(db_err("mark interrupted builds"))
    })
}

/// Build ids whose artifacts are the Last Good Artifact of some Main Document.
pub fn last_good_build_ids(db: &Database, project_id: &str) -> Result<Vec<String>, AppErrorKind> {
    db.read(|c| {
        let mut s = c
            .prepare("SELECT a.build_id FROM last_good_artifact l JOIN artifact a ON a.project_id = l.project_id AND a.id = l.artifact_id WHERE l.project_id = ?1")
            .map_err(db_err("query last good artifacts"))?;
        let rows = s.query_map([project_id], |r| r.get(0)).map_err(db_err("query last good artifacts"))?;
        rows.collect::<Result<_, _>>().map_err(db_err("query last good artifacts"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_builds_and_last_good() {
        let (_tmp, db) = crate::db::test_util::db();
        db.write(|c| {
            c.execute_batch(
                "INSERT INTO project VALUES ('p', '/x', 'k', 'X', 1, 't', 't');
                 INSERT INTO build (id, project_id, root_tex, engine, trigger, status, started_at) VALUES
                   ('b1', 'p', 'main.tex', 'pdflatex', 'manual', 'succeeded', '1'),
                   ('b2', 'p', 'main.tex', 'pdflatex', 'auto', 'running', '2'),
                   ('b3', 'p', 'main.tex', 'pdflatex', 'auto', 'validating', '3');
                 INSERT INTO artifact (id, project_id, build_id, pdf_key, pdf_sha256, byte_length, created_at) VALUES ('a1', 'p', 'b1', 'k', 'h', 10, '1');
                 INSERT INTO last_good_artifact VALUES ('p', 'main.tex', 'a1');",
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(mark_interrupted(&db, "2026-12-05T10:00:00Z").unwrap(), 2);
        let statuses: Vec<String> = db
            .read(|c| {
                let mut s = c.prepare("SELECT status FROM build ORDER BY id").unwrap();
                Ok(s.query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect())
            })
            .unwrap();
        assert_eq!(statuses, ["succeeded", "interrupted", "interrupted"]);
        assert_eq!(last_good_build_ids(&db, "p").unwrap(), ["b1"]);
    }
}
