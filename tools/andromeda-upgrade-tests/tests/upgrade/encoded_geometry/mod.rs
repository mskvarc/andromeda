//! The `GeoProperty` values written as JSON strings (clause 4.7.2) that every
//! sealed release stored as text under the string kind, which the upgrade
//! rewrites as the geometries they encode, each held as a write of the same
//! geometry holds it.

mod converted;
mod current_sub_attributes;
mod history_sub_attributes;
mod hoisted_location;
mod kept_members;
mod queued_strings;
mod reach_parity;
mod rectangle;
mod side_effects;
mod snapshot_branches;
mod string_free_database;
mod top_level_rows;
mod written;
