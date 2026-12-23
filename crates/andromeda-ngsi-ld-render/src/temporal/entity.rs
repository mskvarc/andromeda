//! Temporal entity assembly: [`TemporalEntityRenderer`] assembles a temporal
//! entity representation from decoded history rows (NGSI-LD clause 6.3.10).

use crate::temporal::{
    history_row::{HistoryRowRenderError, TimeRange, neutral_row_to_instance},
    page_cut::PageCut,
};
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    temporal::{TemporalHistoryRow, temporal_document::TemporalDocument},
};
use andromeda_ngsi_ld_query::temporal::compiled::CompiledTemporalQuery;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;

/// The instances of each attribute, in stable insertion order, with the family
/// the attribute's rows recorded.
type TemporalAttrMap = IndexMap<AttributeName, (AttributeType, Vec<InstanceDocument>)>;

/// Output of [`TemporalEntityRenderer`]: the assembled temporal entity together
/// with the instants a `Content-Range` is built from.
#[derive(Debug)]
pub struct TemporalEntityBuildResult {
    /// The assembled temporal entity: several instances per `datasetId`, each
    /// with its `instanceId` (clause 4.5.7), and the family of every attribute
    /// the cut left without an instance, which clause 4.5.9 still needs to name
    /// the attribute's `type` and member.
    pub document: TemporalDocument,
    /// The least and most recent instants the representation carries on the
    /// requested axis, Scope history aside.
    pub time_range: Option<TimeRange>,
}

/// Assembles a temporal entity representation from decoded history rows.
///
/// Groups attribute instances by attribute name, keeps only the instances on
/// the kept side of the response's common [`PageCut`] (clause 6.3.10), and
/// emits the entity along with the instants it carries. The rows are those the
/// compiled projection keeps: a history read reads no other.
#[derive(Debug)]
pub struct TemporalEntityRenderer<'a> {
    /// Entity identifier emitted in the representation.
    entity_id: &'a Identifier,
    /// Entity types emitted in the representation.
    entity_types: &'a [EntityTypeName],
    /// Neutral history observations to assemble, consumed by the assembly.
    rows: Vec<TemporalHistoryRow>,
    /// Compiled temporal representation policy.
    compiled: &'a CompiledTemporalQuery,
    /// The cut the partial response the entity belongs to is made at, absent
    /// when the response is complete.
    cut: Option<PageCut>,
    /// The attributes every instance of which lies beyond the cut and was
    /// left unread, each with the family of the first instance its page
    /// holds.
    unread: Vec<(AttributeName, AttributeType)>,
}

impl<'a> TemporalEntityRenderer<'a> {
    /// Create a renderer for the given entity and row set, cut at `cut`.
    #[must_use]
    pub const fn new(
        entity_id: &'a Identifier,
        entity_types: &'a [EntityTypeName],
        rows: Vec<TemporalHistoryRow>,
        compiled: &'a CompiledTemporalQuery,
        cut: Option<PageCut>,
    ) -> TemporalEntityRenderer<'a> {
        TemporalEntityRenderer {
            entity_id,
            entity_types,
            rows,
            compiled,
            cut,
            unread: Vec::new(),
        }
    }

    /// The same renderer, rendering `unread` too: attributes every instance
    /// of which lies beyond the cut and was left unread, each with the family
    /// of the first instance its page holds. Each renders as an attribute the
    /// cut left without an instance, in the place its name takes among the
    /// attributes of `rows`, as it would had its instances been read.
    #[must_use]
    pub fn with_unread(self, unread: Vec<(AttributeName, AttributeType)>) -> TemporalEntityRenderer<'a> {
        TemporalEntityRenderer { unread, ..self }
    }
}

impl TemporalEntityRenderer<'_> {
    /// Assemble the temporal entity and the instants it carries.
    ///
    /// An attribute every instance of which lies beyond the cut is still
    /// rendered, with no instance: the stream was read, it merely continues on
    /// the next page, and a client reading the page by attribute finds it
    /// there.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryRowRenderError`] for a stored row that no longer reads
    /// as the instance it recorded.
    pub fn render(self) -> Result<TemporalEntityBuildResult, HistoryRowRenderError> {
        let TemporalEntityRenderer {
            entity_id,
            entity_types,
            rows,
            compiled,
            cut,
            unread,
        } = self;
        let timeproperty = compiled.window.timeproperty;

        let mut attrs: TemporalAttrMap = IndexMap::with_capacity(rows.len().min(64));
        let mut min_time: Option<DateTime<Utc>> = None;
        let mut max_time: Option<DateTime<Utc>> = None;

        for mut row in rows {
            let kept = cut.is_none_or(|cut| cut.keeps(&row, timeproperty));
            // The reified Scope has no position on the requested axis. Clause
            // 4.5.6 names it beside "each Property and Relationship" rather
            // than among them, and clause 4.18 makes a Scope valid "from the
            // time it has been set until the time it has been explicitly
            // removed" rather than observed at an instant inside the window.
            // Annex C clause C.5.16 renders one set an hour before the window
            // it answers. Letting that instant into the range would report a
            // window the request never asked for.
            if kept
                && !row.attribute_name.is_scope()
                && let Some(instant) = row.time_axis(timeproperty)
            {
                min_time = Some(min_time.map_or(instant, |seen: DateTime<Utc>| seen.min(instant)));
                max_time = Some(max_time.map_or(instant, |seen: DateTime<Utc>| seen.max(instant)));
            }
            let family = row.attribute_type;
            // clone: the map takes its key by value, and the row is still needed after the entry call.
            let (_, instances) = attrs.entry(row.attribute_name.clone()).or_insert_with(|| (family, Vec::new()));
            if kept {
                leave_out_repeated_removal_instant(&mut row);
                instances.push(neutral_row_to_instance(row)?);
            }
        }
        place_unread(&mut attrs, unread);

        let emptied = attrs
            .iter()
            .filter(|(_, (_, instances))| instances.is_empty())
            .map(|(attr_name, (family, _))| (attr_name.clone(), Some(*family)))
            .collect();

        let attributes = attrs
            .into_iter()
            .map(|(attr_name, (_, instances))| (attr_name, AttributeMember::Instances(instances)))
            .collect();
        let entity = EntityDocument::new(Some(entity_id.clone()), entity_types.to_vec(), None, None, attributes);

        Ok(TemporalEntityBuildResult {
            document: TemporalDocument::new(entity, EntitySystemTimes::default(), emptied),
            time_range: min_time.zip(max_time),
        })
    }
}

/// Place each of `unread` that `attrs` lacks among its attributes, with no
/// instance, where its name sorts.
///
/// A store hands the rows of an entity over ordered by attribute name, its
/// Scope history leading them, so the attribute map holds the attributes in
/// the bytewise order of their names after the Scope: the place an attribute
/// read and left out whole by the cut would have taken.
fn place_unread(attrs: &mut TemporalAttrMap, unread: Vec<(AttributeName, AttributeType)>) {
    for (name, family) in unread {
        if attrs.contains_key(&name) {
            continue;
        }
        let place = attrs
            .keys()
            .position(|held| !held.is_scope() && held.as_str() > name.as_str())
            .unwrap_or(attrs.len());
        attrs.shift_insert(place, name, (family, Vec::new()));
    }
}

/// Drop the `observedAt` of a removed reified Scope instance where it repeats
/// `deletedAt`.
///
/// Clause 4.5.7 gives a deleted instance the instant of its `deletedAt`, and a
/// removal written without an instant of its own is recorded as observed when it
/// was written, which is that instant again. A removal a client dated otherwise
/// keeps its `observedAt`: the Scope ends there, and nothing else in the answer
/// says so.
pub fn leave_out_repeated_removal_instant(row: &mut TemporalHistoryRow) {
    if row.attribute_name.is_scope() && row.value.deleted_at().is_some_and(|deleted_at| row.observed_at == Some(deleted_at)) {
        row.observed_at = None;
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::{entity::TemporalEntityRenderer, page_cut::PageCut};
    use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        attribute_type::AttributeType,
        entity_type_name::EntityTypeName,
        identifier::Identifier,
        instance_identity::InstanceIdentity,
        temporal_format::TemporalFormat,
        time::date_time::NgsiLdDateTime,
        time_prop::TimeProp,
    };
    use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance};
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_ngsi_ld_query::{
        entity_selection::EntitySelection,
        temporal::{
            compiled::CompiledTemporalQuery,
            instance_page::PageDirection,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::TemporalWindow,
        },
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
    use chrono::{DateTime, Duration, TimeZone, Utc};
    use pretty_assertions::assert_eq;
    use uuid::Uuid;

    fn instant() -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000, 0).single().expect("valid instant")
    }

    fn attr_name(name: &str) -> AttributeName {
        format!("https://example.com/{name}").parse().expect("valid attribute name")
    }

    fn row(attr: &str, instance: u32) -> TemporalHistoryRow {
        TemporalHistoryRow {
            attribute_name: attr_name(attr),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value: TemporalValue::Number {
                number: JsonNumber::from(1),
                datatype: None,
            },
            observed_at: Some(instant()),
            recorded_at: instant(),
            created_at: Some(instant()),
            modified_at: Some(instant()),
            instance: EvolutionInstance::Attribute(InstanceIdentity::Generated(Uuid::from_u128(u128::from(instance)))),
            metadata: None,
            stream_extent: StreamExtent::Whole,
        }
    }

    fn compiled() -> CompiledTemporalQuery {
        CompiledTemporalQuery::builder()
            .entities(EntitySelection::builder().build())
            .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).build())
            .instances(InstanceSelection::builder().build())
            .representation(
                Representation::builder()
                    .format(TemporalFormat::Normalized)
                    .sys_attrs(SysAttrsInclusion::Strip)
                    .build(),
            )
            .build()
    }

    fn entity_id() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("valid URI")
    }

    fn entity_types() -> Vec<EntityTypeName> {
        vec!["Vehicle".parse().expect("valid type name")]
    }

    /// Assemble `rows`, uncut.
    fn assembled(rows: Vec<TemporalHistoryRow>) -> EntityDocument {
        let compiled = compiled();
        TemporalEntityRenderer::new(&entity_id(), &entity_types(), rows, &compiled, None)
            .render()
            .expect("the rows render")
            .document
            .into_parts()
            .0
    }

    /// The instances one attribute of the assembled entity carries.
    fn instances(entity: &EntityDocument, name: &str) -> Option<usize> {
        match entity.attributes().get(name)? {
            AttributeMember::Instances(instances) => Some(instances.len()),
            AttributeMember::Remove => None,
        }
    }

    /// A reified Scope row holding `value`, observed at the fixture instant.
    fn scope_row(instance: u32, value: TemporalValue) -> TemporalHistoryRow {
        let mut scope = row("speed", instance);
        scope.attribute_name = expanded_properties::SCOPE.as_str().parse().expect("valid attribute name");
        scope.value = value;
        scope
    }

    fn removed() -> TemporalValue {
        TemporalValue::Tombstone { deleted_at: instant() }
    }

    fn set_scope() -> TemporalValue {
        TemporalValue::Scopes(vec!["/Madrid".parse().expect("a scope path")])
    }

    /// The instances `name` of the assembled entity carries.
    fn instance_documents(entity: &EntityDocument, name: &str) -> Vec<InstanceDocument> {
        match entity.attributes().get(name) {
            Some(AttributeMember::Instances(instances)) => instances.clone(),
            Some(AttributeMember::Remove) | None => Vec::new(),
        }
    }

    /// The `observedAt` an instance renders, when it renders one.
    fn observed(instance: &InstanceDocument) -> Option<DateTime<Utc>> {
        instance.observed_at().and_then(Slot::as_set).map(|observed| observed.get())
    }

    /// Clause 4.5.7: a removed Scope instance is placed by `deletedAt`, so an
    /// `observedAt` is rendered only where it says something else.
    #[test]
    fn a_removed_scope_renders_only_an_observed_at_of_its_own() {
        let earlier = instant() - Duration::hours(3);
        for (observed_at, rendered_at) in [(Some(instant()), None), (Some(earlier), Some(earlier)), (None, None)] {
            let mut tombstone = scope_row(0, removed());
            tombstone.observed_at = observed_at;
            let entity = assembled(vec![tombstone]);
            let rendered = instance_documents(&entity, expanded_properties::SCOPE.as_str());
            assert_eq!(rendered.len(), 1);
            assert_eq!(observed(&rendered[0]), rendered_at, "{observed_at:?}");
            assert_eq!(rendered[0].deleted_at().map(NgsiLdDateTime::get), Some(instant()));
        }
    }

    #[test]
    fn a_set_scope_keeps_its_observed_at() {
        let entity = assembled(vec![scope_row(0, set_scope())]);
        let rendered = instance_documents(&entity, expanded_properties::SCOPE.as_str());
        assert_eq!(observed(&rendered[0]), Some(instant()));
    }

    #[test]
    fn a_scope_removed_then_set_again_renders_the_removal_without_observed_at_and_the_set_with_it() {
        let later = instant() + Duration::minutes(5);
        let mut set_again = scope_row(1, set_scope());
        set_again.observed_at = Some(later);
        let entity = assembled(vec![scope_row(0, removed()), set_again]);
        let rendered = instance_documents(&entity, expanded_properties::SCOPE.as_str());
        assert_eq!(rendered.len(), 2);
        assert_eq!((observed(&rendered[0]), rendered[0].deleted_at().is_some()), (None, true));
        assert_eq!(observed(&rendered[1]), Some(later));
    }

    /// The removal of an ordinary attribute keeps the `observedAt` it declared.
    #[test]
    fn a_removed_attribute_instance_keeps_its_declared_observed_at() {
        let mut tombstone = row("speed", 0);
        tombstone.value = removed();
        let entity = assembled(vec![tombstone]);
        let rendered = instance_documents(&entity, "https://example.com/speed");
        assert_eq!(observed(&rendered[0]), Some(instant()));
    }

    /// Scope history is kept whatever its instant and takes no part in the
    /// reported range, with or without the `observedAt` the strip removes
    /// after the cut and the range have read it.
    #[test]
    fn a_removed_scope_stays_whatever_the_cut_and_its_range_ignores_it() {
        let mut inside = scope_row(0, removed());
        inside.observed_at = Some(instant() + Duration::minutes(1));
        let mut beyond = scope_row(1, removed());
        beyond.observed_at = Some(instant() + Duration::minutes(9));
        let cut = PageCut {
            direction: PageDirection::Forward,
            boundary: instant() + Duration::minutes(2),
        };
        let compiled = compiled();
        let built = TemporalEntityRenderer::new(&entity_id(), &entity_types(), vec![inside, beyond], &compiled, Some(cut))
            .render()
            .expect("the rows render");
        assert_eq!(instances(built.document.entity(), expanded_properties::SCOPE.as_str()), Some(2));
        assert_eq!(built.time_range, None);
    }

    /// A row observed `minutes` after the fixture instant.
    fn row_at(attr: &str, instance: u32, minutes: i64) -> TemporalHistoryRow {
        let mut row = row(attr, instance);
        row.observed_at = Some(instant() + Duration::minutes(minutes));
        row
    }

    /// An attribute the cut emptied whose instances were never read renders
    /// as one read and left out whole: empty, in the place its name sorts to
    /// after the Scope, with the family it was named with.
    #[test]
    fn an_unread_attribute_takes_the_place_its_name_sorts_to() {
        let mut scope = scope_row(0, set_scope());
        scope.observed_at = Some(instant());
        let rows = vec![scope, row("alpha", 1), row("gamma", 2)];
        let compiled = compiled();
        let built = TemporalEntityRenderer::new(&entity_id(), &entity_types(), rows, &compiled, None)
            .with_unread(vec![
                (attr_name("beta"), AttributeType::Relationship),
                (attr_name("alpha"), AttributeType::Relationship),
            ])
            .render()
            .expect("the rows render");
        let names: Vec<&str> = built.document.entity().attributes().keys().map(AttributeName::as_str).collect();
        assert_eq!(
            names,
            vec![
                expanded_properties::SCOPE.as_str(),
                "https://example.com/alpha",
                "https://example.com/beta",
                "https://example.com/gamma"
            ]
        );
        assert_eq!(instances(built.document.entity(), "https://example.com/alpha"), Some(1));
        assert_eq!(
            built
                .document
                .emptied()
                .iter()
                .map(|(name, family)| (name.clone(), *family))
                .collect::<Vec<_>>(),
            vec![(attr_name("beta"), Some(AttributeType::Relationship))]
        );
    }

    /// Clause 6.3.10: the instances beyond the response's common cut are left
    /// out, an attribute left with none stays present and empty, and the range
    /// the representation reports is the one it actually carries.
    #[test]
    fn a_cut_leaves_out_the_instances_beyond_it_and_keeps_emptied_attributes() {
        let rows = vec![row_at("speed", 0, 1), row_at("speed", 1, 2), row_at("speed", 2, 3), row_at("fuel", 3, 5)];
        let cut = PageCut {
            direction: PageDirection::Forward,
            boundary: instant() + Duration::minutes(2),
        };
        let compiled = compiled();
        let built = TemporalEntityRenderer::new(&entity_id(), &entity_types(), rows, &compiled, Some(cut))
            .render()
            .expect("the rows render");
        assert_eq!(instances(built.document.entity(), "https://example.com/speed"), Some(2));
        assert_eq!(instances(built.document.entity(), "https://example.com/fuel"), Some(0));
        assert_eq!(built.time_range, Some((instant() + Duration::minutes(1), instant() + Duration::minutes(2))));
        assert_eq!(
            built
                .document
                .emptied()
                .iter()
                .map(|(name, family)| (name.clone(), *family))
                .collect::<Vec<_>>(),
            vec![(attr_name("fuel"), Some(AttributeType::Property))],
            "the emptied attribute keeps its family for clause 4.5.9"
        );
    }
}
