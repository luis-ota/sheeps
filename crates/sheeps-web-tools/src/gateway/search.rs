//! Search validation, cache, budget, and Exa dispatch.

use serde::Serialize;
use serde_json::Value;
use sheeps_core::hash::ContentHash;
use sheeps_core::time::Timestamp;
use time::OffsetDateTime;
use url::Url;

use sheeps_core::accounting::{
    BudgetReservation, PROVIDER_SECOND_CALLS, QuotaScope, ReservationStatus, SEARCH_DEEP_CALLS,
    SEARCH_MINUTE_CALLS, SEARCH_QUERY_CALLS,
};

use super::{
    AuditDraft, Authorization, PROVIDER_SECOND_LIMIT, SEARCH_MINUTE_LIMIT, WebToolsGateway,
    accounting_error, accounting_identity, age_secs, may_have_charged, minute_window,
    new_operation_id, quota_dimension, saturating_u32, search_timeout, second_window, utc_day,
};
use crate::audit::{CacheLayer, Provider};
use crate::authorization::{ContentTaint, Principal, RequestMeta, SearchRegion};
use crate::budget::BudgetScope;
use crate::class::{ApprovalClass, DataClass, SearchTool};
use crate::error::{ToolError, ToolResult};
use crate::protocol::{
    CacheInfo, CachePurgeOutcome, CostInfo, CostSource, DeepOutput, EmptyArgs, Provenance,
    SearchDeepArgs, SearchOutcome, SearchQueryArgs, SearchResult, SearchStatusOutcome, SearchType,
    ToolOutcome, ToolRequest,
};
use crate::search::adapter::{ExaRequest, ExaResponse};
use crate::search::cache::{CachedSearch, CachedSearchPayload};
use crate::search::dlp::{normalize_objective, normalize_query, screen_json, screen_query};
use crate::web::sanitize::{sanitize_text, truncate_utf8};

const ISO_COUNTRIES: &str = "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS YE YT ZA ZM ZW";

#[derive(Debug, Clone)]
struct PreparedSearch {
    typed: ToolRequest,
    provider: ExaRequest,
    query_hash: ContentHash,
    query_length: u32,
    query_redactions: Vec<String>,
    cache_key: String,
    cacheable: bool,
    estimate: u64,
    scope: BudgetScope,
    deep: bool,
    lite: bool,
    max_highlight_chars: u32,
}

impl WebToolsGateway {
    pub(super) async fn invoke_search(
        &mut self,
        principal: &Principal,
        request: ToolRequest,
        meta: RequestMeta,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<(ToolOutcome, ApprovalClass, bool)> {
        // The configured Exa client is bound to a fixed region. A request that
        // asks for another region is refused before any cache lookup or HTTP.
        if self.exa.region() != principal.search.region {
            return Err(ToolError::ClientRegionMismatch);
        }
        match request {
            ToolRequest::SearchQuery(_) | ToolRequest::SearchDeep(_) => {
                self.search_query(principal, request, meta, draft, now)
                    .await
            }
            ToolRequest::SearchStatus(_) => {
                let class = SearchTool::Status.class_for(principal.search.data_class);
                match self.authorize(
                    principal,
                    &ToolRequest::SearchStatus(EmptyArgs::default()),
                    class,
                    principal.search.version,
                    vec![],
                    meta,
                    now,
                )? {
                    Authorization::Proceed(approved) => {
                        self.begin_pending(principal, draft, class).await?;
                        draft.provider = Some(Provider::Exa);
                        draft.region = Some(principal.search.region);
                        let snapshot = self
                            .accounting
                            .status(&accounting_identity(principal), utc_day(now))
                            .map_err(accounting_error)?;
                        let outcome = ToolOutcome::SearchStatus(SearchStatusOutcome {
                            region: principal.search.region,
                            data_class: principal.search.data_class,
                            query_calls: saturating_u32(snapshot.query_calls),
                            deep_calls: saturating_u32(snapshot.deep_calls),
                            query_spent_usd_micros: snapshot.search.committed_micros(),
                            deep_spent_usd_micros: snapshot.search_deep.committed_micros(),
                            daily_spent_usd_micros: snapshot.daily.committed_micros(),
                            stale_fallback_enabled: principal.search.allow_stale,
                        });
                        Ok((outcome, class, approved))
                    }
                    Authorization::NeedsApproval(approval) => {
                        Ok((ToolOutcome::NeedsApproval(approval), class, false))
                    }
                }
            }
            ToolRequest::SearchCachePurge(_) => {
                let class = SearchTool::CachePurge.class_for(principal.search.data_class);
                let details = vec![("workspace".into(), principal.workspace_id.clone())];
                match self.authorize(
                    principal,
                    &ToolRequest::SearchCachePurge(EmptyArgs::default()),
                    class,
                    principal.search.version,
                    details,
                    meta,
                    now,
                )? {
                    Authorization::Proceed(approved) => {
                        self.begin_pending(principal, draft, class).await?;
                        let l1 = self.l1.purge_workspace(&principal.workspace_id);
                        let l2 = self.l2.purge_workspace(&principal.workspace_id)?;
                        let outcome = ToolOutcome::CachePurged(CachePurgeOutcome {
                            workspace_id: principal.workspace_id.clone(),
                            purged_entries: l1 + l2,
                        });
                        Ok((outcome, class, approved))
                    }
                    Authorization::NeedsApproval(approval) => {
                        Ok((ToolOutcome::NeedsApproval(approval), class, false))
                    }
                }
            }
            _ => Err(ToolError::UnknownTool),
        }
    }

    #[allow(clippy::collapsible_if)]
    async fn search_query(
        &mut self,
        principal: &Principal,
        request: ToolRequest,
        meta: RequestMeta,
        draft: &mut AuditDraft,
        now: Timestamp,
    ) -> ToolResult<(ToolOutcome, ApprovalClass, bool)> {
        let prepared = prepare_search(&request, principal, now, &self.limits)?;
        let tool = if prepared.deep {
            SearchTool::Deep
        } else {
            SearchTool::Query
        };
        let class = tool.class_for(principal.search.data_class);
        if !class.fits(principal.search.max_class) {
            return Err(ToolError::Scope);
        }
        draft.provider = Some(Provider::Exa);
        draft.region = Some(principal.search.region);
        draft.query_hash = Some(prepared.query_hash);
        draft.query_length = Some(prepared.query_length);
        draft.query_redactions = prepared.query_redactions.clone();
        draft.cost_estimated_usd_micros = prepared.estimate;
        let details = vec![
            ("query_hash".into(), prepared.query_hash.to_string()),
            ("results".into(), prepared.provider.num_results.to_string()),
            ("region".into(), principal.search.region.as_str().into()),
        ];
        let approved = match self.authorize(
            principal,
            &prepared.typed,
            class,
            principal.search.version,
            details,
            meta,
            now,
        )? {
            Authorization::Proceed(approved) => approved,
            Authorization::NeedsApproval(approval) => {
                return Ok((ToolOutcome::NeedsApproval(approval), class, false));
            }
        };
        self.begin_pending(principal, draft, class).await?;

        if prepared.cacheable {
            if let Some(entry) = self
                .l1
                .get(&principal.workspace_id, &prepared.cache_key, now)
            {
                draft.cache_hit = Some(CacheLayer::L1);
                draft.request_id = entry.payload.request_id.clone();
                draft.cost_source = CostSource::NotBilled;
                let outcome = cached_outcome(entry, &prepared, principal, now, false);
                return Ok((outcome, class, approved));
            }
            if let Some(entry) = self
                .l2
                .get(&principal.workspace_id, &prepared.cache_key, now)?
            {
                draft.cache_hit = Some(CacheLayer::L2);
                draft.request_id = entry.payload.request_id.clone();
                draft.cost_source = CostSource::NotBilled;
                let outcome = cached_outcome(entry, &prepared, principal, now, false);
                return Ok((outcome, class, approved));
            }
        }

        let run_limit = if prepared.deep {
            principal.search.deep_run_budget_micros
        } else {
            principal.search.run_budget_micros
        };
        let identity = accounting_identity(principal);
        let operation_id = new_operation_id();
        let day = utc_day(now);
        // The reservation is committed before anything can reach the provider.
        match self
            .accounting
            .reserve(&BudgetReservation {
                identity: identity.clone(),
                operation_id: operation_id.clone(),
                scope: prepared.scope,
                utc_day: day,
                amount_micros: prepared.estimate,
                run_limit_micros: run_limit,
                daily_limit_micros: principal.search.daily_budget_micros,
            })
            .map_err(accounting_error)?
        {
            ReservationStatus::Reserved => {}
            // Operation IDs are minted per call, so a terminal replay is a collision.
            ReservationStatus::Settled { .. } | ReservationStatus::Released => {
                return Err(ToolError::Internal("accounting_replay"));
            }
        }
        let max_queries = principal
            .search
            .max_queries_per_run
            .min(self.limits.max_queries_per_run);
        let max_deep = principal
            .search
            .max_deep_calls_per_run
            .min(self.limits.max_deep_calls_per_run);
        let run_dimension = if prepared.deep {
            quota_dimension(
                SEARCH_DEEP_CALLS,
                QuotaScope::Run,
                0,
                1,
                u64::from(max_deep),
            )
        } else {
            quota_dimension(
                SEARCH_QUERY_CALLS,
                QuotaScope::Run,
                0,
                1,
                u64::from(max_queries),
            )
        };
        let dimensions = vec![
            run_dimension,
            quota_dimension(
                SEARCH_MINUTE_CALLS,
                QuotaScope::Bot,
                minute_window(now),
                1,
                SEARCH_MINUTE_LIMIT,
            ),
            quota_dimension(
                PROVIDER_SECOND_CALLS,
                QuotaScope::Global,
                second_window(now),
                1,
                PROVIDER_SECOND_LIMIT,
            ),
        ];
        if let Err(error) = self.debit_quota(principal, &operation_id, now, dimensions) {
            // Nothing was dispatched, so this refusal releases the reservation.
            self.release_if_uncharged(&identity, &operation_id, false);
            return Err(error);
        }

        let timeout = search_timeout(prepared.lite, prepared.deep);
        let first = self.exa.search(prepared.provider.clone(), timeout).await;
        // `unknown_charge`: a failed first attempt may have been charged before a
        // lite retry succeeded. Its reserved estimate then stays on the books.
        let (response, degraded, unknown_charge) = match first {
            Ok(response) => (response, false, false),
            Err(error) => {
                let ambiguous = may_have_charged(&error);
                let can_degrade = !prepared.deep
                    && prepared.provider.search_type == "auto"
                    && principal.search.allow_auto_degrade
                    && prepared.provider.freshness_hours.is_none()
                    && matches!(
                        error,
                        ToolError::SearchUnavailable | ToolError::SearchTimeout
                    );
                if can_degrade {
                    let mut lite = prepared.provider.clone();
                    lite.search_type = "lite".into();
                    match self.exa.search(lite, search_timeout(true, false)).await {
                        Ok(response) => (response, true, ambiguous),
                        Err(lite_error) => {
                            self.release_if_uncharged(
                                &identity,
                                &operation_id,
                                ambiguous || may_have_charged(&lite_error),
                            );
                            if prepared.cacheable
                                && principal.search.allow_stale
                                && matches!(
                                    lite_error,
                                    ToolError::SearchUnavailable | ToolError::SearchTimeout
                                )
                            {
                                if let Some(entry) = self.l2.get_stale(
                                    &principal.workspace_id,
                                    &prepared.cache_key,
                                    now,
                                )? {
                                    draft.cache_hit = Some(CacheLayer::L3);
                                    draft.request_id = entry.payload.request_id.clone();
                                    draft.stale = true;
                                    draft.cost_source = CostSource::NotBilled;
                                    let outcome =
                                        cached_outcome(entry, &prepared, principal, now, true);
                                    return Ok((outcome, class, approved));
                                }
                            }
                            return Err(lite_error);
                        }
                    }
                } else {
                    self.release_if_uncharged(&identity, &operation_id, ambiguous);
                    if prepared.cacheable
                        && principal.search.allow_stale
                        && matches!(
                            error,
                            ToolError::SearchUnavailable | ToolError::SearchTimeout
                        )
                    {
                        if let Some(entry) =
                            self.l2
                                .get_stale(&principal.workspace_id, &prepared.cache_key, now)?
                        {
                            draft.cache_hit = Some(CacheLayer::L3);
                            draft.stale = true;
                            draft.cost_source = CostSource::NotBilled;
                            draft.request_id = entry.payload.request_id.clone();
                            let outcome = cached_outcome(entry, &prepared, principal, now, true);
                            return Ok((outcome, class, approved));
                        }
                    }
                    return Err(error);
                }
            }
        };

        let final_type = response.search_type.clone();
        let actual = response
            .actual_cost_micros
            .unwrap_or_else(|| estimate_for_type(&final_type));
        let charged = if unknown_charge {
            actual.saturating_add(prepared.estimate)
        } else {
            actual
        };
        self.accounting
            .settle(&identity, &operation_id, charged)
            .map_err(accounting_error)?;
        draft.cost_actual_usd_micros = actual;
        draft.cost_source = if response.actual_cost_micros.is_some() {
            CostSource::Provider
        } else {
            CostSource::Estimated
        };
        draft.degraded = degraded;
        draft.request_id = response.request_id.clone();
        let payload = cache_payload(&response, prepared.max_highlight_chars);
        draft.pages_done = payload.results.len() as u32;
        if prepared.cacheable {
            let entry = CachedSearch {
                payload: payload.clone(),
                retrieved_at: now,
            };
            self.l1.put(
                &principal.workspace_id,
                &prepared.cache_key,
                entry.clone(),
                now,
            );
            self.l2.put(
                &principal.workspace_id,
                &prepared.cache_key,
                &final_type,
                entry,
                now,
            )?;
        }
        let outcome = response_outcome(
            response,
            payload,
            &prepared,
            principal,
            now,
            actual,
            draft.cost_source,
            CacheInfo {
                hit: false,
                age_seconds: 0,
                stale: false,
            },
            degraded,
        );
        Ok((outcome, class, approved))
    }
}

fn prepare_search(
    request: &ToolRequest,
    principal: &Principal,
    now: Timestamp,
    limits: &super::WebToolsLimits,
) -> ToolResult<PreparedSearch> {
    if principal.search_taint == ContentTaint::Authenticated {
        return Err(ToolError::SearchTaintedQuery);
    }
    if principal.search.data_class == DataClass::Restricted {
        return Err(ToolError::DataClass);
    }
    match request {
        ToolRequest::SearchQuery(args) => prepare_query(args, request, principal, now, limits),
        ToolRequest::SearchDeep(args) => prepare_deep(args, request, principal, now, limits),
        _ => Err(ToolError::UnknownTool),
    }
}

fn prepare_query(
    args: &SearchQueryArgs,
    typed: &ToolRequest,
    principal: &Principal,
    now: Timestamp,
    limits: &super::WebToolsLimits,
) -> ToolResult<PreparedSearch> {
    let query = normalize_query(&args.query)?;
    let objective = normalize_objective(args.objective.as_deref())?;
    let report = screen_query(&query, objective.as_deref())?;
    let query_redactions = report
        .categories
        .iter()
        .map(|category| (*category).to_owned())
        .collect::<Vec<_>>();
    validate_common(
        &query,
        objective.as_deref(),
        args.num_results,
        &args.include_domains,
        &args.exclude_domains,
        args.start_published_date.as_deref(),
        args.end_published_date.as_deref(),
        args.country.as_deref(),
        principal,
        now,
        limits,
    )?;
    screen_egress_fields(&args.include_domains, &args.exclude_domains)?;
    if let Some(hours) = args.freshness_hours {
        if hours > 720 {
            return Err(ToolError::SearchBadRequest);
        }
        if args.search_type == SearchType::Lite {
            return Err(ToolError::SearchBadRequest);
        }
    }
    if args.max_characters_per_result == 0 || args.max_characters_per_result > 8_000 {
        return Err(ToolError::SearchBadRequest);
    }
    let include = normalize_domains(
        &args.include_domains,
        principal.search.allow_wildcard_domains,
    )?;
    let exclude = normalize_domains(
        &args.exclude_domains,
        principal.search.allow_wildcard_domains,
    )?;
    let search_type = match args.search_type {
        SearchType::Auto => "auto",
        SearchType::Lite => "lite",
    };
    let user_identifier = user_identifier(principal);
    let identity = SearchIdentity {
        query: query.clone(),
        objective: objective.clone(),
        search_type,
        num_results: args.num_results,
        include_domains: include.clone(),
        exclude_domains: exclude.clone(),
        start_published_date: args.start_published_date.clone(),
        end_published_date: args.end_published_date.clone(),
        freshness_hours: args.freshness_hours,
        country: args
            .country
            .as_deref()
            .map(|value| value.to_ascii_uppercase()),
        highlights: args.highlights,
        max_characters_per_result: args.max_characters_per_result,
        region: principal.search.region,
        data_class: principal.search.data_class,
        output_schema: None,
        system_prompt: None,
    };
    let query_hash = hash_value(&identity)?;
    let cache_key = ContentHash::compute_json(&(&principal.workspace_id, query_hash))
        .map_err(|_| ToolError::Internal("cache_key"))?
        .to_string();
    let query_length = query.chars().count() as u32;
    let provider = ExaRequest {
        query,
        objective,
        search_type: search_type.into(),
        num_results: args.num_results,
        include_domains: include,
        exclude_domains: exclude,
        start_published_date: args.start_published_date.clone(),
        end_published_date: args.end_published_date.clone(),
        freshness_hours: args.freshness_hours,
        country: args
            .country
            .as_deref()
            .map(|value| value.to_ascii_uppercase()),
        highlights: args.highlights,
        max_characters_per_result: args.max_characters_per_result,
        user_identifier,
        output_schema: None,
        system_prompt: None,
    };
    Ok(PreparedSearch {
        typed: typed.clone(),
        provider,
        query_hash,
        query_length,
        query_redactions,
        cache_key,
        cacheable: args.freshness_hours != Some(0),
        estimate: estimate_for_type(search_type),
        scope: BudgetScope::Search,
        deep: false,
        lite: search_type == "lite",
        max_highlight_chars: args.max_characters_per_result,
    })
}

fn prepare_deep(
    args: &SearchDeepArgs,
    typed: &ToolRequest,
    principal: &Principal,
    now: Timestamp,
    limits: &super::WebToolsLimits,
) -> ToolResult<PreparedSearch> {
    let query = normalize_query(&args.query)?;
    let objective = normalize_objective(args.objective.as_deref())?;
    let system_prompt = args
        .system_prompt
        .as_deref()
        .map(normalize_prompt)
        .transpose()?;
    let _report = screen_query(&query, Some(objective.as_deref().unwrap_or_default()))?;
    if let Some(prompt) = &system_prompt {
        let _prompt_report = screen_query("", Some(prompt))?;
    }
    validate_common(
        &query,
        objective.as_deref(),
        args.num_results,
        &args.include_domains,
        &args.exclude_domains,
        args.start_published_date.as_deref(),
        args.end_published_date.as_deref(),
        args.country.as_deref(),
        principal,
        now,
        limits,
    )?;
    screen_egress_fields(&args.include_domains, &args.exclude_domains)?;
    if let Some(prompt) = &system_prompt {
        crate::search::dlp::screen_egress(prompt)?;
    }
    screen_json(&args.output_schema)?;
    validate_schema(&args.output_schema, limits)?;
    if args.max_characters_per_result == 0 || args.max_characters_per_result > 8_000 {
        return Err(ToolError::SearchBadRequest);
    }
    let include = normalize_domains(
        &args.include_domains,
        principal.search.allow_wildcard_domains,
    )?;
    let exclude = normalize_domains(
        &args.exclude_domains,
        principal.search.allow_wildcard_domains,
    )?;
    let search_type = args.search_type.as_str();
    let identity = SearchIdentity {
        query: query.clone(),
        objective: objective.clone(),
        search_type,
        num_results: args.num_results,
        include_domains: include.clone(),
        exclude_domains: exclude.clone(),
        start_published_date: args.start_published_date.clone(),
        end_published_date: args.end_published_date.clone(),
        freshness_hours: None,
        country: args
            .country
            .as_deref()
            .map(|value| value.to_ascii_uppercase()),
        highlights: args.highlights,
        max_characters_per_result: args.max_characters_per_result,
        region: principal.search.region,
        data_class: principal.search.data_class,
        output_schema: Some(args.output_schema.clone()),
        system_prompt: system_prompt.clone(),
    };
    let query_hash = hash_value(&identity)?;
    let query_length = query.chars().count() as u32;
    let provider = ExaRequest {
        query,
        objective,
        search_type: search_type.into(),
        num_results: args.num_results,
        include_domains: include,
        exclude_domains: exclude,
        start_published_date: args.start_published_date.clone(),
        end_published_date: args.end_published_date.clone(),
        freshness_hours: None,
        country: args
            .country
            .as_deref()
            .map(|value| value.to_ascii_uppercase()),
        highlights: args.highlights,
        max_characters_per_result: args.max_characters_per_result,
        user_identifier: user_identifier(principal),
        output_schema: Some(args.output_schema.clone()),
        system_prompt,
    };
    Ok(PreparedSearch {
        typed: typed.clone(),
        provider,
        query_hash,
        query_length,
        query_redactions: Vec::new(),
        cache_key: String::new(),
        cacheable: false,
        estimate: 12_000,
        scope: BudgetScope::SearchDeep,
        deep: true,
        lite: false,
        max_highlight_chars: args.max_characters_per_result,
    })
}

#[derive(Debug, Serialize)]
struct SearchIdentity {
    query: String,
    objective: Option<String>,
    search_type: &'static str,
    num_results: u8,
    include_domains: Vec<String>,
    exclude_domains: Vec<String>,
    start_published_date: Option<String>,
    end_published_date: Option<String>,
    freshness_hours: Option<u32>,
    country: Option<String>,
    highlights: bool,
    max_characters_per_result: u32,
    region: SearchRegion,
    data_class: DataClass,
    output_schema: Option<Value>,
    system_prompt: Option<String>,
}

fn hash_value<T: Serialize>(value: &T) -> ToolResult<ContentHash> {
    ContentHash::compute_json(value).map_err(|_| ToolError::Internal("query_hash"))
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::collapsible_if)]
fn validate_common(
    query: &str,
    _objective: Option<&str>,
    num_results: u8,
    include: &[String],
    exclude: &[String],
    start: Option<&str>,
    end: Option<&str>,
    country: Option<&str>,
    principal: &Principal,
    now: Timestamp,
    limits: &super::WebToolsLimits,
) -> ToolResult<()> {
    let hard_results = limits.max_results.min(10);
    if num_results == 0 || num_results > hard_results {
        return Err(ToolError::SearchBadRequest);
    }
    if num_results > principal.search.max_results.min(hard_results) {
        return Err(ToolError::Scope);
    }
    if include.len() > 10 || exclude.len() > 10 {
        return Err(ToolError::SearchBadRequest);
    }
    if (!include.is_empty() || !exclude.is_empty()) && query.to_ascii_lowercase().contains("site:")
    {
        return Err(ToolError::SearchBadRequest);
    }
    let start = start.map(parse_date).transpose()?;
    let end = end.map(parse_date).transpose()?;
    if let (Some(start), Some(end)) = (start, end) {
        if start > end {
            return Err(ToolError::SearchBadRequest);
        }
    }
    let now_seconds = (now.as_millis() / 1_000) as i64;
    if start.is_some_and(|value| value.unix_timestamp() > now_seconds)
        || end.is_some_and(|value| value.unix_timestamp() > now_seconds)
    {
        return Err(ToolError::SearchBadRequest);
    }
    if let Some(country) = country {
        let country = country.to_ascii_uppercase();
        if country.len() != 2
            || !ISO_COUNTRIES
                .split_whitespace()
                .any(|candidate| candidate == country.as_str())
        {
            return Err(ToolError::SearchBadRequest);
        }
    }
    Ok(())
}

fn parse_date(raw: &str) -> ToolResult<OffsetDateTime> {
    if raw.len() > 64 {
        return Err(ToolError::SearchBadRequest);
    }
    OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339)
        .map_err(|_| ToolError::SearchBadRequest)
}

fn normalize_domains(values: &[String], allow_wildcard: bool) -> ToolResult<Vec<String>> {
    let mut output = Vec::new();
    for raw in values {
        let raw = raw.trim();
        if raw.is_empty() || raw.len() > 512 || raw.chars().any(char::is_control) {
            return Err(ToolError::SearchBadRequest);
        }
        let wildcard = raw.starts_with("*.");
        if raw.contains('*') && (!wildcard || !allow_wildcard) {
            return Err(ToolError::SearchBadRequest);
        }
        let candidate = raw.strip_prefix("*.").unwrap_or(raw);
        if candidate.contains("://")
            || candidate.contains('@')
            || candidate.contains('?')
            || candidate.contains('#')
        {
            return Err(ToolError::SearchBadRequest);
        }
        let parsed =
            Url::parse(&format!("https://{candidate}")).map_err(|_| ToolError::SearchBadRequest)?;
        if !matches!(parsed.host(), Some(url::Host::Domain(_)))
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.port().is_some()
        {
            return Err(ToolError::SearchBadRequest);
        }
        let mut normalized = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        if wildcard {
            normalized = format!("*.{normalized}");
        }
        if !parsed.path().is_empty() && parsed.path() != "/" {
            normalized.push_str(parsed.path());
        }
        output.push(normalized);
    }
    output.sort();
    output.dedup();
    Ok(output)
}

fn screen_egress_fields(include: &[String], exclude: &[String]) -> ToolResult<()> {
    for domain in include.iter().chain(exclude.iter()) {
        crate::search::dlp::screen_egress(domain)?;
    }
    Ok(())
}

fn normalize_prompt(raw: &str) -> ToolResult<String> {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() || normalized.chars().count() > 2_048 {
        return Err(ToolError::SearchBadRequest);
    }
    Ok(normalized)
}

fn validate_schema(schema: &Value, limits: &super::WebToolsLimits) -> ToolResult<()> {
    let object = schema.as_object().ok_or(ToolError::SearchBadRequest)?;
    let properties = object
        .get("properties")
        .and_then(Value::as_object)
        .ok_or(ToolError::SearchBadRequest)?;
    if properties.is_empty() || properties.len() > limits.max_schema_properties {
        return Err(ToolError::SearchBadRequest);
    }
    // Count nesting through `properties`/`items` only. Leaf annotations such
    // as `type`, `description`, and `enum` must not inflate the depth, which
    // previously rejected every ordinary two-level schema.
    if schema_depth(schema) > limits.max_schema_depth {
        return Err(ToolError::SearchBadRequest);
    }
    Ok(())
}

fn schema_depth(value: &Value) -> usize {
    let object = match value.as_object() {
        Some(object) => object,
        None => return 0,
    };
    let mut deepest = 0;
    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        for child in properties.values() {
            deepest = deepest.max(1 + schema_depth(child));
        }
    }
    if let Some(items) = object.get("items") {
        deepest = deepest.max(1 + schema_depth(items));
    }
    deepest
}

fn user_identifier(principal: &Principal) -> String {
    ContentHash::compute_bytes(
        format!(
            "{}:{}:{}",
            principal.workspace_id, principal.bot_id, principal.run_id
        )
        .as_bytes(),
    )
    .to_string()
    .chars()
    .take(32)
    .collect()
}

fn estimate_for_type(search_type: &str) -> u64 {
    match search_type {
        "lite" => 4_000,
        "deep" | "deep-lite" => 12_000,
        _ => 7_000,
    }
}

fn cache_payload(response: &ExaResponse, max_highlight_chars: u32) -> CachedSearchPayload {
    CachedSearchPayload {
        request_id: response.request_id.clone(),
        search_type: response.search_type.clone(),
        search_time_ms: response.search_time_ms,
        results: response
            .results
            .iter()
            .filter_map(|result| search_result(result, max_highlight_chars))
            .collect(),
        notices: response
            .notices
            .iter()
            .map(|notice| sanitize_text(truncate_utf8(notice, 2_048)))
            .collect(),
        deep_output: response.output.as_ref().map(|output| DeepOutput {
            content: sanitize_json(output.get("content").unwrap_or(output)),
            grounding: output.get("grounding").map(sanitize_json),
        }),
        truncated: response.results.iter().any(|result| {
            result
                .highlights
                .iter()
                .any(|highlight| highlight.len() > max_highlight_chars as usize)
        }),
    }
}

fn search_result(
    result: &crate::search::adapter::ExaResult,
    max_chars: u32,
) -> Option<SearchResult> {
    if result.url.len() > 2_048 || result.url.chars().any(char::is_control) {
        return None;
    }
    let parsed = Url::parse(&result.url).ok()?;
    if !matches!(parsed.scheme(), "https" | "http") || !parsed.username().is_empty() {
        return None;
    }
    let highlights = result
        .highlights
        .iter()
        .take(10)
        .map(|highlight| {
            let clean = sanitize_text(highlight);
            truncate_utf8(&clean, max_chars as usize).to_owned()
        })
        .filter(|highlight| !highlight.is_empty())
        .collect();
    Some(SearchResult {
        title: result
            .title
            .as_deref()
            .map(|title| sanitize_text(truncate_utf8(title, 512))),
        url: result.url.clone(),
        published_date: result.published_date.clone(),
        highlights,
        source_domain: parsed.host_str().map(|host| host.to_ascii_lowercase()),
    })
}

fn sanitize_json(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(sanitize_text(text)),
        Value::Array(values) => Value::Array(values.iter().map(sanitize_json).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), sanitize_json(value)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn response_outcome(
    response: ExaResponse,
    payload: CachedSearchPayload,
    prepared: &PreparedSearch,
    principal: &Principal,
    now: Timestamp,
    actual: u64,
    source: CostSource,
    cache: CacheInfo,
    degraded: bool,
) -> ToolOutcome {
    ToolOutcome::Search(SearchOutcome {
        provider: "exa",
        region: principal.search.region,
        request_id: response.request_id,
        search_type: response.search_type,
        search_time_ms: response.search_time_ms,
        results: payload.results,
        notices: payload.notices,
        deep_output: payload.deep_output,
        cost: CostInfo {
            estimated_usd_micros: prepared.estimate,
            actual_usd_micros: actual,
            source,
        },
        cache,
        degraded,
        degraded_reason: degraded.then_some("auto_unavailable"),
        truncated: payload.truncated,
        provenance: Provenance {
            retrieved_at: now,
            input_digest: prepared.query_hash,
            trust: "untrusted",
        },
    })
}

fn cached_outcome(
    entry: CachedSearch,
    prepared: &PreparedSearch,
    principal: &Principal,
    now: Timestamp,
    stale: bool,
) -> ToolOutcome {
    let age_seconds = age_secs(now, entry.retrieved_at);
    ToolOutcome::Search(SearchOutcome {
        provider: "exa",
        region: principal.search.region,
        request_id: entry.payload.request_id,
        search_type: entry.payload.search_type,
        search_time_ms: entry.payload.search_time_ms,
        results: entry.payload.results,
        notices: entry.payload.notices,
        deep_output: entry.payload.deep_output,
        cost: CostInfo {
            // The estimate is still the cost avoided by the cache hit; only
            // the provider charge is zero.
            estimated_usd_micros: prepared.estimate,
            actual_usd_micros: 0,
            source: CostSource::NotBilled,
        },
        cache: CacheInfo {
            hit: true,
            age_seconds,
            stale,
        },
        degraded: false,
        degraded_reason: None,
        truncated: entry.payload.truncated,
        provenance: Provenance {
            // Provenance reports when the provider produced the cached data,
            // not when the cache was read.
            retrieved_at: entry.retrieved_at,
            input_digest: prepared.query_hash,
            trust: "untrusted",
        },
    })
}
