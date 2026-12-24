mod requests;
mod runs;
mod teams;
pub(crate) use requests::Admission;
use std::path::{Path, PathBuf};

use crate::domain::{Engine, Inference, Model, Profile, Thread, Turn, Workspace};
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
            CREATE TABLE IF NOT EXISTS desktop_settings (
                id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS session_profiles (
                session TEXT PRIMARY KEY REFERENCES sessions(id), body TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS attachments (
                session TEXT NOT NULL, item TEXT NOT NULL, refs TEXT NOT NULL, outputs TEXT NOT NULL,
                PRIMARY KEY(session,item), FOREIGN KEY(session,item) REFERENCES messages(session,item)
            );
            CREATE INDEX IF NOT EXISTS pending_requests ON messages(session)
                WHERE kind='permission' AND status='pending';
        ",
        )?;
        let store = Self(db);
        store.init_requests()?;
        store.init_runs()?;
        store.init_teams()?;
        Ok(store)
    }

    pub fn projects(&self) -> Result<Vec<PathBuf>> {
        let mut stmt = self
            .0
            .prepare("SELECT path FROM projects ORDER BY rowid DESC")?;
        Ok(stmt
            .query_map([], |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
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
        self.launch(project, adapter, model, id())
    }

    pub(crate) fn launch(
        &self,
        project: &str,
        adapter: &str,
        model: Option<&str>,
        sid: String,
    ) -> Result<String> {
        crate::scheduler::validate_id(&sid)?;
        let created=self.0.execute(
            "INSERT INTO sessions(id,project,adapter,model,title) VALUES(?,?,?,?,'新会话') ON CONFLICT(id) DO NOTHING",
            params![sid, project, adapter, model],
        )?;
        if created == 0 {
            let matches: bool = self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND project=? AND adapter=?
                 AND model IS ? AND archived=0 AND NOT EXISTS(
                     SELECT 1 FROM session_profiles WHERE session=sessions.id
                 ))",
                params![sid, project, adapter, model],
                |r| r.get(0),
            )?;
            ensure!(matches, "会话 ID 已绑定到其他配置或已归档");
        }
        Ok(sid)
    }

    pub fn session(&self, sid: &str) -> Result<(String, OpenSession)> {
        let query = "SELECT s.adapter,p.path,s.remote,s.model FROM sessions s
                     JOIN projects p ON p.id=s.project WHERE s.id=? AND s.archived=0";
        Ok(self.0.query_row(query, [sid], |r| {
            let opts = OpenSession {
                cwd: PathBuf::from(r.get::<_, String>(1)?),
                resume: r.get(2)?,
                provider: None,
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

    pub fn begin(&mut self, sid: &str, prompt: &str, refs: &[String]) -> Result<String> {
        let item = id();
        self.begin_request(sid, &item, prompt, refs, Admission::Direct)?;
        Ok(item)
    }

    pub(crate) fn begin_request(
        &mut self,
        sid: &str,
        item: &str,
        prompt: &str,
        refs: &[String],
        source: Admission,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        Self::admit_running(&tx, sid, item, source)?;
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
            params![sid, item, prompt],
        )?;
        if !refs.is_empty() {
            tx.execute(
                "INSERT INTO attachments VALUES(?,?,?,'[]')",
                params![sid, item, serde_json::to_string(refs)?],
            )?;
        }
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
            Event::ActivityDelta { item, detail } => {
                self.0.execute("INSERT INTO messages(session,item,kind,title,text,status)
                    VALUES(?,?,'tool','',?,'inProgress')
                    ON CONFLICT(session,item) DO UPDATE SET text=substr(text || excluded.text,1,32000)
                    WHERE length(text)<32000",
                    params![sid,format!("{turn}:tool:{item}"),detail.chars().take(32000).collect::<String>()])?;
            }
            Event::PermissionResolved { request } => {
                self.0.execute(
                    "UPDATE messages SET status='expired',can_allow=0
                    WHERE session=? AND item=? AND kind='permission' AND status='pending'",
                    params![sid, request],
                )?;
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
        self.finish_request(sid, result)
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
                       AND kind='permission' AND status='pending'),
                (SELECT count(*) FROM task_requests WHERE session=sessions.id AND state IN ('queued','paused')),
                (SELECT id FROM task_requests WHERE session=sessions.id AND state='running')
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
                    "queued": r.get::<_,usize>(8)?,
                    "active_request":r.get::<_,Option<String>>(9)?,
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
        let queue = match sid {
            Some(s) => self.queue(s)?,
            None => vec![],
        };
        Ok(json!({"projects":projects,"sessions":sessions,"messages":messages,"queue":queue}))
    }

    pub fn settings(&self) -> Result<Workspace> {
        let raw: Option<String> = self
            .0
            .query_row("SELECT body FROM desktop_settings WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        let mut w: Workspace = raw
            .map(|b| serde_json::from_str(&b))
            .transpose()?
            .unwrap_or_default();
        w.validate()?;
        Ok(w)
    }
    pub fn save_settings(&self, w: &Workspace) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO desktop_settings VALUES(1,?)",
            [serde_json::to_string(w)?],
        )?;
        Ok(())
    }
    pub fn create_native(&mut self, project: &str, p: &Profile) -> Result<String> {
        let tx = self.0.transaction()?;
        let sid = id();
        let model = (!p.model.model.is_empty()).then_some(&p.model.model);
        tx.execute(
            "INSERT INTO sessions(id,project,adapter,model,title) VALUES(?,?,?,?,'新会话')",
            params![sid, project, p.model.adapter(), model],
        )?;
        tx.execute(
            "INSERT INTO session_profiles VALUES(?,?)",
            params![sid, serde_json::to_string(p)?],
        )?;
        tx.commit()?;
        Ok(sid)
    }
    pub fn profile(&self, sid: &str) -> Result<Option<Profile>> {
        let raw: Option<String> = self
            .0
            .query_row(
                "SELECT body FROM session_profiles WHERE session=?",
                [sid],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    pub fn set_inference(&mut self, sid: &str, choice: Inference) -> Result<()> {
        let (adapter, _) = self.session(sid)?;
        let mut profile = match self.profile(sid)? {
            Some(profile) => profile,
            None if adapter == "codex" => Profile {
                model: Model {
                    writable: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            None => anyhow::bail!("该会话由外部引擎管理"),
        };
        ensure!(profile.model.adapter() == adapter, "会话配置与引擎不匹配");
        profile.model.apply_inference(choice)?;
        let tx = self.0.transaction()?;
        let model = (!profile.model.model.is_empty()).then_some(&profile.model.model);
        tx.execute(
            "UPDATE sessions SET model=? WHERE id=? AND archived=0",
            params![model, sid],
        )?;
        tx.execute(
            "INSERT INTO session_profiles(session,body) VALUES(?,?)
             ON CONFLICT(session) DO UPDATE SET body=excluded.body",
            params![sid, serde_json::to_string(&profile)?],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn add_outputs(&self, sid: &str, item: &str, paths: &[String]) -> Result<()> {
        for path in paths {
            self.0.execute(
                "INSERT INTO attachments VALUES(?,?,'[]',json_array(?))
                ON CONFLICT(session,item) DO UPDATE SET outputs=json_insert(outputs,'$[#]',?)
                WHERE NOT EXISTS(SELECT 1 FROM json_each(outputs) WHERE value=?)",
                params![sid, item, path, path, path],
            )?;
        }
        Ok(())
    }
    // Session and message IDs are the same across the web and native views.
    pub fn threads(
        &self,
        selected: Option<&str>,
        running: impl Fn(&str) -> bool,
    ) -> Result<Vec<Thread>> {
        let mut rows=self.0.prepare("SELECT s.id,s.title,p.path,s.archived,s.adapter,s.model,f.body,
            EXISTS(SELECT 1 FROM messages WHERE session=s.id AND kind='permission' AND status='pending'),coalesce(s.updated,0),
            (SELECT count(*) FROM task_requests WHERE session=s.id AND state IN ('queued','paused')),
            EXISTS(SELECT 1 FROM task_requests t JOIN run_attempts a ON a.request=t.id
                JOIN teams g ON g.run=a.run WHERE t.session=s.id AND g.leader<>s.id)
                AND NOT EXISTS(SELECT 1 FROM task_requests t LEFT JOIN run_attempts a ON a.request=t.id
                    WHERE t.session=s.id AND a.request IS NULL)
            FROM sessions s JOIN projects p ON s.project=p.id LEFT JOIN session_profiles f ON f.session=s.id
            ORDER BY s.updated DESC,s.rowid DESC")?;
        let mut sessions = vec![];
        let mut rows = rows.query([])?;
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let profile = if let Some(raw) = r.get::<_, Option<String>>(6)? {
                serde_json::from_str::<Profile>(&raw)?
            } else {
                Profile {
                    bot: 0,
                    model: Model {
                        engine: if r.get::<_, String>(4)? == "acp" {
                            Engine::Acp
                        } else {
                            Engine::Codex
                        },
                        model: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                        writable: true,
                        ..Default::default()
                    },
                }
            };
            let active = running(&id);
            let turns = if Some(id.as_str()) == selected {
                self.turns(&id, active)?
            } else {
                vec![]
            };
            sessions.push(Thread {
                team_member: r.get(10)?,
                queued: r.get(9)?,
                pending: if selected == Some(id.as_str()) {
                    self.queue(&id)?
                } else {
                    vec![]
                },
                updated: r.get(8)?,
                id,
                name: r.get(1)?,
                root: PathBuf::from(r.get::<_, String>(2)?),
                archived: r.get(3)?,
                waiting: r.get(7)?,
                model: profile.model,
                bot: profile.bot,
                running: active,
                turns,
            });
        }
        Ok(sessions)
    }
    pub fn turns(&self, sid: &str, running: bool) -> Result<Vec<Turn>> {
        let mut stmt=self.0.prepare("SELECT m.item,kind,title,text,status,can_allow,a.refs,a.outputs FROM messages m
            LEFT JOIN attachments a ON a.session=m.session AND a.item=m.item WHERE m.session=? ORDER BY m.rowid")?;
        let mut rows = stmt.query([sid])?;
        let mut turns: Vec<Turn> = vec![];
        while let Some(r) = rows.next()? {
            let kind: String = r.get(1)?;
            let text: String = r.get(3)?;
            if kind == "user" {
                let files = |idx: usize| -> Result<Vec<String>> {
                    Ok(r.get::<_, Option<String>>(idx)?
                        .map(|b| serde_json::from_str(&b))
                        .transpose()?
                        .unwrap_or_default())
                };
                turns.push(Turn {
                    id: r.get(0)?,
                    question: text,
                    references: files(6)?,
                    outputs: files(7)?,
                    status: "完成".into(),
                    ..Default::default()
                });
            } else if let Some(t) = turns.last_mut() {
                match kind.as_str(){
                    "assistant"=>{if !t.answer.is_empty(){t.answer.push_str("\n\n");}t.answer.push_str(&text)},
                    "error"|"info"=>t.status=text,
                    _=>t.events.push(json!({"id":r.get::<_,String>(0)?,"kind":kind,"title":r.get::<_,String>(2)?,"text":text,"status":r.get::<_,String>(4)?,"can_allow":r.get::<_,bool>(5)?}))
                }
            }
        }
        if running && let Some(t) = turns.last_mut() {
            t.status = "执行中".into();
        }
        Ok(turns)
    }
    pub fn history(&self, sid: &str) -> Result<Vec<Value>> {
        let mut stmt=self.0.prepare("SELECT kind,text FROM messages WHERE session=? AND kind IN ('user','assistant') ORDER BY rowid DESC LIMIT 16")?;
        let mut messages = stmt
            .query_map([sid], |r| {
                Ok(json!({"role":r.get::<_,String>(0)?,"content":r.get::<_,String>(1)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        messages.reverse();
        Ok(messages)
    }
}
