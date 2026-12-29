-- Tables for alert-dedup-routing. Needs PostgreSQL 14 or later.
CREATE TABLE IF NOT EXISTS alert_deliveries (
  delivery_id text PRIMARY KEY,
  claimed_at  timestamptz NOT NULL,
  finished    boolean NOT NULL
);
CREATE TABLE IF NOT EXISTS alert_state (
  alert_key         text PRIMARY KEY,
  severity          text NOT NULL,
  notified_severity text,
  notified_open     integer NOT NULL,
  open              jsonb NOT NULL,   -- fingerprints that are firing now
  opened_at         timestamptz NOT NULL,
  last_seen_at      timestamptz NOT NULL,
  last_notified_at  timestamptz,
  page_key          text,             -- PagerDuty dedup_key while an incident is ours to close
  changes           jsonb NOT NULL,   -- times of recent open/close changes
  flapping          boolean NOT NULL,
  occurrences       integer NOT NULL
);
CREATE INDEX IF NOT EXISTS alert_state_page_key ON alert_state (page_key) WHERE page_key IS NOT NULL;
CREATE TABLE IF NOT EXISTS alert_decisions (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  alert_key  text NOT NULL,
  action     text NOT NULL,
  reason     text NOT NULL,
  service    text NOT NULL,
  team       text NOT NULL,
  decided_at timestamptz NOT NULL
);
CREATE TABLE IF NOT EXISTS alert_rejects (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  problem     text NOT NULL,
  payload     jsonb NOT NULL,
  received_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE IF NOT EXISTS service_routes (
  service text PRIMARY KEY,
  team    text NOT NULL,
  channel text NOT NULL,
  tier    integer NOT NULL CHECK (tier BETWEEN 1 AND 3)
);
-- An empty service, environment or alertname matches everything. At least one must be set.
CREATE TABLE IF NOT EXISTS maintenance_windows (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  service     text,
  environment text,
  alertname   text,
  starts_at   timestamptz NOT NULL,
  ends_at     timestamptz NOT NULL CHECK (ends_at > starts_at),
  reason      text NOT NULL,
  CHECK (coalesce(service, environment, alertname) IS NOT NULL)
);
