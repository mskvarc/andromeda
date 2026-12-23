//! What a page of a temporal query says of the entities whose history stored
//! here does not read back (clause 6.3.17).
//!
//! The local read under a merge reaches past the page, so it meets such
//! entities all over the collection. A page names the ones it would have held:
//! those that fall between the entity before the page and its last one in the
//! order of the collection, and past every entity when the page ends it. One
//! the page answers from the parts of the context sources misses its part
//! stored here alone.

use andromeda_http_response::unreadable_entity_warning::UnreadableEntity;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;

/// What each of `unread` is missing from `page`, cut from the merged
/// collection `ordered` lists the identifiers of, ascending byte-wise; an
/// entity of another page is left to that page.
pub(super) fn unread_on_page(unread: Vec<Identifier>, ordered: &[Identifier], page: &[TemporalHistory]) -> Vec<UnreadableEntity> {
    let mut held = page.iter().filter_map(TemporalHistory::id).map(Identifier::as_str);
    let first = held.next();
    let last = held.next_back().or(first);
    let before = match first {
        Some(first) => ordered.iter().map(Identifier::as_str).take_while(|id| *id < first).last(),
        None => ordered.last().map(Identifier::as_str),
    };
    let ends_the_collection = last == ordered.last().map(Identifier::as_str) || last.is_none();
    unread
        .into_iter()
        .filter(|id| before.is_none_or(|before| id.as_str() > before) && (ends_the_collection || last.is_some_and(|last| id.as_str() <= last)))
        .map(|id| missing_from(id, page))
        .collect()
}

/// What `page` misses of the entity `id`, whose history stored here does not
/// read back.
pub(super) fn missing_from(id: Identifier, page: &[TemporalHistory]) -> UnreadableEntity {
    if page.iter().any(|entity| entity.id() == Some(&id)) {
        UnreadableEntity::PartLeftOut(id)
    } else {
        UnreadableEntity::LeftOut(id)
    }
}

#[cfg(test)]
mod tests {
    use crate::{temporal::query::unread_here::unread_on_page, test_history::held_history};
    use andromeda_http_response::unreadable_entity_warning::UnreadableEntity;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
    use sonic_rs::json;

    fn well(number: u32) -> Identifier {
        format!("urn:ngsi-ld:Well:{number}").parse().expect("a valid identifier")
    }

    async fn page(numbers: &[u32]) -> Vec<TemporalHistory> {
        let mut page = Vec::new();
        for number in numbers {
            page.push(held_history(json!({"id": well(*number).to_string(), "type": "Well"})).await);
        }
        page
    }

    /// The wells 2, 5 and 9 do not read back here, and a source holds another
    /// part of the well 5. The collection of 1, 3, 5 and 7 is paged by two: each
    /// unread well is named by the one page it falls in.
    #[tokio::test]
    async fn each_unread_entity_is_named_by_the_page_it_falls_in() {
        let ordered = [well(1), well(3), well(5), well(7)];
        let unread = || vec![well(2), well(5), well(9)];
        for (held, named) in [
            (vec![1, 3], vec![UnreadableEntity::LeftOut(well(2))]),
            (vec![5, 7], vec![UnreadableEntity::PartLeftOut(well(5)), UnreadableEntity::LeftOut(well(9))]),
            (vec![], vec![UnreadableEntity::LeftOut(well(9))]),
        ] {
            pretty_assertions::assert_eq!(unread_on_page(unread(), &ordered, &page(&held).await), named, "{held:?}");
        }
        pretty_assertions::assert_eq!(unread_on_page(vec![well(2)], &[], &[]), vec![UnreadableEntity::LeftOut(well(2))]);
    }
}
