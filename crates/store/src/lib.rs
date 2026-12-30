//! Local persistence: one SQLite file in the OS data directory, each entity
//! stored as the same JSON document a Reqlo export holds. Keeping the JSON
//! shape means no column migrations as fields are added — `#[serde(default)]`
//! on the model fills them in on read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use reqlo_core::export::{CollectionExport, Export, SCHEMA_VERSION, WorkspaceExport};
use reqlo_core::model::{ApiRequest, Collection, Environment, Folder, HistoryEntry, Workspace, new_id, now_ms};
use reqlo_core::runner::{RECORD_LIMIT, Record};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use rusqlite::Error as DbError;
pub use vault::Status as SecretStorage;

mod vault;
use vault::Vault;

#[derive(Debug)]
pub enum StoreError {
    Db(rusqlite::Error),
    Json(serde_json::Error),
    Io(std::io::Error),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "Database error: {e}"),
            Self::Json(e) => write!(f, "Stored data couldn't be read: {e}"),
            Self::Io(e) => write!(f, "Couldn't open the data folder: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}
impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// An entity stored as a document.
pub trait Doc: Serialize + DeserializeOwned {
    const KIND: &'static str;
    fn id(&self) -> &str;
    fn workspace_id(&self) -> &str;
    /// Load order: position for tree items, newest first for history.
    fn sort_key(&self) -> f64 {
        0.0
    }
}

macro_rules! doc {
    ($ty:ty, $kind:literal, $ws:ident, $sort:expr) => {
        impl Doc for $ty {
            const KIND: &'static str = $kind;
            fn id(&self) -> &str {
                &self.id
            }
            fn workspace_id(&self) -> &str {
                &self.$ws
            }
            fn sort_key(&self) -> f64 {
                ($sort)(self)
            }
        }
    };
}

doc!(Workspace, "workspace", id, |w: &Workspace| w.created_at as f64);
doc!(Collection, "collection", workspace_id, |c: &Collection| c.position);
doc!(Folder, "folder", workspace_id, |f: &Folder| f.position);
doc!(ApiRequest, "request", workspace_id, |r: &ApiRequest| r.position);
doc!(Environment, "environment", workspace_id, |e: &Environment| e.created_at as f64);
doc!(HistoryEntry, "history", workspace_id, |h: &HistoryEntry| -(h.executed_at as f64));
doc!(Record, "run", workspace_id, |r: &Record| -(r.finished_at as f64));

/// A kept run, as its list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct RunSummary {
    pub id: String,
    pub label: String,
    pub finished_at: i64,
    pub passed: usize,
    pub failed: usize,
}

/// Everything the UI shows for one workspace.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkspaceData {
    pub workspace: Workspace,
    pub collections: Vec<Collection>,
    pub folders: Vec<Folder>,
    pub requests: Vec<ApiRequest>,
    pub environments: Vec<Environment>,
}

/// What [`Store::sync_collection`] changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Synced {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    /// Whether the collection wasn't here before.
    pub new_collection: bool,
    pub workspace_id: String,
}

pub struct Store {
    conn: Connection,
    vault: Vault,
}

/// History kept per workspace; older entries are dropped as new ones land.
pub const HISTORY_LIMIT: usize = 500;

impl Store {
    /// `<data dir>/reqlo/reqlo.db` — ~/.local/share on Linux,
    /// ~/Library/Application Support on macOS, %APPDATA% on Windows.
    pub fn default_path() -> PathBuf {
        dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("reqlo").join("reqlo.db")
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(StoreError::Io)?;
        }
        Self::init(Connection::open(path)?)
    }

    /// Opens the database with its secrets encrypted, the key in the OS
    /// keyring. `REQLO_KEYRING=off` keeps them in the clear and
    /// `REQLO_KEYRING=memory` uses a key that dies with the process; a
    /// driven (headless) app never touches the real keyring.
    pub fn open_sealed(path: &Path) -> Result<Self> {
        let store = Self::open(path)?;
        let choice = std::env::var("REQLO_KEYRING").unwrap_or_default();
        let vault = match choice.as_str() {
            "off" => Vault::plain("REQLO_KEYRING is off"),
            "memory" => Vault::memory(),
            _ if std::env::var_os("GPUI_KIT_DRIVER").is_some() => Vault::plain("a driven app leaves the keyring alone"),
            _ => {
                let id = match store.setting("vaultId")? {
                    Some(id) => id,
                    None => {
                        let id = new_id();
                        store.set_setting("vaultId", Some(&id))?;
                        id
                    }
                };
                Vault::keyring(&format!("database-key:{id}"))
            }
        };
        store.with_vault(vault)
    }

    /// Uses `vault` from now on, and encrypts what's stored in the clear.
    fn with_vault(mut self, vault: Vault) -> Result<Self> {
        self.vault = vault;
        if !self.vault.encrypts() {
            self.set_setting("vaultSealed", None)?;
            return Ok(self);
        }
        if self.setting("vaultSealed")?.is_none() {
            let tx = self.conn.unchecked_transaction()?;
            let rows: Vec<(String, String, String)> = {
                let mut stmt = self.conn.prepare("SELECT kind, id, body FROM docs")?;
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
            };
            for (kind, id, body) in rows {
                let Ok(mut doc) = serde_json::from_str::<Value>(&body) else { continue };
                self.vault.seal_doc(&mut doc);
                let sealed = doc.to_string();
                if sealed != body {
                    self.conn
                        .execute("UPDATE docs SET body = ?3 WHERE kind = ?1 AND id = ?2", params![kind, id, sealed])?;
                }
            }
            tx.commit()?;
            self.set_setting("vaultSealed", Some("1"))?;
        }
        Ok(self)
    }

    /// Where secrets are kept.
    pub fn secret_storage(&self) -> &SecretStorage {
        &self.vault.status
    }

    /// Encrypted values read so far that couldn't be opened: the key that
    /// sealed them is gone from the keyring.
    pub fn unreadable_secrets(&self) -> usize {
        self.vault.unreadable.get()
    }

    fn decode<T: DeserializeOwned>(&self, body: &str) -> serde_json::Result<T> {
        if !vault::has_sealed(body) {
            return serde_json::from_str(body);
        }
        let mut doc: Value = serde_json::from_str(body)?;
        self.vault.open_doc(&mut doc);
        serde_json::from_value(doc)
    }

    fn encode<T: Serialize>(&self, doc: &T) -> serde_json::Result<String> {
        if !self.vault.encrypts() {
            return serde_json::to_string(doc);
        }
        let mut doc = serde_json::to_value(doc)?;
        self.vault.seal_doc(&mut doc);
        Ok(doc.to_string())
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS docs (
               kind TEXT NOT NULL,
               id TEXT NOT NULL,
               workspace_id TEXT NOT NULL,
               sort REAL NOT NULL DEFAULT 0,
               body TEXT NOT NULL,
               PRIMARY KEY (kind, id)
             );
             CREATE INDEX IF NOT EXISTS docs_by_workspace ON docs (kind, workspace_id, sort);
             CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        Ok(Self { conn, vault: Vault::plain("not set up") })
    }

    /// Where the database is, unless it is in memory.
    pub fn path(&self) -> Option<PathBuf> {
        self.conn.path().filter(|p| !p.is_empty()).map(PathBuf::from)
    }

    /// Copies the database at `db` to a new file `to`, whole and consistent
    /// even while the app writes to it. Its own connection, so it can run
    /// off the UI thread.
    pub fn backup_file(db: &Path, to: &Path) -> Result<()> {
        let conn = Connection::open(db)?;
        conn.execute("VACUUM INTO ?1", [to.to_string_lossy()])?;
        Ok(())
    }

    /// A backup made by `backup_file`, read-only, its secrets opened with
    /// this store's key.
    pub fn open_backup(&self, path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.query_row("SELECT count(*) FROM docs", [], |r| r.get::<_, i64>(0))?;
        Ok(Self { conn, vault: self.vault.share() })
    }

    /// Another connection to the same database with the same secrets key,
    /// for a second window.
    pub fn reopen(&self) -> Result<Self> {
        let path = self
            .conn
            .path()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| StoreError::Io(std::io::Error::other("an in-memory database can't be opened again")))?;
        let mut store = Self::open(&path)?;
        store.vault = self.vault.share();
        Ok(store)
    }

    /// Changes when another connection, such as another window's, commits
    /// a change; not for this connection's own.
    pub fn data_version(&self) -> i64 {
        self.conn.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap_or(0)
    }

    pub fn put<T: Doc>(&self, doc: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO docs (kind, id, workspace_id, sort, body) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (kind, id) DO UPDATE SET workspace_id = ?3, sort = ?4, body = ?5",
            params![T::KIND, doc.id(), doc.workspace_id(), doc.sort_key(), self.encode(doc)?],
        )?;
        Ok(())
    }

    pub fn get<T: Doc>(&self, id: &str) -> Result<Option<T>> {
        let body: Option<String> = self
            .conn
            .query_row("SELECT body FROM docs WHERE kind = ?1 AND id = ?2", params![T::KIND, id], |r| r.get(0))
            .optional()?;
        Ok(body.map(|b| self.decode(&b)).transpose()?)
    }

    fn list<T: Doc>(&self, workspace_id: Option<&str>, limit: Option<usize>) -> Result<Vec<T>> {
        let limit = limit.map(|l| l as i64).unwrap_or(-1);
        let mut stmt = self.conn.prepare_cached(
            "SELECT body FROM docs WHERE kind = ?1 AND (?2 IS NULL OR workspace_id = ?2) ORDER BY sort LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![T::KIND, workspace_id, limit], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for body in rows {
            // One unreadable row shouldn't take the whole workspace with it.
            match self.decode(&body?) {
                Ok(doc) => out.push(doc),
                Err(e) => eprintln!("reqlo: skipping an unreadable {}: {e}", T::KIND),
            }
        }
        Ok(out)
    }

    pub fn delete<T: Doc>(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM docs WHERE kind = ?1 AND id = ?2", params![T::KIND, id])?;
        Ok(())
    }

    pub fn workspaces(&self) -> Result<Vec<Workspace>> {
        self.list(None, None)
    }

    /// The first workspace, creating one on first run.
    pub fn ensure_workspace(&self) -> Result<Workspace> {
        if let Some(ws) = self.workspaces()?.into_iter().next() {
            return Ok(ws);
        }
        let ws = Workspace::default();
        self.put(&ws)?;
        Ok(ws)
    }

    pub fn load(&self, workspace: Workspace) -> Result<WorkspaceData> {
        let id = workspace.id.clone();
        Ok(WorkspaceData {
            collections: self.list(Some(&id), None)?,
            folders: self.list(Some(&id), None)?,
            requests: self.list(Some(&id), None)?,
            environments: self.list(Some(&id), None)?,
            workspace,
        })
    }

    /// Newest first.
    pub fn history(&self, workspace_id: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        self.list(Some(workspace_id), Some(limit))
    }

    /// The request's last `limit` sends, oldest first, for its trend chart.
    pub fn trend(&self, request_id: &str, limit: usize) -> Result<Vec<reqlo_core::trend::Point>> {
        let mut stmt = self.conn.prepare(
            "SELECT json_extract(body, '$.executedAt'), json_extract(body, '$.durationMs'),
               json_extract(body, '$.status'), json_extract(body, '$.ok')
             FROM docs WHERE kind = 'history' AND json_extract(body, '$.requestId') = ?1
             ORDER BY json_extract(body, '$.executedAt') DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![request_id, limit as i64], |r| {
            Ok(reqlo_core::trend::Point {
                at: r.get::<_, Option<i64>>(0)?.unwrap_or(0) as _,
                ms: r.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
                status: r.get::<_, Option<i64>>(2)?.map(|s| s as u16),
                ok: r.get::<_, Option<bool>>(3)?.unwrap_or(false),
            })
        })?;
        let mut points = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        points.reverse();
        Ok(points)
    }

    pub fn add_history(&self, entry: &HistoryEntry) -> Result<()> {
        self.put(entry)?;
        // Pinned and favorite entries are what people come back for: kept
        // past the limit.
        self.conn.execute(
            "DELETE FROM docs WHERE kind = 'history' AND workspace_id = ?1
               AND NOT json_extract(body, '$.pinned') AND NOT json_extract(body, '$.favorite')
               AND id NOT IN (SELECT id FROM docs WHERE kind = 'history' AND workspace_id = ?1 ORDER BY sort LIMIT ?2)",
            params![entry.workspace_id, HISTORY_LIMIT as i64],
        )?;
        Ok(())
    }

    /// Keeps a finished run, dropping the oldest past [`RECORD_LIMIT`].
    pub fn add_run(&self, record: &Record) -> Result<()> {
        self.put(record)?;
        self.conn.execute(
            "DELETE FROM docs WHERE kind = 'run' AND workspace_id = ?1
               AND id NOT IN (SELECT id FROM docs WHERE kind = 'run' AND workspace_id = ?1 ORDER BY sort LIMIT ?2)",
            params![record.workspace_id, RECORD_LIMIT as i64],
        )?;
        Ok(())
    }

    /// The latest kept run of the same collection or folder that ended
    /// before `record`.
    pub fn run_before(&self, record: &Record) -> Result<Option<Record>> {
        let body: Option<String> = self
            .conn
            .query_row(
                "SELECT body FROM docs WHERE kind = 'run' AND workspace_id = ?1
                   AND json_extract(body, '$.targetId') = ?2 AND sort > ?3 AND id != ?4
                 ORDER BY sort LIMIT 1",
                params![record.workspace_id, record.target_id, -(record.finished_at as f64), record.id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(body.map(|b| self.decode(&b)).transpose()?)
    }

    /// The kept runs, newest first, without reading each one whole.
    pub fn runs(&self, workspace_id: &str) -> Result<Vec<RunSummary>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, json_extract(body, '$.label'), json_extract(body, '$.finishedAt'),
               (SELECT count(*) FROM json_each(body, '$.rows') WHERE json_extract(value, '$.result') IS NOT NULL
                  AND json_extract(value, '$.passed')),
               (SELECT count(*) FROM json_each(body, '$.rows') WHERE json_extract(value, '$.result') IS NOT NULL
                  AND NOT json_extract(value, '$.passed'))
             FROM docs WHERE kind = 'run' AND workspace_id = ?1 ORDER BY sort",
        )?;
        let rows = stmt.query_map([workspace_id], |r| {
            Ok(RunSummary {
                id: r.get(0)?,
                label: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                finished_at: r.get::<_, Option<i64>>(2)?.unwrap_or_default(),
                passed: r.get::<_, i64>(3)? as usize,
                failed: r.get::<_, i64>(4)? as usize,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn clear_history(&self, workspace_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM docs WHERE kind = 'history' AND workspace_id = ?1", params![workspace_id])?;
        Ok(())
    }

    /// A folder and everything under it.
    pub fn delete_folder(&self, data: &WorkspaceData, folder_id: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let mut doomed = vec![folder_id.to_owned()];
        let mut i = 0;
        while i < doomed.len() {
            let parent = doomed[i].clone();
            doomed.extend(
                data.folders.iter().filter(|f| f.parent_folder_id.as_deref() == Some(&parent)).map(|f| f.id.clone()),
            );
            i += 1;
        }
        for id in &doomed {
            self.delete::<Folder>(id)?;
        }
        for r in data.requests.iter().filter(|r| r.folder_id.as_ref().is_some_and(|f| doomed.contains(f))) {
            self.delete::<ApiRequest>(&r.id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads a collection back from its exported folder. The collection
    /// already here with the same id takes the folder's state: its folders
    /// and requests are updated, the new ones added, and the ones whose
    /// files were deleted removed. Secrets the export left out keep the
    /// values they have here. A collection not here yet is added, keeping
    /// its ids when nothing else uses them, so the next read matches it.
    pub fn sync_collection(&self, data: &WorkspaceData, mut export: CollectionExport) -> Result<Synced> {
        use reqlo_core::redact::restore;
        let ws = data.workspace.id.clone();
        let Some(existing) = data.collections.iter().find(|c| c.id == export.collection.id) else {
            let taken = self.get::<Collection>(&export.collection.id)?.is_some()
                || export
                    .folders
                    .iter()
                    .try_fold(false, |t, f| Ok::<_, StoreError>(t || self.get::<Folder>(&f.id)?.is_some()))?
                || export
                    .requests
                    .iter()
                    .try_fold(false, |t, r| Ok::<_, StoreError>(t || self.get::<ApiRequest>(&r.id)?.is_some()))?;
            let added = export.requests.len();
            if taken {
                let id = self.import(Export::Collection(export), &ws)?;
                return Ok(Synced { added, updated: 0, removed: 0, new_collection: true, workspace_id: id });
            }
            let tx = self.conn.unchecked_transaction()?;
            let c = &mut export.collection;
            c.workspace_id.clone_from(&ws);
            c.position = data.collections.iter().map(|c| c.position + 1.0).fold(0.0, f64::max);
            self.put(c)?;
            for f in &mut export.folders {
                f.workspace_id.clone_from(&ws);
                self.put(f)?;
            }
            for r in &mut export.requests {
                r.workspace_id.clone_from(&ws);
                self.put(r)?;
            }
            tx.commit()?;
            return Ok(Synced { added, updated: 0, removed: 0, new_collection: true, workspace_id: ws });
        };
        let tx = self.conn.unchecked_transaction()?;
        let c = &mut export.collection;
        c.workspace_id.clone_from(&ws);
        restore::defaults(&mut c.defaults, &existing.defaults);
        if c.spec_source.is_none() {
            c.spec_source.clone_from(&existing.spec_source);
        }
        if c.git_sync.is_none() {
            c.git_sync.clone_from(&existing.git_sync);
        }
        if *c != *existing {
            self.put(c)?;
        }
        let collection_id = c.id.clone();
        let old_folders: HashMap<&str, &Folder> =
            data.folders.iter().filter(|f| f.collection_id == collection_id).map(|f| (f.id.as_str(), f)).collect();
        let old_requests: HashMap<&str, &ApiRequest> = data
            .requests
            .iter()
            .filter(|r| r.collection_id.as_deref() == Some(&collection_id))
            .map(|r| (r.id.as_str(), r))
            .collect();
        // A file written by hand has no id, and gets a new one each read:
        // it is the one here of the same name in the same folder.
        let mut renamed: HashMap<String, String> = HashMap::new();
        let mut claimed: std::collections::HashSet<String> =
            export.folders.iter().map(|f| f.id.clone()).filter(|id| old_folders.contains_key(id.as_str())).collect();
        for f in &mut export.folders {
            if let Some(parent) = f.parent_folder_id.as_mut()
                && let Some(to) = renamed.get(parent)
            {
                parent.clone_from(to);
            }
            if old_folders.contains_key(f.id.as_str()) {
                continue;
            }
            if let Some(old) = old_folders
                .values()
                .find(|o| o.name == f.name && o.parent_folder_id == f.parent_folder_id && !claimed.contains(&o.id))
            {
                claimed.insert(old.id.clone());
                renamed.insert(std::mem::replace(&mut f.id, old.id.clone()), old.id.clone());
            }
        }
        claimed
            .extend(export.requests.iter().map(|r| r.id.clone()).filter(|id| old_requests.contains_key(id.as_str())));
        for r in &mut export.requests {
            if let Some(folder) = r.folder_id.as_mut()
                && let Some(to) = renamed.get(folder)
            {
                folder.clone_from(to);
            }
            if old_requests.contains_key(r.id.as_str()) {
                continue;
            }
            if let Some(old) = old_requests
                .values()
                .find(|o| o.name == r.name && o.folder_id == r.folder_id && !claimed.contains(&o.id))
            {
                claimed.insert(old.id.clone());
                r.id.clone_from(&old.id);
            }
        }
        for f in &mut export.folders {
            f.workspace_id.clone_from(&ws);
            if let Some(old) = old_folders.get(f.id.as_str()) {
                restore::defaults(&mut f.defaults, &old.defaults);
                if f == *old {
                    continue;
                }
            }
            self.put(f)?;
        }
        let mut removed = 0;
        for id in old_folders.keys().filter(|id| !export.folders.iter().any(|f| f.id == **id)) {
            self.delete::<Folder>(id)?;
        }
        let (mut added, mut updated) = (0, 0);
        for r in &mut export.requests {
            r.workspace_id.clone_from(&ws);
            match old_requests.get(r.id.as_str()) {
                Some(old) => {
                    restore::request(r, old);
                    if r == *old {
                        continue;
                    }
                    updated += 1;
                }
                // A request in another collection here moves into this one.
                None => added += 1,
            }
            self.put(r)?;
        }
        for id in old_requests.keys().filter(|id| !export.requests.iter().any(|r| r.id == **id)) {
            self.delete::<ApiRequest>(id)?;
            removed += 1;
        }
        tx.commit()?;
        Ok(Synced { added, updated, removed, new_collection: false, workspace_id: ws })
    }

    /// A collection with all its folders and requests.
    pub fn delete_collection(&self, data: &WorkspaceData, collection_id: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.delete::<Collection>(collection_id)?;
        for f in data.folders.iter().filter(|f| f.collection_id == collection_id) {
            self.delete::<Folder>(&f.id)?;
        }
        for r in data.requests.iter().filter(|r| r.collection_id.as_deref() == Some(collection_id)) {
            self.delete::<ApiRequest>(&r.id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A workspace with everything in it, and the settings kept for it.
    pub fn delete_workspace(&self, workspace_id: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.conn
            .execute("DELETE FROM docs WHERE workspace_id = ?1 OR (kind = 'workspace' AND id = ?1)", [workspace_id])?;
        self.conn.execute("DELETE FROM settings WHERE key LIKE '%:' || ?1", [workspace_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Erases every workspace and setting but those named in `keep`.
    pub fn reset(&self, keep: &[&str]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.conn.execute("DELETE FROM docs", [])?;
        let keep = serde_json::to_string(keep)?;
        self.conn.execute("DELETE FROM settings WHERE key NOT IN (SELECT value FROM json_each(?1))", [keep])?;
        tx.commit()?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(v) => self.conn.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
                params![key, v],
            )?,
            None => self.conn.execute("DELETE FROM settings WHERE key = ?1", [key])?,
        };
        Ok(())
    }

    /// Imports an export under fresh ids, so importing the same file twice,
    /// or a file exported from this very workspace, never overwrites
    /// anything. A collection goes into `into_workspace`; a workspace export
    /// becomes a new workspace. Returns the workspace id it landed in.
    pub fn import(&self, export: Export, into_workspace: &str) -> Result<String> {
        let tx = self.conn.unchecked_transaction()?;
        let mut ids: HashMap<String, String> = HashMap::new();
        let mut remap = |old: &str| ids.entry(old.to_owned()).or_insert_with(new_id).clone();

        let (ws_id, collections, folders, requests, environments, history) = match export {
            Export::Workspace(e) => {
                let mut ws = e.workspace;
                ws.id = remap(&ws.id);
                ws.updated_at = now_ms();
                self.put(&ws)?;
                (ws.id, e.collections, e.folders, e.requests, e.environments, e.history)
            }
            Export::Collection(e) => {
                // Land after the workspace's existing collections.
                let mut c = e.collection;
                c.position = self
                    .list::<Collection>(Some(into_workspace), None)?
                    .iter()
                    .map(|c| c.position + 1.0)
                    .fold(0.0, f64::max);
                (into_workspace.to_owned(), vec![c], e.folders, e.requests, vec![], vec![])
            }
        };

        for mut c in collections {
            c.id = remap(&c.id);
            c.workspace_id = ws_id.clone();
            self.put(&c)?;
        }
        for mut f in folders {
            f.id = remap(&f.id);
            f.workspace_id = ws_id.clone();
            f.collection_id = remap(&f.collection_id);
            f.parent_folder_id = f.parent_folder_id.as_deref().map(&mut remap);
            self.put(&f)?;
        }
        for mut r in requests {
            r.id = remap(&r.id);
            r.workspace_id = ws_id.clone();
            r.collection_id = r.collection_id.as_deref().map(&mut remap);
            r.folder_id = r.folder_id.as_deref().map(&mut remap);
            r.run_first = r.run_first.as_deref().map(&mut remap);
            self.put(&r)?;
        }
        for mut env in environments {
            env.id = remap(&env.id);
            env.workspace_id = ws_id.clone();
            self.put(&env)?;
        }
        for mut h in history {
            h.id = remap(&h.id);
            h.workspace_id = ws_id.clone();
            h.request_id = h.request_id.as_deref().map(&mut remap);
            h.snapshot.request_id = h.request_id.clone();
            h.snapshot.workspace_id = ws_id.clone();
            h.environment_id = h.environment_id.as_deref().map(&mut remap);
            self.put(&h)?;
        }
        tx.commit()?;
        Ok(ws_id)
    }

    pub fn export_workspace(&self, workspace_id: &str) -> Result<Option<WorkspaceExport>> {
        let Some(workspace) = self.get::<Workspace>(workspace_id)? else { return Ok(None) };
        let data = self.load(workspace)?;
        Ok(Some(WorkspaceExport {
            schema: "reqlo.workspace".into(),
            version: SCHEMA_VERSION,
            exported_at: now_ms(),
            history: self.history(workspace_id, HISTORY_LIMIT)?,
            workspace: data.workspace,
            collections: data.collections,
            folders: data.folders,
            requests: data.requests,
            environments: data.environments,
        }))
    }

    pub fn export_collection(&self, data: &WorkspaceData, collection_id: &str) -> Option<CollectionExport> {
        let collection = data.collections.iter().find(|c| c.id == collection_id)?.clone();
        Some(CollectionExport {
            schema: "reqlo.collection".into(),
            version: SCHEMA_VERSION,
            exported_at: now_ms(),
            folders: data.folders.iter().filter(|f| f.collection_id == collection_id).cloned().collect(),
            requests: data
                .requests
                .iter()
                .filter(|r| r.collection_id.as_deref() == Some(collection_id))
                .cloned()
                .collect(),
            collection,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_are_kept_newest_first_up_to_the_limit() {
        use reqlo_core::runner::{RecordRow, Result as RunResult};
        let store = Store::open_in_memory().unwrap();
        for n in 0..RECORD_LIMIT + 3 {
            let row = |passed| RecordRow { result: Some(RunResult::default()), passed, ..RecordRow::default() };
            let record = Record {
                id: format!("r{n}"),
                workspace_id: "w".into(),
                label: format!("Run {n}"),
                finished_at: n as i64,
                rows: vec![row(true), row(true), row(false), RecordRow::default()],
                ..Record::default()
            };
            store.add_run(&record).unwrap();
        }
        let runs = store.runs("w").unwrap();
        assert_eq!(runs.len(), RECORD_LIMIT);
        let last = RECORD_LIMIT + 2;
        assert_eq!(
            runs[0],
            RunSummary {
                id: format!("r{last}"),
                label: format!("Run {last}"),
                finished_at: last as i64,
                passed: 2,
                failed: 1
            }
        );
        assert!(store.get::<Record>("r0").unwrap().is_none());
        assert_eq!(store.get::<Record>(&format!("r{last}")).unwrap().unwrap().counts(), (2, 1));
        assert!(store.runs("other").unwrap().is_empty());

        let latest = store.get::<Record>(&format!("r{last}")).unwrap().unwrap();
        let before = store.run_before(&latest).unwrap().unwrap();
        assert_eq!(before.id, format!("r{}", last - 1));
        let other = Record { target_id: "elsewhere".into(), ..latest.clone() };
        assert!(store.run_before(&other).unwrap().is_none());
    }

    fn sample() -> (Workspace, Collection, Folder, ApiRequest) {
        let ws = Workspace { name: "Team".into(), ..Workspace::default() };
        let c = Collection { workspace_id: ws.id.clone(), ..Collection::default() };
        let f = Folder { workspace_id: ws.id.clone(), collection_id: c.id.clone(), ..Folder::default() };
        let r = ApiRequest {
            workspace_id: ws.id.clone(),
            collection_id: Some(c.id.clone()),
            folder_id: Some(f.id.clone()),
            url: "https://x.io".into(),
            ..ApiRequest::default()
        };
        (ws, c, f, r)
    }

    #[test]
    fn a_backup_is_the_whole_database_secrets_still_sealed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reqlo.db");
        let store = Store::open(&path).unwrap().with_vault(Vault::memory()).unwrap();
        let (mut ws, c, _, r) = sample();
        ws.globals.push(reqlo_core::model::Kv { secret: Some(true), ..reqlo_core::model::Kv::new("token", "hunter2") });
        store.put(&ws).unwrap();
        store.put(&c).unwrap();
        store.put(&r).unwrap();
        let copy = dir.path().join("backups").join("reqlo-2026-12-30.db");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        // Taken while `store` still has the database open.
        Store::backup_file(&store.path().unwrap(), &copy).unwrap();
        assert!(!std::fs::read(&copy).unwrap().windows(7).any(|w| w == b"hunter2"));
        store.put(&ApiRequest { name: "after".into(), ..r.clone() }).unwrap();
        let backup = store.open_backup(&copy).unwrap();
        let export = backup.export_workspace(&ws.id).unwrap().unwrap();
        assert_eq!(export.workspace.globals, ws.globals);
        assert_eq!(export.requests, vec![r]);
        assert!(Store::backup_file(&path, &copy).is_err(), "an existing file isn't overwritten");
        assert!(store.open_backup(&dir.path().join("none.db")).is_err());
    }

    #[test]
    fn persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("reqlo.db");
        let (ws, c, f, r) = sample();
        {
            let store = Store::open(&path).unwrap();
            store.put(&ws).unwrap();
            store.put(&c).unwrap();
            store.put(&f).unwrap();
            store.put(&r).unwrap();
            store.set_setting("activeEnvironment", Some("e1")).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let data = store.load(store.ensure_workspace().unwrap()).unwrap();
        assert_eq!(data.workspace, ws);
        assert_eq!(data.requests, vec![r]);
        assert_eq!(store.setting("activeEnvironment").unwrap().as_deref(), Some("e1"));
    }

    #[test]
    fn encrypts_secrets_at_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reqlo.db");
        let mut ws = Workspace::default();
        ws.globals.push(reqlo_core::model::Kv { secret: Some(true), ..reqlo_core::model::Kv::new("token", "hunter2") });
        {
            // Stored in the clear first, as before there was a keyring.
            let store = Store::open(&path).unwrap();
            store.put(&ws).unwrap();
        }
        let raw = |path: &Path| {
            let conn = Connection::open(path).unwrap();
            conn.query_row("SELECT body FROM docs WHERE kind = 'workspace'", [], |r| r.get::<_, String>(0)).unwrap()
        };
        assert!(raw(&path).contains("hunter2"));
        let store = Store::open(&path).unwrap().with_vault(Vault::memory()).unwrap();
        // The existing value was sealed on open, and reads back whole.
        assert!(!raw(&path).contains("hunter2"));
        assert_eq!(store.get::<Workspace>(&ws.id).unwrap().unwrap(), ws);
        assert_eq!(store.load(ws.clone()).unwrap().workspace, ws);
        drop(store);
        // Without the key, the value comes back empty and is counted.
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get::<Workspace>(&ws.id).unwrap().unwrap().globals[0].value, "");
        assert_eq!(store.unreadable_secrets(), 1);
    }

    #[test]
    fn syncs_a_collection_from_its_folder() {
        use reqlo_core::model::{Auth, AuthType};
        let store = Store::open_in_memory().unwrap();
        let (ws, c, f, mut r) = sample();
        r.auth = Auth { token: Some("hunter2".into()), ..Auth::of(AuthType::Bearer) };
        let other = ApiRequest { id: new_id(), name: "Gone".into(), ..r.clone() };
        for doc in [&r, &other] {
            store.put(doc).unwrap();
        }
        store.put(&ws).unwrap();
        store.put(&c).unwrap();
        store.put(&f).unwrap();
        let data = store.load(ws.clone()).unwrap();
        let mut export = store.export_collection(&data, &c.id).unwrap();
        reqlo_core::redact::Redactor::default().collection_export(&mut export);
        // In the repo: one renamed, one deleted, one added.
        export.requests.retain(|x| x.id == r.id);
        export.requests[0].name = "Renamed".into();
        export.requests.push(ApiRequest { id: new_id(), name: "New".into(), ..export.requests[0].clone() });
        let synced = store.sync_collection(&data, export.clone()).unwrap();
        assert_eq!((synced.added, synced.updated, synced.removed, synced.new_collection), (1, 1, 1, false));
        let data = store.load(ws.clone()).unwrap();
        assert_eq!(data.collections.len(), 1);
        let renamed = data.requests.iter().find(|x| x.id == r.id).unwrap();
        assert_eq!(renamed.name, "Renamed");
        // The token the export left out is still here.
        assert_eq!(renamed.auth.token.as_deref(), Some("hunter2"));
        assert!(!data.requests.iter().any(|x| x.name == "Gone"));
        // Again, unchanged: nothing to do; "New" came with a fresh id, as a
        // file written without one does, and is matched by name.
        export.requests[1].id = new_id();
        let again = store.sync_collection(&data, export.clone()).unwrap();
        assert_eq!((again.added, again.updated, again.removed), (0, 0, 0));
        // Into another workspace: a new collection that keeps its ids.
        let ws2 = Workspace::default();
        store.put(&ws2).unwrap();
        let data2 = store.load(ws2.clone()).unwrap();
        let fresh = store.sync_collection(&data2, export).unwrap();
        assert!(fresh.new_collection);
        // Its ids are taken by the first workspace, so it got new ones.
        assert_eq!(store.load(ws2).unwrap().requests.len(), 2);
        assert_eq!(store.load(ws).unwrap().requests.len(), 2);
    }

    #[test]
    fn deletes_a_workspace_and_resets_everything() {
        let store = Store::open_in_memory().unwrap();
        let (ws, c, f, r) = sample();
        store.put(&ws).unwrap();
        store.put(&c).unwrap();
        store.put(&f).unwrap();
        store.put(&r).unwrap();
        let other = Workspace { name: "Other".into(), ..Workspace::default() };
        store.put(&other).unwrap();
        store.set_setting(&format!("tabs:{}", ws.id), Some("x")).unwrap();
        store.set_setting(&format!("tabs:{}", other.id), Some("y")).unwrap();
        store.set_setting("theme", Some("dark")).unwrap();

        store.delete_workspace(&ws.id).unwrap();
        assert_eq!(store.workspaces().unwrap(), vec![other.clone()]);
        assert!(store.get::<ApiRequest>(&r.id).unwrap().is_none());
        assert!(store.setting(&format!("tabs:{}", ws.id)).unwrap().is_none());
        assert_eq!(store.setting(&format!("tabs:{}", other.id)).unwrap().as_deref(), Some("y"));

        store.reset(&["theme"]).unwrap();
        assert!(store.workspaces().unwrap().is_empty());
        assert!(store.setting(&format!("tabs:{}", other.id)).unwrap().is_none());
        assert_eq!(store.setting("theme").unwrap().as_deref(), Some("dark"));
    }

    #[test]
    fn orders_by_position_and_deletes_folders_deeply() {
        let store = Store::open_in_memory().unwrap();
        let (ws, c, f, r) = sample();
        let child = Folder { parent_folder_id: Some(f.id.clone()), position: 1.0, ..f.clone() };
        let child = Folder { id: new_id(), ..child };
        let deep = ApiRequest { id: new_id(), folder_id: Some(child.id.clone()), position: -1.0, ..r.clone() };
        let loose = ApiRequest { id: new_id(), folder_id: None, position: 5.0, ..r.clone() };
        for d in [&r, &deep, &loose] {
            store.put(d).unwrap();
        }
        store.put(&ws).unwrap();
        store.put(&c).unwrap();
        store.put(&f).unwrap();
        store.put(&child).unwrap();
        let data = store.load(ws.clone()).unwrap();
        assert_eq!(data.requests.iter().map(|r| &r.id).collect::<Vec<_>>(), [&deep.id, &r.id, &loose.id]);
        store.delete_folder(&data, &f.id).unwrap();
        let data = store.load(ws).unwrap();
        assert!(data.folders.is_empty());
        assert_eq!(data.requests, vec![loose]);
    }

    #[test]
    fn imports_under_fresh_ids_and_keeps_links() {
        let store = Store::open_in_memory().unwrap();
        let (ws, c, f, r) = sample();
        let export = WorkspaceExport {
            schema: "reqlo.workspace".into(),
            version: SCHEMA_VERSION,
            exported_at: 0,
            workspace: ws.clone(),
            collections: vec![c.clone()],
            folders: vec![f.clone()],
            requests: vec![r.clone()],
            environments: vec![Environment { workspace_id: ws.id.clone(), ..Environment::default() }],
            history: vec![],
        };
        let a = store.import(Export::Workspace(export.clone()), "").unwrap();
        let b = store.import(Export::Workspace(export), "").unwrap();
        assert_ne!(a, b);
        assert_eq!(store.workspaces().unwrap().len(), 2);
        let data = store.load(store.get::<Workspace>(&a).unwrap().unwrap()).unwrap();
        let (nc, nf, nr) = (&data.collections[0], &data.folders[0], &data.requests[0]);
        assert_ne!(nc.id, c.id);
        assert_eq!(nf.collection_id, nc.id);
        assert_eq!(nr.folder_id.as_ref(), Some(&nf.id));
        assert_eq!(nr.collection_id.as_ref(), Some(&nc.id));
        assert_eq!(data.environments.len(), 1);

        let col = store.export_collection(&data, &nc.id).unwrap();
        store.import(Export::Collection(col), &a).unwrap();
        let data = store.load(data.workspace).unwrap();
        assert_eq!(data.collections.len(), 2);
        assert_eq!(data.collections[1].position, 1.0);
    }

    #[test]
    fn trims_history_but_keeps_pinned() {
        let store = Store::open_in_memory().unwrap();
        let pinned =
            HistoryEntry { id: new_id(), workspace_id: "w".into(), executed_at: 0, pinned: true, ..Default::default() };
        store.add_history(&pinned).unwrap();
        for i in 1..=HISTORY_LIMIT as i64 + 3 {
            store
                .add_history(&HistoryEntry {
                    id: new_id(),
                    workspace_id: "w".into(),
                    executed_at: i,
                    ..Default::default()
                })
                .unwrap();
        }
        let all = store.history("w", usize::MAX).unwrap();
        assert_eq!(all.len(), HISTORY_LIMIT + 1);
        assert_eq!(all[0].executed_at, HISTORY_LIMIT as i64 + 3);
        assert!(all.iter().any(|h| h.pinned));
    }
}
