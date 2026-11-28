//! Stable, content-free errors for the public-web tool families.

use thiserror::Error;

/// Result returned by the gateway and its adapters.
pub type ToolResult<T> = Result<T, ToolError>;

/// Failure of a `search.*` or `web.*` operation.
///
/// Variants never contain provider bodies, queries, page text, URLs, or keys.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ToolError {
    /// The name is not in the public-web catalog.
    #[error("public-web tool is not available")]
    UnknownTool,
    /// The tool, class, origin, or handle is outside the effective grant.
    #[error("public-web tool is outside the caller scope")]
    Scope,
    /// The typed request is invalid.
    #[error("invalid public-web request: {0}")]
    InvalidRequest(&'static str),
    /// A credential-bearing field was supplied by the model.
    #[error("credential material is not accepted in a public-web payload")]
    CredentialInPayload,
    /// A secret pattern was found in search egress.
    #[error("secret material is not accepted in a search query")]
    SecretInQuery,
    /// Personal data was found in search egress.
    #[error("personal data is not accepted in a search query")]
    PiiInQuery,
    /// Authenticated browser content was used as search input.
    #[error("authenticated content cannot be sent to search")]
    SearchTaintedQuery,
    /// The workspace data class is not cleared for the provider.
    #[error("workspace data class exceeds provider clearance")]
    DataClass,
    /// The search provider rejected the request shape.
    #[error("search provider rejected the request")]
    SearchBadRequest,
    /// The configured search key is missing, invalid, or revoked.
    #[error("search provider authentication failed")]
    SearchAuth,
    /// The search provider refused the content or team.
    #[error("search provider denied the request")]
    SearchDenied,
    /// Search provider region unavailable or incompatible with the client.
    #[error("search provider region is unavailable")]
    SearchRegion,
    /// Web content was derived from an authenticated browser read.
    #[error("authenticated browser content cannot become a web URL")]
    WebTaintedUrl,
    /// The web cell is not running behind the required netns/proxy.
    #[error("web cell egress isolation is not proven")]
    WebCell,
    /// A one-shot notification could not be delivered.
    #[error("public-web notification failed")]
    Notification,
    /// The search provider is unavailable after bounded retries.
    #[error("search provider is unavailable")]
    SearchUnavailable,
    /// The search provider deadline elapsed.
    #[error("search provider timed out")]
    SearchTimeout,
    /// The search provider returned a status the contract does not document.
    /// The outcome is unknown, so the reservation is kept. It never triggers a
    /// lite retry or a stale-cache fallback.
    #[error("search provider returned a status not expected for /search")]
    SearchUndocumentedStatus,
    /// A provider or gateway rate limit was reached.
    #[error("public-web rate limit exceeded: {0}")]
    RateLimit(&'static str),
    /// A cost or page budget would be exceeded.
    #[error("public-web budget exceeded: {0}")]
    Budget(&'static str),
    /// A configured quota would be exceeded.
    #[error("public-web quota exceeded: {0}")]
    Quota(&'static str),
    /// The search cache could not be read, written, or purged.
    #[error("search cache operation failed")]
    Cache,
    /// The audit sink could not durably accept the event.
    #[error("audit operation failed")]
    Audit,
    /// The configured client and the requested/processing region disagree.
    /// Refused before cache or any HTTP request.
    #[error("search client region is incompatible with the requested region")]
    ClientRegionMismatch,
    /// The configured search client is not cleared to run in this region.
    #[error("search client is not cleared for this region")]
    ClientRegionDenied,
    /// Personal data was found in egress outside the query text.
    #[error("personal data is not accepted in web tool egress")]
    PiiInEgress,
    /// Secret material was found in egress outside the query text.
    #[error("secret material is not accepted in web tool egress")]
    SecretInEgress,
    /// The provider requested a redirect or subresource the gateway cannot
    /// verify as public and in-scope.
    #[error("public-web redirect or subresource was denied")]
    SubresourceDenied,
    /// The web cell's required egress proxy/netns is not configured or verified.
    #[error("public-web egress cell is not verified")]
    EgressCellUnverified,
    /// The requested tool is not a valid public-web catalog name.
    #[error("public-web tool name is not valid")]
    InvalidToolName,
    /// An ambiguous/failed attempt consumed budget with no usable result.
    #[error("public-web attempt was ambiguous")]
    AmbiguousAttempt,
    /// The approval has expired or been pruned.
    #[error("approval is expired or unknown")]
    ApprovalExpired,
    /// The approval does not match the exact operation.
    #[error("approval does not match the operation")]
    ApprovalMismatch,
    /// A local step-up is required.
    #[error("local step-up is required")]
    StepUpRequired,
    /// A second distinct human confirmation is required.
    #[error("a second distinct human confirmation is required")]
    SecondConfirmationRequired,
    /// The URL is not canonical or is outside the origin grant.
    #[error("public-web URL was denied")]
    EgressDenied,
    /// DNS resolution failed or produced no public address.
    #[error("public-web host has no public address")]
    DnsDenied,
    /// Firecrawl Local is unavailable or rejected its local token.
    #[error("web cell is unavailable")]
    WebUnavailable,
    /// A web job disappeared, expired, or belongs to another caller.
    #[error("web job is unknown")]
    WebUnknown,
    /// Firecrawl reported a cloud-sourced result while cloud mode was off.
    #[error("web cloud fallback is forbidden")]
    CloudFallback,
    /// An artifact could not be stored or exceeded its cap.
    #[error("artifact operation failed: {0}")]
    Artifact(&'static str),
    /// An HTTP response exceeded the adapter's byte cap.
    #[error("provider response exceeded the byte cap")]
    ResponseTooLarge,
    /// An HTTP request failed without a usable provider response.
    #[error("public-web HTTP request failed")]
    Http,
    /// An HTTP deadline elapsed.
    #[error("public-web HTTP request timed out")]
    HttpTimeout,
    /// An internal gateway invariant failed.
    #[error("internal public-web invariant violated: {0}")]
    Internal(&'static str),
    /// A provider credential is missing, ambiguous, or malformed.
    #[error("provider credential is not configured")]
    SecretUnavailable,
    /// A provider credential file is not a private regular file.
    #[error("provider credential file is not private")]
    SecretInsecure,
}

impl ToolError {
    /// Stable code used by the bot-facing bridge and audit chain.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnknownTool => "E_UNKNOWN_TOOL",
            Self::Scope => "E_SCOPE",
            Self::InvalidRequest(_) => "E_INVALID_REQUEST",
            Self::CredentialInPayload => "E_CREDENTIAL_IN_PAYLOAD",
            Self::SecretInQuery => "E_SECRET_IN_QUERY",
            Self::PiiInQuery => "E_PII_IN_QUERY",
            Self::SearchTaintedQuery => "E_SEARCH_TAINTED_QUERY",
            Self::DataClass => "E_DATA_CLASS",
            Self::SearchBadRequest => "E_SEARCH_BAD_REQUEST",
            Self::SearchAuth => "E_SEARCH_AUTH",
            Self::SearchDenied => "E_SEARCH_DENIED",
            Self::SearchRegion => "E_SEARCH_REGION",
            Self::WebTaintedUrl => "E_WEB_TAINTED_URL",
            Self::WebCell => "E_WEB_CELL",
            Self::Notification => "E_NOTIFICATION",
            Self::ClientRegionMismatch => "E_CLIENT_REGION_MISMATCH",
            Self::ClientRegionDenied => "E_CLIENT_REGION_DENIED",
            Self::PiiInEgress => "E_PII_IN_EGRESS",
            Self::SecretInEgress => "E_SECRET_IN_EGRESS",
            Self::SubresourceDenied => "E_SUBRESOURCE_DENIED",
            Self::EgressCellUnverified => "E_WEB_CELL",
            Self::InvalidToolName => "E_INVALID_TOOL_NAME",
            Self::AmbiguousAttempt => "E_AMBIGUOUS_ATTEMPT",
            Self::SearchUnavailable => "E_SEARCH_UNAVAILABLE",
            Self::SearchTimeout => "E_SEARCH_TIMEOUT",
            Self::SearchUndocumentedStatus => "E_SEARCH_UNDOCUMENTED",
            Self::RateLimit(_) => "E_RATE_LIMIT",
            Self::Budget(_) => "E_BUDGET",
            Self::Quota(_) => "E_QUOTA",
            Self::Cache => "E_CACHE",
            Self::Audit => "E_AUDIT",
            Self::ApprovalExpired => "E_APPROVAL_EXPIRED",
            Self::ApprovalMismatch => "E_APPROVAL_MISMATCH",
            Self::StepUpRequired => "E_STEP_UP_REQUIRED",
            Self::SecondConfirmationRequired => "E_SECOND_CONFIRMATION_REQUIRED",
            Self::EgressDenied => "E_EGRESS_DENIED",
            Self::DnsDenied => "E_EGRESS_DENIED",
            Self::WebUnavailable => "E_UNAVAILABLE",
            Self::WebUnknown => "E_UNKNOWN",
            Self::CloudFallback => "E_CLOUD_FALLBACK",
            Self::Artifact(_) => "E_ARTIFACT",
            Self::ResponseTooLarge => "E_RESPONSE_TOO_LARGE",
            Self::Http => "E_HTTP",
            Self::HttpTimeout => "E_TIMEOUT",
            Self::Internal(_) => "E_INTERNAL",
            Self::SecretUnavailable => "E_SECRET_UNAVAILABLE",
            Self::SecretInsecure => "E_SECRET_INSECURE",
        }
    }

    /// Whether the exact read-only operation may be retried by a caller.
    pub const fn retryable(&self) -> bool {
        matches!(
            self,
            Self::SearchUnavailable
                | Self::SearchTimeout
                | Self::RateLimit(_)
                | Self::Http
                | Self::HttpTimeout
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable_and_do_not_contain_payloads() {
        assert_eq!(ToolError::SecretInQuery.code(), "E_SECRET_IN_QUERY");
        assert_eq!(ToolError::CloudFallback.code(), "E_CLOUD_FALLBACK");
        assert!(
            !ToolError::InvalidRequest("query")
                .to_string()
                .contains("sk-")
        );
    }
}
