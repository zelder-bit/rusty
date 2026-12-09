//! The vector cache: one row per file, keyed by path, size and mtime. Vectors
//! are stored as int8 (384 bytes each); scores move by well under 0.01.

use super::model::normalized;
use super::{DIM, MODEL_ID, index_path};
use crate::ai::search::Candidate;
use std::path::Path;

/// How long a row's "seen" time may lag before a search refreshes it.
const TOUCH_AFTER: i64 = 86_400;
/// Rows not seen in a search for this long are dropped.
const FORGET_AFTER: i64 = 90 * 86_400;

pub struct Index {
    db: rusqlite::Connection,
}

impl Index {
    pub fn open() -> Result<Self, String> {
        Self::open_at(&index_path())
    }

    fn open_at(path: &Path) -> Result<Self, String> {
        let fail = |e: rusqlite::Error| format!("Couldn't open the search index: {e}");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let db = rusqlite::Connection::open(path).map_err(fail)?;
        // Vectors of your file names and excerpts: readable by you only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS vectors (path TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime INTEGER NOT NULL, seen INTEGER NOT NULL, v BLOB NOT NULL);",
        )
        .map_err(fail)?;
        let model: Option<String> = db.query_row("SELECT value FROM meta WHERE key='model'", [], |r| r.get(0)).ok();
        if model.as_deref() != Some(MODEL_ID) {
            db.execute_batch("DELETE FROM vectors;").map_err(fail)?;
            db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('model', ?1)", [MODEL_ID]).map_err(fail)?;
        }
        Ok(Self { db })
    }

    /// The cached vector of each candidate (None where missing or stale).
    pub fn lookup(&self, cands: &[Candidate]) -> Result<Vec<Option<Vec<f32>>>, String> {
        let mut get = self.db.prepare_cached("SELECT size, mtime, v FROM vectors WHERE path = ?1").map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(cands.len());
        for c in cands {
            let row: Option<(i64, i64, Vec<u8>)> = get.query_row([c.path.to_string_lossy().as_ref()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
            out.push(row.and_then(|(size, mtime, blob)| {
                let current = size as u64 == c.size && mtime as u64 == c.mtime && blob.len() == DIM;
                current.then(|| decode(&blob))
            }));
        }
        Ok(out)
    }

    pub fn store(&self, items: &[(&Candidate, &Vec<f32>)]) -> Result<(), String> {
        let now = now();
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        {
            let mut put = tx
                .prepare_cached("INSERT OR REPLACE INTO vectors (path, size, mtime, seen, v) VALUES (?1, ?2, ?3, ?4, ?5)")
                .map_err(|e| e.to_string())?;
            for (c, v) in items {
                put.execute(rusqlite::params![c.path.to_string_lossy().as_ref(), c.size as i64, c.mtime as i64, now, encode(v)])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// After a search: note that these files still exist (at most daily per
    /// row), then forget files no search has seen for 90 days.
    pub fn mark_seen(&self, cands: &[Candidate]) {
        let now = now();
        let Ok(tx) = self.db.unchecked_transaction() else { return };
        if let Ok(mut touch) = tx.prepare_cached("UPDATE vectors SET seen = ?2 WHERE path = ?1 AND seen < ?3") {
            for c in cands {
                let _ = touch.execute(rusqlite::params![c.path.to_string_lossy().as_ref(), now, now - TOUCH_AFTER]);
            }
        }
        let _ = tx.commit();
    }

    pub fn prune(&self) {
        let _ = self.db.execute("DELETE FROM vectors WHERE seen < ?1", [now() - FORGET_AFTER]);
    }
}

fn encode(v: &[f32]) -> Vec<u8> {
    v.iter().map(|x| ((x * 127.0).round().clamp(-127.0, 127.0) as i8) as u8).collect()
}

fn decode(b: &[u8]) -> Vec<f32> {
    normalized(&b.iter().map(|&x| f32::from(x as i8) / 127.0).collect::<Vec<_>>())
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fileops::Kind;
    use std::path::PathBuf;

    fn cand(name: &str) -> Candidate {
        Candidate { path: PathBuf::from("/x").join(name), rel: name.into(), is_dir: false, size: 10, mtime: 5, kind: Kind::Text }
    }

    #[test]
    fn round_trip() {
        let path = std::env::temp_dir().join(format!("rusty-index-test-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let idx = Index::open_at(&path).unwrap();
        let a = cand("a.txt");
        let mut b = cand("b.txt");
        let v = normalized(&(0..DIM).map(|i| (i as f32).sin()).collect::<Vec<_>>());
        idx.store(&[(&a, &v), (&b, &v)]).unwrap();
        b.mtime = 6; // changed since
        let got = idx.lookup(&[a, b]).unwrap();
        let back = got[0].clone().unwrap();
        assert!(super::super::dot(&v, &back) > 0.999);
        assert!(got[1].is_none());
        drop(idx);
        let _ = std::fs::remove_file(&path);
    }
}
