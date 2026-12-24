//! The mappings and the ledgers of a re-assembly test, kept as the store keeps
//! them: one local subscription, its companion, the copies the sources hold of
//! it with their claims and debts, and the copies withdrawn. What time does to
//! a lease or a debt a test does at will, and what the transaction of a change
//! owes a test asks for.

use crate::{
    companion_comparison::ComparisonStart,
    copy_members::CopyMember,
    minted_subscription_id::{IdentifierOrigin, mint_subscription_id},
    placement_terms::PlacementTerms,
    reassembly_harness::forwarding_maps::withdrawals::withdrawals_of,
    redirect_ledger::{CopyStanding, DebtKey, RedirectTarget},
    update_retry::UPDATE_RETRY,
};
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_retry::retry_number::RetryNumber;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use chrono::{DateTime, Utc};
use enumset::EnumSet;
use std::{
    mem,
    num::NonZeroU32,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// The mappings as the ledger of the comparison.
mod comparisons;
/// The mappings as the subscription forwarding store.
mod mappings;
/// The mappings as the redirect ledger.
mod redirects;
/// The mappings as the worklist of the sources.
mod source_work;
/// The mappings as the withdrawal ledger.
mod withdrawals;

/// An update owed to the companion or a copy.
#[derive(Debug, Clone)]
struct HeldDebt {
    /// The key of the change it stands for.
    key: i64,
    /// When it is due, `None` while it is suspended.
    due: Option<Instant>,
    /// How often it was put off.
    postponements: u32,
}

/// The placement a copy is claimed for.
#[derive(Debug, Clone)]
struct HeldClaim {
    /// The copy that takes the recorded one's place, `None` when the recorded
    /// one is the one being placed.
    replacement: Option<Identifier>,
    /// The debt the replacement is first sent for, `None` when the recorded copy
    /// is the one being placed.
    debt: Option<i64>,
    /// When its lease ends.
    lease_until: Instant,
    /// How often it was put off.
    postponements: u32,
    /// When the source first refused the copy for a reason that can pass.
    refused_since: Option<DateTime<Utc>>,
}

/// Which terms a companion or a copy was placed under, or was owed since.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum PlacedUnder {
    /// The ones adopted last.
    #[default]
    AdoptedTerms,
    /// Earlier ones, and it is still to be owed the others.
    EarlierTerms,
}

/// The record of one copy.
#[derive(Debug, Clone)]
struct CopyRecord {
    /// The registration whose source holds it.
    registration: Identifier,
    /// The identifier it carries there.
    remote: Identifier,
    /// The members the source may hold.
    held: EnumSet<CopyMember>,
    /// The update it is owed.
    debt: Option<HeldDebt>,
    /// Its open placement.
    claim: Option<HeldClaim>,
    /// The terms it was placed under.
    placed_under: PlacedUnder,
}

impl CopyRecord {
    /// Whether the copy holds the subscription as it stands.
    const fn standing(&self) -> CopyStanding {
        match (&self.debt, self.placed_under) {
            (None, PlacedUnder::AdoptedTerms) => CopyStanding::UpToDate,
            (Some(_), _) | (None, PlacedUnder::EarlierTerms) => CopyStanding::Outdated,
        }
    }
}

/// A copy owed its deletion.
#[derive(Debug, Clone)]
struct Withdrawal {
    /// The copy.
    copy: ForwardedCopy,
    /// When its deletion is due, `None` while its source takes none.
    due: Option<Instant>,
    /// How often it was put off.
    postponements: u32,
    /// Until when a request may still bring the copy to its source.
    may_arrive_until: Option<Instant>,
}

/// What rounds a span to the nearest second.
const HALF_A_SECOND: Duration = Duration::from_millis(500);

/// Whether the store links a companion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum CompanionLinks {
    /// It does.
    #[default]
    Taken,
    /// Every link fails.
    Refused,
}

/// Whether the store reads the deletions owed at a registration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum OwedReads {
    /// It does.
    #[default]
    Answered,
    /// Every read fails.
    Refused,
}

/// Whether the store holds the local subscription.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LocalStanding {
    /// It does.
    #[default]
    Held,
    /// It was deleted.
    Deleted,
}

/// Every row the store would hold.
#[derive(Debug, Default)]
struct Rows {
    /// Whether the local subscription was deleted, and every row of it.
    local: LocalStanding,
    /// Whether a companion can be linked.
    links: CompanionLinks,
    /// Whether the deletions owed at a registration can be read.
    owed_reads: OwedReads,
    /// The companion, once one is linked.
    companion: Option<Identifier>,
    /// The update the companion is owed, or its creation.
    companion_debt: Option<HeldDebt>,
    /// The terms whose receiver the companion notifies.
    companion_placed_under: PlacedUnder,
    /// Since when the sources the subscription came through are not known.
    origin_unknown_since: Option<DateTime<Utc>>,
    /// The `Via` chain the subscription came here with.
    came_through: Option<Via>,
    /// The copies.
    copies: Vec<CopyRecord>,
    /// The withdrawn copies.
    withdrawals: Vec<Withdrawal>,
    /// The registrations updated in a member that decides on their copies.
    reconsidered: Vec<Identifier>,
    /// Since when a registration was written no companion was compared with.
    changed_since: Option<DateTime<Utc>>,
    /// The walk under way over the companions.
    walk: Option<ComparisonStart>,
    /// The registrations that have expired and that no sweep has removed yet.
    unswept: Vec<Identifier>,
    /// The terms adopted last.
    adopted: Option<PlacementTerms>,
    /// The last debt key given out.
    last_key: i64,
}

impl Rows {
    /// A debt under a key of its own, due at `due`.
    const fn new_debt(&mut self, due: Instant) -> HeldDebt {
        self.last_key += 1;
        HeldDebt {
            key: self.last_key,
            due: Some(due),
            postponements: 0,
        }
    }

    /// Owe an update due at `due` to every copy `behind` picks.
    fn owe_copies(&mut self, due: Instant, behind: impl Fn(&CopyRecord) -> bool) {
        for index in 0..self.copies.len() {
            if behind(&self.copies[index]) {
                let debt = self.new_debt(due);
                self.copies[index].debt = Some(debt);
            }
        }
    }

    /// Owe the companion an update, or its creation, due at `due`.
    fn owe_companion(&mut self, due: Instant) {
        self.companion_debt = Some(self.new_debt(due));
    }

    /// Have every deletion owed at `registration` due at `due`, as if none had been
    /// tried.
    fn reopen_withdrawals(&mut self, registration: &Identifier, due: Instant) {
        for withdrawal in self.withdrawals.iter_mut().filter(|withdrawal| withdrawal.copy.registration == *registration) {
            withdrawal.due = Some(due);
            withdrawal.postponements = 0;
        }
    }

    /// The copy recorded at `registration`.
    fn copy_mut(&mut self, registration: &Identifier) -> Option<&mut CopyRecord> {
        self.copies.iter_mut().find(|copy| copy.registration == *registration)
    }
}

/// When what was put off `postponements` times before is due again.
fn due_again(postponements: u32) -> Instant {
    Instant::now() + UPDATE_RETRY.delay(RetryNumber::new(NonZeroU32::MIN.saturating_add(postponements)))
}

/// Where the placement of the copy at a registration stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlacementStanding {
    /// No copy is recorded there.
    Absent,
    /// The source's answer settled the copy.
    Settled,
    /// A placement is claimed there.
    Claimed,
}

/// The mappings of one local subscription, which they name by `local`.
pub(crate) struct ForwardingMaps {
    /// The local subscription.
    pub(crate) local: Identifier,
    /// The registration of the source that sends the notifications.
    pub(crate) sender: Identifier,
    /// The identifier its notifications are posted under, when no copy a test names
    /// is recorded by it: the copy is then only read, and never forgotten.
    unlisted_copy: Option<Identifier>,
    /// The rows.
    rows: Mutex<Rows>,
    /// The copies claimed before they were sent, in the order they were.
    claimed: Mutex<Vec<ForwardedCopy>>,
}

impl ForwardingMaps {
    /// The mappings naming `local`, the `copy` its notifications come under at
    /// `sender`'s source and its `companion`, with `copies` settled at the
    /// sources, each holding `held`.
    pub(crate) fn new(
        local: Identifier,
        sender: Identifier,
        copy: Identifier,
        companion: Identifier,
        copies: Vec<ForwardedCopy>,
        held: EnumSet<CopyMember>,
    ) -> ForwardingMaps {
        ForwardingMaps {
            local,
            sender,
            unlisted_copy: (!copies.iter().any(|listed| listed.remote_subscription == copy)).then_some(copy),
            rows: Mutex::new(Rows {
                companion: Some(companion),
                copies: copies
                    .into_iter()
                    .map(|copy| CopyRecord {
                        registration: copy.registration,
                        remote: copy.remote_subscription,
                        held,
                        debt: None,
                        claim: None,
                        placed_under: PlacedUnder::AdoptedTerms,
                    })
                    .collect(),
                ..Rows::default()
            }),
            claimed: Mutex::new(Vec::new()),
        }
    }

    /// The rows.
    fn rows(&self) -> MutexGuard<'_, Rows> {
        self.rows.lock().expect("the rows are never poisoned")
    }

    /// The companion linked to the local subscription.
    pub(crate) fn companion(&self) -> Option<Identifier> {
        self.rows().companion.clone()
    }

    /// Forget the companion, as before the first one is created and once the
    /// store has deleted it.
    pub(crate) fn unlink_companion(&self) {
        self.rows().companion = None;
    }

    /// Write what the transaction that creates the local subscription does: the
    /// sources its request had passed through and the debt of its companion.
    pub(crate) fn record_creation(&self, incoming_via: Option<&Via>) {
        let due = Instant::now() + UPDATE_RETRY.first();
        let mut rows = self.rows();
        rows.companion = None;
        rows.came_through = incoming_via.cloned();
        rows.owe_companion(due);
    }

    /// Record that the local subscription came here with `via`, as an update that
    /// comes with it does.
    pub(crate) fn learn_origin(&self, via: Option<&Via>) {
        self.rows().came_through = via.cloned();
    }

    /// Mark the companion as an upgrade does that finds it without the sources
    /// its subscription came through.
    pub(crate) fn forget_origin(&self, since: DateTime<Utc>) {
        self.rows().origin_unknown_since = Some(since);
    }

    /// Owe what the transaction of an update of the local subscription owes: an
    /// update to its companion and to every copy.
    pub(crate) fn owe_subscription_update(&self) {
        let due = Instant::now() + UPDATE_RETRY.first();
        let mut rows = self.rows();
        rows.owe_companion(due);
        rows.owe_copies(due, |_| true);
    }

    /// Owe what the transaction of an update of `registration` owes: an update
    /// to every copy held at its source, and every deletion owed there
    /// again.
    pub(crate) fn owe_registration_update(&self, registration: &Identifier) {
        let due = Instant::now() + UPDATE_RETRY.first();
        let mut rows = self.rows();
        rows.owe_copies(due, |copy| copy.registration == *registration);
        if let Some(claim) = rows.copy_mut(registration).and_then(|copy| copy.claim.as_mut()) {
            claim.lease_until = due;
            claim.postponements = 0;
            claim.refused_since = None;
        }
        rows.reopen_withdrawals(registration, due);
    }

    /// Record what the transaction of an update that has `registration` name
    /// another source does: each copy is owed its deletion at the one before and
    /// claimed anew, due at once, under an identifier of its own. Answers the
    /// identifiers left behind, those owed their deletion from before among them.
    /// One the source before assigned is owed nothing any more.
    pub(crate) fn move_registration(&self, registration: &Identifier) -> Vec<Identifier> {
        let now = Instant::now();
        let mut rows = self.rows();
        rows.reopen_withdrawals(registration, now + UPDATE_RETRY.first());
        let mut left = Vec::new();
        if let Some(copy) = rows.copy_mut(registration) {
            left = withdrawals_of(copy);
            copy.remote = mint_subscription_id().expect("an identifier is minted");
            copy.held = EnumSet::empty();
            copy.claim = Some(HeldClaim {
                replacement: None,
                debt: None,
                lease_until: now,
                postponements: 0,
                refused_since: None,
            });
        }
        rows.withdrawals.extend(left);
        drop(rows);
        self.last_copies_at(registration)
    }

    /// The copies owed their deletion at `registration`, which is removed or came to
    /// name another source. One its source assigned an identifier is owed nothing
    /// any more.
    pub(crate) fn last_copies_at(&self, registration: &Identifier) -> Vec<Identifier> {
        let mut rows = self.rows();
        let named = rows
            .withdrawals
            .iter()
            .filter(|withdrawal| withdrawal.copy.registration == *registration)
            .map(|withdrawal| withdrawal.copy.remote_subscription.clone())
            .collect();
        rows.withdrawals.retain(|withdrawal| {
            withdrawal.copy.registration != *registration || IdentifierOrigin::of(&withdrawal.copy.remote_subscription) == IdentifierOrigin::Minted
        });
        drop(rows);
        named
    }

    /// Forget the copy at `registration` with everything it owes, as its deletion
    /// and the source's answer to it leave it.
    pub(crate) fn forget(&self, registration: &Identifier) {
        self.rows().copies.retain(|copy| copy.registration != *registration);
    }

    /// Record that `registration` was updated in a member that decides on its
    /// copies, as its transaction does.
    pub(crate) fn reconsider(&self, registration: &Identifier) {
        self.rows().reconsidered.push(registration.clone());
    }

    /// Record that a registration was written at `at`, as its transaction does.
    pub(crate) fn note_registration(&self, at: DateTime<Utc>) {
        let mut rows = self.rows();
        rows.changed_since = Some(rows.changed_since.map_or(at, |since| since.min(at)));
    }

    /// Whether the companions are still to be compared with a registration.
    pub(crate) fn is_to_be_compared(&self) -> bool {
        let rows = self.rows();
        rows.changed_since.is_some() || rows.walk.is_some()
    }

    /// Keep the row of the expired `registration` until its sweep.
    pub(crate) fn await_sweep_of(&self, registration: &Identifier) {
        self.rows().unswept.push(registration.clone());
    }

    /// Remove the row of every expired registration.
    pub(crate) fn sweep(&self) {
        self.rows().unswept.clear();
    }

    /// Settle every debt, as the updates it stands for would once taken.
    pub(crate) fn settle_debts(&self) {
        let mut rows = self.rows();
        rows.companion_debt = None;
        rows.companion_placed_under = PlacedUnder::AdoptedTerms;
        for copy in &mut rows.copies {
            copy.debt = None;
            copy.placed_under = PlacedUnder::AdoptedTerms;
        }
    }

    /// Remove the local subscription as its deletion does: every copy is owed
    /// its own, and the mappings go.
    pub(crate) fn delete_local(&self) {
        let mut rows = self.rows();
        let copies = mem::take(&mut rows.copies);
        rows.withdrawals.extend(copies.iter().flat_map(withdrawals_of));
        rows.companion = None;
        rows.companion_debt = None;
        rows.local = LocalStanding::Deleted;
    }

    /// Make everything owed, claimed or withdrawn due now, as the time each
    /// waits for would. A suspended update stays without an instant.
    pub(crate) fn make_due(&self) {
        let now = Instant::now();
        let mut rows = self.rows();
        for withdrawal in &mut rows.withdrawals {
            withdrawal.may_arrive_until = None;
            if let Some(due) = &mut withdrawal.due {
                *due = now;
            }
        }
        if let Some(due) = rows.companion_debt.as_mut().and_then(|debt| debt.due.as_mut()) {
            *due = now;
        }
        for copy in &mut rows.copies {
            if let Some(claim) = &mut copy.claim {
                claim.lease_until = now;
            }
            if let Some(due) = copy.debt.as_mut().and_then(|debt| debt.due.as_mut()) {
                *due = now;
            }
        }
    }

    /// Have the source of `registration` have refused the copy claimed there since
    /// `since`.
    pub(crate) fn refused_since(&self, registration: &Identifier, since: DateTime<Utc>) {
        if let Some(claim) = self.rows().copy_mut(registration).and_then(|copy| copy.claim.as_mut()) {
            claim.refused_since = Some(since);
        }
    }

    /// Whether `target` is behind: owed an update, or placed under earlier terms.
    pub(crate) fn owes(&self, target: &RedirectTarget) -> bool {
        let mut rows = self.rows();
        match target {
            RedirectTarget::Companion => rows.companion_debt.is_some() || rows.companion_placed_under == PlacedUnder::EarlierTerms,
            RedirectTarget::CopyAt(registration) => rows.copy_mut(registration).is_some_and(|copy| copy.standing() == CopyStanding::Outdated),
        }
    }

    /// How long from now the update `target` is owed falls due, rounded to the
    /// second, `None` when none is owed or it is suspended.
    pub(crate) fn seconds_until_due(&self, target: &RedirectTarget) -> Option<u64> {
        let due = self.debt(target)?.due?;
        Some((due + HALF_A_SECOND).saturating_duration_since(Instant::now()).as_secs())
    }

    /// How long from now the deletion of the withdrawn copy `remote` falls due,
    /// rounded to the second, `None` when none is owed or it is suspended.
    pub(crate) fn seconds_until_deletion(&self, remote: &Identifier) -> Option<u64> {
        let due = self
            .rows()
            .withdrawals
            .iter()
            .find(|withdrawal| withdrawal.copy.remote_subscription == *remote)?
            .due?;
        Some((due + HALF_A_SECOND).saturating_duration_since(Instant::now()).as_secs())
    }

    /// Fail every link of a companion from now on.
    pub(crate) fn refuse_links(&self) {
        self.rows().links = CompanionLinks::Refused;
    }

    /// Fail every read of the deletions owed at a registration from now on.
    pub(crate) fn refuse_owed_reads(&self) {
        self.rows().owed_reads = OwedReads::Refused;
    }

    /// The debt of `target`.
    fn debt(&self, target: &RedirectTarget) -> Option<HeldDebt> {
        let mut rows = self.rows();
        match target {
            RedirectTarget::Companion => rows.companion_debt.clone(),
            RedirectTarget::CopyAt(registration) => rows.copy_mut(registration).and_then(|copy| copy.debt.clone()),
        }
    }

    /// Where the placement of the copy at `registration` stands.
    pub(crate) fn placement_at(&self, registration: &Identifier) -> PlacementStanding {
        match self.rows().copy_mut(registration) {
            None => PlacementStanding::Absent,
            Some(copy) if copy.claim.is_some() => PlacementStanding::Claimed,
            Some(_) => PlacementStanding::Settled,
        }
    }

    /// The identifier the copy at `registration` is recorded under.
    pub(crate) fn recorded_at(&self, registration: &Identifier) -> Option<Identifier> {
        self.rows().copy_mut(registration).map(|copy| copy.remote.clone())
    }

    /// The copies claimed before they were sent, in the order they were.
    pub(crate) fn claimed(&self) -> Vec<ForwardedCopy> {
        self.claimed.lock().expect("the claims are never poisoned").clone()
    }

    /// The copies owed their deletion.
    pub(crate) fn withdrawn_copies(&self) -> Vec<Identifier> {
        self.rows()
            .withdrawals
            .iter()
            .map(|withdrawal| withdrawal.copy.remote_subscription.clone())
            .collect()
    }

    /// Note the claim of `remote` at `registration`.
    fn note_claim(&self, registration: &Identifier, remote: &Identifier) {
        self.claimed.lock().expect("the claims are never poisoned").push(ForwardedCopy {
            registration: registration.clone(),
            remote_subscription: remote.clone(),
        });
    }
}

/// Every identifier the source of `copy` may hold it under.
fn identifiers_of(copy: &CopyRecord) -> Vec<ForwardedCopy> {
    let replacement = copy.claim.as_ref().and_then(|claim| claim.replacement.as_ref());
    [Some(&copy.remote), replacement]
        .into_iter()
        .flatten()
        .map(|remote| ForwardedCopy {
            registration: copy.registration.clone(),
            remote_subscription: remote.clone(),
        })
        .collect()
}

/// The key of `debt` as the ports name it.
fn key_of(debt: Option<&HeldDebt>) -> Option<DebtKey> {
    debt.map(|debt| DebtKey::from(debt.key))
}
