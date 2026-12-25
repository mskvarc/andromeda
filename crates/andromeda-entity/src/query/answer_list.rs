//! The list a read answers its Entities by, whoever holds them (clauses 4.21,
//! 5.7.1.4, 5.7.1.5, 5.7.2.4 and 5.7.2.5).
//!
//! A Context Source is never told a `pick` or an `omit` and returns every
//! Attribute it holds, and under split entities so does the local read, so the
//! request's `attrs`, `pick` or `omit` is applied to the merged Entities.
//! `attrs` is also a filter: an Entity holding none of its Attributes does not
//! match a query (clause 5.7.2.4) and is not found by a retrieval (clause
//! 5.7.1.4). A projection reducing an Entity to no member at all leaves it
//! unanswered, by the rule the local query selects by ([`ProjectedMembers`]).
//!
//! The `attrs` list is read over the instances of every dataset, and those of
//! the named `datasetId`s are kept afterwards, the order clause 5.7.2.4 states.
//! Clause 5.7.1.4 names the two steps of a retrieval the other way round, and
//! there "the Attribute shall not be returned with the Entity" for want of an
//! instance in a named dataset, while the Entity is not found when it "does not
//! have any of the Attributes in the Attribute list". An Entity holding a listed
//! Attribute in another dataset has it, so both operations answer the Entity
//! without the Attribute, and so does a holder that did both.

use crate::query::{
    projection_remainder::remainder_under,
    state_projection::{keeps_a_standing_attribute, narrow_state},
};
use andromeda_linked_retrieval::narrowing::{list::ListInForce, list_terms::ListTerms};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_query::{
    dataset_selector::{DatasetFilter, DatasetSelector},
    entity::compiled::CompiledEntityQuery,
    projection::{expanded_projection::ExpandedProjection, projected_members::ProjectedMembers, returned_attributes::ReturnedAttributes},
};
use chrono::{DateTime, Utc};
use iri_rs::IriBuf;

/// Which instances the Entities a list is applied to still hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldInstances {
    /// Those of every dataset.
    EveryDataset,
    /// Those of the named datasets, kept by a holder that had applied the
    /// `attrs` list before.
    NamedDatasets,
}

/// The clause 4.21 list a read answers its Entities by, with what an Entity
/// has to carry to be answered under it.
#[derive(Debug, Clone, Copy)]
pub struct AnswerList<'q> {
    /// The `pick` and `omit` each answered Entity is reduced by.
    projection: &'q ExpandedProjection,
    /// The `attrs` each answered Entity is reduced by where there is no
    /// projection.
    attrs: &'q [IriBuf],
    /// What an Entity has to carry for the projection to leave it a member.
    members: &'q ProjectedMembers,
    /// The datasets the instances of those members are read in.
    member_datasets: &'q DatasetFilter,
    /// Which instances the Entities hold.
    instances: HeldInstances,
}

impl<'q> AnswerList<'q> {
    /// The list of a read that named no `attrs`, `pick` or `omit`: every
    /// Entity is answered whole.
    pub const UNRESTRICTED: AnswerList<'static> = AnswerList {
        projection: &ExpandedProjection {
            pick: Vec::new(),
            omit: Vec::new(),
        },
        attrs: &[],
        members: &ProjectedMembers::Unconditional,
        member_datasets: &DatasetFilter::Unfiltered,
        instances: HeldInstances::EveryDataset,
    };

    /// The list `projection` or else `attrs` states, `members` being what the
    /// projection requires of an Entity, read over the instances of
    /// `member_datasets`.
    #[must_use]
    pub const fn new(
        projection: &'q ExpandedProjection,
        attrs: &'q [IriBuf],
        members: &'q ProjectedMembers,
        member_datasets: &'q DatasetFilter,
    ) -> AnswerList<'q> {
        AnswerList {
            projection,
            attrs,
            members,
            member_datasets,
            instances: HeldInstances::EveryDataset,
        }
    }

    /// The list `compiled` answers by.
    #[must_use]
    pub const fn of(compiled: &'q CompiledEntityQuery) -> AnswerList<'q> {
        let selection = &compiled.selection;
        AnswerList::new(
            &compiled.projection,
            selection.attrs.as_slice(),
            &selection.projected_members,
            &selection.member_datasets,
        )
    }

    /// The same list over Entities whose holders applied the `attrs` list to
    /// what they hold and then kept the instances of the `named` datasets, all
    /// of them where it names none (clauses 5.7.1.4 and 5.7.2.4).
    #[must_use]
    pub const fn selected_at_holders(self, named: &[DatasetSelector]) -> AnswerList<'q> {
        AnswerList {
            instances: if named.is_empty() {
                HeldInstances::EveryDataset
            } else {
                HeldInstances::NamedDatasets
            },
            ..self
        }
    }

    /// The same list, its projection satisfied by a member held in any dataset:
    /// what a holder reads its own part by before an auxiliary source's is
    /// added.
    ///
    /// Clause 4.3.6.2 has an auxiliary Attribute added only where nobody else
    /// has it, in whichever dataset, so a part whose instances the named
    /// `datasetId`s all leave out still keeps the Attribute from being added.
    #[must_use]
    pub const fn over_every_dataset(self) -> AnswerList<'q> {
        AnswerList {
            member_datasets: &DatasetFilter::Unfiltered,
            ..self
        }
    }

    /// The Attributes an answered Entity can hold.
    #[must_use]
    pub fn returned_attributes(self) -> ReturnedAttributes<'q> {
        ReturnedAttributes::of(self.projection, self.attrs)
    }

    /// The `entities` the list answers at `now`, each reduced to it, in the
    /// order they come.
    #[must_use]
    pub fn answered<T: AsRef<EntityState> + AsMut<EntityState>>(self, entities: Vec<T>, now: DateTime<Utc>) -> Vec<T> {
        entities.into_iter().filter_map(|entity| self.answered_entity(entity, now)).collect()
    }

    /// `entity` reduced to the list, `None` when the list leaves it unanswered
    /// at `now`.
    #[must_use]
    pub fn answered_entity<T: AsRef<EntityState> + AsMut<EntityState>>(self, mut entity: T, now: DateTime<Utc>) -> Option<T> {
        self.admits(entity.as_ref(), now).then(|| {
            self.reduce(entity.as_mut());
            entity
        })
    }

    /// Reduce `state`, one the list admits, to it.
    pub(crate) fn reduce(self, state: &mut EntityState) {
        narrow_state(state, self.in_force());
    }

    /// The one list that applies, the `pick` or `omit` before the `attrs`.
    fn in_force(self) -> ListInForce<'q> {
        ListInForce::of(Some(self.projection), self.attrs)
    }

    /// Whether the list answers an Entity of `state` at `now`.
    ///
    /// An Entity is answered when it holds a standing Attribute the `attrs`
    /// list names, or, under a projection, when it keeps a member: an
    /// attribute whose every instance expired at `now` is not one the
    /// compacted Entity carries (clause 4.22), nor is one without an instance
    /// in a named dataset. One that comes without any
    /// Attribute from holders that kept the named datasets alone was selected
    /// by an instance they left out, so it is answered as it is.
    pub(crate) fn admits(self, state: &EntityState, now: DateTime<Utc>) -> bool {
        let list = self.in_force();
        if list.is_unrestricted() {
            return true;
        }
        let emptied_at_its_holders = self.instances == HeldInstances::NamedDatasets && state.attributes().is_empty();
        let listed = matches!(list, ListInForce::Payload(ListTerms::Attributes(_)));
        let selected = !listed || emptied_at_its_holders || keeps_a_standing_attribute(state, list, now);
        selected && remainder_under(state, self.members, self.member_datasets, now).is_members()
    }
}

#[cfg(test)]
mod tests {
    use crate::query::answer_list::AnswerList;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
    use andromeda_ngsi_ld_query::{
        dataset_selector::{DatasetFilter, DatasetSelector},
        entity::compiled::CompiledEntityQuery,
        entity_selection::EntitySelection,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, projected_members::ProjectedMembers},
    };
    use chrono::Utc;
    use iri_rs::IriBuf;
    use sonic_rs::{Value, json};

    const SPEED: &str = "https://example.com/speed";
    const NAME: &str = "https://example.com/name";
    const LOCATION: &str = "https://uri.etsi.org/ngsi-ld/location";

    fn property(value: &Value) -> Value {
        json!([{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]}])
    }

    fn merged() -> Vec<ReceivedState> {
        let document = json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.com/Vehicle"],
            "https://uri.etsi.org/ngsi-ld/scope": [{"@value": "/Madrid"}],
            SPEED: property(&json!(80)),
            NAME: property(&json!("Bus")),
            LOCATION: property(&json!("here"))
        }]);
        let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state");
        vec![ReceivedState {
            state,
            system_times: EntitySystemTimes::default(),
            linked: Vec::new(),
        }]
    }

    fn iri(value: &str) -> IriBuf {
        IriBuf::new(value.to_owned()).expect("valid IRI")
    }

    fn attribute(value: &str) -> ExpandedProjectionTerm {
        ExpandedProjectionTerm::Attribute {
            iri: iri(value),
            linked: Vec::new(),
        }
    }

    /// The query compiled to `projection`, with the member rule it selects
    /// by.
    fn projecting(projection: ExpandedProjection) -> CompiledEntityQuery {
        CompiledEntityQuery::builder()
            .selection(EntitySelection::builder().projected_members(ProjectedMembers::of(&projection)).build())
            .projection(projection)
            .build()
    }

    /// The query listing `attrs`.
    fn listing(attrs: &[&str]) -> CompiledEntityQuery {
        CompiledEntityQuery::builder()
            .selection(EntitySelection::builder().attrs(attrs.iter().map(|name| iri(name)).collect()).build())
            .build()
    }

    fn answered(compiled: &CompiledEntityQuery) -> Vec<ReceivedState> {
        AnswerList::of(compiled).answered(merged(), Utc::now())
    }

    /// The Vehicle as its holder answers it once it kept no instance of it.
    fn emptied() -> ReceivedState {
        let document = json!([{"@id": "urn:ngsi-ld:Vehicle:1", "@type": ["https://example.com/Vehicle"]}]);
        let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state");
        ReceivedState {
            state,
            system_times: EntitySystemTimes::default(),
            linked: Vec::new(),
        }
    }

    fn datasets(named: &[&str]) -> Vec<DatasetSelector> {
        named.iter().map(|dataset| dataset.parse().expect("a valid dataset selector")).collect()
    }

    fn names(versions: &[ReceivedState]) -> Vec<&str> {
        versions
            .iter()
            .flat_map(|version| version.state.attributes().names().map(AttributeName::as_str))
            .collect()
    }

    /// Clause 4.21: a `pick` keeps the picked attributes of a merged entity and
    /// drops the `scope` it does not name.
    #[test]
    fn a_pick_narrows_a_merged_entity_to_its_attributes() {
        let compiled = projecting(ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Id, attribute(NAME)]).build());
        let narrowed = answered(&compiled);
        pretty_assertions::assert_eq!(names(&narrowed), vec![NAME]);
        assert!(narrowed[0].state.scope().is_none());
    }

    /// Clause 4.21: an `omit` removes the attribute it names and keeps the rest.
    #[test]
    fn an_omit_removes_its_attribute_from_a_merged_entity() {
        let compiled = projecting(ExpandedProjection::builder().omit(vec![attribute(LOCATION)]).build());
        let narrowed = answered(&compiled);
        pretty_assertions::assert_eq!(names(&narrowed), vec![NAME, SPEED]);
        assert!(narrowed[0].state.scope().is_some());
    }

    /// Clause 5.7.2.5: `attrs` reduces a merged entity to the attributes it
    /// names.
    #[test]
    fn attrs_narrow_a_merged_entity_to_the_attributes_they_name() {
        pretty_assertions::assert_eq!(names(&answered(&listing(&[SPEED]))), vec![SPEED]);
    }

    /// Clause 5.7.2.4: `attrs` naming nothing the entity holds leaves no answer.
    #[test]
    fn attrs_naming_nothing_held_leave_no_merged_entity() {
        pretty_assertions::assert_eq!(answered(&listing(&["https://example.com/other"])).len(), 0);
    }

    /// Clauses 5.7.1.4 and 5.7.2.4: a holder told the `attrs` list and the
    /// `datasetId`s answers an entity bare where it holds a listed attribute in
    /// another dataset, and without a `datasetId` such an entity holds none.
    /// One that holds attributes and no listed one is none the list selects.
    #[test]
    fn an_entity_its_holder_left_no_instance_is_answered_under_attrs_beside_a_dataset() {
        let compiled = listing(&[SPEED]);
        for (named, answers_the_emptied) in [(vec!["urn:ngsi-ld:Dataset:a"], true), (Vec::new(), false)] {
            let named = datasets(&named);
            let list = AnswerList::of(&compiled).selected_at_holders(&named);
            pretty_assertions::assert_eq!(list.answered_entity(emptied(), Utc::now()).is_some(), answers_the_emptied, "{named:?}");
        }
        let named = datasets(&["urn:ngsi-ld:Dataset:a"]);
        let other = listing(&["https://example.com/other"]);
        pretty_assertions::assert_eq!(AnswerList::of(&other).selected_at_holders(&named).answered(merged(), Utc::now()).len(), 0);
    }

    /// A `pick` keeping neither `id` nor `type` leaves an entity without
    /// attributes nothing, whatever its holder left out of it.
    #[test]
    fn a_pick_leaves_an_emptied_entity_unanswered() {
        let compiled = projecting(ExpandedProjection::builder().pick(vec![attribute(SPEED)]).build());
        let named = datasets(&["urn:ngsi-ld:Dataset:a"]);
        assert!(
            AnswerList::of(&compiled)
                .selected_at_holders(&named)
                .answered_entity(emptied(), Utc::now())
                .is_none()
        );
    }

    /// Clause 5.7.2.4: an attribute without an instance in the named dataset
    /// "shall not be returned with the Entity", so one picked attribute in
    /// another dataset leaves the entity no member, and the `id` one.
    #[test]
    fn a_picked_attribute_of_another_dataset_leaves_no_member() {
        for (pick, named, answered_entities) in [
            (vec![attribute(SPEED)], vec!["urn:ngsi-ld:Dataset:a"], 0),
            (vec![attribute(SPEED)], vec!["urn:ngsi-ld:Dataset:a", "@none"], 1),
            (vec![attribute(SPEED)], Vec::new(), 1),
            (vec![ExpandedProjectionTerm::Id, attribute(SPEED)], vec!["urn:ngsi-ld:Dataset:a"], 1),
        ] {
            let mut compiled = projecting(ExpandedProjection::builder().pick(pick).build());
            compiled.selection.member_datasets = DatasetFilter::from_selectors(&datasets(&named));
            pretty_assertions::assert_eq!(answered(&compiled).len(), answered_entities, "{compiled:?}");
        }
    }

    /// Clause 4.21: a `pick` keeping `id` answers the entity whatever else it
    /// holds.
    #[test]
    fn a_pick_keeping_the_id_keeps_the_bare_entity() {
        let compiled = projecting(ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Id]).build());
        let narrowed = answered(&compiled);
        pretty_assertions::assert_eq!(narrowed.len(), 1);
        pretty_assertions::assert_eq!(names(&narrowed), Vec::<&str>::new());
    }

    /// Clause 5.7.2.5: a `pick` that would reduce the merged entity to no
    /// member at all leaves it unanswered, as the local read never selects
    /// such an entity.
    #[test]
    fn a_pick_leaving_no_member_leaves_no_merged_entity() {
        let compiled = projecting(ExpandedProjection::builder().pick(vec![attribute("https://example.com/other")]).build());
        pretty_assertions::assert_eq!(answered(&compiled).len(), 0);
    }

    /// No list in force narrows nothing.
    #[test]
    fn an_unrestricted_list_keeps_every_member() {
        let narrowed = AnswerList::UNRESTRICTED.answered(merged(), Utc::now());
        pretty_assertions::assert_eq!(names(&narrowed).len(), 3);
    }

    /// Clause 4.3.6.2: the part an auxiliary source is added to is kept for an
    /// Attribute in any dataset, and the merged Entity is answered for one in a
    /// named dataset alone.
    #[test]
    fn a_part_is_read_over_every_dataset_and_the_merged_entity_over_the_named() {
        let dataset: DatasetSelector = "urn:ngsi-ld:Dataset:b".parse().expect("a dataset selector");
        let datasets = DatasetFilter::from_selectors(&[dataset]);
        let speed = ExpandedProjectionTerm::Attribute {
            iri: IriBuf::new(SPEED.to_owned()).expect("a valid IRI"),
            linked: Vec::new(),
        };
        let projection = ExpandedProjection::builder().pick(vec![speed]).build();
        let members = ProjectedMembers::of(&projection);
        let list = AnswerList::new(&projection, &[], &members, &datasets);
        pretty_assertions::assert_eq!(list.answered(merged(), Utc::now()).len(), 0);
        pretty_assertions::assert_eq!(list.over_every_dataset().answered(merged(), Utc::now()).len(), 1);
    }
}
