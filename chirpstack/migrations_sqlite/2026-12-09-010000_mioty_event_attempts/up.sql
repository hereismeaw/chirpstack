-- Failed delivery attempts. The outbox drops the event when this reaches the limit.
ALTER TABLE mioty_event ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
