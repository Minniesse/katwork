-- Evidence reports and their per-claim checks (SP2a Task 12). A verification pass appends one
-- `evidence_reports` row, or an explicit `unavailable` one, and every check it ran as
-- `claim_checks` rows. Both tables are append-only: a trigger refuses UPDATE and DELETE. A later
-- task replaces the trigger function with one that allows audited redaction.

-- `claim_checks.model_call_id` is a composite foreign key; the judge task fills it.
ALTER TABLE model_calls ADD CONSTRAINT model_calls_id_workspace_id_key UNIQUE (id, workspace_id);

-- One row per pass over one artifact version. `job_id` and `run_id` are both set, or both NULL (a
-- re-verification after a deletion belongs to no job). `report` and the counts are set exactly
-- for `outcome = 'report'`; an `unavailable` row holds the code that says why.
CREATE TABLE evidence_reports (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces (id),
    artifact_version_id UUID NOT NULL,
    job_id UUID NULL,
    run_id UUID NULL,
    outcome TEXT NOT NULL,
    code TEXT NULL,
    verifier_version INT NOT NULL,
    passed INT NULL, failed INT NULL, unverified INT NULL,
    report JSONB NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (id, workspace_id),
    FOREIGN KEY (artifact_version_id, workspace_id) REFERENCES artifact_versions (id, workspace_id),
    FOREIGN KEY (job_id, workspace_id) REFERENCES jobs (id, workspace_id),
    FOREIGN KEY (run_id, workspace_id) REFERENCES runs (id, workspace_id),
    CONSTRAINT evidence_reports_outcome_check CHECK (outcome IN ('report', 'unavailable')),
    CONSTRAINT evidence_reports_shape_check CHECK (
        (outcome = 'report' AND code IS NULL AND passed IS NOT NULL AND failed IS NOT NULL
            AND unverified IS NOT NULL AND report IS NOT NULL)
        OR (outcome = 'unavailable' AND code IS NOT NULL AND code <> '' AND passed IS NULL
            AND failed IS NULL AND unverified IS NULL AND report IS NULL)),
    CONSTRAINT evidence_reports_counts_check CHECK (passed >= 0 AND failed >= 0 AND unverified >= 0),
    CONSTRAINT evidence_reports_job_run_check CHECK ((job_id IS NULL) = (run_id IS NULL)),
    CONSTRAINT evidence_reports_verifier_check CHECK (verifier_version >= 1)
);
CREATE INDEX evidence_reports_job ON evidence_reports (workspace_id, job_id);
-- The route's "latest row of a version" read.
CREATE INDEX evidence_reports_latest
    ON evidence_reports (workspace_id, artifact_version_id, created_at DESC, id DESC);

-- One row per check of one claim in one pass. The judge columns stay NULL until the judge task.
CREATE TABLE claim_checks (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces (id),
    report_id UUID NOT NULL,
    claim_id UUID NOT NULL,
    ref_ordinal INT NULL,
    method TEXT NOT NULL, verdict TEXT NOT NULL, basis TEXT NOT NULL, code TEXT NOT NULL,
    detail JSONB NOT NULL,
    origin TEXT NOT NULL,
    advisory BOOLEAN NOT NULL,
    verifier_version INT NOT NULL,
    judge_provider TEXT NULL, judge_model TEXT NULL, same_provider BOOLEAN NULL,
    model_call_id UUID NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (id, workspace_id),
    FOREIGN KEY (report_id, workspace_id) REFERENCES evidence_reports (id, workspace_id),
    FOREIGN KEY (claim_id, workspace_id) REFERENCES claims (id, workspace_id),
    FOREIGN KEY (model_call_id, workspace_id) REFERENCES model_calls (id, workspace_id),
    CONSTRAINT claim_checks_method_check CHECK (method IN ('resolve','quote','qualifier','number',
        'date','cell','arithmetic','amount_words','judge','human')),
    CONSTRAINT claim_checks_verdict_check
        CHECK (verdict IN ('supported','unsupported','contradicted','inconclusive')),
    CONSTRAINT claim_checks_basis_check CHECK (basis IN ('exact','derived','judged','none')),
    CONSTRAINT claim_checks_code_check CHECK (code <> ''),
    CONSTRAINT claim_checks_origin_check CHECK (origin IN ('harness')),
    CONSTRAINT claim_checks_ref_ordinal_check CHECK (ref_ordinal >= 0),
    CONSTRAINT claim_checks_verifier_check CHECK (verifier_version >= 1),
    CONSTRAINT claim_checks_judge_check CHECK (
        (judge_provider IS NULL AND judge_model IS NULL AND same_provider IS NULL)
        OR (judge_provider IS NOT NULL AND judge_model IS NOT NULL AND same_provider IS NOT NULL))
);
CREATE INDEX claim_checks_report ON claim_checks (report_id);

-- Append-only: UPDATE and DELETE raise (SQLSTATE P0001). TRUNCATE is not covered.
CREATE FUNCTION evidence_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION '% on % is not allowed: evidence rows are append-only', TG_OP, TG_TABLE_NAME;
END $$;
CREATE TRIGGER evidence_reports_append_only BEFORE UPDATE OR DELETE ON evidence_reports
    FOR EACH ROW EXECUTE FUNCTION evidence_append_only();
CREATE TRIGGER claim_checks_append_only BEFORE UPDATE OR DELETE ON claim_checks
    FOR EACH ROW EXECUTE FUNCTION evidence_append_only();

-- The run's outputs, for the pass and for conclusion's count.
CREATE INDEX artifact_versions_run ON artifact_versions (workspace_id, run_id) WHERE run_id IS NOT NULL;
-- Reply cards: the evidence events a job's conclusion published.
CREATE INDEX events_evidence ON events (thread_id, seq) WHERE kind = 'katwork.evidence';
