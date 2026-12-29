-- Tables for leaked-secret-response. No secret values are ever stored.
CREATE TABLE IF NOT EXISTS secret_incidents (
  alert_key  text PRIMARY KEY,   -- owner/repo#number:action
  claimed_at timestamptz NOT NULL,
  severity   text,
  outcome    text                -- notified, contained, escalated or closed
);
