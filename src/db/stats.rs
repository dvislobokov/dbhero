//! PostgreSQL monitoring. Probe privileges once per catalog revision and never
//! use a different connection profile or change role to read a statistic.
use super::{Source, pg};
use crate::i18n as tr;
use anyhow::{Result, ensure};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Report {
    Database,
    Sessions,
    Active,
    Long,
    Idle,
    Waiting,
    Blockers,
    Locks,
    Statements,
    Tables,
    Indexes,
    Unused,
    Sizes,
    Io,
    Vacuum,
    VacuumProgress,
    IndexProgress,
    Functions,
    Replication,
    Slots,
}
use Report::*;
pub const REPORTS: &[Report] = &[
    Database,
    Sessions,
    Active,
    Long,
    Idle,
    Waiting,
    Blockers,
    Locks,
    Statements,
    Tables,
    Indexes,
    Unused,
    Sizes,
    Io,
    Vacuum,
    VacuumProgress,
    IndexProgress,
    Functions,
    Replication,
    Slots,
];

impl Report {
    pub fn label(self) -> &'static str {
        match self {
            Database => tr::stats_db(),
            Sessions => tr::sessions(),
            Active => tr::stats_activity(),
            Long => tr::stats_long(),
            Idle => tr::stats_idle(),
            Waiting => tr::stats_waiting(),
            Blockers => tr::stats_locks(),
            Locks => tr::stats_all_locks(),
            Statements => tr::stats_statements(),
            Tables => tr::stats_tables(),
            Indexes => tr::stats_indexes(),
            Unused => tr::stats_unused(),
            Sizes => tr::stats_sizes(),
            Io => tr::stats_io(),
            Vacuum => tr::stats_vacuum(),
            VacuumProgress => tr::stats_vacuum_progress(),
            IndexProgress => tr::stats_index_progress(),
            Functions => tr::stats_functions(),
            Replication => tr::stats_replication(),
            Slots => tr::stats_slots(),
        }
    }
    pub fn group(self) -> usize {
        match self {
            Sessions | Active | Long | Idle | Waiting | Blockers | Locks => 0,
            Database | Statements | Tables | Io | Functions | Replication | Slots => 1,
            _ => 2,
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Access {
    allowed: HashSet<Report>,
    all_stats: bool,
    statements: Option<String>,
}
impl Access {
    pub fn has(&self, report: Report) -> bool {
        self.allowed.contains(&report)
    }
    pub fn available(&self) -> bool {
        self.has(Sessions) || self.has(Database)
    }
    pub fn scope(&self) -> &'static str {
        if !self.has(Sessions) {
            tr::stats_db_only()
        } else if self.all_stats {
            tr::stats_permitted()
        } else {
            tr::stats_limited()
        }
    }
    fn activity_filter(&self) -> &'static str {
        if self.all_stats {
            ""
        } else {
            " AND a.usename = CURRENT_USER"
        }
    }

    /// The caller wraps discovery in a savepoint. Restricted catalogs should not
    /// turn a missing optional view or a revoked privilege into a failed login.
    pub(super) fn detect(tx: &mut postgres::Transaction<'_>) -> Result<Self> {
        let row=tx.query_one(r#"
SELECT pg_catalog.pg_has_role('pg_read_all_stats', 'USAGE'),
       ARRAY(SELECT c.relname::text FROM pg_catalog.pg_class c
             WHERE c.relnamespace = 'pg_catalog'::pg_catalog.regnamespace
               AND (c.relname LIKE 'pg_stat%' OR c.relname IN ('pg_locks','pg_replication_slots','pg_index','pg_database'))
               AND pg_catalog.has_table_privilege(c.oid, 'SELECT')),
       ARRAY(SELECT sig FROM pg_catalog.unnest(ARRAY[
           'pg_catalog.pg_blocking_pids(integer)','pg_catalog.pg_stat_get_activity(integer)',
           'pg_catalog.pg_relation_size(regclass)','pg_catalog.pg_total_relation_size(regclass)',
           'pg_catalog.pg_indexes_size(regclass)','pg_catalog.pg_table_size(regclass)',
           'pg_catalog.pg_backend_pid()','pg_catalog.pg_stat_get_db_xact_commit(oid)'
       ]) AS sig WHERE pg_catalog.has_function_privilege(pg_catalog.to_regprocedure(sig),'EXECUTE')),
       (SELECT pg_catalog.quote_ident(n.nspname) FROM pg_catalog.pg_extension e
        JOIN pg_catalog.pg_namespace n ON n.oid=e.extnamespace
        JOIN pg_catalog.pg_class c ON c.relnamespace=n.oid AND c.relname='pg_stat_statements'
        WHERE e.extname='pg_stat_statements'
          AND pg_catalog.current_setting('pg_stat_statements.track',true) IS NOT NULL
          AND pg_catalog.has_schema_privilege(n.oid,'USAGE')
          AND pg_catalog.has_table_privilege(c.oid,'SELECT')
          AND EXISTS (SELECT 1 FROM pg_catalog.pg_attribute
                      WHERE attrelid=c.oid AND attname='total_exec_time' AND NOT attisdropped))
"#,&[])?;
        let all_stats: bool = row.try_get(0)?;
        let views = row.try_get::<_, Vec<String>>(1)?;
        let functions = row.try_get::<_, Vec<String>>(2)?;
        let statements: Option<String> = row.try_get(3)?;
        let has = |name: &str| views.iter().any(|s| s == name);
        let can = |name: &str| {
            functions
                .iter()
                .any(|f| f.strip_prefix("pg_catalog.") == Some(name))
        };
        let sessions = has("pg_stat_activity")
            && can("pg_stat_get_activity(integer)")
            && can("pg_backend_pid()");
        let sizes = can("pg_table_size(regclass)")
            && can("pg_total_relation_size(regclass)")
            && can("pg_indexes_size(regclass)");
        let allowed = REPORTS
            .iter()
            .copied()
            .filter(|r| match r {
                Database => has("pg_stat_database") && can("pg_stat_get_db_xact_commit(oid)"),
                Sessions | Active | Long | Idle | Waiting => sessions,
                Blockers => sessions && can("pg_blocking_pids(integer)"),
                Locks => sessions && has("pg_locks"),
                Tables | Vacuum => has("pg_stat_user_tables"),
                Io => has("pg_statio_user_tables"),
                Sizes => has("pg_stat_user_tables") && sizes,
                Indexes => has("pg_stat_user_indexes"),
                Unused => {
                    has("pg_stat_user_indexes")
                        && has("pg_index")
                        && can("pg_relation_size(regclass)")
                }
                VacuumProgress => has("pg_stat_progress_vacuum") && sessions,
                IndexProgress => has("pg_stat_progress_create_index") && sessions,
                Functions => has("pg_stat_user_functions"),
                Statements => statements.is_some() && has("pg_database"),
                Replication => has("pg_stat_replication") && all_stats,
                Slots => has("pg_replication_slots") && all_stats,
            })
            .collect();
        Ok(Self {
            allowed,
            all_stats,
            statements,
        })
    }

    pub fn sql(&self, report: Report, threshold: u32, pid: Option<i32>) -> Option<String> {
        if !self.has(report) {
            return None;
        }
        let filter = self.activity_filter();
        let db =
            "a.datname = pg_catalog.current_database() AND a.pid <> pg_catalog.pg_backend_pid()";
        let sql=match report {
            Sessions|Active|Long|Idle|Waiting=>{
                let condition=match report {
                    Active=>"\n  AND a.state = 'active'".into(),
                    Long=>format!("\n  AND EXTRACT(EPOCH FROM (CURRENT_TIMESTAMP - a.xact_start)) >= {threshold}"),
                    Idle=>"\n  AND a.state IN ('idle in transaction', 'idle in transaction (aborted)')".into(),
                    Waiting=>"\n  AND a.wait_event_type = 'Lock'".into(),
                    _=>pid.map_or_else(String::new,|id|format!("\n  AND a.pid = {id}")),
                };
                let order=if report==Active{"a.query_start"}else{"a.xact_start"};
                format!("SELECT a.pid, a.usename, a.application_name, a.state, a.client_addr,
       CURRENT_TIMESTAMP - a.xact_start AS transaction_age,
       CASE WHEN a.state = 'active' THEN CURRENT_TIMESTAMP - a.query_start END AS query_age,
       a.wait_event_type, a.wait_event, a.backend_start, a.xact_start,
       a.query_start, a.state_change, a.backend_xid, a.backend_xmin, a.query
FROM pg_catalog.pg_stat_activity AS a
WHERE {db}{filter}{condition}
ORDER BY {order} NULLS LAST, a.pid")
            }
            Blockers=>format!("SELECT a.pid AS waiting_pid, a.usename AS waiting_role, a.wait_event,
       a.query_start AS waiting_query_start, ids.pid AS blocking_pid,
       b.usename AS blocking_role, b.state AS blocking_state,
       CURRENT_TIMESTAMP - b.xact_start AS blocking_transaction_age,
       a.query AS waiting_query, b.query AS blocking_query
FROM pg_catalog.pg_stat_activity AS a
CROSS JOIN LATERAL pg_catalog.unnest(pg_catalog.pg_blocking_pids(a.pid)) AS ids(pid)
LEFT JOIN pg_catalog.pg_stat_activity AS b
  ON b.pid = ids.pid AND b.datname = a.datname{}
WHERE {db}{filter} AND a.wait_event_type = 'Lock'
ORDER BY a.query_start, a.pid, ids.pid",filter.replace("a.usename","b.usename")),
            Locks=>format!("SELECT l.pid, a.usename, l.locktype, l.mode, l.granted,
       l.relation::pg_catalog.regclass AS relation, l.page, l.tuple, l.transactionid,
       l.virtualtransaction, a.state, a.wait_event, a.query
FROM pg_catalog.pg_locks AS l
JOIN pg_catalog.pg_stat_activity AS a USING (pid)
WHERE {db}{filter}
ORDER BY l.granted, l.pid, l.locktype"),
            Database=>"SELECT * FROM pg_catalog.pg_stat_database
WHERE datname = pg_catalog.current_database()".into(),
            Tables=>"SELECT schemaname, relname, n_live_tup, n_dead_tup, seq_scan, idx_scan,
       n_tup_ins, n_tup_upd, n_tup_del, n_tup_hot_upd, n_mod_since_analyze
FROM pg_catalog.pg_stat_user_tables
ORDER BY seq_scan DESC, schemaname, relname".into(),
            Indexes=>"SELECT schemaname, relname, indexrelname, idx_scan, idx_tup_read, idx_tup_fetch
FROM pg_catalog.pg_stat_user_indexes
ORDER BY idx_scan DESC, schemaname, indexrelname".into(),
            Unused=>"SELECT s.schemaname, s.relname, s.indexrelname, s.idx_scan,
       pg_catalog.pg_relation_size(s.indexrelid) AS index_bytes
FROM pg_catalog.pg_stat_user_indexes AS s
JOIN pg_catalog.pg_index AS i USING (indexrelid)
WHERE s.idx_scan = 0 AND NOT i.indisunique AND NOT i.indisprimary
  AND NOT i.indisexclusion AND i.indisvalid
ORDER BY index_bytes DESC, s.schemaname, s.indexrelname".into(),
            Sizes=>"SELECT schemaname, relname, pg_catalog.pg_total_relation_size(relid) AS total_bytes,
       pg_catalog.pg_table_size(relid) AS table_bytes, pg_catalog.pg_indexes_size(relid) AS index_bytes
FROM pg_catalog.pg_stat_user_tables
ORDER BY total_bytes DESC, schemaname, relname".into(),
            Io=>"SELECT schemaname, relname, heap_blks_read, heap_blks_hit, idx_blks_read, idx_blks_hit,
       toast_blks_read, toast_blks_hit
FROM pg_catalog.pg_statio_user_tables
ORDER BY heap_blks_read DESC, schemaname, relname".into(),
            Vacuum=>"SELECT schemaname, relname, n_live_tup, n_dead_tup, last_vacuum, last_autovacuum,
       last_analyze, last_autoanalyze, vacuum_count, autovacuum_count, analyze_count, autoanalyze_count
FROM pg_catalog.pg_stat_user_tables
ORDER BY n_dead_tup DESC, schemaname, relname".into(),
            VacuumProgress|IndexProgress=>{
                let view=if report==VacuumProgress {"pg_stat_progress_vacuum"}else{"pg_stat_progress_create_index"};
                format!("SELECT p.* FROM pg_catalog.{view} AS p
JOIN pg_catalog.pg_stat_activity AS a USING (pid)
WHERE {db}{filter}
ORDER BY p.pid")
            }
            Functions=>"SELECT schemaname, funcname, calls, total_time, self_time
FROM pg_catalog.pg_stat_user_functions
ORDER BY total_time DESC, funcid".into(),
            Statements=>format!("SELECT userid::pg_catalog.regrole AS role, calls, total_exec_time, mean_exec_time,
       rows, shared_blks_read, shared_blks_hit, temp_blks_written, query
FROM {}.pg_stat_statements
WHERE dbid = (SELECT oid FROM pg_catalog.pg_database WHERE datname = pg_catalog.current_database()){}
ORDER BY total_exec_time DESC, queryid",self.statements.as_ref()?,if self.all_stats {""}else{" AND userid = CURRENT_USER::pg_catalog.regrole::oid"}),
            Replication=>"SELECT pid, usename, application_name, client_addr, state, sync_state,
       sent_lsn, write_lsn, flush_lsn, replay_lsn, write_lag, flush_lag, replay_lag
FROM pg_catalog.pg_stat_replication ORDER BY pid".into(),
            Slots=>"SELECT slot_name, slot_type, database, active, active_pid, restart_lsn, confirmed_flush_lsn
FROM pg_catalog.pg_replication_slots ORDER BY slot_name".into(),
        };
        Some(format!("{sql};"))
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Activity {
    pub sessions: i64,
    pub active: i64,
    pub long: i64,
    pub idle: i64,
    pub blocked: i64,
}

#[derive(Default, Debug)]
pub struct Totals {
    pub commit: i64,
    pub rollback: i64,
    pub hits: i64,
    pub reads: i64,
    pub deadlocks: i64,
    pub reset: Option<String>,
}
impl Totals {
    pub fn hit_ratio(&self) -> Option<f64> {
        let total = self.hits as f64 + self.reads as f64;
        (total > 0.).then(|| 100. * self.hits as f64 / total)
    }
    pub fn rates(&self, before: &Self, seconds: f64) -> Option<(f64, f64)> {
        if self.reset != before.reset
            || self.commit < before.commit
            || self.rollback < before.rollback
            || seconds <= 0.
        {
            return None;
        }
        Some((
            (self.commit - before.commit) as f64 / seconds,
            (self.rollback - before.rollback) as f64 / seconds,
        ))
    }
}
#[derive(Debug)]
pub struct Issue {
    pub pid: i32,
    pub role: String,
    pub age: i64,
    pub state: Report,
    pub wait: Option<String>,
}
#[derive(Default, Debug)]
pub struct Snapshot {
    pub activity: Option<Activity>,
    pub totals: Option<Totals>,
    pub issues: Vec<Issue>,
}

impl Access {
    pub fn sample(&self, source: &Source, threshold: u32) -> Result<Snapshot> {
        ensure!(self.available(), tr::stats_permissions());
        crate::logging::operation(
            source,
            "stats",
            || {
                let mut client = pg::connect(source)?;
                let mut tx = client.build_transaction().read_only(true).start()?;
                tx.batch_execute("SET LOCAL search_path TO pg_catalog; SET LOCAL lock_timeout='1s'; SET LOCAL statement_timeout='5s'")?;
                let mut data = Snapshot::default();
                if self.has(Database) {
                    let row=tx.query_one("SELECT xact_commit, xact_rollback, blks_hit, blks_read, deadlocks, stats_reset::text
                     FROM pg_stat_database WHERE datname=current_database()",&[])?;
                    data.totals = Some(Totals {
                        commit: row.try_get(0)?,
                        rollback: row.try_get(1)?,
                        hits: row.try_get(2)?,
                        reads: row.try_get(3)?,
                        deadlocks: row.try_get(4)?,
                        reset: row.try_get(5)?,
                    });
                }
                if self.has(Sessions) {
                    // A single snapshot for the counters and the first five problems.
                    // Never pull SQL text or query parameters into a background sample.
                    let sql=format!("WITH sessions AS (
                  SELECT pid, usename, state, wait_event, wait_event_type = 'Lock' AS blocked,
                         state IN ('idle in transaction','idle in transaction (aborted)') AS idle,
                         floor(EXTRACT(EPOCH FROM (CURRENT_TIMESTAMP - xact_start)))::bigint AS age
                  FROM pg_stat_activity a WHERE datname=current_database() AND pid<>pg_backend_pid(){}
                ), summary AS (
                  SELECT count(*), count(*) FILTER (WHERE state='active') AS active,
                         count(*) FILTER (WHERE age >= $1) AS long_count,
                         count(*) FILTER (WHERE idle) AS idle_count,
                         count(*) FILTER (WHERE blocked) AS waiting
                  FROM sessions
                ), problems AS (
                  SELECT * FROM sessions WHERE blocked OR idle OR age >= $1
                  ORDER BY blocked DESC NULLS LAST, age DESC NULLS LAST, pid LIMIT 5
                )
                SELECT s.*,p.pid, p.usename, p.age, p.blocked, p.idle, p.wait_event
                FROM summary s LEFT JOIN problems p ON true
                ORDER BY p.blocked DESC NULLS LAST,p.age DESC NULLS LAST,p.pid",self.activity_filter());
                    for r in tx.query(&sql, &[&i64::from(threshold)])? {
                        data.activity = Some(Activity {
                            sessions: r.try_get(0)?,
                            active: r.try_get(1)?,
                            long: r.try_get(2)?,
                            idle: r.try_get(3)?,
                            blocked: r.try_get(4)?,
                        });
                        if let Some(pid) = r.try_get(5)? {
                            data.issues.push(Issue {
                                pid,
                                role: r.try_get::<_, Option<String>>(6)?.unwrap_or_default(),
                                age: r.try_get::<_, Option<i64>>(7)?.unwrap_or_default(),
                                state: if r.try_get::<_, Option<bool>>(8)?.unwrap_or_default() {
                                    Waiting
                                } else if r.try_get::<_, Option<bool>>(9)?.unwrap_or_default() {
                                    Idle
                                } else {
                                    Long
                                },
                                wait: r.try_get(10)?,
                            });
                        }
                    }
                }
                tx.commit()?;
                Ok(data)
            },
            |s| s.issues.len(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires the restricted PostgreSQL fixture from dev/test-drivers.sh"]
    fn restricted_catalog_still_opens() -> Result<()> {
        let source = crate::db::lab::postgres()?;
        let catalog = source.catalog()?;
        assert!(catalog.siblings.is_empty());
        assert!(!catalog.monitoring.available());
        for report in [Sessions, Long, Database, Statements] {
            assert!(catalog.monitoring.sql(report, 60, None).is_none());
        }
        assert_eq!(source.query("SELECT 1")?.rows[0][0], "1");
        Ok(())
    }

    #[test]
    #[ignore = "Requires PostgreSQL with pg_read_all_stats in an isolated fixture"]
    fn privileged_monitoring() -> Result<()> {
        let source = crate::db::lab::postgres()?;
        let access = source.catalog()?.monitoring;
        assert!(access.all_stats);
        assert!(
            !access
                .sql(Sessions, 60, None)
                .unwrap()
                .contains("a.usename = CURRENT_USER")
        );
        for report in [Replication, Slots] {
            let sql = access.sql(report, 60, None).unwrap();
            assert!(!source.query(&sql)?.columns.is_empty());
        }
        Ok(())
    }
    #[test]
    fn rates_require_comparable_sample_periods() {
        let a = Totals {
            commit: 4,
            rollback: 1,
            ..Default::default()
        };
        let mut b = Totals {
            commit: 14,
            rollback: 3,
            reads: 2,
            hits: 8,
            ..Default::default()
        };
        assert_eq!(b.rates(&a, 2.), Some((5., 1.)));
        assert_eq!(b.hit_ratio(), Some(80.));
        assert_eq!(a.hit_ratio(), None);
        assert!(a.rates(&b, 5.).is_none());
        assert!(b.rates(&a, 0.).is_none());
        b.reset = Some("later".into());
        assert!(b.rates(&a, 1.).is_none());
    }
    #[test]
    fn reports_are_opt_in_and_limited_to_accessible_sessions() {
        let mut scope = Access::default();
        for r in REPORTS {
            assert!(scope.sql(*r, 60, None).is_none());
        }
        scope.allowed.extend([Sessions, Blockers, Long]);
        let sql = scope.sql(Blockers, 60, None).unwrap();
        assert!(sql.contains("a.usename = CURRENT_USER"));
        assert!(sql.contains("b.usename = CURRENT_USER"));
        let one = scope.sql(Sessions, 60, Some(12)).unwrap();
        assert!(one.contains("a.pid = 12"));
        assert!(scope.sql(Long, 300, None).unwrap().contains(">= 300"));
    }
}
