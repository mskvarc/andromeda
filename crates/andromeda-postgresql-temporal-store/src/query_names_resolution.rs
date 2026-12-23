//! Resolving what a temporal statement renders against before it is built:
//! the dictionary keys of the names it reads and, for a selection by
//! attribute alone, the types holding each attribute.

use crate::{error::TemporalStoreError, repo::TemporalRepository};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_query::{
    filter::compiled_filter::CompiledFilter,
    projection::returned_attributes::ReturnedAttributes,
    temporal::{
        compiled::CompiledTemporalQuery,
        grouping::compiled_grouping::{CompiledGrouping, ValueKey},
    },
};
use andromeda_postgresql_pool::idle_checkout::read_idle;
use andromeda_postgresql_query::{
    history_source::{
        HistoryBranch,
        attribute_holders::{AttributeHolders, HeldStreams, HolderType, holder_types_query},
    },
    projected_attribute_names::projected_attribute_names,
    projected_type_names::projected_type_names,
    query_names::QueryNames,
};
use andromeda_postgresql_schema::temporal::StreamTypeCensus;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
use andromeda_postgresql_temporal_query::stage1::evolution_walk::{concerned_attribute_keys, walks_attribute_holders};
use andromeda_temporal::error::TemporalError;
use iri_rs::IriBuf;
use sea_query::Iden;
use sqlx::{PgConnection, Row, postgres::PgRow};
use std::iter;

/// One row of the stream census read: the attribute, a type holding it and
/// how many streams it holds.
fn census_holder(row: &PgRow) -> Result<(AttributeNameKey, HolderType), TemporalStoreError> {
    let attribute: i32 = row.try_get(Iden::to_string(&StreamTypeCensus::AttributeNameKey).as_str())?;
    let type_key: i32 = row.try_get(Iden::to_string(&StreamTypeCensus::EntityTypeNameKey).as_str())?;
    let streams: i64 = row.try_get(Iden::to_string(&HeldStreams).as_str())?;
    Ok((
        AttributeNameKey::from(attribute),
        HolderType {
            type_key: EntityTypeNameKey::from(type_key),
            streams: streams.unsigned_abs(),
        },
    ))
}

/// The keys `aggrGroupBy` groups the aggregates of `compiled` by a value in
/// effect with.
pub(crate) fn value_keys(compiled: &CompiledTemporalQuery) -> impl Iterator<Item = &ValueKey> {
    compiled.representation.grouping.iter().flat_map(CompiledGrouping::value_keys)
}

/// The attribute names a compiled query's statement reads by key.
fn query_attribute_names(compiled: &CompiledTemporalQuery) -> Vec<AttributeName> {
    // Clause 5.7.4.3 confines a temporal ordering to the `id` member, which is
    // a column of the temporal catalogue and names no attribute, so there is no
    // ordering term to resolve. The `attrs` selection, the `pick`/`omit`
    // projection and the attributes an `aggrGroupBy` keys by, with the
    // sub-attributes on their paths, resolve with the filters, so a statement
    // narrows the history it reads by key inside the source rather than by name
    // above it.
    projected_attribute_names(
        compiled
            .instances
            .attr_filter
            .iter()
            .chain(ReturnedAttributes::of(&compiled.projection, &[]).into_names())
            .map(IriBuf::as_str)
            .chain(compiled.entities.projected_members.names())
            .chain(value_keys(compiled).flat_map(|key| {
                let on_the_path = key.reading.sub_attributes().iter().map(AttributeName::as_str);
                iter::once(key.reading.attribute().as_str()).chain(on_the_path)
            })),
        compiled.entities.q.as_ref().map(CompiledFilter::reading),
        compiled.entities.geo.as_ref(),
        &[],
    )
}

impl TemporalRepository {
    /// Resolve the attribute and type names a compiled query's selection reads
    /// through the dictionaries the write path minted their keys in.
    ///
    /// The projection is written inside the transaction that writes the
    /// entity, so a dictionary hit is already backed by committed projection
    /// rows and there is nothing to wait for.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a dictionary lookup fails.
    pub(crate) async fn resolve_query_names(&self, compiled: &CompiledTemporalQuery) -> Result<QueryNames, TemporalError> {
        self.query_names_over(None, compiled).await
    }

    /// [`resolve_query_names`](Self::resolve_query_names) in the transaction
    /// `connection` holds, which sees the names that transaction interned and
    /// has not committed, and waits for no second connection of the pool.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a dictionary lookup fails.
    pub(crate) async fn resolve_query_names_on(&self, connection: &mut PgConnection, compiled: &CompiledTemporalQuery) -> Result<QueryNames, TemporalError> {
        self.query_names_over(Some(connection), compiled).await
    }

    /// The names a compiled query's selection reads, looked up in the
    /// transaction `connection` holds, or through the pool of each dictionary
    /// without one.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a dictionary lookup fails.
    async fn query_names_over(&self, mut connection: Option<&mut PgConnection>, compiled: &CompiledTemporalQuery) -> Result<QueryNames, TemporalError> {
        let attribute_names = query_attribute_names(compiled);
        let attributes = if attribute_names.is_empty() {
            ResolvedNames::default()
        } else {
            match connection.as_deref_mut() {
                Some(connection) => self.attribute_names.lookup_on(connection, &attribute_names).await,
                None => self.attribute_names.lookup(&attribute_names).await,
            }
            .map_err(TemporalStoreError::from)?
        };
        // The catalogue carries type keys, so a type selection resolves through
        // the same dictionary the write path minted them in.
        let type_names = projected_type_names(&compiled.entities);
        let types = if type_names.is_empty() {
            ResolvedNames::default()
        } else {
            match connection {
                Some(connection) => self.entity_type_names.lookup_on(connection, &type_names).await,
                None => self.entity_type_names.lookup(&type_names).await,
            }
            .map_err(TemporalStoreError::from)?
        };
        Ok(QueryNames {
            attributes,
            types,
            ..QueryNames::default()
        })
    }

    /// [`resolve_query_names`](Self::resolve_query_names) beside what stage 1
    /// walks the Evolutions of `branch` with: for a selection by attribute
    /// alone, the types the stream census names as holding each attribute
    /// (clause 5.7.4.4 S1).
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a dictionary lookup or the census read
    /// fails.
    pub(crate) async fn resolve_walk_names(&self, branch: &HistoryBranch, compiled: &CompiledTemporalQuery) -> Result<QueryNames, TemporalError> {
        let mut names = self.resolve_query_names(compiled).await?;
        if walks_attribute_holders(compiled) {
            let keys = concerned_attribute_keys(compiled, &names.attributes);
            if !keys.is_empty() {
                let statement = &holder_types_query(branch.schema(), &keys);
                let rows = read_idle(
                    &self.pool,
                    |mut connection| async move { statement.to_query().fetch_all(&mut *connection).await },
                )
                .await
                .map_err(TemporalStoreError::from)?;
                names.holders = AttributeHolders::new(rows.iter().map(census_holder).collect::<Result<Vec<_>, TemporalStoreError>>()?);
            }
        }
        Ok(names)
    }
}
