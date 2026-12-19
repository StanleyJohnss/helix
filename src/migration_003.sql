-- A single turn may require multiple admission attempts. Count each attempt,
-- including terminal failures, without duplicating turn payloads or latency.
ALTER TABLE requests ADD COLUMN attempts INTEGER NOT NULL DEFAULT 1 CHECK(attempts >= 0);
PRAGMA user_version=3;
