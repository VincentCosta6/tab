//! Workflow runs by item, for the queue's workflow status and an item's
//! list of runs.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params, params_from_iter};

use super::{Store, ts};
use crate::workflow::Run;
use tab_domain::runner::Job;
use tab_domain::workflow::item_status::{FAILED_FOR, OPEN_FOR};

fn runs(rows: impl Iterator<Item = rusqlite::Result<String>>) -> Vec<Run> {
    rows.filter_map(|r| r.ok())
        .filter_map(|b| serde_json::from_str(&b).ok())
        .collect()
}

impl Store {
    /// Runs on items that may show a workflow status (see
    /// [`tab_domain::workflow::item_status`]): every real run on an item
    /// from the last two days, plus older ones still going or blocked
    /// with no newer run of their workflow on that item. Newest first.
    pub fn workflow_runs_on_items(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<Run>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT body FROM workflow_runs r
             WHERE item_id IS NOT NULL AND dry_run = 0 AND (
               started_at >= ?1
               OR (status IN ('running', 'waiting') AND started_at >= ?2)
               OR (status = 'blocked' AND started_at >= ?2 AND NOT EXISTS (
                 SELECT 1 FROM workflow_runs n
                 WHERE n.item_id = r.item_id AND n.workflow_id = r.workflow_id
                   AND n.started_at > r.started_at AND n.dry_run = 0
                   AND n.status NOT IN ('stopped', 'loop_stopped'))))
             ORDER BY started_at DESC LIMIT 2000",
        )?;
        let rows = st.query_map(params![ts(now - FAILED_FOR * 2), ts(now - OPEN_FOR)], |r| {
            r.get::<_, String>(0)
        })?;
        Ok(runs(rows))
    }

    /// Scope history before limiting it. Keep older runs that could still need
    /// attention, even if a busy project has already produced 100 newer runs.
    pub fn workflow_runs_for_project(
        &self,
        project_id: &str,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<(Run, String)>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "WITH recent AS (
                SELECT r.id FROM workflow_runs r JOIN items i ON i.id = r.item_id
                WHERE i.project_id = ?1 AND r.dry_run = 0
                ORDER BY r.started_at DESC, r.id LIMIT 100
             )
             SELECT r.body, i.title FROM workflow_runs r JOIN items i ON i.id = r.item_id
             WHERE i.project_id = ?1 AND r.dry_run = 0 AND (
                r.id IN recent OR (r.started_at >= ?2 AND (
                    r.status IN ('running', 'waiting') OR
                    (r.status IN ('blocked', 'failed', 'throttled') AND NOT EXISTS (
                        SELECT 1 FROM workflow_runs n WHERE n.item_id = r.item_id
                        AND n.workflow_id = r.workflow_id AND n.started_at > r.started_at
                        AND n.dry_run = 0 AND n.status NOT IN ('stopped', 'loop_stopped')
                    ))
                ))
             ) ORDER BY r.started_at DESC, r.id",
        )?;
        let rows = st.query_map(params![project_id, ts(now - OPEN_FOR)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (body, title) = row?;
            Ok((serde_json::from_str(&body)?, title))
        })
        .collect()
    }

    /// One item's real runs, newest first.
    pub fn workflow_runs_for_item(&self, item_id: &str, limit: usize) -> anyhow::Result<Vec<Run>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT body FROM workflow_runs WHERE item_id = ?1 AND dry_run = 0
             ORDER BY started_at DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![item_id, limit as i64], |r| r.get::<_, String>(0))?;
        Ok(runs(rows))
    }

    /// The run a trigger key started for a workflow, if any.
    pub fn workflow_run_by_key(&self, workflow_id: &str, key: &str) -> anyhow::Result<Option<Run>> {
        let body: Option<String> = self
            .conn()
            .query_row(
                "SELECT body FROM workflow_runs WHERE workflow_id = ?1 AND trigger_key = ?2",
                params![workflow_id, key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(body.and_then(|b| serde_json::from_str(&b).ok()))
    }

    /// The jobs these runs handed to runners, oldest first.
    pub fn jobs_for_runs(&self, run_ids: &[String]) -> anyhow::Result<Vec<Job>> {
        let mut out = Vec::new();
        let conn = self.conn();
        for ids in run_ids.chunks(200) {
            let marks = vec!["?"; ids.len()].join(",");
            let mut st = conn.prepare(&format!(
                "SELECT body FROM jobs WHERE run_id IN ({marks}) ORDER BY created_at"
            ))?;
            out.extend(
                st.query_map(params_from_iter(ids), |r| r.get::<_, String>(0))?
                    .filter_map(|r| r.ok())
                    .filter_map(|b| serde_json::from_str::<Job>(&b).ok()),
            );
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::RunStatus;

    fn run(id: &str, workflow: &str, status: RunStatus, at: DateTime<Utc>) -> Run {
        Run {
            id: id.into(),
            workflow_id: workflow.into(),
            workflow_name: "W".into(),
            version: 1,
            status,
            dry_run: false,
            trigger: "t".into(),
            trigger_key: Some(format!("k-{id}")),
            item_id: Some("item".into()),
            chain: vec![],
            steps: vec![],
            error: None,
            started_at: at,
            finished_at: Some(at),
            runner: String::new(),
            resume: None,
            rerun_of: None,
            started_by: None,
            caused_by: None,
            approved: vec![],
        }
    }

    #[test]
    fn project_runs_follow_the_item_and_keep_older_active_runs() {
        use crate::model::IncomingEvent;
        use crate::store::Upsert;
        let s = Store::in_memory().unwrap();
        let now = Utc::now();
        let a = s.project_save(None, "A", "#7c5cff", "folder", now).unwrap();
        let b = s.project_save(None, "B", "#7c5cff", "folder", now).unwrap();
        let ev = IncomingEvent {
            source: "tab".into(),
            external_id: "task".into(),
            kind: "tab.task".into(),
            title: "Test".into(),
            occurred_at: now,
            ..Default::default()
        };
        let Upsert::Inserted(item) = s.upsert(&ev, now).unwrap() else {
            panic!()
        };
        s.item_set_project(&item.id, Some(&a.id), now).unwrap();
        for n in 0..103 {
            let status = if n == 102 {
                RunStatus::Waiting
            } else {
                RunStatus::Succeeded
            };
            let mut r = run(
                &format!("run-{n}"),
                "wf",
                status,
                now - chrono::Duration::minutes(n),
            );
            r.item_id = Some(item.id.clone());
            r.dry_run = n == 0;
            s.workflow_run_insert(&r).unwrap();
        }
        let runs = s.workflow_runs_for_project(&a.id, now).unwrap();
        assert_eq!(runs.len(), 101);
        assert_eq!(runs[0].0.id, "run-1");
        assert_eq!(runs[100].0.status, RunStatus::Waiting);
        assert!(s.workflow_runs_for_project(&b.id, now).unwrap().is_empty());
        s.item_set_project(&item.id, Some(&b.id), now).unwrap();
        assert!(s.workflow_runs_for_project(&a.id, now).unwrap().is_empty());
        assert_eq!(s.workflow_runs_for_project(&b.id, now).unwrap().len(), 101);
    }

    #[test]
    fn runs_on_items_keep_old_blocked_runs_only_until_a_newer_run_replaces_them() {
        let s = Store::in_memory().unwrap();
        let now = Utc::now();
        let days = |d| now - chrono::Duration::days(d);
        s.workflow_run_insert(&run("recent", "w1", RunStatus::Succeeded, days(1)))
            .unwrap();
        s.workflow_run_insert(&run("old-done", "w1", RunStatus::Succeeded, days(4)))
            .unwrap();
        s.workflow_run_insert(&run("old-going", "w2", RunStatus::Waiting, days(4)))
            .unwrap();
        s.workflow_run_insert(&run("old-ask", "w3", RunStatus::Blocked, days(5)))
            .unwrap();
        s.workflow_run_insert(&run("replaced", "w4", RunStatus::Blocked, days(5)))
            .unwrap();
        s.workflow_run_insert(&run("newer", "w4", RunStatus::Failed, days(4)))
            .unwrap();
        s.workflow_run_insert(&run("ancient", "w5", RunStatus::Running, days(9)))
            .unwrap();
        let mut dry = run("dry", "w1", RunStatus::Running, now);
        dry.dry_run = true;
        s.workflow_run_insert(&dry).unwrap();

        let ids: Vec<String> = s
            .workflow_runs_on_items(now)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, ["recent", "old-going", "old-ask"]);

        assert_eq!(s.workflow_runs_for_item("item", 3).unwrap().len(), 3);
        assert_eq!(
            s.workflow_run_by_key("w1", "k-recent").unwrap().unwrap().id,
            "recent"
        );
        assert!(s.workflow_run_by_key("w2", "k-recent").unwrap().is_none());
    }
}
