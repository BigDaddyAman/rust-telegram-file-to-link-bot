CREATE TABLE IF NOT EXISTS files (
    file_id TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    name TEXT NOT NULL,
    downloads INTEGER NOT NULL DEFAULT 0,
    file_size BIGINT,
    expires_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);

ALTER TABLE files ADD COLUMN IF NOT EXISTS backend TEXT;
UPDATE files SET backend = CASE
    WHEN path ~ '^([0-9]+|u-[0-9a-fA-F]{32})/[0-9a-fA-F]{32}$' THEN 's3'
    WHEN strpos(path, '/') > 0 OR strpos(path, chr(92)) > 0 THEN 'local'
    ELSE 's3'
END WHERE backend IS NULL;
ALTER TABLE files ADD COLUMN IF NOT EXISTS delete_pending BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE files ADD COLUMN IF NOT EXISTS storage_target TEXT;

CREATE TABLE IF NOT EXISTS pending_uploads (
    file_id TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    backend TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

ALTER TABLE pending_uploads ADD COLUMN IF NOT EXISTS multipart_id TEXT;
ALTER TABLE pending_uploads ADD COLUMN IF NOT EXISTS storage_target TEXT;

CREATE TABLE IF NOT EXISTS upload_receipts (
    message_key BYTEA PRIMARY KEY,
    file_id TEXT UNIQUE NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS pending_links (
    file_id TEXT PRIMARY KEY REFERENCES files(file_id) ON DELETE CASCADE,
    bot_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    status_id INTEGER,
    retry_requested BOOLEAN NOT NULL DEFAULT FALSE,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_pending_links_due
ON pending_links (bot_id, next_attempt);

CREATE INDEX IF NOT EXISTS idx_files_expires
ON files (expires_at);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

INSERT INTO settings (key, value) VALUES
  ('cleanup_enabled', 'true')
ON CONFLICT (key) DO NOTHING;
