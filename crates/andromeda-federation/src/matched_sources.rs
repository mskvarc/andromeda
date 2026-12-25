//! What the sources of a forwarded read say as a whole, beside what each answered.

use crate::{asked_source::AskedSource, linked_pages::LinkedPages};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// What a forwarded read learnt about the registrations it selected, beyond
/// the entities they returned.
///
/// Table 6.4.3.2-3 lets a source's 501 stand for the operation when that source
/// alone holds the data, which is a fact about the selection rather than about
/// any one answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MatchedSources {
    /// How many registrations that hold data of their own matched, however many reads
    /// each was (or would have been) sent.
    pub registrations: usize,
    /// The error status of the one exclusive or redirect registration that
    /// holds all the data, when it declined the request in a way Table
    /// 6.4.3.2-3 lets the broker relay: a 501 for an unsupported representation.
    pub single_source_status: Option<u16>,
    /// The registrations whose source refused a read it was sent: with 400, or
    /// with an error status the read acts on.
    pub refusing: Vec<Identifier>,
    /// The registrations whose source failed a read it was sent: it answered
    /// another error status, or not at all.
    pub failing: Vec<Identifier>,
    /// The places among the results of the reads that another one, which got no response, stands for.
    pub passed_over: Vec<usize>,
    /// The sources of a temporal read, one for each registration sent it.
    pub asked: Vec<AskedSource>,
    /// The next pages the sources of a temporal read of one explicit page named.
    pub linked: LinkedPages,
    /// The places among the results of the answers that hold the history of the
    /// entities the query selects without its filters, which leave out instances of
    /// the Attributes they name: the reader narrows each of them as its source would.
    pub unfiltered: Vec<usize>,
}
