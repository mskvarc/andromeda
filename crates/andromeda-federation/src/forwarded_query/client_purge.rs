//! A client's purge, by the IRIs of the attributes it names (clause 5.6.21.4).

use crate::{error::FederationError, forwarded_names::forwarded_name, selected_history::DEFAULT_GEOPROPERTY, term_resolver::TermResolver};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time_prop::TimeProp};
use andromeda_ngsi_ld_model::registration::info::RegistrationInfo;
use andromeda_ngsi_ld_query::{filter::referenced_attributes::referenced_attributes, projection::purge::PurgeMode};
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use iri_rs::IriBuf;

/// The member a Scope query reads (clause 4.19).
const SCOPE: &str = "scope";

/// What the filters ask of the attributes a purge deletes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FilteredBy {
    /// That one of them is there, as `attrs` does. An entity is found as long as it has one
    /// another purge is to delete.
    Presence,
    /// More than that, so an entity isn't found without one of them.
    Condition,
}

/// What a client's purge deletes of each entity it selects, and what its filters read to
/// select them. Its names are expanded against the request context alone, so what it
/// deletes at a source is known before the context of that source is.
pub(crate) struct ClientPurge<'a> {
    /// What the client asked for.
    mode: &'a PurgeMode,
    /// The IRIs of the attributes the mode lists, in its order.
    listed: Vec<IriBuf>,
    /// The IRIs of the attributes the filters read, each once.
    filtered: Vec<AttributeName>,
    /// Those among them the filters ask more of than to be there.
    conditions: Vec<AttributeName>,
}

impl<'a> ClientPurge<'a> {
    /// The purge of the entities `query` selects in `mode`.
    ///
    /// The filters read the attributes `q` starts from, the `attrs`, the `GeoProperty` of
    /// the geoquery and the Scope. The system Attributes (clause 4.8) are not counted,
    /// since no purge names one.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when a name does not expand against the
    /// request context, and [`FederationError::Internal`] when it expands to no name.
    pub(crate) async fn of(mode: &'a PurgeMode, query: &EntityQueryParameters, resolver: &TermResolver<'_>) -> Result<ClientPurge<'a>, FederationError> {
        let mut listed = Vec::new();
        for name in named_by(mode) {
            listed.push(resolver.expand_attr(name.as_str()).await?);
        }
        let mut terms: Vec<&str> = Vec::new();
        terms.extend(query.q.iter().flat_map(referenced_attributes).map(AttributeName::as_str));
        terms.extend(
            query
                .geo
                .0
                .iter()
                .map(|geo| geo.geoproperty.as_ref().map_or(DEFAULT_GEOPROPERTY, AttributeName::as_str)),
        );
        terms.extend(query.scope_q.iter().map(|_| SCOPE));
        let conditions = expanded(terms, resolver).await?;
        let mut filtered = conditions.clone(); // clone: the names asked for by `attrs` are added to them
        for name in expanded(query.attrs.iter().flatten().map(AttributeName::as_str), resolver).await? {
            if !filtered.contains(&name) {
                filtered.push(name);
            }
        }
        Ok(ClientPurge {
            mode,
            listed,
            filtered,
            conditions,
        })
    }

    /// What the client asked for.
    pub(super) const fn mode(&self) -> &'a PurgeMode {
        self.mode
    }

    /// The attributes the mode lists, as the client wrote them, each beside its IRI.
    pub(super) fn listed(&self) -> impl Iterator<Item = (&'a AttributeName, &IriBuf)> {
        named_by(self.mode).iter().zip(&self.listed)
    }

    /// Whether the attribute `iri` goes by itself. None does where the entity goes whole.
    pub(super) fn deletes(&self, iri: &str) -> bool {
        let is_listed = || self.listed.iter().any(|listed| listed.as_str() == iri);
        match self.mode {
            PurgeMode::DeleteEntities => false,
            PurgeMode::Drop { .. } => is_listed(),
            PurgeMode::Keep { .. } => !is_listed(),
        }
    }

    /// Whether anything goes of an entity `block` covers.
    ///
    /// Clause 4.3.6.1 counts attribute names among what a registration constrains, so
    /// where a block declares some, a source gives up those alone.
    pub(crate) fn takes_from(&self, block: &RegistrationInfo) -> bool {
        let mut declared = block.attribute_names().peekable();
        match self.mode {
            PurgeMode::DeleteEntities => true,
            PurgeMode::Drop { .. } if declared.peek().is_none() => !self.listed.is_empty(),
            PurgeMode::Keep { .. } if declared.peek().is_none() => true,
            PurgeMode::Drop { .. } | PurgeMode::Keep { .. } => declared.any(|name| self.deletes(name.as_str())),
        }
    }

    /// What the filters ask of the attribute `name`, one they read.
    pub(super) fn filters_by(&self, name: &AttributeName) -> FilteredBy {
        if self.conditions.contains(name) {
            FilteredBy::Condition
        } else {
            FilteredBy::Presence
        }
    }

    /// The attributes that go by themselves and that the filters read.
    pub(super) fn filtered(&self) -> impl Iterator<Item = &AttributeName> {
        self.filtered.iter().filter(|name| self.deletes(name.as_str()))
    }
}

/// The IRIs of `terms`, each once, without the system Attributes.
async fn expanded<'t>(terms: impl IntoIterator<Item = &'t str>, resolver: &TermResolver<'_>) -> Result<Vec<AttributeName>, FederationError> {
    let mut names = Vec::new();
    for term in terms.into_iter().filter(|term| !TimeProp::names(term)) {
        let name = forwarded_name(resolver.expand_attr(term).await?.as_str())?;
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// The attributes `mode` lists.
fn named_by(mode: &PurgeMode) -> &[AttributeName] {
    match mode {
        PurgeMode::DeleteEntities => &[],
        PurgeMode::Drop { attributes, .. } | PurgeMode::Keep { attributes, .. } => attributes,
    }
}
