//! Project thread retrieval for the coordinator. Both rankings read the
//! same live view under one lock, including after moves and rewinds.
use super::{Store, vectors::to_blob};
use rusqlite::params;
use std::collections::HashMap;

#[derive(Debug, serde::Serialize)]
pub(crate) struct Passage {
    thread_id: String,
    item_id: String,
    title: String,
    message_id: String,
    role: String,
    created_at: String,
    excerpt: String,
}

impl Store {
    pub(crate) fn thread_search(
        &self,
        project: &str,
        thread: Option<&str>,
        query: &str,
        vector: Option<&[f32]>,
        limit: usize,
    ) -> anyhow::Result<Vec<Passage>> {
        // Quote tokens individually. A query is never an FTS expression.
        let terms = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .take(16)
            .map(|w| format!("\"{w}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        anyhow::ensure!(!terms.is_empty(), "include a search term");
        let conn = self.conn();
        let mut hits = HashMap::<i64, (f64, Passage)>::new();
        let candidates = limit * 4;
        let mut rank = |sql: &str, needle: &dyn rusqlite::ToSql| -> anyhow::Result<()> {
            let mut stmt = conn.prepare(sql)?;
            let mut rows = stmt.query(params![project, thread, needle, candidates])?;
            let mut position = 0;
            while let Some(r) = rows.next()? {
                let hit = hits.entry(r.get(0)?).or_insert((
                    0.,
                    Passage {
                        thread_id: r.get(1)?,
                        item_id: r.get(2)?,
                        title: r.get(3)?,
                        message_id: r.get(4)?,
                        role: r.get(5)?,
                        created_at: r.get(6)?,
                        excerpt: crate::e2e::redact(&r.get::<_, String>(7)?)
                            .chars()
                            .take(600)
                            .collect(),
                    },
                ));
                hit.0 += 1. / (60 + position) as f64;
                position += 1;
            }
            Ok(())
        };
        rank(
            "SELECT p.id,p.thread_id,p.item_id,p.title,p.uid,p.role,p.created_at,
                     snippet(thread_fts,0,'','','…',52)
              FROM thread_fts JOIN thread_passages p ON p.id=thread_fts.rowid
              WHERE p.project_id=?1 AND (?2 IS NULL OR p.thread_id=?2) AND thread_fts MATCH ?3
              ORDER BY rank, p.id DESC LIMIT ?4",
            &terms,
        )?;
        if let Some(v) = vector {
            rank(
                "SELECT p.id,p.thread_id,p.item_id,p.title,p.uid,p.role,p.created_at,
                         substr(p.content,1,600),vec_distance_cosine(e.embedding,?3) AS distance
                  FROM thread_passages p JOIN thread_embeddings e ON e.message_id=p.id
                  WHERE p.project_id=?1 AND (?2 IS NULL OR p.thread_id=?2)
                    AND length(e.embedding)=length(?3) AND distance < 0.65
                  ORDER BY distance, p.id DESC LIMIT ?4",
                &to_blob(v),
            )?;
        }
        let mut ranked: Vec<_> = hits.into_iter().collect();
        ranked.sort_by(|(a, (x, _)), (b, (y, _))| y.total_cmp(x).then(b.cmp(a)));
        Ok(ranked
            .into_iter()
            .take(limit)
            .map(|(_, (_, p))| p)
            .collect())
    }

    /// A coordinator sees the project. Ordinary chats see only their own
    /// task and its follow-ups, including tasks without a project.
    pub(crate) fn thread_list(
        &self,
        project: Option<&str>,
        parent: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<serde_json::Value>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT s.id,i.id,i.title,s.status,s.updated_at,s.agent,i.state
             FROM sessions s JOIN items i ON i.id=s.item_id
             WHERE s.key IS NULL AND i.project_id IS ?1
             AND ((?2 IS NULL AND ?1 IS NOT NULL) OR i.id=?2 OR EXISTS
                 (SELECT 1 FROM item_links WHERE src=i.id AND dst=?2 AND kind='followup'))
             ORDER BY s.updated_at DESC LIMIT ?3",
        )?;
        Ok(stmt
            .query_map(params![project, parent, limit], |r| {
                let col = |i| r.get::<_, String>(i);
                Ok(
                    serde_json::json!({"thread_id":col(0)?, "item_id":col(1)?, "title":col(2)?,
                "status":col(3)?, "updated_at":col(4)?, "agent":col(5)?, "task_state":col(6)?}),
                )
            })?
            .collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AgentKind, IncomingEvent};
    use chrono::Utc;
    use serde_json::Value;

    #[test]
    fn thread_retrieval_is_scoped_and_keeps_up_with_edits_moves_and_rewind() -> anyhow::Result<()> {
        let db = Store::in_memory()?;
        let now = Utc::now();
        let p = db.project_save(None, "Shop", "", "", now)?;
        let other = db.project_save(None, "Other", "", "", now)?;
        let crate::store::Upsert::Inserted(item) = db.upsert(
            &IncomingEvent {
                source: "tab".into(),
                external_id: "test".into(),
                kind: "tab.task".into(),
                title: "Design".into(),
                occurred_at: now,
                ..Default::default()
            },
            now,
        )?
        else {
            unreachable!()
        };
        db.item_set_project(&item.id, Some(&p.id), now)?;
        let s = db.session_create(Some(&item.id), AgentKind::ClaudeCode, "Design", ".", now)?;
        for (role, kind) in [
            ("assistant", "thinking"),
            ("tool", "tool_result"),
            ("system", "text"),
            ("assistant", "tool"),
        ] {
            db.message_add(&s.id, role, kind, "secret lantern", &Value::Null, now)?;
        }
        let msg = db.message_add(
            &s.id,
            "assistant",
            "text",
            "use the lantern icon",
            &Value::Null,
            now,
        )?;
        let find = |project: &str| db.thread_search(project, None, "lantern", None, 5).unwrap();
        assert_eq!(find(&p.id).len(), 1);
        assert!(find(&other.id).is_empty());
        assert!(
            db.thread_search(&p.id, Some("wrong"), "lantern", None, 2)?
                .is_empty()
        );
        assert!(
            db.thread_search(&p.id, None, "* OR \" (", None, 2)?
                .is_empty()
        );
        db.vectors_prepare("test", 2)?;
        let docs = db.vectors_pending(30)?;
        let keys: Vec<_> = docs
            .iter()
            .filter(|d| d.key.starts_with("thread:"))
            .collect();
        assert_eq!(keys.len(), 1);
        let pair = (keys[0].key.clone(), vec![1., 0.]);
        db.vectors_store(std::slice::from_ref(&pair), now)?;
        let semantic = |project: &str| {
            db.thread_search(project, None, "beacon", Some(&[1., 0.]), 3)
                .unwrap()
        };
        assert_eq!(semantic(&p.id)[0].excerpt, "use the lantern icon");
        assert!(semantic(&other.id).is_empty());
        db.item_set_project(&item.id, Some(&other.id), now)?;
        assert!(find(&p.id).is_empty() && semantic(&p.id).is_empty());
        assert_eq!(find(&other.id)[0].thread_id, s.id);
        db.conn().execute(
            "UPDATE session_messages SET content='lamp' WHERE id=?1",
            [msg.id],
        )?;
        assert!(find(&other.id).is_empty() && semantic(&other.id).is_empty());
        db.messages_delete_from(&s.id, msg.id)?;
        db.vectors_store(&[pair], now)?;
        assert!(
            db.thread_search(&other.id, None, "lamp", Some(&[1., 0.]), 3)?
                .is_empty()
        );
        Ok(())
    }
}
