use std::path::{Path, PathBuf};

use agent_adapter::{Event, OpenSession, Outcome};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub struct Store(Connection);

pub fn id() -> String {
    Uuid::new_v4().to_string()
}

impl Store {
    pub fn new(db: Connection) -> Result<Self> {
        db.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY, path TEXT UNIQUE NOT NULL, name TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY, project TEXT NOT NULL REFERENCES projects(id),
                adapter TEXT NOT NULL, remote TEXT, model TEXT, title TEXT NOT NULL,
                archived INTEGER NOT NULL DEFAULT 0, updated INTEGER DEFAULT (unixepoch())
            );
            CREATE TABLE IF NOT EXISTS messages (
                session TEXT NOT NULL REFERENCES sessions(id), item TEXT NOT NULL,
                kind TEXT NOT NULL, title TEXT NOT NULL DEFAULT '', text TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT '', can_allow INTEGER DEFAULT 0,
                created INTEGER DEFAULT (unixepoch()), PRIMARY KEY(session,item)
            );
            CREATE INDEX IF NOT EXISTS pending_requests ON messages(session)
                WHERE kind='permission' AND status='pending';
            UPDATE messages SET status='expired' WHERE kind='permission' AND status='pending';
        ",
        )?;
        Ok(Self(db))
    }

    pub fn latest_project(&self) -> Result<Option<String>> {
        Ok(self.0.query_row(
            "SELECT id FROM projects ORDER BY (SELECT max(updated) FROM sessions WHERE project=projects.id) DESC, rowid DESC LIMIT 1",
            [], |r|r.get(0)).optional()?)
    }

    pub fn project(&self, path: &Path) -> Result<String> {
        let path = path.canonicalize().context("项目目录不存在")?;
        ensure!(path.is_dir(), "请选择文件夹");
        let path = path.to_str().context("项目路径不是 UTF-8")?;
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path);
        self.0.execute(
            "INSERT OR IGNORE INTO projects VALUES(?,?,?)",
            params![id(), path, name],
        )?;
        Ok(self
            .0
            .query_row("SELECT id FROM projects WHERE path=?", [path], |r| r.get(0))?)
    }

    pub fn path(&self, project: &str) -> Result<PathBuf> {
        let path: String =
            self.0
                .query_row("SELECT path FROM projects WHERE id=?", [project], |r| {
                    r.get(0)
                })?;
        Ok(path.into())
    }

    pub fn create(&self, project: &str, adapter: &str, model: Option<&str>) -> Result<String> {
        let sid = id();
        self.0.execute(
            "INSERT INTO sessions(id,project,adapter,model,title) VALUES(?,?,?,?,'新会话')",
            params![sid, project, adapter, model],
        )?;
        Ok(sid)
    }

    pub fn session(&self, sid: &str) -> Result<(String, OpenSession)> {
        let query = "SELECT s.adapter,p.path,s.remote,s.model FROM sessions s
                     JOIN projects p ON p.id=s.project WHERE s.id=? AND s.archived=0";
        Ok(self.0.query_row(query, [sid], |r| {
            let opts = OpenSession {
                cwd: PathBuf::from(r.get::<_, String>(1)?),
                resume: r.get(2)?,
                model: r.get(3)?,
            };
            Ok((r.get(0)?, opts))
        })?)
    }

    pub fn archive(&self, sid: &str, archived: bool) -> Result<()> {
        ensure!(
            self.0.execute(
                "UPDATE sessions SET archived=? WHERE id=?",
                params![archived, sid]
            )? == 1,
            "未知会话"
        );
        Ok(())
    }

    pub fn remote(&self, sid: &str, remote: &str) -> Result<()> {
        self.0.execute(
            "UPDATE sessions SET remote=? WHERE id=?",
            params![remote, sid],
        )?;
        Ok(())
    }

    pub fn begin(&mut self, sid: &str, prompt: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        let title: String = prompt
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(48)
            .collect();
        tx.execute(
            "UPDATE sessions SET title=CASE WHEN NOT EXISTS(SELECT 1 FROM messages WHERE session=?)
            THEN ? ELSE title END, updated=unixepoch() WHERE id=?",
            params![sid, title, sid],
        )?;
        tx.execute(
            "INSERT INTO messages(session,item,kind,text) VALUES(?,?,'user',?)",
            params![sid, id(), prompt],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn event(&self, sid: &str, turn: &str, event: Event) -> Result<()> {
        match event {
            Event::Text {
                item,
                text,
                replace,
            } => {
                self.0.execute("INSERT INTO messages(session,item,kind,text) VALUES(?,?,'assistant',?)
                    ON CONFLICT(session,item) DO UPDATE SET text=CASE WHEN ? THEN excluded.text ELSE text || excluded.text END",
                    params![sid,format!("{turn}:text:{item}"),text,replace])?;
            }
            Event::Activity {
                item,
                title,
                detail,
                status,
            } => {
                self.0.execute("INSERT INTO messages(session,item,kind,title,text,status) VALUES(?,?,'tool',?,?,?)
                    ON CONFLICT(session,item) DO UPDATE SET title=coalesce(nullif(excluded.title,''),title),
                    text=coalesce(nullif(excluded.text,''),text), status=coalesce(nullif(excluded.status,''),status)",
                    params![sid,format!("{turn}:tool:{item}"),title,detail.chars().take(32000).collect::<String>(),status])?;
            }
            Event::Permission {
                request,
                title,
                detail,
                can_allow,
            } => {
                self.0.execute("INSERT INTO messages(session,item,kind,title,text,status,can_allow) VALUES(?,?,'permission',?,?,'pending',?)",params![sid,request,title,detail,can_allow])?;
            }
        }
        Ok(())
    }

    pub fn decide(&self, sid: &str, request: &str, allow: bool) -> Result<()> {
        let changed = self.0.execute("UPDATE messages SET status=? WHERE session=? AND item=? AND kind='permission' AND status='pending' AND (can_allow OR NOT ?)",
            params![if allow {"allowed"} else {"denied"},sid,request,allow])?;
        ensure!(changed == 1, "审批已处理、已失效或不支持本次授权");
        Ok(())
    }

    pub fn finish(&self, sid: &str, result: &Result<Outcome>) -> Result<()> {
        self.0.execute("UPDATE messages SET status='expired' WHERE session=? AND kind='permission' AND status='pending'", [sid])?;
        let (kind, text) = match result {
            Ok(Outcome::Completed) => return Ok(()),
            Ok(Outcome::Cancelled) => ("info", "本轮已停止".to_owned()),
            Err(err) => ("error", format!("{err:#}")),
        };
        self.0.execute(
            "INSERT INTO messages(session,item,kind,text) VALUES(?,?,?,?)",
            params![sid, id(), kind, text],
        )?;
        Ok(())
    }

    pub fn snapshot(&self, sid: Option<&str>, running: impl Fn(&str) -> bool) -> Result<Value> {
        let mut projects = self
            .0
            .prepare("SELECT id, path, name FROM projects ORDER BY rowid")?;
        let projects = projects
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "path": r.get::<_, String>(1)?,
                    "name": r.get::<_, String>(2)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut sessions = self.0.prepare(
            "SELECT id, project, adapter, model, title, updated, archived,
                EXISTS(SELECT 1 FROM messages WHERE session=sessions.id
                       AND kind='permission' AND status='pending')
             FROM sessions ORDER BY updated DESC, rowid DESC",
        )?;
        let sessions = sessions
            .query_map([], |r| {
                let id: String = r.get(0)?;
                Ok(json!({
                    "id": id,
                    "project": r.get::<_, String>(1)?,
                    "adapter": r.get::<_, String>(2)?,
                    "model": r.get::<_, Option<String>>(3)?,
                    "title": r.get::<_, String>(4)?,
                    "updated": r.get::<_, i64>(5)?,
                    "archived": r.get::<_, bool>(6)?,
                    "waiting": r.get::<_, bool>(7)?,
                    "running": running(&id),
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut messages = self.0.prepare(
            "SELECT item, kind, title, text, status, created, can_allow
             FROM messages WHERE session=? ORDER BY rowid",
        )?;
        let messages = messages
            .query_map([sid], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "kind": r.get::<_, String>(1)?,
                    "title": r.get::<_, String>(2)?,
                    "text": r.get::<_, String>(3)?,
                    "status": r.get::<_, String>(4)?,
                    "created": r.get::<_, i64>(5)?,
                    "can_allow": r.get::<_, bool>(6)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"projects":projects,"sessions":sessions,"messages":messages}))
    }
}
