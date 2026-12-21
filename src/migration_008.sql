-- Owner approvals for actions outside the protected sandbox. Each row keeps
-- the exact prepared arguments; execution uses these, never a later request.
-- A task-scoped approval also acts as a grant for its root task while that
-- task is active.
CREATE TABLE approvals (
    id TEXT PRIMARY KEY,
    run TEXT NOT NULL REFERENCES runs ON DELETE CASCADE,
    root_run TEXT NOT NULL,
    revision INTEGER NOT NULL,
    class TEXT NOT NULL CHECK (class IN ('fetch','unconfined')),
    args TEXT NOT NULL,
    digest TEXT NOT NULL,
    title TEXT NOT NULL,
    detail TEXT NOT NULL,
    scope TEXT CHECK (scope IN ('once','task')),
    status TEXT NOT NULL CHECK (status IN ('pending','approved','consumed','denied','expired','revoked')),
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    decided INTEGER
);
CREATE INDEX approvals_open ON approvals(status) WHERE status IN ('pending','approved');
CREATE INDEX approvals_grants ON approvals(root_run,class) WHERE scope='task' AND status='consumed';
-- Decision log without arguments: what was decided, by which layer.
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    run TEXT NOT NULL REFERENCES runs ON DELETE CASCADE,
    call TEXT NOT NULL,
    tool TEXT NOT NULL,
    class TEXT NOT NULL,
    decision TEXT NOT NULL,
    via TEXT NOT NULL
);
CREATE INDEX audit_run ON audit(run);
PRAGMA user_version=8;
