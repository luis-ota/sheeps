-- Registered as migration 0015 after 0014 in migrations.rs.
-- Adds per-wait one-shot auto-continue opt-in (disabled by default: 0).

ALTER TABLE wait_ticket
    ADD COLUMN auto_continue_once INTEGER NOT NULL DEFAULT 0
        CHECK(auto_continue_once IN (0, 1));
