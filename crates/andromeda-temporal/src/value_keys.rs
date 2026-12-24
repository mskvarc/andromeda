//! The keys of a grouped aggregate that were in effect in an entity, over the
//! parts of it (temporal aggregation grouping extension).
//!
//! The value or the Scope in effect at an instant is a fact of the entity,
//! whichever part holds it, so a part the selection leaves out of the merged
//! entity still keys the aggregates of the others, unless it is recorded under a
//! type the request does not name: clause 5.7.4.4 puts an entity together from the
//! parts whose type matches, and asks a source for no other. Where the response
//! shows the key attribute too, the instances of such a part would be shown with
//! it, so of those inside the window it then keys nothing. No aggregated
//! representation shows the Scope (clause 4.5.19.0), so its history always keys
//! whole.

use crate::{error::TemporalError, history_projection::HistoryProjection, service::TemporalService};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_query::projection::attrs_selection::AttrsAdmission;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

/// Which key instances of a part the merged entity leaves out are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInstances {
    /// Every one: the response shows none of them.
    Every,
    /// Those placed before the window, which no response shows.
    BeforeTheWindow,
}

/// Whether the Scope in force keys the groups of a request's aggregates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKey {
    /// A group is of the instances under one Scope.
    Keyed,
    /// The Scope tells no groups apart.
    Absent,
}

/// What keys the groups of a request's aggregates by being in effect at an
/// instant: at least one attribute, or the Scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueKeys {
    /// The attributes whose value does, as the client wrote them.
    pub attributes: Vec<AttributeName>,
    /// Whether the Scope does.
    pub scope: ScopeKey,
    /// What an unselected part keys the others by.
    pub of_an_unselected_part: KeyInstances,
}

impl TemporalService {
    /// What was in effect that keys the aggregates of the request `params`;
    /// `None` when nothing does.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a key or a projection term does
    /// not expand through `context`.
    pub async fn value_keys(&self, params: &TemporalQueryParameters, context: &ContextSpec) -> Result<Option<ValueKeys>, TemporalError> {
        if !params.groups_by_what_was_in_effect() {
            return Ok(None);
        }
        let attributes = params.value_key_attributes();
        let scope = if params.groups_by_the_scope() { ScopeKey::Keyed } else { ScopeKey::Absent };
        let of_an_unselected_part = if self.shows_any_of(&attributes, params, context).await? {
            KeyInstances::BeforeTheWindow
        } else {
            KeyInstances::Every
        };
        Ok(Some(ValueKeys {
            attributes,
            scope,
            of_an_unselected_part,
        }))
    }

    /// Whether the response to `params` shows one of `attributes`: none beside
    /// an `attrs` list, which a key is refused in, and otherwise what `pick` and
    /// `omit` leave.
    ///
    /// # Errors
    ///
    /// As for [`TemporalService::value_keys`].
    async fn shows_any_of(&self, attributes: &[AttributeName], params: &TemporalQueryParameters, context: &ContextSpec) -> Result<bool, TemporalError> {
        if params.attrs.as_deref().is_some_and(|named| !named.is_empty()) {
            return Ok(false);
        }
        let projection = self.request_projection(params, context).await?;
        let expanded = self.expand_attribute_names(attributes, context, AttrsAdmission::AttributeNamesOnly).await?;
        let shown = HistoryProjection::of(&projection);
        Ok(expanded.iter().any(|attribute| shown.keeps_the_attribute(attribute)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        gathered_fixture::context,
        stub_broker::{StubBroker, service},
        value_keys::{KeyInstances, ScopeKey},
    };
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use pretty_assertions::assert_eq;

    /// A key the response shows is read of an unselected part before the window
    /// alone; `velocity` is the term the context gives the key.
    #[tokio::test]
    async fn an_unselected_part_keys_by_what_the_response_does_not_show() {
        for (query, expected) in [
            ("aggrGroupBy=velocity&attrs=brand", Some(KeyInstances::Every)),
            ("aggrGroupBy=velocity&pick=id,type,brand", Some(KeyInstances::Every)),
            ("aggrGroupBy=velocity&omit=velocity", Some(KeyInstances::Every)),
            ("aggrGroupBy=velocity", Some(KeyInstances::BeforeTheWindow)),
            ("aggrGroupBy=velocity&omit=brand", Some(KeyInstances::BeforeTheWindow)),
            ("aggrGroupBy=unitCode", None),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(&format!("format=groupedValues&{query}")).expect("a valid temporal query");
            let keys = service(StubBroker::new([])).value_keys(&params, &context()).await.expect("the names expand");
            assert_eq!(keys.map(|keys| keys.of_an_unselected_part), expected, "{query}");
        }
    }

    /// The Scope is a key without an attribute, and beside one.
    #[tokio::test]
    async fn the_scope_keys_with_or_without_an_attribute() {
        for (query, expected) in [
            ("aggrGroupBy=scope", Some((0, ScopeKey::Keyed, KeyInstances::Every))),
            ("aggrGroupBy=scope,velocity", Some((1, ScopeKey::Keyed, KeyInstances::BeforeTheWindow))),
            ("aggrGroupBy=velocity&attrs=brand", Some((1, ScopeKey::Absent, KeyInstances::Every))),
            ("aggrGroupBy=id", None),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(&format!("format=groupedValues&{query}")).expect("a valid temporal query");
            let keys = service(StubBroker::new([])).value_keys(&params, &context()).await.expect("the names expand");
            assert_eq!(
                keys.map(|keys| (keys.attributes.len(), keys.scope, keys.of_an_unselected_part)),
                expected,
                "{query}"
            );
        }
    }
}
