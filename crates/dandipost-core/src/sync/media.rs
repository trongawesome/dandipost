//! Pictures and videos of a synced workspace: each file once in the relay's
//! bucket, encrypted (`docs/CONTRACT.md`, "Sync").
//!
//! A media record waits until its file is up, so a computer that has the
//! record can get the file. Files are fetched when they are opened, or when
//! a scheduled post uses them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Duration;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::exchange::Session;
use super::schema::{set_state, state};
use crate::db::ts;
use crate::media_host::MediaHost;
use crate::messages::Msg;
use crate::{Dandipost, Error, Result};

/// How long a file nothing uses stays in the bucket (a deleted item can be
/// put back as long).
const UNUSED_DAYS: i64 = 30;

/// Why a file didn't make it.
enum Failure {
    /// This file: others may.
    File(Error),
    /// The bucket: no use going on.
    Bucket(Error),
}

fn bucket(e: impl std::fmt::Display) -> Failure {
    Failure::Bucket(Error::Invalid(e.to_string()))
}

fn sha_of(path: &Path) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut HashWriter(&mut hash))?;
    Ok(hex::encode(hash.finalize()))
}

struct HashWriter<'a>(&'a mut Sha256);

impl std::io::Write for HashWriter<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(std::io::Error::other)?
}

/// A file that is gone when this is.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Session {
    /// A file's key in the bucket. The hash of a known picture would tell
    /// which it is, so it is a keyed one.
    fn file_key(&self, sha: &str) -> String {
        let name = self.key.blind(&format!("file/{sha}"));
        format!("posta/sync/{}/{name}", self.sync_id)
    }

    fn file_context(&self, sha: &str) -> String {
        format!("{}/file/{sha}", self.sync_id)
    }
}

impl Dandipost {
    /// The bucket media are in now, for noticing another one.
    fn sync_bucket_name(&self) -> Result<String> {
        let cfg = self.inner.secrets.get(crate::MEDIA_BUCKET_KEY)?;
        let part = |k: &str| {
            cfg.as_ref()
                .and_then(|c| c.get(k)?.as_str())
                .unwrap_or_default()
        };
        Ok(format!("{}/{}", part("endpoint"), part("bucket")))
    }

    fn sync_temp(&self) -> Result<Temp> {
        let dir = self.temp_dir();
        std::fs::create_dir_all(&dir)?;
        Ok(Temp(dir.join(format!("sync-{}", uuid::Uuid::new_v4()))))
    }

    fn sync_media_host(&self) -> std::result::Result<Arc<dyn MediaHost>, Failure> {
        self.media_host().ok_or_else(|| bucket(Msg::NoBucket))
    }

    /// Media here whose file isn't in the bucket yet: their records wait.
    pub(super) fn sync_held_media(&self) -> Result<Vec<String>> {
        self.db(|c| {
            let mut st = c.prepare(
                "SELECT o.id FROM sync_outbox o JOIN media m ON m.id = o.id \
                 WHERE o.kind = 'media' \
                   AND NOT EXISTS (SELECT 1 FROM sync_media s WHERE s.media_id = o.id)",
            )?;
            let ids = st.query_map([], |r| r.get(0))?;
            Ok(ids.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Puts files in the bucket, gets the ones scheduled posts need, and
    /// deletes unused ones. Returns how many records can go now.
    pub(super) async fn sync_files(&self) -> Result<usize> {
        let _one = (
            self.refresh_lock("sync-files").lock_owned().await,
            self.refresh_file_lock("sync-files").await,
        );
        let Some(s) = self.sync_session()? else {
            return Ok(0);
        };
        if !self.sync_allows_sending()? {
            return Ok(0);
        }
        let mut ready = 0;
        let mut problem = None;
        let done = self.sync_files_with(&s, &mut ready, &mut problem).await;
        if let Err(Failure::File(e) | Failure::Bucket(e)) = done {
            problem = Some(e);
        }
        let problem = problem.map(|e| {
            let detail = e.to_string().into();
            Msg::SyncFilesWait { detail }.to_string()
        });
        self.db(|c| set_state(c, "files_problem", &problem.unwrap_or_default()))?;
        Ok(ready)
    }

    async fn sync_files_with(
        &self,
        s: &Session,
        ready: &mut usize,
        problem: &mut Option<Error>,
    ) -> std::result::Result<(), Failure> {
        let name = self.sync_bucket_name().map_err(Failure::File)?;
        let now = ts(self.now());
        type Row = (String, String, Option<String>);
        let (up, down) = self
            .db(|c| {
                c.execute(
                    "UPDATE sync_media SET unused_since = ?1 WHERE unused_since IS NULL \
                       AND NOT EXISTS (SELECT 1 FROM media m WHERE m.id = media_id)",
                    params![now],
                )?;
                c.execute(
                    "UPDATE sync_media SET unused_since = NULL WHERE unused_since IS NOT NULL \
                       AND EXISTS (SELECT 1 FROM media m WHERE m.id = media_id)",
                    [],
                )?;
                let up = c
                    .prepare(
                        "SELECT m.id, m.path, s.sha FROM media m \
                         LEFT JOIN sync_media s ON s.media_id = m.id \
                         WHERE s.media_id IS NULL OR (s.sha <> '' AND s.bucket IS NOT ?1) \
                         ORDER BY m.created_at",
                    )?
                    .query_map(params![name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<Vec<Row>>>()?;
                let down = c
                    .prepare(
                        "WITH used(id) AS ( \
                           SELECT json_extract(j.value, '$.id') FROM posts, json_each(posts.media) j \
                           WHERE posts.status = 'scheduled' \
                           UNION \
                           SELECT json_extract(j.value, '$.thumbnailId') \
                           FROM posts, json_each(posts.media) j WHERE posts.status = 'scheduled') \
                         SELECT m.id, m.path, s.sha FROM media m JOIN sync_media s ON s.media_id = m.id \
                         WHERE s.sha <> '' AND m.id IN (SELECT id FROM used)",
                    )?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<Vec<Row>>>()?;
                Ok((up, down))
            })
            .map_err(Failure::File)?;
        for (id, path, sha) in up {
            match self.sync_upload(s, &name, &id, Path::new(&path), sha).await {
                Ok(new) => *ready += usize::from(new),
                Err(Failure::File(e)) => *problem = Some(e),
                Err(e) => return Err(e),
            }
        }
        for (id, path, _) in down {
            if Path::new(&path).exists() {
                continue;
            }
            match self.sync_fetch(s, &id).await {
                Ok(_) => self.changed(),
                Err(Failure::File(e)) => *problem = Some(e),
                Err(e) => return Err(e),
            }
        }
        self.sync_media_gc(s, &name).await?;
        self.sync_drop_old_keys(&name).await.map_err(Failure::File)
    }

    /// Forgets the keys from before computers were removed, once no file is
    /// sealed with them.
    async fn sync_drop_old_keys(&self, bucket: &str) -> Result<()> {
        if self.sync_session()?.is_none_or(|s| s.old_keys.is_empty()) {
            return Ok(());
        }
        let _one = self.sync_locks().await;
        let left: bool = self.db(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM sync_media WHERE sha <> '' AND bucket IS NOT ?1)",
                [bucket],
                |r| r.get(0),
            )?)
        })?;
        match self.sync_session()? {
            Some(s) if !left => self.sync_save_key(&s.key, &[]),
            _ => Ok(()),
        }
    }

    /// Media whose file is only in the bucket.
    pub(super) fn sync_media_elsewhere(&self) -> Result<Vec<String>> {
        let all: Vec<(String, String)> = self.db(|c| {
            let mut st = c.prepare(
                "SELECT m.id, m.path FROM media m JOIN sync_media s ON s.media_id = m.id \
                 WHERE s.sha <> ''",
            )?;
            let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(v.collect::<rusqlite::Result<_>>()?)
        })?;
        let elsewhere = all
            .into_iter()
            .filter(|(_, path)| !Path::new(path).exists());
        Ok(elsewhere.map(|(id, _)| id).collect())
    }

    /// The keys of the workspace's files in the bucket.
    pub(super) fn sync_bucket_files(&self, s: &Session) -> Result<Vec<String>> {
        let shas: Vec<String> = self.db(|c| {
            let mut st = c.prepare("SELECT DISTINCT sha FROM sync_media WHERE sha <> ''")?;
            let v = st.query_map([], |r| r.get(0))?;
            Ok(v.collect::<rusqlite::Result<_>>()?)
        })?;
        Ok(shas.iter().map(|sha| s.file_key(sha)).collect())
    }

    /// Puts one file in the bucket, unless it is there. `true` if the record
    /// waited for it.
    async fn sync_upload(
        &self,
        s: &Session,
        name: &str,
        id: &str,
        path: &Path,
        sha: Option<String>,
    ) -> std::result::Result<bool, Failure> {
        let waited = sha.is_none();
        let file = |e: std::io::Error| Failure::File(Error::Io(e));
        let known = |sha: &str, bucket: Option<&str>| {
            self.db(|c| {
                c.execute(
                    // Not if the key was changed meanwhile.
                    "INSERT INTO sync_media (media_id, sha, bucket) VALUES (?1, ?2, CASE WHEN \
                       (SELECT value FROM sync_state WHERE key = 'keys') IS ?4 THEN ?3 END) \
                     ON CONFLICT(media_id) DO UPDATE SET sha = excluded.sha, bucket = excluded.bucket",
                    params![id, sha, bucket, s.keys],
                )?;
                Ok(())
            })
            .map_err(Failure::File)
        };
        if !path.exists() {
            // Lost here before it was ever synced, or not fetched yet.
            if waited {
                known("", None)?;
            }
            if waited || s.old_keys.is_empty() {
                return Ok(waited);
            }
            // Only the bucket has it, sealed with a key from before.
            match self.sync_fetch(s, id).await {
                Ok(_) => {}
                Err(Failure::File(e) | Failure::Bucket(e)) => return Err(Failure::File(e)),
            }
        }
        let host = self.sync_media_host()?;
        let sha = match sha {
            Some(sha) => sha,
            None => {
                let path = path.to_owned();
                blocking(move || sha_of(&path)).await.map_err(file)?
            }
        };
        let there = self
            .db(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM sync_media \
                     WHERE sha = ?1 AND bucket = ?2 AND unused_since IS NULL)",
                    params![sha, name],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .map_err(Failure::File)?;
        if !there {
            let sealed = self.sync_temp().map_err(Failure::File)?;
            let (key, context) = (s.key.clone(), s.file_context(&sha));
            let (from, to) = (path.to_owned(), sealed.0.clone());
            blocking(move || key.seal_file(&context, &from, &to))
                .await
                .map_err(file)?;
            host.upload_file(&s.file_key(&sha), &sealed.0, "application/octet-stream")
                .await
                .map_err(bucket)?;
        }
        known(&sha, Some(name))?;
        Ok(waited)
    }

    /// The path of a media file, after getting it from the bucket if this
    /// computer doesn't have it yet.
    pub async fn sync_fetch_media(&self, media_id: &str) -> Result<PathBuf> {
        let path = PathBuf::from(self.get_media(media_id).await?.path);
        if path.exists() {
            return Ok(path);
        }
        let Some(s) = self.sync_session()? else {
            return Ok(path);
        };
        match self.sync_fetch(&s, media_id).await {
            Ok(path) => Ok(path),
            Err(Failure::File(e) | Failure::Bucket(e)) => Err(e),
        }
    }

    /// Gets the files a post needs that aren't here yet, covers too. Does
    /// nothing without sync.
    pub(crate) async fn sync_fetch_files(&self, ids: &[&str]) -> Result<()> {
        if !self.sync_enabled()? {
            return Ok(());
        }
        for id in ids {
            self.sync_fetch_media(id).await?;
            if let Some(cover) = self.get_media(id).await?.thumbnail_id {
                self.sync_fetch_media(&cover).await?;
            }
        }
        Ok(())
    }

    /// [`Self::sync_fetch_files`] where a missing file is no error.
    pub(crate) async fn sync_try_fetch(&self, ids: Vec<String>) {
        for id in ids {
            if let Err(e) = self.sync_fetch_files(&[&id]).await {
                tracing::info!("sync: {e}");
                break;
            }
        }
    }

    async fn sync_fetch(&self, s: &Session, id: &str) -> std::result::Result<PathBuf, Failure> {
        let _one = self
            .refresh_lock(&format!("sync-file-{id}"))
            .lock_owned()
            .await;
        let (path, sha) = self
            .db(|c| {
                Ok(c.query_row(
                    "SELECT m.path, s.sha FROM media m LEFT JOIN sync_media s ON s.media_id = m.id \
                     WHERE m.id = ?1",
                    params![id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()?)
            })
            .map_err(Failure::File)?
            .ok_or_else(|| Failure::File(Error::NotFound(format!("media {id}"))))?;
        let missing = || {
            let path = path.clone();
            Failure::File(Msg::MediaFileMissing { path }.into())
        };
        let to = PathBuf::from(&path);
        if to.exists() {
            return Ok(to);
        }
        let sha = sha.filter(|s| !s.is_empty()).ok_or_else(missing)?;
        let host = self.sync_media_host()?;
        let sealed = self.sync_temp().map_err(Failure::File)?;
        let plain = self.sync_temp().map_err(Failure::File)?;
        host.download(&s.file_key(&sha), &sealed.0)
            .await
            .map_err(bucket)?;
        let (key, context) = (s.key.clone(), s.file_context(&sha));
        let old_keys = s.old_keys.clone();
        let (from, opened, target) = (sealed.0.clone(), plain.0.clone(), to.clone());
        let want = sha.clone();
        let current = blocking(move || {
            let current = key.open_file(&context, &from, &opened);
            if let Err(e) = &current
                && !old_keys
                    .iter()
                    .any(|k| k.open_file(&context, &from, &opened).is_ok())
            {
                return Err(std::io::Error::other(e.to_string()));
            }
            if sha_of(&opened)? != want {
                return Err(std::io::Error::other("the synced file is another one"));
            }
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::rename(&opened, &target)?;
            Ok(current.is_ok())
        })
        .await
        .map_err(|e| Failure::File(Error::Io(e)))?;
        let name = self.sync_bucket_name().map_err(Failure::File)?;
        self.db(|c| {
            c.execute(
                // One sealed with a key from before is sealed again.
                "UPDATE sync_media SET bucket = CASE WHEN ?3 \
                   AND (SELECT value FROM sync_state WHERE key = 'keys') IS ?4 THEN ?2 END \
                 WHERE media_id = ?1",
                params![id, name, current, s.keys],
            )?;
            Ok(())
        })
        .map_err(Failure::File)?;
        Ok(to)
    }

    /// Deletes files no record has used for 30 days.
    async fn sync_media_gc(&self, s: &Session, name: &str) -> std::result::Result<(), Failure> {
        let before = ts(self.now() - Duration::days(UNUSED_DAYS));
        let old: Vec<String> = self
            .db(|c| {
                let mut st = c.prepare(
                    "SELECT DISTINCT sha FROM sync_media s WHERE unused_since < ?1 AND NOT EXISTS \
                       (SELECT 1 FROM sync_media t WHERE t.sha = s.sha \
                          AND (t.unused_since IS NULL OR t.unused_since >= ?1))",
                )?;
                let v = st.query_map(params![before], |r| r.get(0))?;
                Ok(v.collect::<rusqlite::Result<_>>()?)
            })
            .map_err(Failure::File)?;
        for sha in old {
            if !sha.is_empty() {
                let key = s.file_key(&sha);
                self.sync_media_host()?.delete(&key).await.map_err(bucket)?;
                tracing::info!("sync: deleted an unused file from {name}");
            }
            self.db(|c| {
                c.execute(
                    "DELETE FROM sync_media WHERE sha = ?1 AND unused_since < ?2",
                    params![sha, before],
                )?;
                Ok(())
            })
            .map_err(Failure::File)?;
        }
        Ok(())
    }

    /// The last trouble with files.
    pub(super) fn sync_files_problem(&self) -> Result<Option<String>> {
        self.db(|c| Ok(state(c, "files_problem")?.filter(|s| !s.is_empty())))
    }
}
