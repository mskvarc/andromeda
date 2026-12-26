//! The purges of a source that told which entities each of them names (clauses 4.3.6.1 and
//! 5.6.21.4).

use crate::{
    FederationService,
    forwarded_query::purge_selection::overlap::NamedEntities,
    outcome::ForwardedWriteOutcome,
    provision_purge::ForwardPurgeRequest,
    purge::{
        query::{AnsweredTypes, PurgeAnswer, PurgeQueries, PurgeQueryFailure},
        settlement::settled,
        source_purge::SourcePurge,
    },
};
use andromeda_entity_map::contribution::AnswerExtent;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use indexmap::IndexMap;
use std::sync::Arc;

/// What becomes of purges that contend for entities, once these are known.
#[derive(Default)]
pub(crate) struct ToldPurges<'a> {
    /// The purges to send, none of which hides an entity from another.
    pub(crate) purges: Vec<SourcePurge<'a>>,
    /// Those of entities no one request deletes all of that the filters read. They aren't
    /// sent.
    pub(crate) inseparable: Vec<SourcePurge<'a>>,
    /// Those of whatever the source may hold beside the entities it named, as it warned.
    pub(crate) left_out: Vec<SourcePurge<'a>>,
}

/// Purges with what they come to where their source can't tell their entities.
pub(crate) type UntoldPurges<'a> = (Vec<SourcePurge<'a>>, ForwardedWriteOutcome);

/// What a source told of one entity.
#[derive(Default)]
struct ToldEntity {
    /// Which purges were asked about in the answers that hold it.
    named_by: Vec<usize>,
    /// The types it carries, none where they can't be read.
    types: Vec<EntityTypeName>,
}

/// A purge that was asked about, and the entities it names.
struct AskedPurge<'p, 'a> {
    /// The purge.
    purge: &'p SourcePurge<'a>,
    /// The entities.
    names: NamedEntities<'p>,
}

impl ToldEntity {
    /// Whether the purge at `at` of `asked` names the entity `id`: its own answer holds it,
    /// or one to a query asked the same way does and the entity is of its types. The answer
    /// of its own can lack the entity, where the source warns or the entity changed in
    /// between.
    fn is_named_by(&self, at: usize, asked: &[AskedPurge<'_, '_>], id: &Identifier) -> bool {
        let Some(AskedPurge { purge, names }) = asked.get(at) else {
            return false;
        };
        let is_found_for = || {
            let mut others = self.named_by.iter().filter_map(|other| asked.get(*other));
            others.any(|other| other.purge.is_asked_as(purge)) && purge.selection.is_of_types(&self.types)
        };
        names.may_hold(id) && (self.named_by.contains(&at) || is_found_for())
    }

    /// Whether a purge that was answered with the entity asked for none of its types. A source
    /// that does that says nothing reliable of the others either.
    fn contradicts(&self, asked: &[AskedPurge<'_, '_>], id: &Identifier) -> bool {
        let mut asked = self.named_by.iter().filter_map(|at| asked.get(*at));
        !self.types.is_empty() && asked.any(|asked| asked.names.may_hold(id) && !asked.purge.selection.is_of_types(&self.types))
    }
}

impl<'a> ToldPurges<'a> {
    /// `purges`, each asked about in the one of `answers` at its place.
    ///
    /// # Errors
    ///
    /// Returns [`PurgeQueryFailure::Broken`] where an answer holds what it wasn't asked for.
    fn of(purges: &[SourcePurge<'a>], answers: &[Arc<PurgeAnswer>]) -> Result<ToldPurges<'a>, PurgeQueryFailure> {
        let asked = purges.iter().map(|purge| AskedPurge {
            purge,
            names: purge.selection.named(),
        });
        let asked: Vec<AskedPurge<'_, 'a>> = asked.collect();
        let mut told: IndexMap<&Identifier, ToldEntity> = IndexMap::new();
        for (at, answer) in answers.iter().enumerate() {
            for (id, types) in &answer.entities {
                let entity = told.entry(id).or_default();
                entity.named_by.push(at);
                entity.types.extend_from_slice(types);
            }
        }
        if told.iter().any(|(id, entity)| entity.contradicts(&asked, id)) {
            return Err(PurgeQueryFailure::Broken);
        }
        let mut groups: IndexMap<Vec<usize>, Vec<Identifier>> = IndexMap::new();
        for (id, entity) in &told {
            let named_by: Vec<usize> = (0..asked.len()).filter(|at| entity.is_named_by(*at, &asked, id)).collect();
            groups.entry(named_by).or_default().push(Identifier::clone(id)); // clone: the purge outlives the answer
        }
        let mut result = ToldPurges::default();
        for (named_by, ids) in groups {
            let named = named_by.iter().filter_map(|at| purges.get(*at));
            // clone: each of the purges names the entities until they are settled
            result.add(named.map(|purge| purge.of(purge.selection.of_entities(ids.clone()))).collect());
        }
        let in_part = purges
            .iter()
            .zip(answers)
            .enumerate()
            .filter(|(_, (_, answer))| answer.extent == AnswerExtent::InPart);
        for (at, (purge, _)) in in_part {
            // An entity is accounted for that goes by the purge, and one that is of none of
            // its types.
            let accounted = told.iter().filter(|(id, entity)| {
                let is_of_others = !entity.types.is_empty() && !purge.selection.is_of_types(&entity.types);
                is_of_others || entity.is_named_by(at, &asked, id)
            });
            let accounted: Vec<Identifier> = accounted.map(|(id, _)| Identifier::clone(id)).collect(); // clone: what is left out outlives the answer
            result.left_out.push(purge.of(purge.selection.but(&accounted)));
        }
        Ok(result)
    }

    /// Add `purges`, all of the same entities by their identifiers.
    fn add(&mut self, purges: Vec<SourcePurge<'a>>) {
        match settled(purges) {
            Ok(purges) => {
                for purge in purges {
                    match self.purges.iter_mut().find(|known| known.differs_by_identifiers_from(&purge)) {
                        Some(known) => known.selection.add_entities_of(purge.selection),
                        None => self.purges.push(purge),
                    }
                }
            }
            Err(purges) => {
                let mut purges = purges.into_iter();
                self.inseparable.extend(purges.next().map(|mut first| {
                    purges.for_each(|other| first.add_registrations_of(&other));
                    first
                }));
            }
        }
    }
}

/// The answers for `purges` that no source has to give: every entity is named by its
/// identifier, and of the same types, so each purge names the ones it lists.
fn known_answers(purges: &[SourcePurge<'_>]) -> Option<Vec<Arc<PurgeAnswer>>> {
    let first = purges.first()?;
    let known = purges.iter().map(|purge| {
        let is_alike = purge.selection.names_the_types_of(&first.selection);
        let ids = purge.selection.identifiers().filter(|_| is_alike)?;
        Some(Arc::new(PurgeAnswer {
            entities: ids.iter().map(|id| (id.clone(), Vec::new())).collect(), // clone: the answer stands for one a source gave
            extent: AnswerExtent::InFull,
        }))
    });
    known.collect()
}

/// Where the answers for some purges come from.
enum Answers {
    /// They are known.
    Known(Vec<Arc<PurgeAnswer>>),
    /// The queries at these places get them.
    Asked(Vec<usize>),
    /// There are none.
    Refused(ForwardedWriteOutcome),
}

impl FederationService {
    /// Settle `groups`, the purges of each of which contend for entities, once their sources
    /// told these. Everything is asked before anything is deleted, and once.
    pub(crate) async fn told_purges<'a>(
        &self,
        groups: Vec<Vec<SourcePurge<'a>>>,
        request: &ForwardPurgeRequest<'_>,
    ) -> Vec<Result<ToldPurges<'a>, UntoldPurges<'a>>> {
        let mut queries = PurgeQueries::default();
        let sought = groups.iter().map(|purges| {
            if let Some(known) = known_answers(purges) {
                return Answers::Known(known);
            }
            let types = if purges.len() > 1 { AnsweredTypes::Read } else { AnsweredTypes::Ignored };
            match queries.add(purges, types, request) {
                Ok(places) => Answers::Asked(places),
                Err(obstacle) => Answers::Refused(ForwardedWriteOutcome::PurgeNotSupported(obstacle)),
            }
        });
        let sought: Vec<Answers> = sought.collect();
        let answered = self.purge_answers(queries, request).await;
        let answers: Vec<Result<Vec<Arc<PurgeAnswer>>, ForwardedWriteOutcome>> = sought
            .into_iter()
            .map(|sought| match sought {
                Answers::Known(known) => Ok(known),
                // clone: several purges read what the one query came to
                Answers::Asked(places) => places.into_iter().filter_map(|place| answered.get(place).cloned()).collect(),
                Answers::Refused(outcome) => Err(outcome),
            })
            .collect();
        let settle = |(purges, answers): (Vec<SourcePurge<'a>>, Result<Vec<Arc<PurgeAnswer>>, ForwardedWriteOutcome>)| {
            let told = answers.and_then(|answers| ToldPurges::of(&purges, &answers).map_err(ForwardedWriteOutcome::from));
            told.map_err(|outcome| (purges, outcome))
        };
        groups.into_iter().zip(answers).map(settle).collect()
    }
}
