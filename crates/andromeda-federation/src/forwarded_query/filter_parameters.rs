//! The name-bearing filters a forwarded query carries (the clause 4.9 query
//! with its `jsonKeys`, the context source filter and the clause 4.10 geo-query),
//! each spelled in the registration's forwarding context (clause 4.3.6.6), and
//! the Linked Entity retrieval a query crossing a Relationship is read under.

use crate::{
    error::FederationError,
    federation_invariant::FederationInvariant,
    forwarded_names::ForwardedNames,
    forwarded_parameter::ForwardedParameter,
    forwarded_query::ForwardedQuery,
};
use andromeda_linked_retrieval::admission::LinkedReference;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_query::{filter::Filter, geo::geo_constraint::GeoConstraint, name_stage::Written};
use andromeda_ngsi_ld_representation::join_mode::JoinMode;
use std::num::NonZeroU32;

impl ForwardedQuery {
    /// Write the clause 4.9 query, spelled in the forwarding context, and the
    /// `jsonKeys` that tell the source which of its members are literal JSON
    /// keys (clause 4.9 EXAMPLE 11).
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Query`] when a name in the query does not
    /// expand against the request context, and [`FederationError::JsonLd`] or
    /// [`FederationError::Internal`] when a `jsonKeys` name does not spell in
    /// the forwarding context.
    pub(super) async fn push_q(
        &mut self,
        q: Option<&Filter<Written>>,
        json_keys: Option<&[AttributeName]>,
        names: &ForwardedNames<'_>,
    ) -> Result<(), FederationError> {
        let Some(q) = q else {
            return Ok(());
        };
        self.push(ForwardedParameter::Q, names.q(q, json_keys).await?.to_string());
        if let Some(json_keys) = json_keys.filter(|keys| !keys.is_empty()) {
            let mut spelled = Vec::with_capacity(json_keys.len());
            for name in json_keys {
                spelled.push(names.attr(name).await?.to_string());
            }
            self.push(ForwardedParameter::JsonKeys, spelled.join(","));
        }
        Ok(())
    }

    /// Write the Linked Entity retrieval a `q` crossing a Relationship is
    /// read under, `join=inline` at `join_level`, and nothing for a `q` that
    /// crosses none.
    ///
    /// Clause 5.7.2.4 refuses a `q` over Linked Entity Attributes without a
    /// retrieval as deep as its hops as a too deep query, and the client's
    /// `joinLevel` admitted those hops here. With `inline` the source nests
    /// its Linked Entities under the Relationships that target them, so its
    /// array holds only the Entities the query matched, and this broker walks
    /// the merged Entities once and renders them in the client's `join`
    /// (clause 4.5.23). `containedBy` stays behind, because it shapes only the
    /// rendering, which is this broker's.
    pub(super) fn push_q_join(&mut self, q: Option<&Filter<Written>>, join_level: Option<NonZeroU32>) {
        if q.is_some_and(Filter::contains_linked_hop) {
            self.push(ForwardedParameter::Join, JoinMode::Inline.to_string());
            self.push_optional(ForwardedParameter::JoinLevel, join_level.map(|level| level.to_string()));
        }
    }

    /// Write the Linked Entity retrieval a temporal `q` crossing a Relationship is
    /// read under, no deeper than the `q` itself, whatever `joinLevel` the client
    /// gave: this broker walks the Linked Entities over the window, and reads none
    /// of the ones a source nests.
    pub(super) fn push_temporal_q_join(&mut self, q: Option<&Filter<Written>>) {
        self.push_q_join(q, LinkedReference::filter_depth(q));
    }

    /// Write the context source filter, whose names are Context Source Property
    /// names expanded like a clause 4.9 query's, spelled in the forwarding
    /// context.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Query`] when a name in the filter does not
    /// expand against the request context.
    pub(super) async fn push_csf(&mut self, csf: Option<&Filter<Written>>, names: &ForwardedNames<'_>) -> Result<(), FederationError> {
        if let Some(csf) = csf {
            self.push(ForwardedParameter::Csf, names.csf(csf).await?.to_string());
        }
        Ok(())
    }

    /// Write the four clause 4.10 geo-query members, the `GeoProperty` spelled
    /// in the forwarding context.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] or [`FederationError::Internal`]
    /// when the `GeoProperty` does not spell in the forwarding context, and
    /// [`FederationError::Internal`] when the admitted geometry cannot be
    /// written back to its wire form.
    pub(super) async fn push_geo(&mut self, geo: Option<&GeoConstraint<Written>>, names: &ForwardedNames<'_>) -> Result<(), FederationError> {
        let Some(geo) = geo else {
            return Ok(());
        };
        // A geometry that cannot travel is a broken invariant, never a reason to
        // forward the query without its geo filter: the source would answer
        // entities the client's filter excludes.
        // Coordinates still encoded travel as the text they arrived as.
        let coordinates = geo.reference.coordinates_text().map_err(FederationInvariant::ForwardedGeometry)?;
        self.push(ForwardedParameter::Georel, geo.georel.to_string());
        self.push(ForwardedParameter::Geometry, geo.reference.geometry_type().to_string());
        self.push(ForwardedParameter::Coordinates, coordinates.into_owned());
        if let Some(geoproperty) = &geo.geoproperty {
            self.push(ForwardedParameter::Geoproperty, names.geoproperty(geoproperty).await?.to_string());
        }
        Ok(())
    }
}
