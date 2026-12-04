#[derive(Debug, thiserror::Error)]
pub enum KatError {
    #[error("job_already_finished")]
    JobAlreadyFinished,
    #[error("job_not_awaiting_input")]
    JobNotAwaitingInput,
    #[error("busy")]
    Busy,
    #[error("invalid_cursor")]
    InvalidCursor,
    #[error("too_many_streams")]
    TooManyStreams,
    #[error("message_too_large")]
    MessageTooLarge,
    #[error("message_empty")]
    MessageEmpty,
    #[error("message_invalid")]
    MessageInvalid,
    #[error("client_msg_id_invalid")]
    ClientMsgIdInvalid,
    #[error("client_msg_id_too_long")]
    ClientMsgIdTooLong,
    #[error("client_msg_id_conflict")]
    ClientMsgIdConflict,
    #[error("thread_title_invalid")]
    ThreadTitleInvalid,

    #[error("kat_name_conflict")]
    KatNameConflict,
    #[error("default_space_required")]
    DefaultSpaceRequired,
    #[error("grant_in_use")]
    GrantInUse,
    #[error("team_lead_conflict")]
    TeamLeadConflict,
    #[error("team_lead_required")]
    TeamLeadRequired,
    #[error("kat_not_in_space")]
    KatNotInSpace,

    #[error("not_found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("space_policy_required")]
    SpacePolicyRequired,
    #[error("unauthenticated")]
    Unauthenticated,
    #[error("reset_token_invalid")]
    ResetTokenInvalid,
    #[error("invite_token_invalid")]
    InviteTokenInvalid,
    #[error("user_exists")]
    UserExists,
    #[error("workspace_ambiguous")]
    WorkspaceAmbiguous,
    #[error("member_exists")]
    MemberExists,
    #[error("last_owner_required")]
    LastOwnerRequired,
    #[error("smtp_unconfigured")]
    SmtpUnconfigured,
    #[error("password_invalid")]
    PasswordInvalid,
    #[error("rate_limited")]
    RateLimited { retry_after_secs: u64 },
    #[error("request_invalid")]
    RequestInvalid,
    #[error("body_too_large")]
    BodyTooLarge,
    #[error("auth_busy")]
    AuthBusy,
    #[error("auth_failed")]
    AuthFailed,
    #[error("mail_delivery_failed")]
    MailDeliveryFailed,

    #[error("host_not_allowed")]
    HostNotAllowed,
    #[error("cross_site_request")]
    CrossSiteRequest,
    #[error("json_required")]
    JsonRequired,
    /// Names the variable (or flag) that failed, never its value.
    #[error("config_invalid ({var})")]
    ConfigInvalid { var: &'static str },
    #[error("command_invalid")]
    CommandInvalid,
    #[error("migration_required")]
    MigrationRequired,
    #[error("link_not_printed")]
    LinkNotPrinted,
    #[error("database_unavailable")]
    DatabaseUnavailable(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("database_error")]
    Database(#[source] sqlx::Error),
    #[error("migration_failed")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("lease_lost")]
    LeaseLost,
    #[error("io_error")]
    Io(#[from] std::io::Error),

    #[error("file_name_invalid")]
    FileNameInvalid,
    #[error("file_type_unsupported")]
    FileTypeUnsupported,
    /// A text-named file that is neither UTF-8 nor UTF-16 with a BOM (TIS-620, Windows-874).
    #[error("file_encoding_unsupported")]
    FileEncodingUnsupported,
    /// An upload whose body is not `application/octet-stream`.
    #[error("octet_stream_required")]
    OctetStreamRequired,
    #[error("too_many_uploads")]
    TooManyUploads,
    #[error("upload_too_slow")]
    UploadTooSlow,
    /// The disk is below the free-space floor, or the filesystem reported it full.
    #[error("storage_full")]
    StorageFull,
    #[error("storage_quota_exceeded")]
    StorageQuotaExceeded,
    /// A blob's bytes no longer match its SHA-256 or its length.
    #[error("blob_corrupt")]
    BlobCorrupt,
    #[error("span_mismatch")]
    SpanMismatch,
    /// An input is never versioned.
    #[error("artifact_immutable")]
    ArtifactImmutable,
    /// A writer's source that is missing, in another workspace or deleted: a tool error, never
    /// an API code.
    #[error("citation_unknown")]
    CitationUnknown,
    /// A verification pass that could not run or finish (a parser refusal, a source of another
    /// Space, a deadline): a pass error and a tool error, never an API code.
    #[error("verification_unavailable")]
    VerificationUnavailable,
}

/// The API error codes the SP2a plan adds, which the web copy covers: every one is a
/// `KatError::code` except `doc_pool_wedged`, which only `/healthz` returns. Later tasks append
/// theirs.
pub const API_CODES: &[&str] = &[
    "file_name_invalid",
    "file_type_unsupported",
    "file_encoding_unsupported",
    "octet_stream_required",
    "too_many_uploads",
    "upload_too_slow",
    "storage_full",
    "storage_quota_exceeded",
    "blob_corrupt",
    "span_mismatch",
    "artifact_immutable",
    "doc_pool_wedged",
];

impl From<sqlx::Error> for KatError {
    fn from(error: sqlx::Error) -> Self {
        if error.as_database_error().and_then(|e| e.code()).as_deref() == Some("55P03") {
            return Self::Busy;
        }
        match error {
            sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::Io(_)
            | sqlx::Error::Tls(_) => Self::DatabaseUnavailable(Box::new(error)),
            _ => Self::Database(error),
        }
    }
}

impl KatError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::JobAlreadyFinished => "job_already_finished",
            Self::JobNotAwaitingInput => "job_not_awaiting_input",
            Self::Busy => "busy",
            Self::InvalidCursor => "invalid_cursor",
            Self::TooManyStreams => "too_many_streams",
            Self::MessageTooLarge => "message_too_large",
            Self::MessageEmpty => "message_empty",
            Self::MessageInvalid => "message_invalid",
            Self::ClientMsgIdInvalid => "client_msg_id_invalid",
            Self::ClientMsgIdTooLong => "client_msg_id_too_long",
            Self::ClientMsgIdConflict => "client_msg_id_conflict",
            Self::ThreadTitleInvalid => "thread_title_invalid",

            Self::KatNameConflict => "kat_name_conflict",
            Self::DefaultSpaceRequired => "default_space_required",
            Self::GrantInUse => "grant_in_use",
            Self::TeamLeadConflict => "team_lead_conflict",
            Self::TeamLeadRequired => "team_lead_required",
            Self::KatNotInSpace => "kat_not_in_space",

            Self::NotFound => "not_found",
            Self::Forbidden => "forbidden",
            Self::SpacePolicyRequired => "space_policy_required",
            Self::Unauthenticated => "unauthenticated",
            Self::ResetTokenInvalid => "reset_token_invalid",
            Self::InviteTokenInvalid => "invite_token_invalid",
            Self::UserExists => "user_exists",
            Self::WorkspaceAmbiguous => "workspace_ambiguous",
            Self::MemberExists => "member_exists",
            Self::LastOwnerRequired => "last_owner_required",
            Self::SmtpUnconfigured => "smtp_unconfigured",
            Self::PasswordInvalid => "password_invalid",
            Self::RateLimited { .. } => "rate_limited",
            Self::RequestInvalid => "request_invalid",
            Self::BodyTooLarge => "body_too_large",
            Self::AuthBusy => "auth_busy",
            Self::AuthFailed => "auth_failed",
            Self::MailDeliveryFailed => "mail_delivery_failed",

            Self::HostNotAllowed => "host_not_allowed",
            Self::CrossSiteRequest => "cross_site_request",
            Self::JsonRequired => "json_required",
            Self::ConfigInvalid { .. } => "config_invalid",
            Self::CommandInvalid => "command_invalid",
            Self::MigrationRequired => "migration_required",
            Self::LinkNotPrinted => "link_not_printed",
            Self::DatabaseUnavailable(_) => "database_unavailable",
            Self::Database(_) => "database_error",
            Self::Migration(_) => "migration_failed",
            Self::LeaseLost => "lease_lost",
            Self::Io(_) => "io_error",

            Self::FileNameInvalid => "file_name_invalid",
            Self::FileTypeUnsupported => "file_type_unsupported",
            Self::FileEncodingUnsupported => "file_encoding_unsupported",
            Self::OctetStreamRequired => "octet_stream_required",
            Self::TooManyUploads => "too_many_uploads",
            Self::UploadTooSlow => "upload_too_slow",
            Self::StorageFull => "storage_full",
            Self::StorageQuotaExceeded => "storage_quota_exceeded",
            Self::BlobCorrupt => "blob_corrupt",
            Self::SpanMismatch => "span_mismatch",
            Self::ArtifactImmutable => "artifact_immutable",
            Self::CitationUnknown => "citation_unknown",
            Self::VerificationUnavailable => "verification_unavailable",
        }
    }
}
