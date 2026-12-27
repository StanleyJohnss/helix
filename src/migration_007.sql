-- Historical schema used by migration fixtures.
CREATE TABLE service_settings (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    protected INTEGER NOT NULL DEFAULT 1 CHECK (protected IN (0,1))
);
INSERT INTO service_settings VALUES(1,1);
PRAGMA user_version=7;
