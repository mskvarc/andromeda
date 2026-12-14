//! The values every sealed release held under the kind and in the spelling
//! the `valueType` gave them, which the upgrade moves to the kind and the
//! spelling the literal's own datatype gives them (clause 4.5.2, RDF 1.1
//! Concepts section 3.3).

mod current_rows;
mod held_columns;
mod history_rows;
mod queued_rows;
mod tree_rows;
