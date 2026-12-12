//! 增量记录（SQLite）：增量判断、审计、断点续传。
//!
//! 默认位于 `~/Library/Application Support/Offload/manifest.db`。

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;

use crate::progress::unix_now;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS files (
  volume_uuid  TEXT    NOT NULL,
  rel_path     TEXT    NOT NULL,   -- 相对卡根目录
  size         INTEGER NOT NULL,
  mtime        INTEGER NOT NULL,
  xxh3_128     BLOB,               -- 规则 2 补记时可为空
  dest_path    TEXT    NOT NULL,
  verified_at  INTEGER NOT NULL,
  PRIMARY KEY (volume_uuid, rel_path, size, mtime)
);
CREATE TABLE IF NOT EXISTS jobs (
  id INTEGER PRIMARY KEY, volume_uuid TEXT, started_at INTEGER, finished_at INTEGER,
  status TEXT, copied INTEGER, skipped INTEGER, bytes INTEGER, error TEXT,
  card_name TEXT, dest_dir TEXT
);
CREATE TABLE IF NOT EXISTS cloud_uploads (
  id          INTEGER PRIMARY KEY,
  provider    TEXT    NOT NULL,
  local_path  TEXT    NOT NULL,
  remote_path TEXT    NOT NULL,
  size        INTEGER NOT NULL,
  status      TEXT    NOT NULL,   -- pending | uploading | done | failed
  remote_id   TEXT,
  remote_md5  TEXT,
  error       TEXT,
  attempts    INTEGER NOT NULL DEFAULT 0,
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL,
  UNIQUE(provider, local_path)
);
CREATE INDEX IF NOT EXISTS idx_cloud_uploads_status ON cloud_uploads(provider, status, id);
";

pub struct Manifest {
    conn: Connection,
}

#[derive(Debug, Clone)]
pub struct FileRecord<'a> {
    pub volume_uuid: &'a str,
    pub rel_path: &'a str,
    pub size: u64,
    pub mtime: i64,
    pub hash: Option<u128>,
    pub dest_path: &'a Path,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobRow {
    pub id: i64,
    pub volume_uuid: String,
    pub card_name: Option<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub copied: u32,
    pub skipped: u32,
    pub bytes: u64,
    pub error: Option<String>,
    pub dest_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloudUploadRow {
    pub id: i64,
    pub provider: String,
    pub local_path: PathBuf,
    pub remote_path: String,
    pub size: u64,
    pub status: String,
    pub remote_id: Option<String>,
    pub remote_md5: Option<String>,
    pub error: Option<String>,
    pub attempts: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CloudUploadStats {
    pub pending: u32,
    pub uploading: u32,
    pub done: u32,
    pub failed: u32,
    pub pending_bytes: u64,
}

#[cfg(not(target_os = "windows"))]
fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home().join("Library/Application Support/Offload/manifest.db")
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("Offload").join("manifest.db");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile).join("AppData").join("Local").join("Offload").join("manifest.db");
        }
        PathBuf::from("manifest.db")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("Offload").join("manifest.db");
        }
        home().join(".local/share/Offload/manifest.db")
    }
}

/// 改名前（PhotoSync）的数据目录（仅 macOS 发布过旧名版本）
#[cfg(target_os = "macos")]
const LEGACY_DIR: &str = "Library/Application Support/PhotoSync";

/// 改名后首次启动：把旧目录里的增量记录搬到 `path`，否则下次插卡会把已备份的文件重拷一遍。
/// 打开数据库之前调用。
pub fn migrate_legacy(path: &Path) {
    #[cfg(target_os = "macos")]
    match migrate_from(&home().join(LEGACY_DIR), path) {
        Ok(true) => tracing::info!(to = %path.display(), "已迁移 PhotoSync 的增量记录"),
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, "迁移 PhotoSync 增量记录失败"),
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

/// 一条文件记录和任务记录都没有：可以放心被旧库覆盖
#[cfg(any(target_os = "macos", test))]
fn is_empty(path: &Path) -> bool {
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|c| c.query_row("SELECT (SELECT count(*) FROM files) + (SELECT count(*) FROM jobs)", [], |r| r.get::<_, i64>(0)))
        .map(|n| n == 0)
        .unwrap_or(false)
}

#[cfg(any(target_os = "macos", test))]
fn migrate_from(legacy_dir: &Path, path: &Path) -> std::io::Result<bool> {
    let old = legacy_dir.join("manifest.db");
    if !old.exists() || (path.exists() && !is_empty(path)) {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // WAL 里可能还有未合并的记录，三个文件一起搬；主库最后搬，中途失败下次还会重试。
    // 新位置上已有的空库（迁移前先启动过一次）连同它的 -wal/-shm 一起被覆盖或删掉。
    for suffix in ["-wal", "-shm"] {
        let from = legacy_dir.join(format!("manifest.db{suffix}"));
        let to = path.with_file_name(format!("manifest.db{suffix}"));
        if from.exists() {
            std::fs::rename(&from, &to)?;
        } else if to.exists() {
            std::fs::remove_file(&to)?;
        }
    }
    std::fs::rename(&old, path)?;
    let _ = std::fs::remove_dir(legacy_dir); // 只在目录已空时成功
    Ok(true)
}

impl Manifest {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// 以只读方式打开已有数据库：不写 PRAGMA、不建表、不做列迁移，用于 UI 频繁查询
    pub fn open_readonly(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let _ = conn.busy_timeout(Duration::from_millis(500));
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        let _ = conn.busy_timeout(Duration::from_millis(2000));
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        // 旧库补列
        for col in ["card_name TEXT", "dest_dir TEXT"] {
            let _ = conn.execute(&format!("ALTER TABLE jobs ADD COLUMN {col}"), []);
        }
        Ok(Self { conn })
    }

    /// 规则 1：该卡该文件已记录（大小与 mtime 一致）时返回当时的目标路径
    pub fn lookup(&self, volume_uuid: &str, rel_path: &str, size: u64, mtime: i64) -> Result<Option<PathBuf>> {
        Ok(self
            .conn
            .query_row(
                "SELECT dest_path FROM files WHERE volume_uuid=?1 AND rel_path=?2 AND size=?3 AND mtime=?4",
                params![volume_uuid, rel_path, size as i64, mtime],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(PathBuf::from))
    }

    pub fn record(&self, rec: &FileRecord) -> Result<()> {
        let hash = rec.hash.map(|h| h.to_be_bytes().to_vec());
        self.conn.execute(
            "INSERT INTO files (volume_uuid, rel_path, size, mtime, xxh3_128, dest_path, verified_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(volume_uuid, rel_path, size, mtime) DO UPDATE SET
               xxh3_128 = COALESCE(excluded.xxh3_128, files.xxh3_128),
               dest_path = excluded.dest_path, verified_at = excluded.verified_at",
            params![
                rec.volume_uuid,
                rec.rel_path,
                rec.size as i64,
                rec.mtime,
                hash,
                rec.dest_path.to_string_lossy(),
                unix_now()
            ],
        )?;
        Ok(())
    }

    pub fn job_start(&self, volume_uuid: &str, card_name: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO jobs (volume_uuid, started_at, status, copied, skipped, bytes, card_name)
             VALUES (?1, ?2, 'running', 0, 0, 0, ?3)",
            params![volume_uuid, unix_now(), card_name],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn job_finish(
        &self,
        id: i64,
        status: &str,
        copied: u32,
        skipped: u32,
        bytes: u64,
        error: Option<&str>,
        dest_dir: Option<&Path>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE jobs SET finished_at=?2, status=?3, copied=?4, skipped=?5, bytes=?6, error=?7, dest_dir=?8 WHERE id=?1",
            params![
                id,
                unix_now(),
                status,
                copied,
                skipped,
                bytes as i64,
                error,
                dest_dir.map(|p| p.to_string_lossy().into_owned())
            ],
        )?;
        Ok(())
    }

    pub fn recent_jobs(&self, limit: u32) -> Result<Vec<JobRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, volume_uuid, card_name, started_at, finished_at, status, copied, skipped, bytes, error, dest_dir
             FROM jobs ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st
            .query_map([limit], |r| {
                Ok(JobRow {
                    id: r.get(0)?,
                    volume_uuid: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    card_name: r.get(2)?,
                    started_at: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    finished_at: r.get(4)?,
                    status: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    copied: r.get::<_, Option<u32>>(6)?.unwrap_or(0),
                    skipped: r.get::<_, Option<u32>>(7)?.unwrap_or(0),
                    bytes: r.get::<_, Option<i64>>(8)?.unwrap_or(0) as u64,
                    error: r.get(9)?,
                    dest_dir: r.get(10)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// 被异常中断（进程被杀）的任务标记为 interrupted
    pub fn close_dangling_jobs(&self) -> Result<()> {
        self.conn.execute(
            "UPDATE jobs SET status='interrupted', finished_at=started_at WHERE status='running'",
            [],
        )?;
        Ok(())
    }

    pub fn file_count(&self) -> Result<u64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, i64>(0))? as u64)
    }

    // —— 云端同步队列 ——

    /// 入队一个待上传文件；若同路径且大小一致且已上传完成，或已在队列中，则返回 Ok(false)。
    pub fn enqueue_cloud_upload(
        &self,
        provider: &str,
        local_path: &Path,
        remote_path: &str,
        size: u64,
    ) -> Result<bool> {
        let lp = local_path.to_string_lossy();
        let existing: Option<(i64, String, i64)> = self
            .conn
            .query_row(
                "SELECT id, status, size FROM cloud_uploads WHERE provider=?1 AND local_path=?2",
                params![provider, lp.as_ref()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let now = unix_now();
        match existing {
            Some((_, status, old_size)) if status == "done" && old_size as u64 == size => Ok(false),
            Some((_, status, _)) if status == "pending" || status == "uploading" => Ok(false),
            Some((id, _, _)) => {
                self.conn.execute(
                    "UPDATE cloud_uploads
                     SET remote_path=?2, size=?3, status='pending', error=NULL, updated_at=?4
                     WHERE id=?1",
                    params![id, remote_path, size as i64, now],
                )?;
                Ok(true)
            }
            None => {
                self.conn.execute(
                    "INSERT INTO cloud_uploads (provider, local_path, remote_path, size, status, attempts, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 'pending', 0, ?5, ?5)",
                    params![provider, lp.as_ref(), remote_path, size as i64, now],
                )?;
                Ok(true)
            }
        }
    }

    /// 进程异常中断后恢复上次处于 uploading 状态的记录
    pub fn reset_interrupted_cloud_uploads(&self, provider: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE cloud_uploads SET status='pending', updated_at=?2 WHERE provider=?1 AND status='uploading'",
            params![provider, unix_now()],
        )?)
    }

    /// 取出下一条待上传记录，跳过 `exclude_ids`（例如本地盘暂时拔出导致文件不可访问）
    pub fn next_pending_cloud_upload(&self, provider: &str, exclude_ids: &[i64]) -> Result<Option<CloudUploadRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, provider, local_path, remote_path, size, status, remote_id, remote_md5, error, attempts, created_at, updated_at
             FROM cloud_uploads
             WHERE provider=?1 AND status='pending'
             ORDER BY id ASC",
        )?;
        let rows = st.query_map([provider], Self::map_cloud_row)?;
        for row in rows {
            let r = row?;
            if !exclude_ids.contains(&r.id) {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    pub fn mark_cloud_uploading(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE cloud_uploads SET status='uploading', attempts=attempts+1, error=NULL, updated_at=?2 WHERE id=?1",
            params![id, unix_now()],
        )?;
        Ok(())
    }

    pub fn mark_cloud_done(&self, id: i64, remote_id: &str, remote_md5: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE cloud_uploads SET status='done', remote_id=?2, remote_md5=?3, error=NULL, updated_at=?4 WHERE id=?1",
            params![id, remote_id, remote_md5, unix_now()],
        )?;
        Ok(())
    }

    pub fn mark_cloud_failed(&self, id: i64, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE cloud_uploads SET status='failed', error=?2, updated_at=?3 WHERE id=?1",
            params![id, error, unix_now()],
        )?;
        Ok(())
    }

    /// 把正在上传但被暂停/取消/本地盘断开的条目退回 pending，不记失败
    pub fn mark_cloud_pending(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE cloud_uploads SET status='pending', updated_at=?2 WHERE id=?1",
            params![id, unix_now()],
        )?;
        Ok(())
    }

    pub fn retry_failed_cloud_uploads(&self, provider: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE cloud_uploads SET status='pending', error=NULL, updated_at=?2 WHERE provider=?1 AND status='failed'",
            params![provider, unix_now()],
        )?)
    }

    pub fn clear_cloud_uploads(&self, provider: &str) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM cloud_uploads WHERE provider=?1", [provider])?)
    }

    pub fn cloud_upload_stats(&self, provider: &str) -> Result<CloudUploadStats> {
        let mut st = self.conn.prepare(
            "SELECT status, COUNT(*), COALESCE(SUM(size), 0)
             FROM cloud_uploads
             WHERE provider=?1
             GROUP BY status",
        )?;
        let mut stats = CloudUploadStats::default();
        let rows = st.query_map([provider], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?, r.get::<_, i64>(2)? as u64))
        })?;
        for row in rows {
            let (status, count, bytes) = row?;
            match status.as_str() {
                "pending" => {
                    stats.pending = count;
                    stats.pending_bytes += bytes;
                }
                "uploading" => {
                    stats.uploading = count;
                    stats.pending_bytes += bytes;
                }
                "done" => stats.done = count,
                "failed" => stats.failed = count,
                _ => {}
            }
        }
        Ok(stats)
    }

    pub fn recent_cloud_uploads(&self, provider: &str, limit: u32) -> Result<Vec<CloudUploadRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, provider, local_path, remote_path, size, status, remote_id, remote_md5, error, attempts, created_at, updated_at
             FROM cloud_uploads
             WHERE provider=?1
             ORDER BY updated_at DESC, id DESC
             LIMIT ?2",
        )?;
        let rows = st
            .query_map(params![provider, limit], Self::map_cloud_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn map_cloud_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CloudUploadRow> {
        Ok(CloudUploadRow {
            id: r.get(0)?,
            provider: r.get(1)?,
            local_path: PathBuf::from(r.get::<_, String>(2)?),
            remote_path: r.get(3)?,
            size: r.get::<_, i64>(4)? as u64,
            status: r.get(5)?,
            remote_id: r.get(6)?,
            remote_md5: r.get(7)?,
            error: r.get(8)?,
            attempts: r.get::<_, Option<u32>>(9)?.unwrap_or(0),
            created_at: r.get(10)?,
            updated_at: r.get(11)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_manifest() {
        let d = tempfile::tempdir().unwrap();
        let legacy = d.path().join("PhotoSync");
        let path = d.path().join("Offload/manifest.db");
        {
            let m = Manifest::open(&legacy.join("manifest.db")).unwrap();
            m.job_start("CARD", "EOS").unwrap();
        }
        // 迁移前新位置已被建了一个空库
        drop(Manifest::open(&path).unwrap());
        assert!(migrate_from(&legacy, &path).unwrap());
        assert!(!legacy.exists());
        let m = Manifest::open(&path).unwrap();
        assert_eq!(m.recent_jobs(10).unwrap().len(), 1);
        // 已迁移过：不再动；新库有数据时也不会被旧库覆盖
        assert!(!migrate_from(&legacy, &path).unwrap());
        let other = d.path().join("Other");
        drop(Manifest::open(&other.join("manifest.db")).unwrap());
        assert!(!migrate_from(&other, &path).unwrap());
    }

    #[test]
    fn record_and_lookup() {
        let m = Manifest::open_in_memory().unwrap();
        let dest = PathBuf::from("/t/2026/10/20/IMG_1.CR3");
        assert!(m.lookup("U", "DCIM/100/IMG_1.CR3", 10, 5).unwrap().is_none());
        m.record(&FileRecord {
            volume_uuid: "U",
            rel_path: "DCIM/100/IMG_1.CR3",
            size: 10,
            mtime: 5,
            hash: Some(42),
            dest_path: &dest,
        })
        .unwrap();
        assert_eq!(m.lookup("U", "DCIM/100/IMG_1.CR3", 10, 5).unwrap(), Some(dest.clone()));
        // mtime 不同 → 视为新文件
        assert!(m.lookup("U", "DCIM/100/IMG_1.CR3", 10, 6).unwrap().is_none());
        // 补记（hash 为空）不会抹掉已有哈希
        m.record(&FileRecord { volume_uuid: "U", rel_path: "DCIM/100/IMG_1.CR3", size: 10, mtime: 5, hash: None, dest_path: &dest })
            .unwrap();
        let h: Option<Vec<u8>> = m.conn.query_row("SELECT xxh3_128 FROM files", [], |r| r.get(0)).unwrap();
        assert_eq!(h.unwrap().len(), 16);
    }

    #[test]
    fn jobs_roundtrip() {
        let m = Manifest::open_in_memory().unwrap();
        let id = m.job_start("U", "EOS_R5").unwrap();
        m.job_finish(id, "done", 3, 1, 999, None, Some(Path::new("/t"))).unwrap();
        let j = &m.recent_jobs(5).unwrap()[0];
        assert_eq!(j.status, "done");
        assert_eq!(j.copied, 3);
        assert_eq!(j.card_name.as_deref(), Some("EOS_R5"));
    }

    #[test]
    fn readonly_reads_existing_manifest() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("manifest.db");
        {
            let m = Manifest::open(&path).unwrap();
            let id = m.job_start("U", "EOS_R5").unwrap();
            m.job_finish(id, "done", 2, 0, 100, None, None).unwrap();
        }
        let ro = Manifest::open_readonly(&path).unwrap();
        assert_eq!(ro.recent_jobs(5).unwrap().len(), 1);
        assert_eq!(ro.file_count().unwrap(), 0);
    }

    #[test]
    fn cloud_upload_queue_lifecycle() {
        let m = Manifest::open_in_memory().unwrap();
        let p = "google_drive";
        let f1 = PathBuf::from("/t/2026/10/20/IMG_1.JPG");
        let f2 = PathBuf::from("/t/2026/10/20/IMG_2.JPG");

        assert!(m.enqueue_cloud_upload(p, &f1, "2026/10/20/IMG_1.JPG", 1000).unwrap());
        // 已在队列中不重复入队
        assert!(!m.enqueue_cloud_upload(p, &f1, "2026/10/20/IMG_1.JPG", 1000).unwrap());
        assert!(m.enqueue_cloud_upload(p, &f2, "2026/10/20/IMG_2.JPG", 2000).unwrap());

        let stats = m.cloud_upload_stats(p).unwrap();
        assert_eq!(stats.pending, 2);
        assert_eq!(stats.pending_bytes, 3000);

        let row1 = m.next_pending_cloud_upload(p, &[]).unwrap().unwrap();
        assert_eq!(row1.local_path, f1);
        // 排除 row1 后拿到 row2
        let row2 = m.next_pending_cloud_upload(p, &[row1.id]).unwrap().unwrap();
        assert_eq!(row2.local_path, f2);

        m.mark_cloud_uploading(row1.id).unwrap();
        assert_eq!(m.reset_interrupted_cloud_uploads(p).unwrap(), 1);
        m.mark_cloud_uploading(row1.id).unwrap();
        m.mark_cloud_done(row1.id, "drive-file-1", Some("abc123")).unwrap();
        // 已 done 且大小一致不重复入队
        assert!(!m.enqueue_cloud_upload(p, &f1, "2026/10/20/IMG_1.JPG", 1000).unwrap());

        m.mark_cloud_uploading(row2.id).unwrap();
        m.mark_cloud_failed(row2.id, "network timeout").unwrap();
        assert_eq!(m.cloud_upload_stats(p).unwrap().failed, 1);
        assert_eq!(m.retry_failed_cloud_uploads(p).unwrap(), 1);
        assert_eq!(m.cloud_upload_stats(p).unwrap().pending, 1);
    }
}
