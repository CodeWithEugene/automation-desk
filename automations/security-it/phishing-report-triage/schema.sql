-- Tables for phishing-report-triage.
CREATE TABLE IF NOT EXISTS phishing_cases (
  campaign_key text PRIMARY KEY,   -- sender|subject
  verdict      text NOT NULL,
  status       text NOT NULL,      -- removed, open, clean or simulation
  score        int NOT NULL,
  reports      int NOT NULL DEFAULT 1,
  updated_at   timestamptz NOT NULL
);
