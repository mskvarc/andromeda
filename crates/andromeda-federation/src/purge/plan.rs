//! Which purges are sent for one client request, and which are refused before that (clauses
//! 4.3.6.1 and 5.6.21.4).

use crate::{
    FederationService,
    error::FederationError,
    expanded_constraints::ExpandedConstraints,
    forwarded_query::purge_selection::PurgeSelection,
    forwarded_write::PlannedWrite,
    multi_status_body::MultiStatusBody,
    operation::ForwardingOperation,
    outcome::{ForwardedWriteOutcome, TransportFailure},
    provision::is_proxied,
    provision_purge::ForwardPurgeRequest,
    purge::{
        contention::PurgeContention,
        obstacle::PurgeObstacle,
        query::PurgeQueryFailure,
        report::{covered_entities, reported_ids},
        source_purge::SourcePurge,
        told::UntoldPurges,
        turns::{DuePurge, PurgeReport, PurgeTarget, PurgeTurns},
    },
    source_key::SourceKey,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use indexmap::IndexMap;
use std::mem;
use tracing::{debug, warn};
use url::Url;

/// The purges of one client request while they are planned.
pub(crate) struct PurgePlan<'a, 'r> {
    /// The client's request.
    request: &'r ForwardPurgeRequest<'a>,
    /// What it asks for, by the expanded names.
    asked_for: &'r ExpandedConstraints,
    /// The purges that may be sent.
    purges: Vec<SourcePurge<'a>>,
    /// What is settled.
    turns: PurgeTurns<'a>,
}

/// One purge with its URL.
struct AddressedPurge<'a> {
    /// The URL.
    url: Url,
    /// The purge.
    purge: SourcePurge<'a>,
    /// Whom a failure is reported against.
    reports: Vec<PurgeReport<'a>>,
}

impl<'a, 'r> PurgePlan<'a, 'r> {
    /// The plan of `request`, which asks for `asked_for`.
    pub(crate) fn new(request: &'r ForwardPurgeRequest<'a>, asked_for: &'r ExpandedConstraints) -> PurgePlan<'a, 'r> {
        PurgePlan {
            request,
            asked_for,
            purges: Vec::new(),
            turns: PurgeTurns::default(),
        }
    }

    /// Add `purges`, those of the matching `registration`.
    ///
    /// None is sent under one that doesn't offer the purge.
    pub(crate) fn add(&mut self, registration: &'a ContextSourceRegistration, purges: Result<Vec<SourcePurge<'a>>, FederationError>) {
        let is_offered = ForwardingOperation::PurgeEntity.matches(registration);
        if purges.as_ref().is_ok_and(Vec::is_empty) {
            // Like Delete Attribute, a purge matches no registration that declares
            // none of the Attributes it deletes, so none refuses it either.
            debug!(registration = %registration.id, "the purge deletes nothing the registration covers");
        } else if !is_offered {
            if is_proxied(registration) {
                self.refuse(registration, purges.ok().map(selections), &ForwardedWriteOutcome::NotAdvertised);
            }
        } else {
            match purges {
                Err(error) => self.refuse(registration, None, &unprepared(error)),
                Ok(purges) => self.purges.extend(purges),
            }
        }
    }

    /// Refuse what `registration` was to be sent, the purges of `names`, because of `outcome`.
    fn refuse(&mut self, registration: &'a ContextSourceRegistration, names: Option<Vec<PurgeSelection>>, outcome: &ForwardedWriteOutcome) {
        if let ForwardedWriteOutcome::Transport(failure) = outcome {
            warn!(registration = %registration.id, %failure, "no purge is sent to a context source");
        }
        let ids = reported_ids(registration, &covered_entities(registration, self.request.selected), self.asked_for);
        let target = PurgeTarget {
            source: SourceKey::of(registration),
            registrations: vec![&registration.id],
            names,
        };
        self.turns.refuse(target, vec![PurgeReport { registration, ids }], outcome);
    }

    /// Take in the purges `told` that are sent, and refuse those of entities no one request
    /// can purge.
    fn add_told(&mut self, purges: Vec<SourcePurge<'a>>, inseparable: Vec<SourcePurge<'a>>) {
        self.purges.extend(purges);
        for purge in inseparable {
            let reports = self.reports(&purge);
            let outcome = ForwardedWriteOutcome::PurgeNotSupported(PurgeObstacle::SeparateRequests);
            self.turns.refuse(target_of(&purge), reports, &outcome);
        }
    }

    /// Report the registrations of `left_out`, purges of what their sources may hold beside
    /// the entities they named.
    fn report_left_out(&mut self, left_out: Vec<SourcePurge<'a>>) {
        for (registration, names) in by_registration(left_out) {
            let target = PurgeTarget {
                source: SourceKey::of(registration),
                registrations: vec![&registration.id],
                names: Some(names),
            };
            let ids = vec![registration.id.clone()]; // clone: the report outlives the registrations that were read
            self.turns
                .refuse(target, vec![PurgeReport { registration, ids }], &PurgeQueryFailure::Warned.into());
        }
    }

    /// Whom a failure of `purge` is reported against.
    fn reports(&self, purge: &SourcePurge<'a>) -> Vec<PurgeReport<'a>> {
        let report = |registration: &'a ContextSourceRegistration| {
            let covered = covered_entities(registration, self.request.selected);
            let ids = PurgeSelection::reported_ids(&[&purge.selection], &covered, self.request.selected, &registration.id);
            PurgeReport {
                registration,
                ids: ids.into_iter().flatten().collect(),
            }
        };
        purge.registrations().map(report).collect()
    }

    /// Refuse the registrations of `failures`, purges whose sources couldn't tell their
    /// entities, each because of what it came to. Nothing is deleted under them then. A purge
    /// that carries out a part of another registration too isn't sent either, and that one
    /// reports it.
    fn refuse_failed(&mut self, failures: Vec<UntoldPurges<'a>>) {
        let mut refused: IndexMap<&'a Identifier, (&'a ContextSourceRegistration, Vec<PurgeSelection>, ForwardedWriteOutcome)> = IndexMap::new();
        for (purges, outcome) in failures {
            for (registration, names) in by_registration(purges) {
                // clone: each registration reports what the one query came to
                let (_, known, _) = refused.entry(&registration.id).or_insert_with(|| (registration, Vec::new(), outcome.clone()));
                known.extend(names);
            }
        }
        let is_kept_back = |purge: &mut SourcePurge<'a>| purge.registrations().any(|registration| refused.contains_key(&registration.id));
        for purge in self.purges.extract_if(.., is_kept_back).collect::<Vec<_>>() {
            let mut reports = self.reports(&purge);
            let mut failure = None;
            reports.retain(|report| match refused.get_mut(&report.registration.id) {
                Some((_, names, outcome)) => {
                    names.push(purge.selection.clone()); // clone: each registration reports what the purge names
                    failure.get_or_insert_with(|| outcome.clone());
                    false
                }
                None => true,
            });
            if let Some(outcome) = failure.filter(|_| !reports.is_empty()) {
                self.turns.refuse(target_of(&purge), reports, &outcome);
            }
        }
        for (registration, names, outcome) in refused.into_values() {
            self.refuse(registration, Some(names), &outcome);
        }
    }

    /// The purges to send in their turns, each with its URL.
    fn into_turns(mut self) -> PurgeTurns<'a> {
        let mut addressed: Vec<AddressedPurge<'a>> = Vec::with_capacity(self.purges.len());
        for purge in mem::take(&mut self.purges) {
            match purge.addressed() {
                Ok(parts) => addressed.extend(parts.into_iter().map(|(url, purge)| AddressedPurge {
                    url,
                    purge,
                    reports: Vec::new(),
                })),
                Err(error) => {
                    let reports = self.reports(&purge);
                    self.turns.refuse(target_of(&purge), reports, &unprepared(error));
                }
            }
        }
        // What a failure is reported against depends on the other purges of its registration.
        let mut registrations: IndexMap<&'a Identifier, (&'a ContextSourceRegistration, Vec<usize>)> = IndexMap::new();
        for (at, sent) in addressed.iter().enumerate() {
            for registration in sent.purge.registrations() {
                let (_, own) = registrations.entry(&registration.id).or_insert_with(|| (registration, Vec::new()));
                own.push(at);
            }
        }
        for (registration, own) in registrations.into_values() {
            let covered = covered_entities(registration, self.request.selected);
            let named: Vec<&PurgeSelection> = own.iter().filter_map(|at| addressed.get(*at)).map(|sent| &sent.purge.selection).collect();
            let reported = PurgeSelection::reported_ids(&named, &covered, self.request.selected, &registration.id);
            for (at, ids) in own.into_iter().zip(reported) {
                if let Some(sent) = addressed.get_mut(at) {
                    sent.reports.push(PurgeReport { registration, ids });
                }
            }
        }
        for AddressedPurge { url, purge, reports } in addressed {
            let due = DuePurge {
                target: target_of(&purge),
                write: self.write(url, &purge),
                reports,
            };
            self.turns.push(purge.turn(), due);
        }
        self.turns
    }

    /// The request that sends `purge` to `url`.
    fn write(&self, url: Url, purge: &SourcePurge<'a>) -> PlannedWrite<'a> {
        // Clause 5.5.14: the source is told the map it is linked to under the map in use, so
        // it joins the same unitary sequence the query that built the map did. A purge for
        // registrations it linked to different maps names its entities itself.
        let mut maps = purge.registrations().map(|registration| self.request.entity_map.location_for(&registration.id));
        let first = maps.next().flatten();
        PlannedWrite {
            registration: purge.lead().clone(), // clone: one write for each purge the registration is sent
            beside: purge.registrations().skip(1).collect(),
            url: Ok(url),
            method: reqwest::Method::DELETE,
            body: None,
            attributes: Vec::new(),
            context: self.request.context,
            triggering: self.request.triggering,
            linked_map: first.filter(|first| maps.all(|other| other == Some(*first))).cloned(),
            multi_status: MultiStatusBody::of(ForwardingOperation::PurgeEntity),
        }
    }
}

/// What each of `purges` names.
fn selections(purges: Vec<SourcePurge<'_>>) -> Vec<PurgeSelection> {
    purges.into_iter().map(|purge| purge.selection).collect()
}

/// What `purges` name under each registration they carry out a part of.
fn by_registration(purges: Vec<SourcePurge<'_>>) -> Vec<(&ContextSourceRegistration, Vec<PurgeSelection>)> {
    let mut by_registration: IndexMap<&Identifier, (&ContextSourceRegistration, Vec<PurgeSelection>)> = IndexMap::new();
    for purge in purges {
        for registration in purge.registrations() {
            let (_, names) = by_registration.entry(&registration.id).or_insert_with(|| (registration, Vec::new()));
            names.push(purge.selection.clone()); // clone: each registration reports what the purge names
        }
    }
    by_registration.into_values().collect()
}

/// Where `purge` goes and what it names there.
fn target_of<'a>(purge: &SourcePurge<'a>) -> PurgeTarget<'a> {
    PurgeTarget {
        source: SourceKey::of(purge.lead()),
        registrations: purge.registrations().map(|registration| &registration.id).collect(),
        names: Some(vec![purge.selection.clone()]), // clone: the purge is sent before its result is weighed against others
    }
}

/// What a purge comes to whose request couldn't be prepared, because of `error`.
fn unprepared(error: FederationError) -> ForwardedWriteOutcome {
    ForwardedWriteOutcome::Transport(TransportFailure::unprepared(error))
}

impl FederationService {
    /// The purges of `plan` in their turns, once every source that has to be asked for its
    /// entities was.
    pub(crate) async fn planned_turns<'a>(&self, mut plan: PurgePlan<'a, '_>) -> PurgeTurns<'a> {
        let PurgeContention { ready, to_ask } = PurgeContention::among(mem::take(&mut plan.purges));
        plan.purges = ready;
        let mut failures = Vec::new();
        let mut left_out = Vec::new();
        for told in self.told_purges(to_ask, plan.request).await {
            match told {
                Ok(told) => {
                    plan.add_told(told.purges, told.inseparable);
                    left_out.extend(told.left_out);
                }
                Err(failure) => failures.push(failure),
            }
        }
        plan.refuse_failed(failures);
        plan.report_left_out(left_out);
        plan.into_turns()
    }
}
