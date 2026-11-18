-- One durable archive boundary for chat, replica and recovered schema-v3 opens.
CREATE TRIGGER IF NOT EXISTS chat_archive_cancels_pending
AFTER UPDATE OF status ON chat_threads WHEN NEW.status='archived'
BEGIN
 UPDATE chat_wake_deliveries
 SET state='failed',error='thread_archived',updated_at=CAST(strftime('%s','now') AS REAL)
 WHERE conversation_kind='thread' AND channel_id=NEW.channel_id
   AND conversation_id=NEW.id AND state='pending';
END;
-- Repair definitely-unsent rows saved before this additive guard existed.
-- In-flight and uncertain submissions retain their original identity/state.
UPDATE chat_wake_deliveries
SET state='failed',error='thread_archived',updated_at=CAST(strftime('%s','now') AS REAL)
WHERE conversation_kind='thread' AND state='pending'
  AND EXISTS(SELECT 1 FROM chat_threads t WHERE t.channel_id=chat_wake_deliveries.channel_id
    AND t.id=chat_wake_deliveries.conversation_id AND t.status='archived');
