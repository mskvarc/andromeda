//! A source that leaves a Room out of its first answer, and answers the Scopes of the window it is asked, for a test
//! whose subject is whether that Room keeps every Scope (clauses 4.18, 5.7.4.4 and 6.3.10).

use crate::{
    context_source::ContextSource,
    room_readings::Room,
    scoped_rooms::{
        ScopeEvent::{self, Set},
        scoped_evolution,
    },
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};

/// The Scopes of the Room the first answer leaves out, whose one temperature is observed at 20:00.
pub const LATE_SCOPES: [ScopeEvent; 3] = [Set("/a", 6), Set("/b", 8), Set("/c", 10)];

/// Where `/a` of the source answers temporal queries.
const PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// The request for the latest instances of `late` over the whole window, which brings the whole of its Scope.
#[must_use]
pub fn whole_scope_request(late: &Room) -> SourceRequest {
    SourceRequest::new(Method::GET, PATH).query("lastN", "1").query("id", &late.id)
}

/// Has `/a` of `source` answer a temporal query for `rooms` over 2026-11-06 in two parts. The first ends at 09:00 and
/// holds the temperatures of the first Room alone. The second has one more of it, and the second Room with the Scopes of
/// [`LATE_SCOPES`] in force from 09:00 on. The source holds nothing from before the day.
///
/// # Errors
///
/// Returns the error of an evolution that cannot be built, and of the source.
pub async fn leave_out_first(source: &ContextSource, rooms: &[Room; 2]) -> Result<()> {
    let [named, late] = rooms;
    let asked = |priority| SourceRequest::new(Method::GET, PATH).priority(priority);
    for (request, answer) in [
        (asked(1).query("timerel", "before"), source_answer::temporal_entities(&[])),
        (
            whole_scope_request(late).priority(2),
            source_answer::temporal_entities(&[scoped_evolution(late, &LATE_SCOPES, &[20])?]),
        ),
        (
            asked(3).query_containing("timeAt", "2026-11-06T09"),
            source_answer::temporal_entities(&[scoped_evolution(named, &[], &[10])?, scoped_evolution(late, &LATE_SCOPES[1..], &[20])?]),
        ),
        (
            asked(4),
            source_answer::partial_temporal_entities(
                &[scoped_evolution(named, &[], &[7, 8, 9])?],
                HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*"),
            ),
        ),
    ] {
        source.answer_when(request, answer).await?;
    }
    Ok(())
}
