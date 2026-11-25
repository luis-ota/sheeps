-- 0004: a `turn` grant is bound to the turn that asked for the action.
--
-- The grant still records the turn that consumed it in `used_turn_id`; this new
-- column is the binding, written when the approval issues the grant. The
-- trigger keeps the invariant even if a future caller bypasses the store.
ALTER TABLE grants ADD COLUMN turn_id TEXT REFERENCES turns(id);

CREATE TRIGGER grants_turn_scope_requires_turn
BEFORE INSERT ON grants
WHEN NEW.scope = 'turn' AND NEW.turn_id IS NULL
BEGIN
    SELECT RAISE(ABORT, 'turn-scoped grant needs turn_id');
END;

CREATE INDEX grants_bound_turn ON grants(turn_id);
