//! A context source that holds a part of one entity, for the tests of what a join
//! reads through [`EntityQueryService`](crate::query::EntityQueryService).

use crate::{
    error::EntityError,
    port::{
        asked_part::AskedPart,
        linked_target::LinkedTarget,
        split_target::{SplitTarget, TargetAnswers},
        target_coverage::{RegisteredSource, TargetCoverage},
        target_reader::TargetReader,
    },
    query::remote_linked::RemoteLinkedEntitySource,
};
use andromeda_configuration::schema::federation::query::SplitEntitiesDefault;
use andromeda_federation::split_entities::{SplitEntities, resolve_split_entities};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{held::HeldIdentifiers, source::RemoteResolution};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    registration::{forwarding_mode::ForwardingMode, info::RegistrationInfo},
};
use futures::future::BoxFuture;
use std::{
    future::{poll_fn, ready},
    mem,
    num::{NonZeroU32, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::Poll,
};

/// The source of one inclusive registration, which answers a request for the parts of
/// its entity and holds no whole one. Entities are whole unless a request says
/// otherwise.
#[derive(Debug)]
pub struct OnePartSource {
    /// The identifier of the registration.
    registration: Identifier,
    /// What it is registered for.
    information: RegistrationInfo,
    /// The part.
    part: EntityState,
    /// How many requests for an entity it was sent.
    asked: AtomicUsize,
}

impl OnePartSource {
    /// The source of `registration`, registered for `information` and holding `part`.
    #[must_use]
    pub const fn new(registration: Identifier, information: RegistrationInfo, part: EntityState) -> OnePartSource {
        OnePartSource {
            registration,
            information,
            part,
            asked: AtomicUsize::new(0),
        }
    }

    /// How many requests for an entity it was sent.
    #[must_use]
    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::Relaxed)
    }

    /// Count a request, and answer it with `answer` only when it is polled again, so that
    /// others made at once are under way before it is answered.
    fn answering<T>(&self, answer: T) -> impl Future<Output = T> + use<T> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let mut answer = Some(answer);
        let mut is_under_way = false;
        poll_fn(move |context| {
            if mem::replace(&mut is_under_way, true) {
                answer.take().map_or(Poll::Pending, Poll::Ready)
            } else {
                context.waker().wake_by_ref();
                Poll::Pending
            }
        })
    }

    /// Its answer to a request for `targets`.
    fn answer(&self, targets: &[&SplitTarget]) -> TargetAnswers {
        let asked = |target: &&SplitTarget| AskedPart {
            id: target.id.clone(),                   // clone: the answer outlives the target it is about
            registration: self.registration.clone(), // clone: every answer names the registration
            mode: ForwardingMode::Inclusive,
            information: Arc::new([self.information.clone()]), // clone: every answer names the block
            types: target.types.as_slice().into(),
            state: (target.id == *self.part.id()).then(|| ReceivedState {
                state: self.part.clone(), // clone: the source answers with it again
                system_times: EntitySystemTimes::default(),
                linked: Vec::new(),
            }),
        };
        TargetAnswers {
            parts: targets.iter().map(asked).collect(),
            failures: Vec::new(),
        }
    }
}

/// Nothing held, and nothing left unanswered.
const fn nothing() -> RemoteResolution<ReceivedState> {
    RemoteResolution {
        entities: Vec::new(),
        failures: Vec::new(),
    }
}

impl RemoteLinkedEntitySource for OnePartSource {
    fn fetch_linked<'life0, 'life1, 'life2, 'life3, 'life4, 'async_trait>(
        &'life0 self,
        _id: &'life1 Identifier,
        _types: &'life2 [EntityTypeName],
        _remaining_depth: NonZeroU32,
        _held: HeldIdentifiers<'life3>,
        _context: &'life4 ContextSpec,
    ) -> BoxFuture<'async_trait, Result<RemoteResolution<ReceivedState>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(self.answering(Ok(nothing())))
    }

    fn concurrency(&self) -> NonZeroUsize {
        NonZeroUsize::MIN
    }

    fn reaches_sources(&self) -> bool {
        true
    }

    fn split_entities(&self, explicit: Option<bool>) -> SplitEntities {
        resolve_split_entities(SplitEntitiesDefault::Complete, explicit)
    }

    fn target_limit(&self) -> NonZeroU32 {
        NonZeroU32::MAX
    }

    fn coverage<'life0, 'life1, 'async_trait>(&'life0 self, _types: &'life1 [EntityTypeName]) -> BoxFuture<'async_trait, Result<TargetCoverage, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(ready(Ok(TargetCoverage {
            holding: vec![RegisteredSource {
                registration: self.registration.clone(), // clone: the coverage outlives the call
                information: vec![self.information.clone()],
            }],
            supplementing: Vec::new(),
        })))
    }

    fn fetch_targets<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _targets: &'life1 [LinkedTarget],
    ) -> BoxFuture<'async_trait, Result<RemoteResolution<ReceivedState>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(ready(Ok(nothing())))
    }

    fn fetch_parts<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        targets: &'life1 [&'life2 SplitTarget],
        _reader: TargetReader,
    ) -> BoxFuture<'async_trait, Result<TargetAnswers, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(self.answering(Ok(self.answer(targets))))
    }
}
