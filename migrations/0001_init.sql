-- osbx-code initial database schema
-- Requires PostgreSQL 17+ with pgcrypto and pgvector extensions.

CREATE EXTENSION IF NOT EXISTS pgcrypto;
CREATE EXTENSION IF NOT EXISTS vector;

-- ---------------------------------------------------------------------------
-- Helper Functions
-- ---------------------------------------------------------------------------

-- Immutable helper for indexing TEXT[] fields inside generated tsvector columns.
CREATE OR REPLACE FUNCTION osbx_array_to_text(arr TEXT[])
RETURNS TEXT
LANGUAGE SQL
IMMUTABLE
AS $$
    SELECT coalesce(array_to_string(arr, ' '), '');
$$;

-- Standard updated_at trigger function.
CREATE OR REPLACE FUNCTION osbx_set_updated_at()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    NEW.updated_at = now();
    RETURN NEW;
END;
$$;

-- ---------------------------------------------------------------------------
-- 1. Identity & Auth (Single-User Local-First, osbx-control Multi-User Ready)
-- ---------------------------------------------------------------------------

CREATE TABLE users (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    external_subject TEXT UNIQUE,
    username         TEXT NOT NULL UNIQUE,
    display_name     TEXT NOT NULL,
    email            TEXT,
    role             TEXT NOT NULL DEFAULT 'member'
                     CHECK (role IN ('admin', 'member', 'viewer')),
    is_active        BOOLEAN NOT NULL DEFAULT TRUE,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TRIGGER trg_users_updated_at
    BEFORE UPDATE ON users
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

-- Seed default local admin principal for zero-friction single-user local mode.
INSERT INTO users (id, username, display_name, role, is_active)
VALUES (
    '00000000-0000-0000-0000-000000000001',
    'local-admin',
    'Local Admin',
    'admin',
    TRUE
)
ON CONFLICT (id) DO NOTHING;

CREATE TABLE auth_tokens (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id      UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    token_hash   TEXT NOT NULL UNIQUE,
    token_prefix TEXT NOT NULL,
    scopes       TEXT[] NOT NULL DEFAULT ARRAY['*']::TEXT[],
    last_used_at TIMESTAMPTZ,
    expires_at   TIMESTAMPTZ,
    revoked_at   TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_auth_tokens_user_id ON auth_tokens (user_id);
CREATE INDEX idx_auth_tokens_active ON auth_tokens (token_hash) WHERE revoked_at IS NULL;

-- ---------------------------------------------------------------------------
-- 2. Projects, Sandboxes, Enrollment & Agent Setup
-- ---------------------------------------------------------------------------

CREATE TABLE projects (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id  UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000001'
                   REFERENCES users(id) ON DELETE CASCADE,
    slug           TEXT NOT NULL,
    name           TEXT NOT NULL,
    description    TEXT NOT NULL DEFAULT '',
    repo_url       TEXT,
    default_branch TEXT NOT NULL DEFAULT 'main',
    metadata       JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (owner_user_id, slug)
);

CREATE INDEX idx_projects_owner ON projects (owner_user_id);

CREATE TRIGGER trg_projects_updated_at
    BEFORE UPDATE ON projects
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

CREATE TABLE enrollment_tokens (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000001'
                  REFERENCES users(id) ON DELETE CASCADE,
    project_id    UUID REFERENCES projects(id) ON DELETE SET NULL,
    name          TEXT NOT NULL,
    token_hash    TEXT NOT NULL UNIQUE,
    token_prefix  TEXT NOT NULL,
    reusable      BOOLEAN NOT NULL DEFAULT FALSE,
    max_uses      INT CHECK (max_uses IS NULL OR max_uses > 0),
    use_count     INT NOT NULL DEFAULT 0 CHECK (use_count >= 0),
    expires_at    TIMESTAMPTZ,
    revoked_at    TIMESTAMPTZ,
    last_used_at  TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_enrollment_tokens_owner ON enrollment_tokens (owner_user_id);
CREATE INDEX idx_enrollment_tokens_project ON enrollment_tokens (project_id);
CREATE INDEX idx_enrollment_tokens_active ON enrollment_tokens (token_hash) WHERE revoked_at IS NULL;

CREATE TABLE sandboxes (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id       UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000001'
                        REFERENCES users(id) ON DELETE CASCADE,
    project_id          UUID REFERENCES projects(id) ON DELETE SET NULL,
    enrollment_token_id UUID REFERENCES enrollment_tokens(id) ON DELETE SET NULL,
    name                TEXT NOT NULL,
    hostname            TEXT,
    token_hash          TEXT NOT NULL UNIQUE,
    status              TEXT NOT NULL DEFAULT 'offline'
                        CHECK (status IN ('online', 'offline', 'revoked')),
    workspace_path      TEXT NOT NULL DEFAULT '/workspace',
    git_remote          TEXT,
    git_branch          TEXT,
    git_head_sha        TEXT,
    agent_version       TEXT,
    harnesses           JSONB NOT NULL DEFAULT '[]'::jsonb,
    secret_slots        JSONB NOT NULL DEFAULT '[]'::jsonb,
    gortex_status       JSONB NOT NULL DEFAULT '{}'::jsonb,
    mcp_status          JSONB NOT NULL DEFAULT '{}'::jsonb,
    metadata            JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at        TIMESTAMPTZ,
    revoked_at          TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_sandboxes_owner ON sandboxes (owner_user_id);
CREATE INDEX idx_sandboxes_project ON sandboxes (project_id);
CREATE INDEX idx_sandboxes_status ON sandboxes (status);
CREATE INDEX idx_sandboxes_active_token ON sandboxes (token_hash) WHERE revoked_at IS NULL;

CREATE TRIGGER trg_sandboxes_updated_at
    BEFORE UPDATE ON sandboxes
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

CREATE TABLE agent_setup_profiles (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id           UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000001'
                            REFERENCES users(id) ON DELETE CASCADE,
    project_id              UUID REFERENCES projects(id) ON DELETE CASCADE,
    sandbox_id              UUID REFERENCES sandboxes(id) ON DELETE CASCADE,
    mcp_servers             JSONB NOT NULL DEFAULT '[]'::jsonb,
    instructions            TEXT NOT NULL DEFAULT '',
    skills                  JSONB NOT NULL DEFAULT '[]'::jsonb,
    default_harness         TEXT,
    default_model           TEXT,
    default_effort          TEXT,
    default_permission_mode TEXT NOT NULL DEFAULT 'default',
    default_account_slot    TEXT,
    allowed_account_slots   TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    presets                 JSONB NOT NULL DEFAULT '{}'::jsonb,
    revision                BIGINT NOT NULL DEFAULT 1,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (project_id IS NOT NULL OR sandbox_id IS NOT NULL)
);

CREATE UNIQUE INDEX uq_agent_setup_project_default
    ON agent_setup_profiles (project_id)
    WHERE sandbox_id IS NULL;

CREATE UNIQUE INDEX uq_agent_setup_sandbox_override
    ON agent_setup_profiles (sandbox_id)
    WHERE sandbox_id IS NOT NULL;

CREATE TRIGGER trg_agent_setup_profiles_updated_at
    BEFORE UPDATE ON agent_setup_profiles
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

-- ---------------------------------------------------------------------------
-- 3. Threads, Turns & Streaming Turn Events
-- ---------------------------------------------------------------------------

CREATE TABLE threads (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id     UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000001'
                      REFERENCES users(id) ON DELETE CASCADE,
    project_id        UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sandbox_id        UUID REFERENCES sandboxes(id) ON DELETE SET NULL,
    title             TEXT NOT NULL DEFAULT 'New Thread',
    status            TEXT NOT NULL DEFAULT 'idle'
                      CHECK (status IN ('idle', 'working', 'waiting_prompt', 'error', 'archived')),
    harness           TEXT NOT NULL DEFAULT 'claude',
    model             TEXT,
    effort            TEXT,
    permission_mode   TEXT NOT NULL DEFAULT 'default',
    account_slot      TEXT,
    worktree_mode     TEXT NOT NULL DEFAULT 'workspace_root'
                      CHECK (worktree_mode IN ('workspace_root', 'worktree')),
    worktree_path     TEXT,
    worktree_branch   TEXT,
    base_ref          TEXT,
    native_session_id TEXT,
    notes_document_id UUID,
    metadata          JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_activity_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_threads_owner ON threads (owner_user_id);
CREATE INDEX idx_threads_project_activity ON threads (project_id, last_activity_at DESC);
CREATE INDEX idx_threads_sandbox ON threads (sandbox_id);
CREATE INDEX idx_threads_status ON threads (status);

CREATE TRIGGER trg_threads_updated_at
    BEFORE UPDATE ON threads
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

CREATE TABLE turns (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    thread_id          UUID NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_number        INT NOT NULL CHECK (turn_number > 0),
    prompt             TEXT NOT NULL,
    status             TEXT NOT NULL DEFAULT 'queued'
                       CHECK (status IN ('queued', 'running', 'waiting_prompt', 'completed', 'interrupted', 'failed')),
    harness            TEXT NOT NULL,
    model              TEXT,
    effort             TEXT,
    permission_mode    TEXT NOT NULL DEFAULT 'default',
    account_slot       TEXT,
    input_tokens       BIGINT NOT NULL DEFAULT 0,
    output_tokens      BIGINT NOT NULL DEFAULT 0,
    cache_read_tokens  BIGINT NOT NULL DEFAULT 0,
    cache_write_tokens BIGINT NOT NULL DEFAULT 0,
    cost_usd           DOUBLE PRECISION,
    error_message      TEXT,
    distilled_at       TIMESTAMPTZ,
    started_at         TIMESTAMPTZ,
    completed_at       TIMESTAMPTZ,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (thread_id, turn_number)
);

CREATE INDEX idx_turns_thread_number ON turns (thread_id, turn_number DESC);
CREATE INDEX idx_turns_status ON turns (status);
CREATE INDEX idx_turns_undistilled ON turns (completed_at) WHERE status = 'completed' AND distilled_at IS NULL;

CREATE TABLE turn_events (
    id         BIGSERIAL PRIMARY KEY,
    turn_id    UUID NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    thread_id  UUID NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    seq        BIGINT NOT NULL CHECK (seq >= 0),
    event_type TEXT NOT NULL,
    payload    JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (turn_id, seq)
);

CREATE INDEX idx_turn_events_turn_seq ON turn_events (turn_id, seq ASC);
CREATE INDEX idx_turn_events_thread_id ON turn_events (thread_id, id ASC);
CREATE INDEX idx_turn_events_type ON turn_events (turn_id, event_type);

-- ---------------------------------------------------------------------------
-- 4. Project Brains (Multi-Repo Knowledge, Hybrid FTS + pgvector, Indexing)
-- ---------------------------------------------------------------------------

CREATE TABLE brains (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id       UUID NOT NULL DEFAULT '00000000-0000-0000-0000-000000000001'
                        REFERENCES users(id) ON DELETE CASCADE,
    slug                TEXT NOT NULL,
    name                TEXT NOT NULL,
    description         TEXT NOT NULL DEFAULT '',
    graph_key           TEXT NOT NULL UNIQUE,
    llm_provider_config JSONB NOT NULL DEFAULT '{}'::jsonb,
    embedding_model     TEXT NOT NULL DEFAULT 'BAAI/bge-small-en-v1.5',
    indexing_status     TEXT NOT NULL DEFAULT 'idle'
                        CHECK (indexing_status IN ('idle', 'queued', 'indexing', 'ready', 'error')),
    last_indexed_at     TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (owner_user_id, slug)
);

CREATE INDEX idx_brains_owner ON brains (owner_user_id);

CREATE TRIGGER trg_brains_updated_at
    BEFORE UPDATE ON brains
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

-- Many-to-one binding: multiple Projects can share one Brain; each Project binds to at most one Brain.
CREATE TABLE brain_projects (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    brain_id         UUID NOT NULL REFERENCES brains(id) ON DELETE CASCADE,
    project_id       UUID NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    repo_slug        TEXT NOT NULL,
    git_url          TEXT,
    last_indexed_sha TEXT,
    last_indexed_at  TIMESTAMPTZ,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (project_id),
    UNIQUE (brain_id, repo_slug)
);

CREATE INDEX idx_brain_projects_brain ON brain_projects (brain_id);

CREATE TRIGGER trg_brain_projects_updated_at
    BEFORE UPDATE ON brain_projects
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

CREATE TABLE brain_documents (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    brain_id          UUID NOT NULL REFERENCES brains(id) ON DELETE CASCADE,
    project_id        UUID REFERENCES projects(id) ON DELETE SET NULL,
    thread_id         UUID REFERENCES threads(id) ON DELETE SET NULL,
    repo_slug         TEXT,
    kind              TEXT NOT NULL CHECK (kind IN ('notes', 'doc', 'skill', 'memory')),
    title             TEXT NOT NULL,
    content           TEXT NOT NULL,
    anchored_node_ids TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    metadata          JSONB NOT NULL DEFAULT '{}'::jsonb,
    status            TEXT NOT NULL DEFAULT 'active'
                      CHECK (status IN ('active', 'pending_curation', 'archived', 'superseded')),
    tsv               TSVECTOR GENERATED ALWAYS AS (
                          setweight(to_tsvector('english', coalesce(title, '')), 'A') ||
                          setweight(to_tsvector('english', coalesce(content, '')), 'B')
                      ) STORED,
    embedding         vector(384),
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_brain_documents_brain_kind ON brain_documents (brain_id, kind, status);
CREATE INDEX idx_brain_documents_brain_repo ON brain_documents (brain_id, repo_slug);
CREATE INDEX idx_brain_documents_thread ON brain_documents (thread_id) WHERE thread_id IS NOT NULL;
CREATE INDEX idx_brain_documents_anchored_nodes_gin ON brain_documents USING gin (anchored_node_ids);
CREATE INDEX idx_brain_documents_tsv_gin ON brain_documents USING gin (tsv);
CREATE INDEX idx_brain_documents_embedding_hnsw
    ON brain_documents USING hnsw (embedding vector_cosine_ops);

CREATE TRIGGER trg_brain_documents_updated_at
    BEFORE UPDATE ON brain_documents
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

-- Link threads.notes_document_id to brain_documents now that both tables exist.
ALTER TABLE threads
    ADD CONSTRAINT fk_threads_notes_document
    FOREIGN KEY (notes_document_id) REFERENCES brain_documents(id) ON DELETE SET NULL;

-- Hybrid lexical + vector index over FalkorDB knowledge graph nodes for semantic find_entity.
CREATE TABLE brain_node_embeddings (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    brain_id    UUID NOT NULL REFERENCES brains(id) ON DELETE CASCADE,
    node_id     TEXT NOT NULL,
    node_type   TEXT NOT NULL,
    repo_slug   TEXT,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    aliases     TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    evidence    TEXT,
    confidence  DOUBLE PRECISION NOT NULL DEFAULT 1.0,
    indexed_sha TEXT,
    tsv         TSVECTOR GENERATED ALWAYS AS (
                    setweight(to_tsvector('english', coalesce(name, '')), 'A') ||
                    setweight(to_tsvector('english', osbx_array_to_text(aliases)), 'A') ||
                    setweight(to_tsvector('english', coalesce(description, '')), 'B') ||
                    setweight(to_tsvector('english', coalesce(evidence, '')), 'C')
                ) STORED,
    embedding   vector(384),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (brain_id, node_id)
);

CREATE INDEX idx_brain_node_embeddings_brain_type ON brain_node_embeddings (brain_id, node_type);
CREATE INDEX idx_brain_node_embeddings_brain_repo ON brain_node_embeddings (brain_id, repo_slug);
CREATE INDEX idx_brain_node_embeddings_aliases_gin ON brain_node_embeddings USING gin (aliases);
CREATE INDEX idx_brain_node_embeddings_tsv_gin ON brain_node_embeddings USING gin (tsv);
CREATE INDEX idx_brain_node_embeddings_embedding_hnsw
    ON brain_node_embeddings USING hnsw (embedding vector_cosine_ops);

CREATE TRIGGER trg_brain_node_embeddings_updated_at
    BEFORE UPDATE ON brain_node_embeddings
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

-- Cached indexed source snapshots for cross-repo source_read & source_search even when sibling sandboxes are offline.
CREATE TABLE brain_repo_files (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    brain_id     UUID NOT NULL REFERENCES brains(id) ON DELETE CASCADE,
    project_id   UUID REFERENCES projects(id) ON DELETE SET NULL,
    repo_slug    TEXT NOT NULL,
    commit_sha   TEXT NOT NULL,
    path         TEXT NOT NULL,
    language     TEXT,
    size_bytes   INT NOT NULL DEFAULT 0 CHECK (size_bytes >= 0),
    content_text TEXT NOT NULL,
    tsv          TSVECTOR GENERATED ALWAYS AS (
                     setweight(to_tsvector('simple', coalesce(path, '')), 'A') ||
                     setweight(to_tsvector('simple', coalesce(content_text, '')), 'B')
                 ) STORED,
    indexed_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (brain_id, repo_slug, path)
);

CREATE INDEX idx_brain_repo_files_brain_repo ON brain_repo_files (brain_id, repo_slug);
CREATE INDEX idx_brain_repo_files_commit ON brain_repo_files (brain_id, repo_slug, commit_sha);
CREATE INDEX idx_brain_repo_files_tsv_gin ON brain_repo_files USING gin (tsv);

-- Graph correction flags submitted via MCP correct_graph for background verification & application.
CREATE TABLE brain_graph_flags (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    brain_id           UUID NOT NULL REFERENCES brains(id) ON DELETE CASCADE,
    project_id         UUID REFERENCES projects(id) ON DELETE SET NULL,
    thread_id          UUID REFERENCES threads(id) ON DELETE SET NULL,
    target_kind        TEXT NOT NULL
                       CHECK (target_kind IN ('node', 'edge', 'missing_node', 'missing_edge')),
    target_id          TEXT,
    issue              TEXT NOT NULL,
    suggested_fix      TEXT,
    evidence           TEXT,
    status             TEXT NOT NULL DEFAULT 'pending'
                       CHECK (status IN ('pending', 'verified', 'applied', 'rejected')),
    verification_notes TEXT,
    created_by         TEXT NOT NULL DEFAULT 'agent',
    resolved_at        TIMESTAMPTZ,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_brain_graph_flags_brain_status ON brain_graph_flags (brain_id, status);
CREATE INDEX idx_brain_graph_flags_created ON brain_graph_flags (brain_id, created_at DESC);

CREATE TRIGGER trg_brain_graph_flags_updated_at
    BEFORE UPDATE ON brain_graph_flags
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();

-- Repository indexing job history & progress tracking.
CREATE TABLE brain_index_jobs (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    brain_id         UUID NOT NULL REFERENCES brains(id) ON DELETE CASCADE,
    project_id       UUID REFERENCES projects(id) ON DELETE SET NULL,
    sandbox_id       UUID REFERENCES sandboxes(id) ON DELETE SET NULL,
    mode             TEXT NOT NULL DEFAULT 'incremental'
                     CHECK (mode IN ('incremental', 'full')),
    status           TEXT NOT NULL DEFAULT 'queued'
                     CHECK (status IN ('queued', 'running', 'completed', 'failed', 'cancelled')),
    from_sha         TEXT,
    to_sha           TEXT,
    used_gortex      BOOLEAN NOT NULL DEFAULT FALSE,
    files_processed  INT NOT NULL DEFAULT 0 CHECK (files_processed >= 0),
    nodes_upserted   INT NOT NULL DEFAULT 0 CHECK (nodes_upserted >= 0),
    edges_upserted   INT NOT NULL DEFAULT 0 CHECK (edges_upserted >= 0),
    progress_message TEXT,
    error_message    TEXT,
    started_at       TIMESTAMPTZ,
    completed_at     TIMESTAMPTZ,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_brain_index_jobs_brain_created ON brain_index_jobs (brain_id, created_at DESC);
CREATE INDEX idx_brain_index_jobs_status ON brain_index_jobs (status);

CREATE TRIGGER trg_brain_index_jobs_updated_at
    BEFORE UPDATE ON brain_index_jobs
    FOR EACH ROW EXECUTE FUNCTION osbx_set_updated_at();
