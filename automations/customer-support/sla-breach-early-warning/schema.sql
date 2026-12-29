-- One row for each deadline somebody was warned about. outcome stays empty while the clock runs.
CREATE TABLE IF NOT EXISTS sla_warnings (
  ticket_id bigint NOT NULL,
  metric text NOT NULL,
  breach_at timestamptz NOT NULL,
  level text NOT NULL CHECK (level IN ('tight', 'late', 'escalated', 'breached')),
  owner text,
  warned_at timestamptz NOT NULL DEFAULT now(),
  outcome text CHECK (outcome IN ('met', 'missed', 'unclear')),
  ended_at timestamptz,
  PRIMARY KEY (ticket_id, metric, breach_at)
);
CREATE INDEX IF NOT EXISTS sla_warnings_open ON sla_warnings (ticket_id) WHERE outcome IS NULL;
