-- Migration 1: initial schema, verbatim from docs/BACKEND_SCHEMA.md §2.
-- foreign_keys is a per-connection PRAGMA set by Database::open, not part of the migration.
CREATE TABLE project (
  id TEXT PRIMARY KEY NOT NULL,
  root_path TEXT NOT NULL,
  root_key TEXT NOT NULL UNIQUE,
  display_name TEXT NOT NULL,
  trusted INTEGER NOT NULL DEFAULT 0 CHECK (trusted IN (0,1)),
  created_at TEXT NOT NULL,
  last_opened_at TEXT NOT NULL
);
CREATE TABLE project_settings (
  project_id TEXT PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE,
  root_tex TEXT,
  engine TEXT NOT NULL DEFAULT 'pdflatex' CHECK (engine IN ('pdflatex','xelatex','lualatex')),
  auto_build INTEGER NOT NULL DEFAULT 1 CHECK (auto_build IN (0,1)), -- effective only with Trust
  auto_save INTEGER NOT NULL DEFAULT 0 CHECK (auto_save IN (0,1)),
  debounce_ms INTEGER NOT NULL DEFAULT 800 CHECK (debounce_ms BETWEEN 300 AND 3000),
  timeout_seconds INTEGER NOT NULL DEFAULT 120 CHECK (timeout_seconds BETWEEN 30 AND 600),
  shell_escape TEXT NOT NULL DEFAULT 'off' CHECK (shell_escape IN ('off','restricted'))
);
CREATE TABLE app_setting (
  key TEXT PRIMARY KEY NOT NULL,
  value_json TEXT NOT NULL CHECK (json_valid(value_json)),
  updated_at TEXT NOT NULL
);
CREATE TABLE session (
  project_id TEXT PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE,
  active_path TEXT,
  layout_json TEXT NOT NULL CHECK (json_valid(layout_json)),
  viewer_json TEXT NOT NULL CHECK (json_valid(viewer_json)),
  updated_at TEXT NOT NULL
);
CREATE TABLE session_tab (
  project_id TEXT NOT NULL REFERENCES session(project_id) ON DELETE CASCADE,
  relative_path TEXT NOT NULL,
  tab_order INTEGER NOT NULL CHECK (tab_order >= 0),
  cursor_line INTEGER NOT NULL CHECK (cursor_line >= 0),
  cursor_character INTEGER NOT NULL CHECK (cursor_character >= 0),
  scroll_top REAL NOT NULL DEFAULT 0 CHECK (scroll_top >= 0),
  PRIMARY KEY (project_id, relative_path),
  UNIQUE (project_id, tab_order)
);
CREATE TABLE draft (
  project_id TEXT NOT NULL REFERENCES project(id) ON DELETE CASCADE,
  relative_path TEXT NOT NULL,
  base_hash TEXT,
  content TEXT NOT NULL,
  eol TEXT NOT NULL CHECK (eol IN ('LF','CRLF','MIXED')),
  bom INTEGER NOT NULL CHECK (bom IN (0,1)),
  editor_generation TEXT NOT NULL,
  buffer_version INTEGER NOT NULL CHECK (buffer_version >= 0),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (project_id, relative_path)
);
CREATE TABLE build (
  id TEXT PRIMARY KEY NOT NULL,
  project_id TEXT NOT NULL REFERENCES project(id) ON DELETE CASCADE,
  root_tex TEXT NOT NULL,
  engine TEXT NOT NULL CHECK (engine IN ('pdflatex','xelatex','lualatex')),
  trigger TEXT NOT NULL CHECK (trigger IN ('manual','auto')),
  status TEXT NOT NULL CHECK (status IN ('preparing','running','validating','succeeded','failed','canceled','interrupted')),
  started_at TEXT NOT NULL,
  finished_at TEXT,
  exit_code INTEGER,
  error_code TEXT,
  manifest_key TEXT,
  log_key TEXT,
  log_truncated INTEGER NOT NULL DEFAULT 0 CHECK (log_truncated IN (0,1)),
  UNIQUE (project_id, id)
);
CREATE INDEX idx_build_recent ON build(project_id, started_at DESC);
CREATE TABLE artifact (
  id TEXT PRIMARY KEY NOT NULL,
  project_id TEXT NOT NULL,
  build_id TEXT NOT NULL UNIQUE,
  pdf_key TEXT NOT NULL,
  synctex_key TEXT,
  pdf_sha256 TEXT NOT NULL,
  byte_length INTEGER NOT NULL CHECK (byte_length > 0),
  viewer_validated INTEGER NOT NULL DEFAULT 0 CHECK (viewer_validated IN (0,1)),
  created_at TEXT NOT NULL,
  UNIQUE (project_id, id),
  FOREIGN KEY (project_id,build_id) REFERENCES build(project_id,id) ON DELETE CASCADE
);
CREATE TABLE last_good_artifact (
  project_id TEXT NOT NULL REFERENCES project(id) ON DELETE CASCADE,
  root_tex TEXT NOT NULL,
  artifact_id TEXT NOT NULL,
  PRIMARY KEY (project_id, root_tex),
  FOREIGN KEY (project_id,artifact_id) REFERENCES artifact(project_id,id) ON DELETE CASCADE
);
