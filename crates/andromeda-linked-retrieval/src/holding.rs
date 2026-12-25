//! How the Linked Entities of a join are held (clause 4.3.6.7).

/// Whether each holder of a Linked Entity has the whole of it.
///
/// It is `splitEntities` as a join reads it: that of the request or of the
/// Subscription, or else the default of the deployment, and
/// [`LinkedHolding::Whole`] where that does not apply, for a request with `local`, a
/// `localOnly` Subscription and a Snapshot (clauses 5.2.12 and 5.2.23).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkedHolding {
    /// Each holder has it whole. One the local store holds is read there alone, and
    /// the holder of another resolves what it links to as well.
    Whole,
    /// Any holder may have a part of it. It is assembled from the parts of them all.
    Split,
}
