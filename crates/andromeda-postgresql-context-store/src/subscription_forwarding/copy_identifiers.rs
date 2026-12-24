//! The statements that name every copy a context source may hold, and the ones
//! that forget the records of copies.
//!
//! A source may hold a copy the mappings record and one claimed to take its
//! place.

use crate::{subscription_forwarding::redirect_statements::after_the_step, subscription_store::surrogate_key::subscription_key_of};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, ngsi_ld_urn::SubscriptionId};
use andromeda_postgresql_schema::subscription_forwarding::{ForwardedSubscriptionPlacements, ForwardedSubscriptions, WithdrawnSubscriptionCopies};
use andromeda_postgresql_seaquery::{catalog_function::random_uuid, literal::int_literal};
use sea_query::{
    Alias,
    CaseStatement,
    Condition,
    DeleteStatement,
    Expr,
    ExprTrait,
    Func,
    Iden,
    JoinType,
    Keyword,
    LockType,
    Order,
    Query,
    SelectStatement,
    SimpleExpr,
    UnionType,
    UpdateStatement,
    extension::postgres::PgExpr,
};

/// The alias the recorded copies are read under.
const RECORDED: &str = "recorded";

/// The alias a read joins the claims under.
const CLAIM: &str = "c";

/// The registrations a statement reads or writes the copies at.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RegistrationSelection<'r> {
    /// This one.
    One(&'r Identifier),
    /// The ones whose identifiers the select reads.
    Each(&'r SelectStatement),
}

impl RegistrationSelection<'_> {
    /// Whether the selection holds the registration `named`.
    pub(crate) fn holds(self, named: SimpleExpr) -> SimpleExpr {
        match self {
            RegistrationSelection::One(registration) => named.eq(registration.as_str()),
            RegistrationSelection::Each(registrations) => named.in_subquery(registrations.clone()), // clone: a subquery takes its select by value
        }
    }
}

/// Which copies a statement reads or forgets.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CopySelection<'c> {
    /// Every copy of the local subscription.
    OfSubscription(&'c Identifier),
    /// Every copy of the local subscription of this surrogate key.
    OfKey(i64),
    /// The copy of the local subscription at the registration.
    At(&'c Identifier, &'c Identifier),
    /// Every copy at the registrations.
    AtEach(RegistrationSelection<'c>),
}

/// The rows `copies` names in a table that names a copy by the surrogate key of
/// its local subscription in `local` and its registration in `registration`.
fn selected<C: Iden + Copy + 'static>(copies: CopySelection<'_>, local: C, registration: C) -> Condition {
    let (local, registration) = (Expr::col(local), Expr::col(registration));
    match copies {
        CopySelection::OfSubscription(subscription) => Condition::all().add(local.in_subquery(subscription_key_of(subscription))),
        CopySelection::OfKey(subscription) => Condition::all().add(local.eq(subscription)),
        CopySelection::At(subscription, at) => Condition::all()
            .add(local.in_subquery(subscription_key_of(subscription)))
            .add(registration.eq(at.as_str())),
        CopySelection::AtEach(registrations) => Condition::all().add(registrations.holds(registration)),
    }
}

/// Until when what was sent under a claim whose lease ends at `lease` may still
/// reach its source, NULL where no claim is joined.
///
/// The lease of a claim that was never put off outlasts its request. Putting one
/// off moves the end of its lease to the next attempt, up to an hour ahead, with no
/// request under way until then. What the last one left on its way, and one sent
/// meanwhile, is taken to arrive within the shortest time between two attempts.
fn arrival_bound(lease: SimpleExpr, postponements: SimpleExpr) -> SimpleExpr {
    CaseStatement::new()
        .case(postponements.gt(int_literal(0)), Func::least([lease.clone(), after_the_step()])) // clone: both arms read the lease
        .finally(lease)
        .into()
}

/// The registration and remote identifier of every copy `copies` names, the
/// ones claimed to take another's place among them, each once under every
/// identifier its source may hold it. Beside each stands until when what was sent
/// under its claim may still reach the source, NULL for one that is not claimed.
pub(crate) fn identifiers_statement(copies: CopySelection<'_>) -> SelectStatement {
    let may_arrive_until = WithdrawnSubscriptionCopies::MayArriveUntil;
    let replacements = Query::select()
        .column(ForwardedSubscriptionPlacements::RegistrationId)
        .column(ForwardedSubscriptionPlacements::ReplacementSubscriptionId)
        .expr_as(
            arrival_bound(
                Expr::col(ForwardedSubscriptionPlacements::LeaseUntil),
                Expr::col(ForwardedSubscriptionPlacements::Postponements),
            ),
            may_arrive_until,
        )
        .from(ForwardedSubscriptionPlacements::Table)
        .cond_where(selected(
            copies,
            ForwardedSubscriptionPlacements::LocalSubscriptionKey,
            ForwardedSubscriptionPlacements::RegistrationId,
        ))
        .and_where(Expr::col(ForwardedSubscriptionPlacements::ReplacementSubscriptionId).is_not_null())
        .to_owned();
    let recorded = Query::select()
        .column(ForwardedSubscriptions::LocalSubscriptionKey)
        .column(ForwardedSubscriptions::RegistrationId)
        .column(ForwardedSubscriptions::RemoteSubscriptionId)
        .from(ForwardedSubscriptions::Table)
        .cond_where(selected(
            copies,
            ForwardedSubscriptions::LocalSubscriptionKey,
            ForwardedSubscriptions::RegistrationId,
        ))
        .to_owned();
    let copy = Alias::new(RECORDED);
    let claim = Alias::new(CLAIM);
    let is_its_claim = Expr::col((claim.clone(), ForwardedSubscriptionPlacements::LocalSubscriptionKey))
        .equals((copy.clone(), ForwardedSubscriptions::LocalSubscriptionKey))
        .and(Expr::col((claim.clone(), ForwardedSubscriptionPlacements::RegistrationId)).equals((copy.clone(), ForwardedSubscriptions::RegistrationId)))
        .and(Expr::col((claim.clone(), ForwardedSubscriptionPlacements::ReplacementSubscriptionId)).is_null());
    Query::select()
        .column((copy.clone(), ForwardedSubscriptions::RegistrationId))
        .column((copy.clone(), ForwardedSubscriptions::RemoteSubscriptionId))
        .expr_as(
            arrival_bound(
                Expr::col((claim.clone(), ForwardedSubscriptionPlacements::LeaseUntil)),
                Expr::col((claim.clone(), ForwardedSubscriptionPlacements::Postponements)),
            ),
            may_arrive_until,
        )
        .from_subquery(recorded, copy)
        .join_as(JoinType::LeftJoin, ForwardedSubscriptionPlacements::Table, claim, is_its_claim)
        .union(UnionType::All, replacements)
        .to_owned()
}

/// Hold the records of the copies `copies` names as a deletion of them does, in
/// the order of their keys.
///
/// A placement that settles puts the identifier its source assigned into the
/// record. Held, the record says under which identifier the source holds the
/// copy until the transaction has removed it, and a placement that settles after
/// it finds none.
pub(crate) fn hold_copies_statement(copies: CopySelection<'_>) -> SelectStatement {
    Query::select()
        .column(ForwardedSubscriptions::RegistrationId)
        .from(ForwardedSubscriptions::Table)
        .cond_where(selected(
            copies,
            ForwardedSubscriptions::LocalSubscriptionKey,
            ForwardedSubscriptions::RegistrationId,
        ))
        .order_by(ForwardedSubscriptions::LocalSubscriptionKey, Order::Asc)
        .order_by(ForwardedSubscriptions::RegistrationId, Order::Asc)
        .lock(LockType::Update)
        .to_owned()
}

/// Forget the copy of `local` at `registration` recorded as `remote`, and the
/// claim and the debt it holds with it.
pub(crate) fn forget_copy_statement(local: &Identifier, registration: &Identifier, remote: &Identifier) -> DeleteStatement {
    forget_copies_statement(CopySelection::At(local, registration))
        .and_where(Expr::col(ForwardedSubscriptions::RemoteSubscriptionId).eq(remote.as_str()))
        .to_owned()
}

/// Record each copy at `registration` under an identifier minted for it, as one no
/// source holds yet. The identifiers it was recorded under are to be read first.
pub(crate) fn mint_copies_statement(registration: &Identifier) -> UpdateStatement {
    Query::update()
        .table(ForwardedSubscriptions::Table)
        .value(
            ForwardedSubscriptions::RemoteSubscriptionId,
            Expr::val(SubscriptionId::forwarded_prefix()).concat(random_uuid()),
        )
        .value(ForwardedSubscriptions::HeldMembers, SimpleExpr::Keyword(Keyword::Null))
        .and_where(Expr::col(ForwardedSubscriptions::RegistrationId).eq(registration.as_str()))
        .to_owned()
}

/// Forget every copy `copies` names, and the claims and the debts they hold
/// with them.
pub(crate) fn forget_copies_statement(copies: CopySelection<'_>) -> DeleteStatement {
    Query::delete()
        .from_table(ForwardedSubscriptions::Table)
        .cond_where(selected(
            copies,
            ForwardedSubscriptions::LocalSubscriptionKey,
            ForwardedSubscriptions::RegistrationId,
        ))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::copy_identifiers::{
        CopySelection,
        RegistrationSelection,
        forget_copies_statement,
        forget_copy_statement,
        hold_copies_statement,
        identifiers_statement,
        mint_copies_statement,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_schema::csr::Csr;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Expr, ExprTrait, Query};

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("a URI")
    }

    fn local() -> Identifier {
        uri("urn:ngsi-ld:Subscription:local")
    }

    fn registration() -> Identifier {
        uri("urn:ngsi-ld:ContextSourceRegistration:b")
    }

    #[test]
    fn the_copies_of_a_subscription_are_read_with_the_ones_claimed_to_take_their_place() {
        assert_statement_snapshot!(
            "copy-identifiers-the-copies-of-a-subscription-are-read-with-the-ones-claimed-to-take-their-place",
            identifiers_statement(CopySelection::OfSubscription(&local()))
        );
    }

    /// A deletion and the settlement of a placement take the record in turn, so
    /// the identifier a source assigned is recorded before the deletion reads it
    /// or finds the record gone.
    #[test]
    fn a_deletion_holds_the_records_of_the_copies_it_removes() {
        let due = Query::select()
            .column(Csr::Id)
            .from(Csr::Table)
            .and_where(Expr::col(Csr::ExpiresAt).is_not_null())
            .to_owned();
        assert_statement_snapshot!(
            "copy-identifiers-the-deletion-of-registrations-holds-the-records-of-the-copies-at-them",
            hold_copies_statement(CopySelection::AtEach(RegistrationSelection::Each(&due)))
        );
        assert_statement_snapshot!(
            "copy-identifiers-the-deletion-of-a-subscription-holds-the-records-of-its-copies",
            hold_copies_statement(CopySelection::OfKey(7))
        );
        assert_statement_snapshot!(
            "copy-identifiers-every-copy-at-the-registrations-a-deletion-removes-is-read",
            identifiers_statement(CopySelection::AtEach(RegistrationSelection::Each(&due)))
        );
    }

    /// A source the registration names instead of the one before is given copies
    /// of their own, under identifiers the one before never saw.
    #[test]
    fn the_copies_at_a_moved_registration_are_recorded_under_identifiers_of_their_own() {
        assert_statement_snapshot!(
            "copy-identifiers-the-copies-at-a-moved-registration-are-recorded-under-identifiers-of-their-own",
            mint_copies_statement(&registration())
        );
    }

    /// The identifier at the source is part of the match, so releasing a claim
    /// forgets the copy that was only claimed and no other.
    #[test]
    fn a_copy_is_forgotten_by_the_identifier_it_was_claimed_under() {
        assert_statement_snapshot!(
            "copy-identifiers-a-copy-is-forgotten-by-the-identifier-it-was-claimed-under",
            forget_copy_statement(&local(), &registration(), &uri("urn:ngsi-ld:Subscription:remote"))
        );
    }

    #[test]
    fn a_withdrawal_forgets_the_copy_at_one_registration_or_every_copy() {
        assert_statement_snapshot!(
            "copy-identifiers-a-withdrawal-forgets-the-copy-at-one-registration",
            forget_copies_statement(CopySelection::At(&local(), &registration()))
        );
        assert_statement_snapshot!(
            "copy-identifiers-a-withdrawal-forgets-every-copy-of-a-subscription",
            forget_copies_statement(CopySelection::OfSubscription(&local()))
        );
    }
}
