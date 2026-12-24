//! What a subscription is created for, which its creation records with it.

use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// What a subscription is created for.
#[derive(Debug, Clone, Copy)]
pub enum CreationOrigin<'c> {
    /// A request, with the `Via` chain it came with (Table 6.3.18-2), `None`
    /// when it came through no context source.
    Requested(Option<&'c Via>),
    /// This broker, which has it mirror the local subscription of this
    /// identifier as its companion (clause 5.8.1.4). The two are linked by the
    /// creation, which fails when the other does not exist or has a companion.
    Mirroring(&'c Identifier),
}
