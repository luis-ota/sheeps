-- Registered as migration 0014 after 0013 in migrations.rs.
--
-- A chat session keeps `bot_id`, a free display name (the `--bot` value). The
-- canvas needs the sheep's registered identity, the ULID in `bots`, to match
-- traffic to a tile. That identity is stored here, separately, and pinned the
-- first time a session is opened while its sheep is registered. It is never
-- overwritten: a later rename or archive of the bot leaves it unchanged.
--
-- The column is nullable. Sessions opened before this migration, and sessions
-- whose `--bot` name is not registered, keep NULL and produce no canvas pulses.
ALTER TABLE chat_sessions ADD COLUMN sheep_bot_id TEXT
    CHECK(sheep_bot_id IS NULL OR (
        length(sheep_bot_id) = 26
        AND sheep_bot_id NOT GLOB '*[^0123456789ABCDEFGHJKMNPQRSTVWXYZ]*'
    ));

-- Once pinned, the identity never changes and is never cleared. Re-writing the
-- same value is not a change. The pin itself (NULL to a value) is allowed.
CREATE TRIGGER chat_sessions_sheep_identity_immutable
BEFORE UPDATE OF sheep_bot_id ON chat_sessions
WHEN OLD.sheep_bot_id IS NOT NULL AND NEW.sheep_bot_id IS NOT OLD.sheep_bot_id
BEGIN
    SELECT RAISE(ABORT, 'chat session sheep identity is immutable once pinned');
END;
