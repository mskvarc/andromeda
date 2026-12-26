//! The `EntityMap` a temporal query runs under (clauses 5.5.14 and 5.14.5).
//!
//! Resolving what the query runs under happens before any context source is
//! contacted, since the map fixes which of them are contacted at all; recording
//! what they contributed, and shedding the entities the prepared page found no
//! longer matching, happens once they have answered.

use crate::{
    error::TemporalHttpClassify,
    history_read::TemporalHistoryRead,
    temporal::{
        ProblemResponse,
        ResultInstanceExt,
        TemporalQueryParameters,
        TimeRel,
        local_map_entities::LocalHistoryEntities,
        query::written_query::WrittenQuery,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity_map::{
    contribution::SourceContribution,
    fingerprint::{FingerprintedRequest, fingerprint_of},
    recording::{PageMatches, RecordingFailure},
    reuse::{EntityMapFlag, EntityMapUse},
    service::EntityMapService,
};
use andromeda_http_extraction::follow_up_context::under_follow_up_context;
use andromeda_http_headers::ngsild_entity_map::NgsiLdEntityMap;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_query::filter::reading::filter_reading::FilterReading;
use andromeda_ngsi_ld_request::{follow_up_inputs::FollowUpInputs, query::temporal::admitted::AdmittedTemporalRequest};
use andromeda_temporal::{error::TemporalError, temporal_invariant::TemporalInvariant};
use axum::http::Uri;

/// Resolve the Entity Map the query runs under.
///
/// Clause 5.5.14: a referenced live map fixes the entities the query considers
/// and the sources it contacts, and holds the query to the creating request's
/// parameters (the temporal window excepted); an expired or unknown one yields
/// no inference, so a fresh map is created instead. The fingerprint is taken
/// over `query` and `csf`, the compiled query as written, which compiles only
/// for a read that runs under a map, and over the request's other inputs, the
/// `@context` `query` expands under among them, as the client wrote it.
///
/// # Errors
///
/// The classified failure of fingerprinting the request or of reading the map
/// store.
pub(super) async fn resolve_query_map(
    entity_maps: &EntityMapService,
    target: &ContextTarget,
    params: &TemporalQueryParameters,
    query: &WrittenQuery<'_>,
    csf: Option<&FilterReading>,
    referenced: Option<&NgsiLdEntityMap>,
    instance: &Uri,
) -> Result<EntityMapUse, ProblemResponse> {
    let referenced = referenced.map(NgsiLdEntityMap::as_inner);
    let flag = EntityMapFlag::from_parameter(params.entity_map);
    if !target.permits_federation() || !flag.involves_a_map(referenced) {
        return Ok(EntityMapUse::None);
    }
    let compiled = query.compiled().await?;
    let fingerprint = under_follow_up_context(query.context(), |context| {
        fingerprint_of(FingerprintedRequest::QueryTemporal {
            query: compiled,
            csf,
            inputs: &FollowUpInputs::of_temporal(params, context),
        })
    })
    .with_instance(instance)?;
    entity_maps
        .resolve_use(referenced, flag, &fingerprint, params.entity_map_lifetime.as_ref())
        .await
        .with_instance(instance)
}

/// `query`, held to the live map `map_use` reuses.
///
/// The query was admitted as the client wrote it, an omitted temporal window
/// standing for all history. A map that lists nothing it names then leaves it no
/// entity to consider (clause 5.5.14), which is not a query that named none
/// (clause 5.7.4.4).
pub(super) fn held_to_map(mut query: AdmittedTemporalRequest, map_use: &mut EntityMapUse) -> AdmittedTemporalRequest {
    let written = query.selectors().into_owned(); // clone: the map rewrites the selectors while they are read
    map_use.hold_selection(&written, query.selection_mut());
    query
}

/// Stand an omitted temporal window for all history up to a far-future
/// horizon, which is what a follow-up under a map may leave to the map.
///
/// # Errors
///
/// [`TemporalError`] when the far-future horizon cannot be parsed.
pub(crate) fn open_window(params: &mut TemporalQueryParameters) -> Result<(), TemporalError> {
    if params.timerel.is_none() && params.time_at.is_none() {
        params.timerel = Some(TimeRel::Before);
        params.time_at = Some(
            "9999-12-31T23:59:59Z"
                .parse::<NgsiLdDateTime>()
                .map(NgsiLdDateTime::get)
                .map_err(|source| TemporalError::from(TemporalInvariant::EntityMapHorizon(source)))?,
        );
    }
    Ok(())
}

/// Record the Entity Map the query ran under and return its location.
///
/// The recording itself is the same for every read that runs under a map and
/// belongs to the map policy; this is the temporal query's half of it: the
/// histories this broker still answers with, or the ones the merge kept where
/// `matches` holds them, together with the Linked Entities the join reached, which
/// clause 5.5.14 counts as part of the same unitary request, and the classification
/// of the two vocabularies of failure.
///
/// # Errors
///
/// The classified failure of listing the matching identifiers or of writing to
/// the map store.
pub(crate) async fn record_query_map(
    entity_maps: &EntityMapService,
    read: &TemporalHistoryRead<'_>,
    map_use: EntityMapUse,
    (contributions, mut matches): (Vec<SourceContribution>, PageMatches),
    linked_ids: Vec<Identifier>,
    instance: &Uri,
) -> Result<Option<Identifier>, ProblemResponse> {
    match &mut matches {
        PageMatches::Merged(survivors) => survivors.extend(linked_ids.iter().cloned()), // clone: the match set owns its identifiers
        PageMatches::Undecided | PageMatches::PerSource => {}
    }
    let local = LocalHistoryEntities::Queried {
        read,
        linked: &linked_ids,
        instance,
    };
    entity_maps
        .record_read(map_use, contributions, &local, matches)
        .await
        .map_err(|failure| match failure {
            RecordingFailure::LocalEntities(problem) => problem,
            RecordingFailure::Store(error) => ProblemResponse::classified(error.classify_for_temporal_http(), instance.clone()), // clone: the problem response owns the request URI it names
        })
}

#[cfg(test)]
mod tests {
    use crate::temporal::{
        TemporalQueryParameters,
        query::{forwarding::QueryScope, request_entity_map::held_to_map},
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_entity_map::{considered_part::ConsideredPart, reuse::EntityMapUse};
    use andromeda_linked_retrieval::admission::TemporalJoin;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{entity_map::EntityMap, entity_map_fingerprint::WindowComparison, query::body::Query};
    use andromeda_ngsi_ld_query::filter::{compilation::FilterAdmission, complexity::FilterComplexityLimits, language_targeting::LanguageTargeting};
    use andromeda_ngsi_ld_request::query::temporal::{admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation};
    use chrono::{TimeDelta, Utc};
    use pct::form;
    use sonic_rs::json;

    fn identifier(text: &str) -> Identifier {
        text.parse().expect("an identifier")
    }

    /// `params`, admitted and held to a map listing Vehicle a1, which a source holds.
    fn followed(params: TemporalQueryParameters) -> AdmittedTemporalRequest {
        let mut map = EntityMap::local(identifier("urn:ngsi-ld:EntityMap:1"), Utc::now() + TimeDelta::hours(1), []);
        map.add_remote_entities(&identifier("urn:ngsi-ld:ContextSourceRegistration:1"), [identifier("urn:ngsi-ld:Vehicle:a1")]);
        let mut map_use = EntityMapUse::Reuse {
            map: Box::new(map),
            considered: ConsideredPart::Whole,
            window: WindowComparison::Same,
        };
        let admission = FilterAdmission {
            complexity: FilterComplexityLimits::PARSED,
            language_targeting: LanguageTargeting::Specification,
        };
        let admitted = params
            .admit(TemporalQueryOperation::Query, TemporalJoin::Spec, admission)
            .expect("the query is one a client may send");
        held_to_map(admitted, &mut map_use)
    }

    /// Clause 5.5.14: an `EntityMap` "fixes the Entities to be considered". A
    /// follow-up that names nothing the map lists considers none, so no source
    /// can hold one of it and none is asked. One that names a listed Entity asks
    /// the sources for it.
    #[test]
    fn a_temporal_follow_up_naming_nothing_the_map_lists_is_answered_with_nothing() {
        for (named, considered, scope) in [
            ("idPattern=%5Eurn:ngsi-ld:Vehicle:c", vec![], QueryScope::Local),
            ("id=urn:ngsi-ld:Vehicle:b1", vec![], QueryScope::Local),
            (
                "idPattern=%5Eurn:ngsi-ld:Vehicle:a",
                vec![identifier("urn:ngsi-ld:Vehicle:a1")],
                QueryScope::Distributed,
            ),
        ] {
            let query = format!("type=Vehicle&{named}&timerel=after&timeAt=2019-01-01T00:00:00Z");
            let held = followed(form::from_str(&query).expect("a valid query"));
            pretty_assertions::assert_eq!(held.id, Some(considered), "{named}");
            pretty_assertions::assert_eq!(QueryScope::of(&ContextTarget::Live, &held), scope, "{named}");
        }
    }

    /// Clause 5.7.4.4 refuses a query that names no `type`, `attrs`, `q` or
    /// `geoQ`. One whose selectors the map leaves no Entity named a type in each,
    /// and is answered with nothing.
    #[test]
    fn a_temporal_union_naming_nothing_the_map_lists_is_no_query_too_wide() {
        for selectors in [
            json!([{"type": "Vehicle", "idPattern": "^urn:ngsi-ld:Vehicle:b"}, {"type": "Bus", "idPattern": "^urn:ngsi-ld:Bus:c"}]),
            json!([{"type": "Vehicle", "id": "urn:ngsi-ld:Vehicle:b1"}, {"type": "Bus", "id": "urn:ngsi-ld:Bus:c1"}]),
            json!([{"type": "Vehicle", "idPattern": "^urn:ngsi-ld:Vehicle:b"}]),
        ] {
            let body: Query = sonic_rs::from_value(&json!({
                "type": "Query",
                "entities": selectors,
                "temporalQ": {"timerel": "after", "timeAt": "2019-01-01T00:00:00Z"}
            }))
            .expect("a valid body");
            let held = followed(TemporalQueryParameters::try_from(body).expect("a temporal query"));
            assert!(held.entity_selectors.is_empty(), "{selectors}");
            pretty_assertions::assert_eq!(held.id, Some(Vec::new()), "{selectors}");
            pretty_assertions::assert_eq!(QueryScope::of(&ContextTarget::Live, &held), QueryScope::Local, "{selectors}");
        }
    }
}
