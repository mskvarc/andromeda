//! The value keys of a grouped aggregate over the parts of an entity (temporal
//! aggregation grouping extension).
//!
//! The value in effect at an instant is a fact of the entity, whichever part
//! holds it, so a part the selection leaves out of the merged entity still
//! keys the aggregates of the others. Where the response shows the key
//! attribute too, the instances of such a part would be shown with it, so of
//! those inside the window it then keys nothing.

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

/// The attributes whose value in effect keys the groups of a request's
/// aggregates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueKeys {
    /// The attributes, as the client wrote them; at least one.
    pub attributes: Vec<AttributeName>,
    /// What an unselected part keys the others by.
    pub of_an_unselected_part: KeyInstances,
}

impl TemporalService {
    /// The value keys of the request `params`; `None` when no attribute keys
    /// its aggregates.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a key or a projection term does
    /// not expand through `context`.
    pub async fn value_keys(&self, params: &TemporalQueryParameters, context: &ContextSpec) -> Result<Option<ValueKeys>, TemporalError> {
        let attributes = params.value_key_attributes();
        if attributes.is_empty() {
            return Ok(None);
        }
        let of_an_unselected_part = if self.shows_any_of(&attributes, params, context).await? {
            KeyInstances::BeforeTheWindow
        } else {
            KeyInstances::Every
        };
        Ok(Some(ValueKeys {
            attributes,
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
        value_keys::KeyInstances,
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
}
