//! The statements a test runs to put a trigger on a broker's relation: a
//! trigger function that either waits for a lock the test holds or refuses the
//! row, the row trigger that calls it, and the removal of both.
//!
//! A test holds a broker statement back at a chosen point by taking an
//! advisory lock its trigger waits for, and fails one by making its trigger
//! refuse the row. Neither changes the relation's definition, so removing the
//! trigger and the function leaves the database as the broker built it.

use crate::{
    command::{Command, rendering::RenderedCommand},
    identifier::{quoted_iden, quoted_table},
};
use sea_query::{DynIden, IntoIden, TableName};
use strum::Display;

/// What a test trigger function does to the row a trigger passes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TriggerAction {
    /// Wait for the shared transaction-scoped advisory lock keyed on the pair,
    /// then let the row through. A test session holding the same key
    /// exclusively keeps every such statement waiting until it releases it,
    /// and the statements then go on together.
    AwaitLock {
        /// The first key of the pair.
        class: i32,
        /// The second key of the pair.
        object: i32,
    },
    /// Fail the statement with `raise_exception`.
    Refuse,
}

/// `CREATE FUNCTION <name>() RETURNS trigger LANGUAGE plpgsql AS ...`, the
/// function a test trigger calls.
#[derive(Clone, Debug)]
pub struct TriggerFunctionCreation {
    /// The function created.
    name: DynIden,
    /// What it does to a row.
    action: TriggerAction,
}

impl TriggerFunctionCreation {
    /// Create `name`, doing `action` to every row passed to it.
    pub fn new(name: impl IntoIden, action: TriggerAction) -> TriggerFunctionCreation {
        TriggerFunctionCreation {
            name: name.into_iden(),
            action,
        }
    }
}

impl RenderedCommand for TriggerFunctionCreation {
    fn rendered(&self) -> String {
        // A BEFORE trigger that returns NULL skips its row, so the waiting
        // function returns the row it was passed: OLD for a deletion, which has
        // no NEW, and NEW otherwise.
        let body = match self.action {
            TriggerAction::AwaitLock { class, object } => {
                format!("BEGIN PERFORM pg_advisory_xact_lock_shared({class}, {object}); IF TG_OP = 'DELETE' THEN RETURN OLD; END IF; RETURN NEW; END")
            }
            TriggerAction::Refuse => "BEGIN RAISE EXCEPTION 'a test trigger refused the row'; END".to_owned(),
        };
        format!(
            "CREATE FUNCTION {}() RETURNS trigger LANGUAGE plpgsql AS $test_trigger$ {body} $test_trigger$",
            quoted_iden(&self.name)
        )
    }
}

impl Command for TriggerFunctionCreation {}

/// `DROP FUNCTION IF EXISTS <name>()`.
#[derive(Clone, Debug)]
pub struct TriggerFunctionRemoval(DynIden);

impl TriggerFunctionRemoval {
    /// Drop `name`, if it exists.
    pub fn new(name: impl IntoIden) -> TriggerFunctionRemoval {
        TriggerFunctionRemoval(name.into_iden())
    }
}

impl RenderedCommand for TriggerFunctionRemoval {
    fn rendered(&self) -> String {
        format!("DROP FUNCTION IF EXISTS {}()", quoted_iden(&self.0))
    }
}

impl Command for TriggerFunctionRemoval {}

/// When a row trigger fires, relative to the change of its row.
#[derive(Clone, Copy, Debug, Display, Eq, PartialEq)]
pub enum TriggerTiming {
    /// Before the row changes, with no lock of its own taken yet for an
    /// insert, and with the row locked for an update or a deletion.
    #[strum(serialize = "BEFORE")]
    Before,
    /// After the row changed, holding its lock.
    #[strum(serialize = "AFTER")]
    After,
}

/// The change of a row a trigger fires on.
#[derive(Clone, Copy, Debug, Display, Eq, PartialEq)]
pub enum TriggerEvent {
    /// An inserted row.
    #[strum(serialize = "INSERT")]
    Insert,
    /// An updated row.
    #[strum(serialize = "UPDATE")]
    Update,
    /// A deleted row.
    #[strum(serialize = "DELETE")]
    Delete,
}

/// `CREATE TRIGGER <name> <timing> <event> ON <relation> FOR EACH ROW
/// EXECUTE FUNCTION <function>()`.
#[derive(Clone, Debug)]
pub struct RowTriggerCreation {
    /// The trigger created.
    name: DynIden,
    /// The relation it fires on.
    relation: TableName,
    /// When it fires.
    timing: TriggerTiming,
    /// What it fires on.
    event: TriggerEvent,
    /// The function it calls.
    function: DynIden,
}

impl RowTriggerCreation {
    /// Fire `function` for every row of `relation` that `event` changes, at
    /// `timing`.
    pub fn new(name: impl IntoIden, relation: impl Into<TableName>, timing: TriggerTiming, event: TriggerEvent, function: impl IntoIden) -> RowTriggerCreation {
        RowTriggerCreation {
            name: name.into_iden(),
            relation: relation.into(),
            timing,
            event,
            function: function.into_iden(),
        }
    }
}

impl RenderedCommand for RowTriggerCreation {
    fn rendered(&self) -> String {
        format!(
            "CREATE TRIGGER {} {} {} ON {} FOR EACH ROW EXECUTE FUNCTION {}()",
            quoted_iden(&self.name),
            self.timing,
            self.event,
            quoted_table(&self.relation),
            quoted_iden(&self.function)
        )
    }
}

impl Command for RowTriggerCreation {}

/// `DROP TRIGGER IF EXISTS <name> ON <relation>`.
#[derive(Clone, Debug)]
pub struct RowTriggerRemoval {
    /// The trigger dropped.
    name: DynIden,
    /// The relation it fires on.
    relation: TableName,
}

impl RowTriggerRemoval {
    /// Drop `name` of `relation`, if it exists.
    pub fn new(name: impl IntoIden, relation: impl Into<TableName>) -> RowTriggerRemoval {
        RowTriggerRemoval {
            name: name.into_iden(),
            relation: relation.into(),
        }
    }
}

impl RenderedCommand for RowTriggerRemoval {
    fn rendered(&self) -> String {
        format!("DROP TRIGGER IF EXISTS {} ON {}", quoted_iden(&self.name), quoted_table(&self.relation))
    }
}

impl Command for RowTriggerRemoval {}

#[cfg(test)]
mod tests {
    use crate::{
        command::rendering::RenderedCommand,
        test_trigger::{RowTriggerCreation, RowTriggerRemoval, TriggerAction, TriggerEvent, TriggerFunctionCreation, TriggerFunctionRemoval, TriggerTiming},
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, TableName};

    #[test]
    fn a_waiting_function_takes_the_shared_lock_of_its_pair_and_passes_its_row_on() {
        assert_eq!(
            TriggerFunctionCreation::new(Alias::new("hold_rows"), TriggerAction::AwaitLock { class: 7, object: 11 }).rendered(),
            "CREATE FUNCTION \"hold_rows\"() RETURNS trigger LANGUAGE plpgsql AS $test_trigger$ BEGIN PERFORM \
             pg_advisory_xact_lock_shared(7, 11); IF TG_OP = 'DELETE' THEN RETURN OLD; END IF; RETURN NEW; END $test_trigger$"
        );
    }

    #[test]
    fn a_refusing_function_raises_an_exception() {
        assert_eq!(
            TriggerFunctionCreation::new(Alias::new("refuse_rows"), TriggerAction::Refuse).rendered(),
            "CREATE FUNCTION \"refuse_rows\"() RETURNS trigger LANGUAGE plpgsql AS $test_trigger$ BEGIN RAISE EXCEPTION 'a \
             test trigger refused the row'; END $test_trigger$"
        );
    }

    #[test]
    fn a_row_trigger_names_its_timing_event_relation_and_function() {
        assert_eq!(
            RowTriggerCreation::new(
                Alias::new("hold_claims"),
                TableName::from(Alias::new("pending_side_effects")),
                TriggerTiming::After,
                TriggerEvent::Update,
                Alias::new("hold_rows")
            )
            .rendered(),
            r#"CREATE TRIGGER "hold_claims" AFTER UPDATE ON "pending_side_effects" FOR EACH ROW EXECUTE FUNCTION "hold_rows"()"#
        );
    }

    #[test]
    fn the_removals_drop_only_what_exists() {
        assert_eq!(
            RowTriggerRemoval::new(Alias::new("hold_claims"), TableName::from(Alias::new("pending_side_effects"))).rendered(),
            r#"DROP TRIGGER IF EXISTS "hold_claims" ON "pending_side_effects""#
        );
        assert_eq!(
            TriggerFunctionRemoval::new(Alias::new("hold_rows")).rendered(),
            r#"DROP FUNCTION IF EXISTS "hold_rows"()"#
        );
    }
}
