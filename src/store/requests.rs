//! Durable task receipts. A running request's ID is the associated user message ID.
use super::{Store, id};
use crate::scheduler::{Activity, MAX_PENDING, Pending, Receipt, State, Task};
use agent_adapter::Outcome;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::json;

pub(crate) enum Admission {
    Direct,
    Run {
        run: String,
        attempt: String,
        context: String,
    },
    Team {
        run: String,
        attempt: String,
        context: String,
        writable: bool,
    },
    Composed,
    Queued,
}

impl Store {
    pub(super) fn init_requests(&self) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute_batch("
            CREATE TABLE IF NOT EXISTS task_requests(
                id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id),
                state TEXT NOT NULL CHECK(state IN ('queued','running','paused','completed','failed','cancelled','interrupted')),
                body TEXT, composed INTEGER NOT NULL, queued INTEGER NOT NULL,
                error TEXT
            );
            CREATE UNIQUE INDEX IF NOT EXISTS active_request ON task_requests(session) WHERE state='running';
            CREATE INDEX IF NOT EXISTS session_queue ON task_requests(session,state);
            UPDATE messages SET status='expired',can_allow=0 WHERE kind='permission' AND status='pending';
            INSERT INTO messages(session,item,kind,text)
                SELECT session,'interrupted:'||id,'info','上次运行已中断，请确认结果后重新发送'
                FROM task_requests WHERE state='running';
            UPDATE task_requests SET state='interrupted',error='上次运行已中断' WHERE state='running';
            UPDATE task_requests SET state='paused',error='应用已重启，请确认后继续' WHERE state='queued';
        ")?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn replay(&self, sid: &str, key: &str, text: &str) -> Result<Option<Receipt>> {
        let old = self
            .0
            .query_row(
                "SELECT r.session,coalesce(r.body,m.text),r.queued,r.composed
            FROM task_requests r LEFT JOIN messages m ON m.session=r.session AND m.item=r.id
            WHERE r.id=?",
                [key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((session, body, queued, composed)) = old else {
            return Ok(None);
        };
        ensure!(
            session == sid && text == body && !composed,
            "请求 ID 已绑定到其他任务"
        );
        Ok(Some(Receipt::new(sid, key.into(), queued)))
    }

    pub(crate) fn enqueue(&self, sid: &str, key: &str, text: &str, composed: bool) -> Result<()> {
        let count: i64 = self.0.query_row(
            "SELECT count(*) FROM task_requests WHERE session=? AND state IN ('queued','paused')",
            [sid],
            |r| r.get(0),
        )?;
        ensure!(count < MAX_PENDING as i64, "排队任务已达上限 {MAX_PENDING}");
        self.0.execute(
            "INSERT INTO task_requests(id,session,state,body,composed,queued)
            VALUES(?,?,'queued',?,?,1)",
            params![key, sid, text, composed],
        )?;
        Ok(())
    }

    pub(super) fn admit_running(
        tx: &Transaction<'_>,
        sid: &str,
        key: &str,
        source: Admission,
    ) -> Result<()> {
        if matches!(source, Admission::Queued) {
            let changed = tx.execute(
                "UPDATE task_requests SET state='running',body=NULL,error=NULL
                WHERE session=? AND id=? AND state IN ('queued','paused')",
                params![sid, key],
            )?;
            ensure!(changed == 1, "排队任务已失效");
            tx.execute("UPDATE task_requests SET state='queued',error=NULL WHERE session=? AND state='paused'",[sid])?;
        } else {
            tx.execute("INSERT INTO task_requests(id,session,state,composed,queued) VALUES(?,?,'running',?,0)",params![key,sid,matches!(source,Admission::Composed)])?;
            if let Admission::Run { attempt, .. } | Admission::Team { attempt, .. } = source {
                ensure!(tx.execute(
                    "UPDATE run_attempts SET request=? WHERE id=? AND request IS NULL AND error IS NULL",
                    params![key,attempt],
                )? == 1, "步骤已派发");
            }
        }
        Ok(())
    }

    pub(super) fn finish_request(&self, sid: &str, result: &Result<Outcome>) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        let (state, reason) = match result {
            Ok(Outcome::Completed) => ("completed", None),
            Ok(Outcome::Cancelled) => ("cancelled", Some("本轮已停止".to_owned())),
            Err(e) => ("failed", Some(format!("{e:#}"))),
        };
        tx.execute("UPDATE messages SET status='expired',can_allow=0 WHERE session=? AND kind='permission' AND status='pending'", [sid])?;
        let key: String = tx.query_row(
            "UPDATE task_requests SET state=?,error=? WHERE session=? AND state='running' RETURNING id",
            params![state, reason, sid],
            |row| row.get(0),
        ).optional()?.context("任务已结束或不存在")?;
        if state == "completed" {
            self.check_team_result(sid, &key)?;
        }
        if let Some(text) = reason {
            let kind = if state == "failed" { "error" } else { "info" };
            tx.execute(
                "INSERT INTO messages(session,item,kind,text) VALUES(?,?,?,?)",
                params![sid, id(), kind, text],
            )?;
            tx.execute("UPDATE task_requests SET state='paused',error='上一轮未完成，请确认后继续' WHERE session=? AND state='queued'",[sid])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn pause_queue(&self, sid: &str, error: &str) -> Result<()> {
        self.0.execute(
            "UPDATE task_requests SET state='paused',error=? WHERE session=? AND state='queued'",
            params![error, sid],
        )?;
        Ok(())
    }

    pub(crate) fn queue(&self, sid: &str) -> Result<Vec<Pending>> {
        let mut stmt = self.0.prepare(
            "SELECT id,body,state,composed,error FROM task_requests
            WHERE session=? AND state IN ('queued','paused') ORDER BY rowid",
        )?;
        Ok(stmt
            .query_map([sid], |r| {
                Ok(Pending {
                    request_id: r.get(0)?,
                    text: r.get(1)?,
                    paused: r.get::<_, String>(2)? == "paused",
                    composed: r.get(3)?,
                    reason: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn has_queue(&self, sid: &str) -> Result<bool> {
        Ok(self.0.query_row("SELECT EXISTS(SELECT 1 FROM task_requests WHERE session=? AND state IN ('queued','paused'))",[sid], |r|r.get(0))?)
    }

    pub(crate) fn cancel_queued(&self, sid: &str, key: &str) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE task_requests SET state='cancelled',error='已移出队列'
            WHERE session=? AND id=? AND state IN ('queued','paused')",
            params![sid, key],
        )?;
        ensure!(changed == 1, "任务已开始、已结束或不属于该会话");
        Ok(())
    }

    pub(crate) fn task_state(&self, sid: &str, key: &str) -> Result<State> {
        let state: String = self
            .0
            .query_row(
                "SELECT CASE WHEN state='running' AND EXISTS(
                SELECT 1 FROM messages WHERE session=?1 AND kind='permission' AND status='pending'
            ) THEN 'waiting' ELSE state END FROM task_requests WHERE session=?1 AND id=?2",
                params![sid, key],
                |r| r.get(0),
            )
            .optional()?
            .context("任务不存在或不属于该会话")?;
        Ok(match state.as_str() {
            "queued" => State::Queued,
            "paused" => State::Paused,
            "running" => State::Running,
            "waiting" => State::Waiting,
            "completed" => State::Completed,
            "failed" => State::Failed,
            "cancelled" => State::Cancelled,
            "interrupted" => State::Interrupted,
            _ => bail!("未知任务状态"),
        })
    }

    pub(crate) fn task(&self, sid: &str, key: &str) -> Result<Task> {
        let state = self.task_state(sid, key)?;
        let (text, error, outputs): (String, Option<String>, Option<String>) = self.0.query_row(
            "SELECT coalesce(r.body,m.text),r.error,a.outputs FROM task_requests r
             LEFT JOIN messages m ON m.session=r.session AND m.item=r.id
             LEFT JOIN attachments a ON a.session=r.session AND a.item=r.id
             WHERE r.session=? AND r.id=?",
            params![sid, key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut answers=self.0.prepare("SELECT text FROM messages WHERE session=? AND kind='assistant' AND item GLOB ? ORDER BY rowid")?;
        let parts = answers
            .query_map(params![sid, format!("{key}:text:*")], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // Item boundaries come from the adapter. Paragraphs within an item are data.
        let answer = parts.join("\n\n");
        let last_start = answer.len() - parts.last().map_or(0, String::len);
        let activity = self
            .0
            .query_row(
                "SELECT substr(title,1,256),substr(text,-1024),substr(status,1,64)
             FROM messages WHERE session=? AND kind='tool' AND item GLOB ?
             ORDER BY rowid DESC LIMIT 1",
                params![sid, format!("{key}:tool:*")],
                |r| {
                    Ok(Activity {
                        title: r.get(0)?,
                        detail: r.get(1)?,
                        status: r.get(2)?,
                    })
                },
            )
            .optional()?;
        let mut approvals = vec![];
        if state == State::Waiting {
            let mut stmt=self.0.prepare("SELECT item,title,text,can_allow FROM messages WHERE session=? AND kind='permission' AND status='pending' ORDER BY rowid")?;
            approvals = stmt
                .query_map([sid], |r| {
                    Ok(
                        json!({"id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,
                "detail":r.get::<_,String>(2)?,"can_allow":r.get::<_,bool>(3)?}),
                    )
                })?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(Task {
            session: sid.into(),
            request_id: key.into(),
            state,
            text,
            answer,
            last_start,
            activity,
            error,
            approvals,
            outputs: outputs
                .map(|s| serde_json::from_str(&s))
                .transpose()?
                .unwrap_or_default(),
        })
    }
}
