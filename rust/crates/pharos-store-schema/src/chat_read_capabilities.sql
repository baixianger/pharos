-- Additive schema-v3 read authority, deliberately separate from execution tokens.
CREATE TABLE IF NOT EXISTS chat_child_read_capabilities (
 token_hash TEXT PRIMARY KEY NOT NULL,
 channel_id TEXT NOT NULL,
 thread_id TEXT NOT NULL,
 member_id TEXT NOT NULL CHECK(member_id!='human'),
 issued_at REAL NOT NULL,
 expires_at REAL NOT NULL,
 revoked_at REAL,
 revocation_reason TEXT,
 FOREIGN KEY(channel_id,thread_id) REFERENCES chat_threads(channel_id,id),
 FOREIGN KEY(channel_id,member_id) REFERENCES channel_memberships(channel_id,member_id)
);
CREATE INDEX IF NOT EXISTS chat_child_read_by_member
 ON chat_child_read_capabilities(channel_id,thread_id,member_id);
-- Persist the revocation: leaving and rejoining must never resurrect old grants.
CREATE TRIGGER IF NOT EXISTS chat_child_read_membership_removed
AFTER UPDATE OF deleted ON channel_memberships WHEN NEW.deleted!=0
BEGIN
 UPDATE chat_child_read_capabilities
 SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='parent_membership_removed'
 WHERE channel_id=NEW.channel_id AND member_id=NEW.member_id AND revoked_at IS NULL;
END;
CREATE TRIGGER IF NOT EXISTS chat_child_read_channel_removed
AFTER UPDATE OF deleted ON channels WHEN NEW.deleted!=0
BEGIN
 UPDATE chat_child_read_capabilities
 SET revoked_at=COALESCE(revoked_at,CAST(strftime('%s','now') AS REAL)),revocation_reason='channel_removed'
 WHERE channel_id=NEW.id AND revoked_at IS NULL;
END;
-- Parent execution authority invalidation conservatively invalidates child reads.
CREATE TRIGGER IF NOT EXISTS chat_child_read_parent_token_revoked
AFTER UPDATE OF revoked_at ON chat_member_tokens
WHEN NEW.conversation_kind='channel' AND NEW.revoked_at IS NOT NULL AND OLD.revoked_at IS NULL
BEGIN
 UPDATE chat_child_read_capabilities
 SET revoked_at=COALESCE(revoked_at,NEW.revoked_at),revocation_reason='parent_capability_revoked'
 WHERE channel_id=NEW.channel_id AND member_id=NEW.member_id AND revoked_at IS NULL;
END;
