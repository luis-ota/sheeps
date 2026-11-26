-- 0008: bind human decisions to a nonce actually displayed by the TUI.
--
-- The coordinator issues one nonce per displayed gate. The binary's in-process
-- TUI render path marks the gate displayed with that same nonce. A decision is
-- accepted only when the evidence carries the issued nonce and the store has
-- recorded that the trusted render path displayed it. A draw made through a
-- TestBackend outside that path cannot satisfy this check.
ALTER TABLE chat_approvals ADD COLUMN display_nonce TEXT
    CHECK(display_nonce IS NULL OR length(display_nonce) BETWEEN 1 AND 128);
ALTER TABLE chat_approvals ADD COLUMN displayed_at_ms INTEGER
    CHECK(displayed_at_ms IS NULL OR displayed_at_ms >= 0);
