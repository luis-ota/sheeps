-- 0007: explicit account/lease reconciliation and removal of unqualified variants.

-- Cross-account native resume and portable checkpoints have no qualified
-- producer in this slice. Existing experimental declarations fail closed to
-- opaque continuity on upgrade.
UPDATE engine_binding
SET continuity_mode = 'opaque_cli'
WHERE continuity_mode IN ('native_resume', 'portable_checkpoint');

-- Billing waits had no evidence producer. Preserve their history as a
-- non-resuming configuration block rather than inventing a quota timer.
UPDATE wait_ticket
SET state = 'blocked', reason = 'configuration', wake_at_ms = NULL
WHERE reason = 'billing' OR state = 'blocked';

ALTER TABLE account_lease ADD COLUMN reconciliation_state TEXT NOT NULL DEFAULT 'active'
    CHECK (reconciliation_state IN ('active', 'reconciled'));
ALTER TABLE account_lease ADD COLUMN reconciled_at_ms INTEGER;
ALTER TABLE account_lease ADD COLUMN reconciliation_reason TEXT;

ALTER TABLE route_selection ADD COLUMN reconciliation_state TEXT NOT NULL DEFAULT 'active'
    CHECK (reconciliation_state IN ('active', 'reconciled'));
ALTER TABLE route_selection ADD COLUMN reconciled_at_ms INTEGER;
ALTER TABLE route_selection ADD COLUMN reconciliation_reason TEXT;

CREATE INDEX account_lease_unreconciled ON account_lease(account_id, expires_at_ms)
WHERE released_at_ms IS NULL AND reconciliation_state = 'active';
CREATE INDEX route_selection_reconciliation ON route_selection(account_id, reconciliation_state);

CREATE TABLE routing_probe_fence (
    scope_key TEXT PRIMARY KEY,
    generation INTEGER NOT NULL CHECK (generation > 0)
);

CREATE TRIGGER account_lease_fencing_only_increases
BEFORE UPDATE OF fencing_token ON account_lease
WHEN NEW.fencing_token <> OLD.fencing_token AND NEW.fencing_token <= OLD.fencing_token
BEGIN
    SELECT RAISE(ABORT, 'account lease fencing token cannot decrease');
END;

CREATE TRIGGER account_lease_identity_is_immutable
BEFORE UPDATE OF lease_id, account_id, run_id ON account_lease
BEGIN
    SELECT RAISE(ABORT, 'account lease identity is immutable');
END;

CREATE TRIGGER route_selection_identity_is_immutable
BEFORE UPDATE OF route_id, run_id, lease_id, account_id ON route_selection
BEGIN
    SELECT RAISE(ABORT, 'route selection identity is immutable');
END;
