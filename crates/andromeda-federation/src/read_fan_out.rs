//! The fan-out shared by every forwarded read (clauses 5.7.1.4, 5.7.2.4,
//! 5.7.3.4, 5.7.4.4 and 6.3.17).
//!
//! A current-entity read and a temporal read send the registrations they
//! selected the same kind of GET; they differ only in the resource path and in
//! how one answer is read back, which is what the callers supply.

use crate::{
    FederationService,
    acted_on_answer::ActedOnAnswer,
    alike_reads::AskedRead,
    answer_pages::AnswerPages,
    answer_standing::AnswerStanding,
    cache::Cacheability,
    error::FederationError,
    linked_pages::LinkedPages,
    matched_sources::MatchedSources,
    outcome::{ForwardGetOutcome, ForwardReadOutcome},
    request::{EntityMapInUse, TriggeringRequest},
    shared_answers::AnswerReader,
    silent_registrations::SilentRegistrations,
    source_read::SourceRead,
};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    query::body::Query,
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
};
use futures::{StreamExt, future::join_all, stream};
use std::collections::HashSet;
use url::Url;

/// One forwarded read, resolved to the request it sends: a GET (queryEntity or
/// retrieveEntity) or a POST batch query (queryBatch), each carrying the URL its
/// construction resolved to or the error that stopped it (clause 4.3.6.1).
pub(crate) enum ForwardedRead {
    /// A GET to `/entities` or `/entities/{id}`.
    Get(Result<Url, FederationError>),
    /// A POST to `/entityOperations/query` with an NGSI-LD `Query` body.
    PostQuery {
        /// The `/entityOperations/query` URL, or the error that stopped it.
        url: Result<Url, FederationError>,
        /// The `Query` body (clause 6.23), boxed because it is the widest
        /// member of a read.
        body: Box<Query>,
    },
}

impl ForwardedRead {
    /// Where the read goes; `None` for one that could not be constructed.
    pub(crate) fn url(&self) -> Option<&Url> {
        match self {
            ForwardedRead::Get(url) | ForwardedRead::PostQuery { url, .. } => url.as_ref().ok(),
        }
    }
}

/// What every GET of one fan-out carries, whichever registration receives it,
/// and the answers a registration reads together with others.
///
/// What a GET carries is one thing (the triggering request as each context source
/// sees it), and none of it varies between the sources contacted. The
/// forwarded requests all resolve against the same JSON-LD context, extend the
/// same `Via` chain and pass through the same headers (clauses 6.3.18, 6.3.19),
/// are cacheable on the same terms (clause 6.3.17), and name the same
/// `EntityMap` (clause 5.5.14).
#[derive(Clone, Copy)]
pub(crate) struct ForwardedGetConditions<'a> {
    /// The JSON-LD context the triggering request resolved to.
    pub(crate) context: &'a ContextSpec,
    /// The request that triggered the forwarding.
    pub(crate) triggering: TriggeringRequest<'a>,
    /// Whether the answers may be served from, and written to, the cache.
    pub(crate) cacheability: Cacheability,
    /// The `EntityMap` the read runs under, which fixes the location each
    /// source is told.
    pub(crate) entity_map: EntityMapInUse<'a>,
    /// The error answer the read is followed up after, which counts as no
    /// failure of the source.
    pub(crate) acted_on: ActedOnAnswer,
    /// What the pages of an answer are of.
    pub(crate) pages: AnswerPages,
    /// The entities a query names and selects no other than, so that an answer holding
    /// them all is complete; `None` where the end of an answer is known by its pages alone.
    pub(crate) named: Option<&'a [Identifier]>,
    /// The answers the registration being asked reads together with others whose
    /// request doesn't differ; `None` for one that is asked on its own, and for
    /// the fan-out as a whole.
    pub(crate) answers: Option<&'a AnswerReader>,
    /// The registrations that gave the reading the fan-out belongs to no response,
    /// which are sent no other; `None` for a read of its own.
    pub(crate) silent: Option<&'a SilentRegistrations>,
    /// The registrations of the same source each read stands for beside the one that is asked;
    /// none where every registration is asked on its own.
    pub(crate) beside: &'a [&'a ContextSourceRegistration],
}

impl<'a> ForwardedGetConditions<'a> {
    /// These conditions for a registration that reads `answers`.
    pub(crate) const fn reading(self, answers: Option<&'a AnswerReader>) -> ForwardedGetConditions<'a> {
        ForwardedGetConditions { answers, ..self }
    }

    /// The read `registration` is sent under these conditions, told the location
    /// of the map in use (clause 5.5.14).
    pub(crate) fn read_of<'b>(&'b self, registration: &'b ContextSourceRegistration) -> SourceRead<'b> {
        SourceRead::builder()
            .registration(registration)
            .inbound(self.context)
            .triggering(self.triggering)
            .linked_map(self.entity_map.location_for(&registration.id))
            .acted_on(self.acted_on)
            .answers(self.answers)
            .silent(self.silent)
            .beside(self.beside)
            .build()
    }
}

/// What one contacted registration answered, before the caller folds it.
///
/// A fan-out yields exactly one answer for every forwarded read it sends, a
/// read the source failed or answered with 404 included, so the answers of a
/// fan-out count the reads each registration was sent.
pub(crate) struct SourceAnswer<T> {
    /// The registration whose source was asked.
    pub(crate) registration: Identifier,
    /// The registration's forwarding mode.
    pub(crate) mode: ForwardingMode,
    /// How the source stands after the read.
    pub(crate) standing: AnswerStanding,
    /// The entry the answer was read into; `None` for a 404 to a retrieval or to an
    /// explicit page, or one that says nothing of what the source holds, which
    /// contributes nothing (clause 6.3.17).
    pub(crate) entry: Option<T>,
}

/// An answer that may name the `EntityMap` its source used for a read or
/// created for a creation (Table 5.2.39-2 `linkedMaps`).
pub(crate) trait LinkedAnswer {
    /// Forget the map the source answered with.
    fn unlink(&mut self);
}

impl FederationService {
    /// Send each target the forwarded read it resolved to (a GET or a POST
    /// batch query), telling each the location of the map in use (clause
    /// 5.5.14), and read each answer with `read`. Both answer with the entities
    /// they carried, so the caller reads them the same way (clause 6.3.17).
    ///
    /// Reads whose requests don't differ are one request, whose answer each of
    /// their registrations reads.
    pub(crate) async fn fan_out_read<T: Send>(
        &self,
        targets: Vec<(ContextSourceRegistration, ForwardedRead)>,
        read: impl Fn(&ContextSourceRegistration, ForwardGetOutcome) -> Option<T> + Sync,
        conditions: ForwardedGetConditions<'_>,
    ) -> Vec<SourceAnswer<T>> {
        let read = &read;
        let alike = self.alike_reads(targets, conditions).await;
        fan_out_unordered(alike, self.csr_concurrency.get(), |reads| {
            join_all(reads.into_iter().map(|asked| async move {
                let AskedRead {
                    registration,
                    read: forwarded,
                    answers,
                } = asked;
                let conditions = conditions.reading(answers.as_ref());
                let source = conditions.read_of(&registration);
                let outcome = match forwarded {
                    ForwardedRead::Get(url) => self.forward_get(source, url, conditions.cacheability).await,
                    ForwardedRead::PostQuery { url, body } => self.forward_post_query(source, url, &body).await,
                };
                let standing = AnswerStanding::after(&outcome, conditions.acted_on);
                let entry = read(&registration, outcome);
                SourceAnswer {
                    mode: registration.access.mode.unwrap_or_default(),
                    standing,
                    entry,
                    registration: registration.id,
                }
            }))
        })
        .flat_map(stream::iter)
        .collect()
        .await
    }
}

/// Append one fan-out target per forwarded request a registration's blocks
/// produce (clause 4.3.6.3). Each target carries the registration that reads its
/// answer back, so the registration is cloned for every request but the last,
/// which moves it; a registration with a single covering block (the common
/// case) is never cloned.
pub(crate) fn expand_registration_targets<Q>(registration: ContextSourceRegistration, requests: Vec<Q>, targets: &mut Vec<(ContextSourceRegistration, Q)>) {
    let mut requests = requests.into_iter();
    let Some(mut current) = requests.next() else {
        return;
    };
    loop {
        if let Some(next) = requests.next() {
            targets.push((registration.clone(), current)); // clone: one target per forwarded request in a multi-block fan-out
            current = next;
        } else {
            targets.push((registration, current));
            break;
        }
    }
}

/// Whether the one exclusive or redirect registration that holds all of the data
/// answered none of the reads it was sent, so that its error is the operation's
/// (clause 6.3.17 and Table 6.4.3.2-3).
///
/// A registration is one source however many reads it is sent. An auxiliary one only
/// supplements the data the others hold (clause 4.3.6.2), so it shares none.
pub(crate) fn is_failed_lone_source<T>(answers: &[SourceAnswer<T>]) -> bool {
    let mut primary = primary_answers(answers).peekable();
    let Some(only) = primary.peek().map(|answer| (&answer.registration, answer.mode)) else {
        return false;
    };
    matches!(only.1, ForwardingMode::Exclusive | ForwardingMode::Redirect)
        && primary.all(|answer| answer.registration == *only.0 && answer.standing != AnswerStanding::Answered)
}

/// The answers of the registrations that hold data of their own.
fn primary_answers<T>(answers: &[SourceAnswer<T>]) -> impl Iterator<Item = &SourceAnswer<T>> {
    answers.iter().filter(|answer| answer.mode != ForwardingMode::Auxiliary)
}

/// Fold the answers of the contacted registrations into the outcome of the
/// read.
///
/// Table 6.4.3.2-3: a registered source alone holding the data answers 501 when it
/// cannot serve the representation, and that answer is the operation's
/// ([`is_failed_lone_source`]). An inclusive source declining is a clause 6.3.17
/// warning instead, because the rest of the data is still served. Only a
/// registration sent a single read keeps the map its source answered with, as
/// [`link_sole_reads`] describes.
pub(crate) fn read_outcome<T: LinkedAnswer>(mut answers: Vec<SourceAnswer<T>>) -> ForwardReadOutcome<T> {
    link_sole_reads(&mut answers);
    let single_source_status = is_failed_lone_source(&answers)
        .then(|| primary_answers(&answers).find_map(|answer| answer.standing.declined_representation()))
        .flatten();
    let registrations = primary_answers(&answers).map(|answer| &answer.registration).collect::<HashSet<_>>().len();
    let refusing = registrations_standing(&answers, AnswerStanding::is_refusal);
    let failing = registrations_standing(&answers, AnswerStanding::is_failure);
    let entries = answers.iter().filter(|answer| answer.entry.is_some()).enumerate();
    let passed_over = entries
        .filter_map(|(place, answer)| (answer.standing == AnswerStanding::PassedOver).then_some(place))
        .collect();
    ForwardReadOutcome {
        results: answers.into_iter().filter_map(|answer| answer.entry).collect(),
        sources: MatchedSources {
            registrations,
            single_source_status,
            refusing,
            failing,
            passed_over,
            asked: Vec::new(),
            linked: LinkedPages::default(),
            unfiltered: Vec::new(),
        },
    }
}

/// The registrations one of whose reads stands as `stands` asks, each named
/// once.
fn registrations_standing<T>(answers: &[SourceAnswer<T>], stands: impl Fn(AnswerStanding) -> bool) -> Vec<Identifier> {
    let mut registrations: Vec<Identifier> = Vec::new();
    for answer in answers.iter().filter(|answer| stands(answer.standing)) {
        if !registrations.contains(&answer.registration) {
            registrations.push(answer.registration.clone()); // clone: the outcome names the registration after the answers are folded
        }
    }
    registrations
}

/// Keep linked only the maps of registrations sent a single read.
///
/// Table 5.2.39-2 links one `EntityMap` to a registration, and a map pins the
/// request that created it (clause 5.5.14). A registration sent one read per
/// covering information block, or per run of identifiers that fits a URL,
/// answers each with a map of its own that pins none of the other reads, so it
/// is linked to none of them, even when only one of its reads named a map. Its
/// entities are still attributed to it.
fn link_sole_reads<T: LinkedAnswer>(answers: &mut [SourceAnswer<T>]) {
    let repeated: Vec<bool> = answers
        .iter()
        .map(|answer| answers.iter().filter(|other| other.registration == answer.registration).nth(1).is_some())
        .collect();
    for (answer, repeated) in answers.iter_mut().zip(repeated) {
        if repeated && let Some(entry) = answer.entry.as_mut() {
            entry.unlink();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        answer_standing::AnswerStanding,
        read_fan_out::{LinkedAnswer, SourceAnswer, read_outcome},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;

    /// An answer naming only the map its source answered with.
    #[derive(Debug, PartialEq, Eq)]
    struct Linked(Option<&'static str>);

    impl LinkedAnswer for Linked {
        fn unlink(&mut self) {
            self.0 = None;
        }
    }

    fn registration(name: &str) -> Identifier {
        format!("urn:ngsi-ld:ContextSourceRegistration:{name}")
            .parse::<Identifier>()
            .expect("a valid registration identifier")
    }

    fn answer(mode: ForwardingMode, standing: AnswerStanding) -> SourceAnswer<Linked> {
        SourceAnswer {
            registration: registration("only"),
            mode,
            standing,
            entry: None,
        }
    }

    /// The answer of one read sent the registration `name`, naming `map`.
    fn read_of(name: &str, map: Option<&'static str>) -> SourceAnswer<Linked> {
        SourceAnswer {
            registration: registration(name),
            mode: ForwardingMode::Inclusive,
            standing: AnswerStanding::Answered,
            entry: Some(Linked(map)),
        }
    }

    /// The answer of one read sent the registration `name` that the source
    /// answered with 404, which leaves no entry.
    fn not_found(name: &str) -> SourceAnswer<Linked> {
        SourceAnswer {
            registration: registration(name),
            mode: ForwardingMode::Inclusive,
            standing: AnswerStanding::Answered,
            entry: None,
        }
    }

    /// Table 5.2.39-2 links one map to a registration and clause 5.5.14 pins a
    /// map to the request that created it: a registration sent two reads keeps
    /// neither map, and so does one whose other read named none or was
    /// answered with 404, while a registration sent one read keeps its own.
    #[test]
    fn a_registration_sent_several_reads_keeps_none_of_the_maps_they_answered_with() {
        let outcome = read_outcome(vec![
            read_of("blocks", Some("urn:ngsi-ld:EntityMap:vehicles")),
            read_of("sole", Some("urn:ngsi-ld:EntityMap:sole")),
            read_of("blocks", Some("urn:ngsi-ld:EntityMap:buildings")),
            read_of("unmapped", None),
            read_of("unmapped", Some("urn:ngsi-ld:EntityMap:unmapped")),
            not_found("missing"),
            read_of("missing", Some("urn:ngsi-ld:EntityMap:missing")),
        ]);
        pretty_assertions::assert_eq!(
            outcome.results,
            vec![
                Linked(None),
                Linked(Some("urn:ngsi-ld:EntityMap:sole")),
                Linked(None),
                Linked(None),
                Linked(None),
                Linked(None),
            ]
        );
    }

    /// A registration is refusing when its source answered 400 and failing when
    /// it answered another error status, however many of its reads did.
    #[test]
    fn a_registration_whose_source_answers_400_is_refusing_and_one_that_failed_failing() {
        let refused = |name: &str| SourceAnswer {
            standing: AnswerStanding::Refused(400),
            ..read_of(name, None)
        };
        let failed = SourceAnswer {
            standing: AnswerStanding::ErrorStatus(500),
            ..read_of("failed", None)
        };
        let outcome = read_outcome(vec![refused("blocks"), read_of("served", None), refused("blocks"), failed, refused("sole")]);
        pretty_assertions::assert_eq!(outcome.sources.refusing, vec![registration("blocks"), registration("sole")]);
        pretty_assertions::assert_eq!(outcome.sources.failing, vec![registration("failed")]);
    }

    /// The entry of a read another one stands for is told from the others by its place
    /// among the results, where a read that found nothing has none.
    #[test]
    fn a_read_passed_over_is_known_by_its_place_among_the_results() {
        let entered = |standing| SourceAnswer {
            entry: Some(Linked(None)),
            ..answer(ForwardingMode::Inclusive, standing)
        };
        let answers = vec![
            entered(AnswerStanding::NoAnswer),
            answer(ForwardingMode::Inclusive, AnswerStanding::Answered),
            entered(AnswerStanding::PassedOver),
            entered(AnswerStanding::Answered),
        ];
        let outcome = read_outcome(answers);
        pretty_assertions::assert_eq!((outcome.results.len(), outcome.sources.passed_over), (3, vec![1]));
    }

    /// Table 6.4.3.2-3: the 501 of the one exclusive source holding the data is
    /// the operation's answer; the same 501 from an inclusive source, or from
    /// one of several sources, is not.
    #[test]
    fn a_lone_proxied_source_declining_the_representation_surfaces_its_501() {
        let exclusive = read_outcome(vec![answer(ForwardingMode::Exclusive, AnswerStanding::ErrorStatus(501))]);
        pretty_assertions::assert_eq!(exclusive.sources.single_source_status, Some(501));
        let redirect = read_outcome(vec![answer(ForwardingMode::Redirect, AnswerStanding::ErrorStatus(501))]);
        pretty_assertions::assert_eq!(redirect.sources.single_source_status, Some(501));

        let inclusive = read_outcome(vec![answer(ForwardingMode::Inclusive, AnswerStanding::ErrorStatus(501))]);
        pretty_assertions::assert_eq!(inclusive.sources.single_source_status, None);
        let forbidden = read_outcome(vec![answer(ForwardingMode::Exclusive, AnswerStanding::ErrorStatus(403))]);
        pretty_assertions::assert_eq!(forbidden.sources.single_source_status, None);
        let several = read_outcome(vec![
            answer(ForwardingMode::Exclusive, AnswerStanding::ErrorStatus(501)),
            read_of("other", None),
        ]);
        pretty_assertions::assert_eq!(several.sources.single_source_status, None);
        pretty_assertions::assert_eq!(several.sources.registrations, 2);
    }

    /// Clause 4.3.6.3 sends one registration a read for each block and constraint it
    /// covers the request by. It is one source all the same, so its 501 is the
    /// operation's when it answered none of them, and one it did answer stands.
    #[test]
    fn a_lone_proxied_source_asked_twice_surfaces_its_501_unless_it_answered_once() {
        let declined = || answer(ForwardingMode::Redirect, AnswerStanding::ErrorStatus(501));
        let failed = || answer(ForwardingMode::Redirect, AnswerStanding::NoAnswer);
        let answered = || answer(ForwardingMode::Redirect, AnswerStanding::Answered);
        for (answers, status) in [
            (vec![declined(), declined()], Some(501)),
            (vec![failed(), declined()], Some(501)),
            (vec![answered(), declined()], None),
            (vec![failed(), failed()], None),
        ] {
            let standings: Vec<_> = answers.iter().map(|answer| answer.standing).collect();
            let outcome = read_outcome(answers);
            pretty_assertions::assert_eq!(
                (outcome.sources.single_source_status, outcome.sources.registrations),
                (status, 1),
                "{standings:?}"
            );
        }
    }

    /// Clause 4.3.6.2: an auxiliary source answering beside the one exclusive
    /// source does not share its data, so the exclusive source's 501 is still
    /// the operation's answer.
    #[test]
    fn an_auxiliary_source_beside_a_lone_proxied_one_leaves_its_501_the_answer() {
        let outcome = read_outcome(vec![
            answer(ForwardingMode::Auxiliary, AnswerStanding::Answered),
            answer(ForwardingMode::Exclusive, AnswerStanding::ErrorStatus(501)),
        ]);
        pretty_assertions::assert_eq!(outcome.sources.single_source_status, Some(501));
        let auxiliary_alone = read_outcome(vec![answer(ForwardingMode::Auxiliary, AnswerStanding::ErrorStatus(501))]);
        pretty_assertions::assert_eq!(auxiliary_alone.sources.single_source_status, None);
    }
}
