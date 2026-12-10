//! The location row when a tenant of a sealed release upgrades: the upgrade
//! moves the hoisted default `location` of the live branch and of each
//! Snapshot's out of the search row into a row of its own, and leaves the
//! hoisted instance row holding no geometry of its own.

mod location_rows;
