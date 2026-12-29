-- History for backup-restore-verification. Keep it outside the cluster that is being tested.
CREATE TABLE IF NOT EXISTS restore_drills (
  id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  cluster_id       text NOT NULL,
  started_at       timestamptz NOT NULL,
  status           text NOT NULL CHECK (status IN ('pass', 'degraded', 'fail', 'skipped')),
  backup_at        timestamptz,
  backup_age_hours numeric,
  restore_minutes  numeric,
  copy_id          text,
  findings         jsonb NOT NULL DEFAULT '[]',
  tables           jsonb NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS restore_drills_cluster ON restore_drills (cluster_id, started_at DESC);
