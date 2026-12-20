-- A missing model keeps pre-selection tasks on the profile's Astra entry.
-- New runs pin the exact catalog ID and any window reported at dispatch.
ALTER TABLE runs ADD COLUMN model TEXT CHECK (model IS NULL OR length(model)>0);
ALTER TABLE runs ADD COLUMN context_window INTEGER CHECK (context_window IS NULL OR context_window>0);

-- Older checks accepted only Astra's five fixed levels. Keep all existing
-- values, row IDs and foreign keys when widening the column constraint.
ALTER TABLE runs RENAME COLUMN effort TO prior_effort;
ALTER TABLE runs ADD COLUMN effort TEXT CHECK (
  effort IS NULL OR (mode='local' AND effort IN ('none','minimal','low','medium','high','xhigh','max'))
);
UPDATE runs SET effort=prior_effort WHERE prior_effort IS NOT NULL;
ALTER TABLE runs DROP COLUMN prior_effort;

-- A single owner preference, independent of the project's archive and of
-- the agent's editable memory. Clearing the editor removes the saved text.
CREATE TABLE owner_instructions (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    text TEXT NOT NULL
);
PRAGMA user_version=6;
