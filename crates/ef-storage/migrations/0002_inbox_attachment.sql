-- Migration 0002: Device-local attachment metadata for F1 image captures (never synced directly).

CREATE TABLE IF NOT EXISTS inbox_attachment (
    id            TEXT PRIMARY KEY,
    inbox_item_id TEXT NOT NULL,
    file_path     TEXT NOT NULL,
    mime_type     TEXT NOT NULL,
    byte_size     INTEGER NOT NULL CHECK (byte_size >= 0),
    sha256        TEXT NOT NULL,
    created_at    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_inbox_attachment_item
    ON inbox_attachment(inbox_item_id, created_at ASC);
