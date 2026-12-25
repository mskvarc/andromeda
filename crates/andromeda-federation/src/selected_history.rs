//! The requests that read the history of a filtered temporal query from a Context
//! Source past its first answer (clauses 5.7.4.4 and 6.3.10).
//!
//! Clause 5.7.4.4 selects an Entity by the instances it has in the interval of the
//! query, once. A source asked again with the filter for the rest of the interval
//! selects by the rest: an Entity that met the filter before the cut is not answered
//! there, and its other Attributes would end at the cut. So one that stops short is
//! asked which Entities the filter selects over the whole interval, and then for the
//! history of those, by their identifiers and without the filter.
//!
//! What the filter leaves out of the instances of the Attributes it names is left to
//! the reader, who judges the part of the source as the source would have. A term
//! reads the instances of every dataset and of Attributes the query does not list, so
//! where the filter names more than one Attribute, the source is asked for those too.
//! A filter that follows a Relationship reads the linked Entities as the source does,
//! so the answer to it stays the one the source judged.

use crate::forwarded_query::id_chunks::{ENCODED_COMMA_LEN, FORWARDED_URL_BUDGET, encoded_len};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    filter::{Filter, referenced_attributes::referenced_attributes},
    name_stage::Written,
};
use url::Url;

/// The parameters of a temporal query that select an Entity by what its instances
/// hold (clauses 4.9, 4.10 and 4.19).
const FILTERS: [&str; 6] = ["q", "scopeQ", "georel", "geometry", "coordinates", "geoproperty"];

/// The `GeoProperty` a geoquery reads that names none (clause 4.10).
pub(crate) const DEFAULT_GEOPROPERTY: &str = "location";

/// A temporal query with a filter, as a source was asked it.
pub(crate) struct FilteredQuery<'u> {
    /// The URL of the request.
    url: &'u Url,
    /// The Attributes the filter names, as the source was asked for them.
    attributes: Vec<String>,
    /// Whether the filter follows a Relationship.
    follows_a_relationship: bool,
}

impl<'u> FilteredQuery<'u> {
    /// The query `url` asks, `None` where it has no filter.
    pub(crate) fn of(url: &'u Url) -> Option<FilteredQuery<'u>> {
        let value_of = |parameter: &str| url.query_pairs().find(|(name, _)| name == parameter).map(|(_, value)| value.into_owned());
        if !FILTERS.into_iter().any(|parameter| value_of(parameter).is_some()) {
            return None;
        }
        let q = value_of("q").and_then(|q| q.parse::<Filter<Written>>().ok());
        let mut attributes: Vec<String> = q.iter().flat_map(referenced_attributes).map(ToString::to_string).collect();
        if value_of("georel").is_some() {
            let located = value_of("geoproperty").unwrap_or_else(|| DEFAULT_GEOPROPERTY.to_owned());
            if !attributes.contains(&located) {
                attributes.push(located);
            }
        }
        Some(FilteredQuery {
            url,
            attributes,
            follows_a_relationship: q.as_ref().is_some_and(Filter::contains_linked_hop),
        })
    }

    /// Whether the filter follows a Relationship. What it leaves out is then decided by
    /// the linked Entities the source reads, which this broker may not reach, so it is
    /// not judged here.
    pub(crate) const fn follows_a_relationship(&self) -> bool {
        self.follows_a_relationship
    }

    /// The request for the identifiers of the Entities the filter selects. It has no
    /// Attribute list, which Table 6.18.3.2-1 admits no projection beside. A source
    /// that does not know the projection answers the latest instance of each
    /// Attribute, so it names every one of them too.
    pub(crate) fn selection(&self) -> Url {
        self.rewritten(
            |name, value| (name != "attrs").then(|| value.to_owned()),
            &[("pick", "id,type"), ("lastN", "1")],
        )
    }

    /// The requests for the history of the Entities `selected`, one for each run of
    /// identifiers a URL has room for.
    pub(crate) fn histories(&self, selected: &[Identifier]) -> Vec<Url> {
        let reads_others = self.attributes.len() > 1;
        let unfiltered = |ids: &str| {
            self.rewritten(
                |name, value| match name {
                    "id" | "idPattern" => None,
                    "datasetId" if reads_others => None,
                    "attrs" if reads_others => Some(self.beside_the_listed(value)),
                    filter if FILTERS.contains(&filter) => None,
                    _ => Some(value.to_owned()),
                },
                &[("id", ids)],
            )
        };
        let room = FORWARDED_URL_BUDGET.saturating_sub(unfiltered("").as_str().len());
        let mut runs: Vec<(usize, Vec<&str>)> = Vec::new();
        for id in selected.iter().map(Identifier::as_str) {
            let alone = encoded_len(id);
            match runs.last_mut() {
                Some((taken, run)) if *taken + ENCODED_COMMA_LEN + alone <= room => {
                    *taken += ENCODED_COMMA_LEN + alone;
                    run.push(id);
                }
                Some(_) | None => runs.push((alone, vec![id])),
            }
        }
        runs.iter().map(|(_, run)| unfiltered(&run.join(","))).collect()
    }

    /// `listed`, the Attribute list of the query, with the Attributes the filter names.
    fn beside_the_listed(&self, listed: &str) -> String {
        let named = self.attributes.iter().map(String::as_str);
        let missing = named.filter(|attribute| !listed.split(',').any(|listed| listed == *attribute));
        listed.split(',').chain(missing).collect::<Vec<_>>().join(",")
    }

    /// The request with the value `keep` gives each parameter, without the ones it
    /// gives none, and with `added`.
    fn rewritten(&self, keep: impl Fn(&str, &str) -> Option<String>, added: &[(&str, &str)]) -> Url {
        let kept: Vec<(String, String)> = self
            .url
            .query_pairs()
            .filter_map(|(name, value)| keep(&name, &value).map(|value| (name.into_owned(), value)))
            .collect();
        let mut url = self.url.clone(); // clone: the rewritten request is the source's own with another query
        url.query_pairs_mut().clear().extend_pairs(kept).extend_pairs(added);
        url
    }
}

#[cfg(test)]
mod tests {
    use crate::{forwarded_query::id_chunks::FORWARDED_URL_BUDGET, selected_history::FilteredQuery};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use pretty_assertions::assert_eq;
    use url::Url;

    /// The request with the query `parameters`.
    fn asked(parameters: &str) -> Url {
        format!("http://source:1026/ngsi-ld/v1/temporal/entities?{parameters}").parse().expect("a URL")
    }

    /// The parameters of `url`, as they were written.
    fn parameters(url: &Url) -> String {
        url.query_pairs().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("&")
    }

    fn ids(numbers: impl IntoIterator<Item = u32>) -> Vec<Identifier> {
        numbers
            .into_iter()
            .map(|number| format!("urn:ngsi-ld:Vehicle:{number:04}").parse().expect("an identifier"))
            .collect()
    }

    #[test]
    fn the_history_is_asked_for_by_the_entities_the_filter_selects() {
        for (query, selection, history) in [
            (
                "type=Car&q=level>4&timeAt=T&options=sysAttrs",
                "type=Car&q=level>4&timeAt=T&options=sysAttrs&pick=id,type&lastN=1",
                "type=Car&timeAt=T&options=sysAttrs&id=urn:ngsi-ld:Vehicle:0001,urn:ngsi-ld:Vehicle:0002",
            ),
            (
                "idPattern=.*&scopeQ=/a&attrs=other&datasetId=urn:d",
                "idPattern=.*&scopeQ=/a&datasetId=urn:d&pick=id,type&lastN=1",
                "attrs=other&datasetId=urn:d&id=urn:ngsi-ld:Vehicle:0001,urn:ngsi-ld:Vehicle:0002",
            ),
            (
                "q=level>4|level<1&attrs=level&datasetId=urn:d",
                "q=level>4|level<1&datasetId=urn:d&pick=id,type&lastN=1",
                "attrs=level&datasetId=urn:d&id=urn:ngsi-ld:Vehicle:0001,urn:ngsi-ld:Vehicle:0002",
            ),
            (
                "q=level>4|brand==\"x\"&georel=near;maxDistance==5&geometry=Point&coordinates=[1,2]&attrs=level,other&datasetId=urn:d",
                "q=level>4|brand==\"x\"&georel=near;maxDistance==5&geometry=Point&coordinates=[1,2]&datasetId=urn:d&pick=id,type&lastN=1",
                "attrs=level,other,brand,location&id=urn:ngsi-ld:Vehicle:0001,urn:ngsi-ld:Vehicle:0002",
            ),
        ] {
            let url = asked(query);
            let filtered = FilteredQuery::of(&url).expect("a filter");
            assert_eq!(parameters(&filtered.selection()), selection);
            let histories: Vec<String> = filtered.histories(&ids([1, 2])).iter().map(parameters).collect();
            assert_eq!(histories, [history]);
        }
        assert!(FilteredQuery::of(&asked("type=Car&attrs=level&timeAt=T")).is_none());
    }

    #[test]
    fn the_identifiers_are_asked_for_in_runs_a_url_has_room_for() {
        let url = asked("type=Car&q=level>4");
        let selected = ids(0..1_000);
        let histories = FilteredQuery::of(&url).expect("a filter").histories(&selected);
        assert!(histories.len() > 1 && histories.iter().all(|history| history.as_str().len() <= FORWARDED_URL_BUDGET));
        let asked: Vec<String> = histories
            .iter()
            .filter_map(|history| history.query_pairs().find(|(name, _)| name == "id").map(|(_, ids)| ids.into_owned()))
            .flat_map(|run| run.split(',').map(ToOwned::to_owned).collect::<Vec<_>>())
            .collect();
        assert_eq!(asked, selected.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(FilteredQuery::of(&url).expect("a filter").histories(&[]), []);
    }
}
