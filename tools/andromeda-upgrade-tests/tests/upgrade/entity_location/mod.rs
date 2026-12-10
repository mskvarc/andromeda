//! The location row when a tenant of a sealed release upgrades: the upgrade
//! moves the hoisted default `location` of the live branch and of each
//! Snapshot's out of the search row into a row of its own, and moves the
//! written geometry of the hoisted instance row into the column of that row
//! no index names.

mod location_rows;
