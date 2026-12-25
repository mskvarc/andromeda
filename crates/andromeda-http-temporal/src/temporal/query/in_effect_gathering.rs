//! Gathering the Scopes a split temporal query's scope filter reads in effect in
//! its window, from every part of the entities it judges (clauses 4.18 and
//! 5.7.4.4).
//!
//! A source answers the window query with the entities that have an Attribute
//! instance in the window, and the local read answers no other either. The Scope of
//! a part without one is the entity's all the same, whether it was set inside the
//! window or is in force when that opens, so it is gathered apart: each source is
//! probed for its Scope events up to the end of the window, and this broker reads its
//! own. The value and geo filters read the instances inside the window alone (clause
//! 5.7.4.4 steps S2 and S3), so only a query carrying a scope filter gathers. An
//! entity a source answered a probe for is judged over every part even when no source
//! answered it for the window. A window that opens nowhere is a probe's own window, so
//! it is read here alone.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    query::{
        forwarding::{ForwardedHistory, TemporalForwarding},
        in_effect_probes::{InEffectRequest, forward_in_effect_probes},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity_map::contribution::{AnswerExtent, SourceContribution};
use andromeda_federation::{
    entity_result::temporal_contributions_of,
    in_effect_probe::InEffectReading,
    outcome::ForwardedTemporalEntities,
    split_entities::SplitEntities,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::filter::language_targeting::LanguageTargeting;
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{local_in_effect::LocalInEffect, query_reading::QueryReading, service::TemporalService};
use axum::http::Uri;

/// The Scopes every part holds in effect in a split query's window.
pub(crate) struct InEffectGathering {
    /// What each source answered each probe with.
    pub(crate) sources: Vec<ForwardedTemporalEntities>,
    /// The Scopes this broker holds of every entity judged.
    pub(crate) local: LocalInEffect,
}

impl InEffectGathering {
    /// Every part a source answered a probe with.
    pub(crate) fn answered_documents(&self) -> impl Iterator<Item = &TemporalDocument> {
        instance_documents(&self.sources)
    }

    /// The registrations whose source answered a probe in part, for the `EntityMap` of
    /// the read: an entity the filters reject for a Scope such a source left out was not
    /// checked (clause 4.3.6.7). What the probes did answer belongs to no page, so the
    /// map is told of none of it.
    pub(crate) fn unread_contributions(&self) -> impl Iterator<Item = SourceContribution> {
        temporal_contributions_of(&self.sources)
            .filter(|contribution| contribution.extent == AnswerExtent::InPart)
            .map(|contribution| SourceContribution {
                entity_ids: Vec::new(),
                linked_map: None,
                ..contribution
            })
    }
}

/// Every part `sources` answered with its instances; an aggregate holds none.
pub(crate) fn instance_documents(sources: &[ForwardedTemporalEntities]) -> impl Iterator<Item = &TemporalDocument> {
    sources.iter().flat_map(|source| source.entities.iter()).filter_map(TemporalHistory::instances)
}

/// What gathering parts of the queried entities reads of the request: the
/// Scope parts of a split query, and the instances of the entities an
/// aggregated query aggregates here.
#[derive(Clone, Copy)]
pub(crate) struct GatheringRequest<'r> {
    /// The branch the query reads.
    pub(crate) target: &'r ContextTarget,
    /// The query, its context and the URI a failure names.
    pub(crate) query: InEffectRequest<'r>,
}

impl<'r> GatheringRequest<'r> {
    /// The gathering of `params` against `target`, under `context`, its
    /// target languages read under `language_targeting` and a failure naming
    /// `instance`.
    pub(crate) const fn new(
        target: &'r ContextTarget,
        params: &'r AdmittedTemporalRequest,
        context: &'r ContextSpec,
        language_targeting: LanguageTargeting,
        instance: &'r Uri,
    ) -> GatheringRequest<'r> {
        GatheringRequest {
            target,
            query: InEffectRequest {
                params,
                context,
                language_targeting,
                instance,
            },
        }
    }

    /// The same gathering for `params`.
    pub(crate) const fn asking(self, params: &'r AdmittedTemporalRequest) -> GatheringRequest<'r> {
        GatheringRequest {
            query: InEffectRequest { params, ..self.query },
            ..self
        }
    }
}

/// Gather the Scopes every part holds in effect in the window, of every
/// entity a source answered the window or a probe with; `None` unless the
/// query is split, distributed, carries a scope filter, and a Scope may be in effect
/// in its window.
///
/// # Errors
///
/// The failures of [`forward_in_effect_probes`], and the classified failure of
/// reading this broker's part.
pub(crate) async fn gather_in_effect(
    sources: TemporalForwarding<'_>,
    service: &TemporalService,
    request: GatheringRequest<'_>,
    filtering: SplitEntities,
    forwarded: Option<&ForwardedHistory>,
) -> Result<Option<InEffectGathering>, ProblemResponse> {
    let GatheringRequest { target, query } = request;
    let reaches_a_scope = query.params.window().is_ok_and(|window| window.scope_reach().is_some());
    let (Some(forwarded), SplitEntities::Split, true, true) = (forwarded, filtering, query.params.scope_q.is_some(), reaches_a_scope) else {
        return Ok(None);
    };
    let probed = forward_in_effect_probes(sources, target, query, &[InEffectReading::Placed, InEffectReading::Deletion]).await?;
    let mut entity_ids: Vec<Identifier> = instance_documents(&forwarded.sources)
        .chain(instance_documents(&probed))
        .filter_map(TemporalDocument::id)
        .cloned()
        .collect();
    entity_ids.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
    entity_ids.dedup();
    let local = service
        .read_local_in_effect(
            target,
            query.params,
            QueryReading {
                context: query.context,
                language_targeting: query.language_targeting,
            },
            &entity_ids,
        )
        .await
        .with_instance(query.instance)?;
    Ok(Some(InEffectGathering { sources: probed, local }))
}

#[cfg(test)]
mod tests {
    use crate::{temporal::query::in_effect_gathering::InEffectGathering, test_history::held_history};
    use andromeda_entity_map::contribution::{AnswerExtent, SourceContribution};
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
    use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
    use andromeda_temporal::local_in_effect::LocalInEffect;
    use sonic_rs::json;

    /// Clause 4.3.6.7: a source that failed a probe, or stopped short in it, left out
    /// Scopes the filters may have needed, so it contributes in part. The entities a
    /// probe answered may have no instance in the window, so the map lists none for it.
    #[tokio::test]
    async fn a_source_that_left_something_out_of_a_probe_contributes_in_part() {
        let registration = |name: &str| -> Identifier { format!("urn:r:{name}").parse().expect("an identifier") };
        let mut sources = Vec::new();
        for (name, warnings, partial_pages) in [
            ("whole", Vec::new(), Vec::new()),
            (
                "failed",
                vec![NgsiLdWarning::new(WarnCode::MiscellaneousPersistentWarning, "returned HTTP 500".to_owned())],
                Vec::new(),
            ),
            ("short", Vec::new(), vec![PartialPage::Unranged]),
        ] {
            sources.push(ForwardedTemporalEntities {
                registration_id: Some(registration(name)),
                mode: ForwardingMode::Inclusive,
                entities: vec![held_history(json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"})).await],
                warnings,
                linked_map: None,
                partial_pages,
            });
        }
        let gathering = InEffectGathering {
            sources,
            local: LocalInEffect::default(),
        };
        let expected = ["failed", "short"].map(|name| SourceContribution {
            registration: registration(name),
            entity_ids: Vec::new(),
            extent: AnswerExtent::InPart,
            linked_map: None,
        });
        pretty_assertions::assert_eq!(gathering.unread_contributions().collect::<Vec<_>>(), expected);
    }
}
