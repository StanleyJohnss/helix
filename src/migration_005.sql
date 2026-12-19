-- NULL preserves the provider default on existing local runs. Persistent
-- requests carry their server deadline separately, without a fixed effort.
ALTER TABLE runs ADD COLUMN effort TEXT CHECK (
  effort IS NULL OR (mode='local' AND effort IN ('low','medium','high','xhigh','max'))
);
-- A stream can announce its phase without exposing any reasoning content.
ALTER TABLE requests ADD COLUMN stage TEXT CHECK (
  stage IS NULL OR stage IN ('thinking','streaming','search')
);
PRAGMA user_version=5;
