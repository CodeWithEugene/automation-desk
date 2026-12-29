CREATE TABLE IF NOT EXISTS signin_state (
  user_id text PRIMARY KEY,
  lat double precision NOT NULL,
  lon double precision NOT NULL,
  country text,
  city text,
  at timestamptz NOT NULL,
  devices jsonb NOT NULL,
  countries jsonb NOT NULL
);

CREATE TABLE IF NOT EXISTS travel_cases (
  case_id text PRIMARY KEY,
  user_id text NOT NULL,
  login text NOT NULL,
  status text NOT NULL,
  opened_at timestamptz NOT NULL,
  detail jsonb NOT NULL
);
