//! Upgrade rehearsals of a v1.0.0 tenant.
//!
//! Each test builds a database at the schema v1.0.0 sealed, writes the rows
//! that release stored, applies the migrations this build embeds on top, and
//! reads the result back. The expected behaviour is the one the
//! documentation and the migrations' own headers state.

#[cfg(test)]
mod carrier_census;
#[cfg(test)]
mod entity_map;
#[cfg(test)]
mod extension;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod history_index;
#[cfg(test)]
mod hoisted_instance;
#[cfg(test)]
mod lockstep;
#[cfg(test)]
mod query_name;
#[cfg(test)]
mod registration;
#[cfg(test)]
mod scope_query;
#[cfg(test)]
mod seal;
#[cfg(test)]
mod sub_attribute_rekey;
#[cfg(test)]
mod subscription;
#[cfg(test)]
mod tenancy;
#[cfg(test)]
mod typed_value_index;
