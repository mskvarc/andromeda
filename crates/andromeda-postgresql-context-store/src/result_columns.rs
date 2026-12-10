//! A statement's result read by the order its statement selects its columns
//! in.
//!
//! The order of a statement's columns is fixed when the statement is built,
//! and every row of one result shares one description of them. A
//! [`ColumnContract`] states that order once, for the statement builder that
//! selects the columns and for the reader that decodes them, with the type the
//! reader decodes each column as. A [`ContractReader`] checks a result's names
//! and types against the contract when it reads the result's first row, and
//! reads every row of that result by position alone: no name is looked up and
//! no value's type is checked again.

use sea_query::Iden;
use sqlx::{
    Column,
    Decode,
    Postgres,
    Row,
    postgres::{PgColumn, PgRow, PgTypeInfo},
};
use std::{fmt::Debug, marker::PhantomData};
use thiserror::Error;

/// The columns a statement selects for one reader, in the order it selects
/// them, and the type the reader decodes each as.
///
/// Implemented through [`column_contract!`](crate::column_contract), which
/// declares each column's type once for the check and the read alike.
pub trait ColumnContract: Copy + Eq + Debug + 'static {
    /// The identifier a statement selects a column under.
    type Name: Iden;

    /// Every column, in select order.
    const ORDER: &'static [Self];

    /// The identifier the statement selects the column under.
    fn name(self) -> Self::Name;

    /// The column's place in [`ColumnContract::ORDER`].
    fn position(self) -> usize;

    /// Whether a result column of type `ty` decodes as the reader decodes
    /// this column.
    fn admits(self, ty: &PgTypeInfo) -> bool;
}

/// One column of a result, as the check reads it.
pub trait ResultColumn {
    /// The name the column carries in the result.
    fn result_name(&self) -> &str;

    /// The column's type.
    fn result_type(&self) -> &PgTypeInfo;
}

impl ResultColumn for PgColumn {
    fn result_name(&self) -> &str {
        Column::name(self)
    }

    fn result_type(&self) -> &PgTypeInfo {
        Column::type_info(self)
    }
}

/// A result whose columns disagree with the contract its reader decodes it
/// by: the statement and its reader do not agree.
#[derive(Debug, Error, PartialEq)]
pub enum ColumnDrift<C: ColumnContract> {
    /// The result holds no column where the contract places `expected`.
    #[error("the result holds no column {}", .expected.name().to_string())]
    Missing {
        /// The column the contract places there.
        expected: C,
    },
    /// Another column sits where the contract places `expected`.
    #[error("the result holds another column at position {position}, where {} belongs", .expected.name().to_string())]
    Misplaced {
        /// The position in the result, from 0.
        position: usize,
        /// The column the contract places there.
        expected: C,
    },
    /// The column `expected` is of a type its reader does not decode.
    #[error("the result's column {} is of type {found}, which its reader does not decode", .expected.name().to_string())]
    Mistyped {
        /// The column.
        expected: C,
        /// The column's type in the result.
        found: PgTypeInfo,
    },
}

/// Where the contract `C` starts among `columns`: at the column named as its
/// first, every one of its columns following in order, each of a type its
/// reader decodes. A contract of no columns starts at 0.
///
/// # Errors
///
/// Returns the [`ColumnDrift`] of the first column of `C` that `columns` does
/// not hold where `C` places it, or holds with a type its reader does not
/// decode.
pub fn contract_start<C: ColumnContract, R: ResultColumn>(columns: &[R]) -> Result<usize, ColumnDrift<C>> {
    let Some(first) = C::ORDER.first().copied() else {
        return Ok(0);
    };
    let start = columns
        .iter()
        .position(|column| column.result_name() == first.name().unquoted())
        .ok_or(ColumnDrift::Missing { expected: first })?;
    for (offset, expected) in C::ORDER.iter().copied().enumerate() {
        let position = start + offset;
        let column = columns.get(position).ok_or(ColumnDrift::Missing { expected })?;
        if column.result_name() != expected.name().unquoted() {
            return Err(ColumnDrift::Misplaced { position, expected });
        }
        if !expected.admits(column.result_type()) {
            return Err(ColumnDrift::Mistyped {
                expected,
                found: column.result_type().clone(),
            });
        }
    }
    Ok(start)
}

/// Reads the rows of a result by the contract `C`, its columns checked once.
///
/// A reader serves the rows of one result: one reader reads every row of one
/// streamed result, however the rows are grouped and dropped along the way,
/// and is made only where that result is owned. It knows the result's
/// description of its columns by their address, beside their count and the
/// names at the contract's first and last positions. A description that
/// reuses the address with another layout, the contract elsewhere among its
/// columns or another number of them, differs in one of those and is checked
/// again rather than read at the positions of the last.
#[derive(Debug)]
pub struct ContractReader<C> {
    /// The description last checked, which every row of one result shares.
    checked: Option<CheckedColumns>,
    /// The contract the rows are read by.
    contract: PhantomData<C>,
}

/// A result's description of its columns as a [`ContractReader`] checked it.
#[derive(Debug, Clone, Copy)]
struct CheckedColumns {
    /// The address of the description's columns.
    address: usize,
    /// How many columns the description holds.
    count: usize,
    /// The position the contract starts at among them.
    start: usize,
}

impl CheckedColumns {
    /// Whether `columns`, found at `address`, are laid out as the description
    /// this check read: at its address, as many columns, and the contract
    /// `C`'s first and last columns at the positions the check found them.
    fn lays_out<C: ColumnContract, R: ResultColumn>(self, address: usize, columns: &[R]) -> bool {
        self.address == address
            && self.count == columns.len()
            && [C::ORDER.first(), C::ORDER.last()].into_iter().flatten().all(|&column| {
                columns
                    .get(self.start + column.position())
                    .is_some_and(|found| found.result_name() == column.name().unquoted())
            })
    }
}

impl<C> ContractReader<C> {
    /// A reader of the rows of one result, which has checked no description
    /// yet. Made where the result is owned and dropped with it.
    pub(crate) const fn for_one_result() -> ContractReader<C> {
        ContractReader {
            checked: None,
            contract: PhantomData,
        }
    }
}

impl<C: ColumnContract> ContractReader<C> {
    /// The cells of `row`. Its columns are checked against `C` unless they are
    /// laid out as the columns this reader checked last, which every row of
    /// one result shares.
    ///
    /// # Errors
    ///
    /// Returns the [`ColumnDrift`] the check of `row`'s columns finds.
    pub fn cells<'r>(&mut self, row: &'r PgRow) -> Result<ContractCells<'r, C>, ColumnDrift<C>> {
        let start = self.start_among::<PgColumn>(row.columns())?;
        Ok(ContractCells {
            row,
            start,
            contract: PhantomData,
        })
    }

    /// Where `C` starts among `columns`: the position checked last when
    /// `columns` are laid out as the description checked last, and found by
    /// a check of `columns` otherwise.
    ///
    /// # Errors
    ///
    /// Returns the [`ColumnDrift`] the check of `columns` finds.
    fn start_among<R: ResultColumn>(&mut self, columns: &[R]) -> Result<usize, ColumnDrift<C>> {
        let address = columns.as_ptr().addr();
        match self.checked {
            Some(checked) if checked.lays_out::<C, R>(address, columns) => Ok(checked.start),
            Some(_) | None => {
                let start = contract_start::<C, R>(columns)?;
                self.checked = Some(CheckedColumns {
                    address,
                    count: columns.len(),
                    start,
                });
                Ok(start)
            }
        }
    }
}

/// The cells of one row, at the positions a [`ContractReader`] checked.
#[derive(Debug)]
pub struct ContractCells<'r, C> {
    /// The row.
    row: &'r PgRow,
    /// The position of the contract's first column in the row.
    start: usize,
    /// The contract the cells are read by.
    contract: PhantomData<C>,
}

impl<'r, C: ColumnContract> ContractCells<'r, C> {
    /// The value of `column`, decoded as `T` without a check of its type: the
    /// reader checked the column's type once, against the type
    /// [`column_contract!`](crate::column_contract) declares the column's
    /// getter with, and only those getters call this.
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error`] when the value does not decode as `T`.
    pub(crate) fn get<T: Decode<'r, Postgres>>(&self, column: C) -> Result<T, sqlx::Error> {
        self.row.try_get_unchecked(self.start + column.position())
    }
}

/// Implement [`ColumnContract`] for the fieldless enum `$contract` and declare
/// one getter per column on [`ContractCells`].
///
/// The columns are listed in select order, each as `Variant => getter: Type`:
/// `Type` is what the getter decodes the column as and what the check admits
/// the result's column against, so the check and the read cannot disagree,
/// and the check matches every variant, so a column without a type does not
/// compile. `$name` maps a column to the identifier it is selected under. A
/// column's position is its enum discriminant, so the list follows the enum's
/// declaration order.
#[macro_export]
macro_rules! column_contract {
    (
        $contract:ident named $name_type:ty, by $name:expr;
        $lifetime:lifetime {
            $( $(#[$doc:meta])* $variant:ident => $getter:ident: $decoded:ty ),+ $(,)?
        }
    ) => {
        const _: () = {
            use $crate::result_columns::{ColumnContract, ContractCells};
            use ::sqlx::postgres::PgTypeInfo;

            // The lifetime names the borrow a decoded type may hold, which the
            // check of its type does not depend on.
            impl<$lifetime> ColumnContract for $contract {
                type Name = $name_type;

                const ORDER: &'static [$contract] = &[$( $contract::$variant ),+];

                fn name(self) -> $name_type {
                    ($name)(self)
                }

                fn position(self) -> usize {
                    self as usize
                }

                fn admits(self, ty: &PgTypeInfo) -> bool {
                    match self {
                        $( $contract::$variant => <$decoded as ::sqlx::Type<::sqlx::Postgres>>::compatible(ty), )+
                    }
                }
            }

            impl<$lifetime> ContractCells<$lifetime, $contract> {
                $(
                    $(#[$doc])*
                    ///
                    /// # Errors
                    ///
                    /// Returns [`sqlx::Error`] when the value does not decode.
                    pub(crate) fn $getter(&self) -> Result<$decoded, ::sqlx::Error> {
                        self.get($contract::$variant)
                    }
                )+
            }
        };
    };
}

#[cfg(test)]
pub(crate) mod fixtures {
    use crate::result_columns::{ColumnContract, ResultColumn};
    use sea_query::Iden;
    use sqlx::{
        Postgres,
        Type,
        postgres::{PgTypeInfo, types::Oid},
    };
    use std::mem;

    /// A result column of a fixture: its name and type.
    pub(crate) struct Described(pub(crate) String, pub(crate) PgTypeInfo);

    impl ResultColumn for Described {
        fn result_name(&self) -> &str {
            &self.0
        }

        fn result_type(&self) -> &PgTypeInfo {
            &self.1
        }
    }

    /// The type PostgreSQL describes a column of the heads and rows a read
    /// selects with, by the name the statement selects it under, as the
    /// migrations declare it. A `text[]` is the driver's resolved type, which
    /// its check of a string array reads the kind of.
    pub(crate) fn schema_type(name: &str) -> PgTypeInfo {
        let oid = |oid: u32| PgTypeInfo::with_oid(Oid(oid));
        match name {
            "entity_key" | "entity_write_count" => oid(20),
            "ordinal" | "attribute_name_key" | "value_datatype_key" | "value_type_key" => oid(23),
            "attribute_kind" | "value_kind" | "unit_code_id" => oid(21),
            "entity_created_at" | "entity_modified_at" | "entity_expires_at" | "created_at" | "modified_at" | "value_date_time" | "observed_at"
            | "expires_at" => oid(1184),
            "id" | "dataset_key" | "value_language" | "value_string" | "value_uri" => oid(25),
            "entity_type_name_keys" | "object_type_keys" => oid(1007),
            "verbatim_scope_paths" => <Vec<String> as Type<Postgres>>::type_info(),
            "value_number" => oid(1700),
            "value_boolean" => oid(16),
            "value_geometry_members" | "value_object" => oid(3802),
            "value_geometry" => PgTypeInfo::with_name("geometry"),
            "sub_attributes" => PgTypeInfo::array_of("sub_attribute"),
            other => panic!("no schema type for the column {other}"),
        }
    }

    /// The names a statement selects the columns of `C` under, in order.
    pub(crate) fn contract_names<C: ColumnContract>() -> impl Iterator<Item = String> {
        C::ORDER.iter().map(|column| column.name().to_string())
    }

    /// The columns `names` name, in order, each of its schema type.
    pub(crate) fn described(names: impl IntoIterator<Item = String>) -> Vec<Described> {
        names
            .into_iter()
            .map(|name| {
                let schema = schema_type(&name);
                Described(name, schema)
            })
            .collect()
    }

    /// The names of the result columns of a rendered `SELECT`, in order: each
    /// selected expression's alias, or the column it reads.
    pub(crate) fn selected_names(sql: &str) -> Vec<String> {
        selected_items(sql).iter().map(|item| result_name(item)).collect()
    }

    /// The result columns of a rendered `SELECT`, in order, each of the type
    /// it is selected as: the type a typed null is cast to, or else the
    /// schema type of the column it reads.
    pub(crate) fn selected_columns(sql: &str) -> Vec<Described> {
        selected_items(sql)
            .iter()
            .map(|item| {
                let name = result_name(item);
                let selected = typed_null_type(item).unwrap_or_else(|| schema_type(&name));
                Described(name, selected)
            })
            .collect()
    }

    /// The expressions a rendered `SELECT` selects, in order, up to its own
    /// `FROM`, past the `FROM` of any subquery it selects.
    fn selected_items(sql: &str) -> Vec<String> {
        let list = sql.strip_prefix("SELECT ").expect("a SELECT");
        let mut items = Vec::new();
        let (mut depth, mut item) = (0_usize, String::new());
        for (at, character) in list.char_indices() {
            if depth == 0 && list[at..].starts_with(" FROM ") {
                break;
            }
            match character {
                '(' => {
                    depth += 1;
                    item.push(character);
                }
                ')' => {
                    depth -= 1;
                    item.push(character);
                }
                ',' if depth == 0 => {
                    items.push(mem::take(&mut item));
                }
                other => item.push(other),
            }
        }
        items.push(item);
        items
    }

    /// The type the typed null `NULL::<type> AS "<name>"` is cast to, `None`
    /// for any other expression.
    fn typed_null_type(item: &str) -> Option<PgTypeInfo> {
        let cast = item.trim().strip_prefix("NULL::")?;
        let token = cast.split_whitespace().next()?;
        Some(match token {
            "timestamptz" => PgTypeInfo::with_oid(Oid(1184)),
            other => panic!("no fixture type for a null cast to {other}"),
        })
    }

    /// The name one selected expression carries in the result.
    fn result_name(item: &str) -> String {
        let named = item.rsplit(" AS ").next().unwrap_or(item);
        named.rsplit('.').next().unwrap_or(named).trim().trim_matches('"').to_owned()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::read::row_columns::{RowColumn, RowKey},
        result_columns::{
            ColumnContract,
            ColumnDrift,
            ContractReader,
            contract_start,
            fixtures::{Described, contract_names, described},
        },
    };
    use andromeda_postgresql_context_query::entity_head::EntityHead;
    use pretty_assertions::assert_eq;
    use sqlx::postgres::{PgTypeInfo, types::Oid};
    use strum::EnumCount;

    /// The columns of `rows_of`: the Entity's key, then the row columns.
    fn page_rows() -> Vec<Described> {
        described(contract_names::<RowKey>().chain(contract_names::<RowColumn>()))
    }

    #[test]
    fn a_contract_after_other_columns_starts_at_its_first_column() {
        let columns = page_rows();
        assert_eq!(contract_start::<RowKey, _>(&columns), Ok(0));
        assert_eq!(contract_start::<RowColumn, _>(&columns), Ok(1));
    }

    #[test]
    fn two_swapped_columns_are_refused() {
        let mut columns = page_rows();
        columns.swap(2, 3);
        assert_eq!(
            contract_start::<RowColumn, _>(&columns),
            Err(ColumnDrift::Misplaced {
                position: 2,
                expected: RowColumn::CreatedAt
            })
        );
    }

    #[test]
    fn a_result_ending_before_the_contract_does_is_refused() {
        let mut columns = page_rows();
        columns.pop();
        assert_eq!(
            contract_start::<RowColumn, _>(&columns),
            Err(ColumnDrift::Missing { expected: RowColumn::ValueUri })
        );
    }

    #[test]
    fn a_result_without_the_first_column_is_refused() {
        let mut columns = page_rows();
        columns.remove(1);
        assert_eq!(
            contract_start::<RowColumn, _>(&columns),
            Err(ColumnDrift::Missing { expected: RowColumn::Ordinal })
        );
    }

    #[test]
    fn a_column_of_another_type_is_refused() {
        let mut columns = page_rows();
        let kind = columns.iter().position(|column| column.0 == "attribute_kind").expect("the kind column");
        columns[kind].1 = PgTypeInfo::with_oid(Oid(23));
        assert_eq!(
            contract_start::<RowColumn, _>(&columns),
            Err(ColumnDrift::Mistyped {
                expected: RowColumn::AttributeKind,
                found: PgTypeInfo::with_oid(Oid(23))
            })
        );
    }

    #[test]
    fn a_head_column_of_another_type_is_refused() {
        let mut columns = described(contract_names::<EntityHead>());
        let write_count = columns
            .iter()
            .position(|column| column.0 == "entity_write_count")
            .expect("the write count column");
        columns[write_count].1 = PgTypeInfo::with_oid(Oid(23));
        assert_eq!(
            contract_start::<EntityHead, _>(&columns),
            Err(ColumnDrift::Mistyped {
                expected: EntityHead::WriteCount,
                found: PgTypeInfo::with_oid(Oid(23))
            })
        );
    }

    #[test]
    fn a_reader_reads_the_rows_of_one_description_at_the_start_it_checked() {
        let columns = page_rows();
        let mut reader = ContractReader::<RowColumn>::for_one_result();
        assert_eq!(reader.start_among(&columns), Ok(1));
        assert_eq!(reader.start_among(&columns), Ok(1));
    }

    #[test]
    fn a_reused_address_with_the_contract_at_other_positions_is_checked_again() {
        let mut columns = page_rows();
        let mut reader = ContractReader::<RowColumn>::for_one_result();
        assert_eq!(reader.start_among(&columns), Ok(1));
        let address = columns.as_ptr();
        columns.rotate_left(1);
        assert_eq!(columns.as_ptr(), address);
        assert_eq!(reader.start_among(&columns), Ok(0));
    }

    /// The contract's ends keep their names and positions, so only the count
    /// tells the descriptions apart, and the check then finds the swap.
    #[test]
    fn a_reused_address_with_another_column_count_is_checked_again() {
        let mut columns = page_rows();
        columns.reserve(1);
        let mut reader = ContractReader::<RowColumn>::for_one_result();
        assert_eq!(reader.start_among(&columns), Ok(1));
        let address = columns.as_ptr();
        columns.swap(2, 3);
        columns.push(Described("extra".to_owned(), PgTypeInfo::with_oid(Oid(25))));
        assert_eq!(columns.as_ptr(), address);
        assert_eq!(
            reader.start_among(&columns),
            Err(ColumnDrift::Misplaced {
                position: 2,
                expected: RowColumn::CreatedAt
            })
        );
    }

    /// A column's position is where the contract lists it, and the contract
    /// lists every column once.
    #[test]
    fn every_contract_column_sits_at_its_position() {
        fn positions<C: ColumnContract>(count: usize) {
            assert_eq!(C::ORDER.len(), count);
            for (index, column) in C::ORDER.iter().enumerate() {
                assert_eq!(column.position(), index, "{column:?}");
            }
        }
        positions::<RowColumn>(RowColumn::COUNT);
        positions::<RowKey>(RowKey::COUNT);
        positions::<EntityHead>(EntityHead::ALL.len());
    }

    /// The head contract reads the members in the order every head statement
    /// projects them.
    #[test]
    fn the_head_contract_is_the_order_heads_are_projected_in() {
        assert_eq!(<EntityHead as ColumnContract>::ORDER, EntityHead::ALL.as_slice());
    }
}
