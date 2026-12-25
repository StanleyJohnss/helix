-- An existing install starts with protected mode on. src/store.rs turns it off for a new one.
-- A missing row also reads as protected.
CREATE TABLE service_settings (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    protected INTEGER NOT NULL DEFAULT 1 CHECK (protected IN (0,1))
);
INSERT INTO service_settings VALUES(1,1);
PRAGMA user_version=7;
