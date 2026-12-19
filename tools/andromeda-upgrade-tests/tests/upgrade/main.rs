//! Upgrade rehearsals of a tenant of a sealed release.
//!
//! Each test builds a database at the schema a sealed release left, writes
//! the rows that release stored, applies the migrations this build embeds on
//! top, and reads the result back. A rehearsal of a migration no sealed
//! release holds runs from every sealed release. The expected behaviour is the
//! one the documentation and the migrations' own headers state.

#[cfg(test)]
mod carrier_census;
#[cfg(test)]
mod encoded_geometry;
#[cfg(test)]
mod entity_location;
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
mod literal_datatype;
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
mod stored_durations;
#[cfg(test)]
mod stream_buckets;
#[cfg(test)]
mod sub_attribute_rekey;
#[cfg(test)]
mod subscription;
#[cfg(test)]
mod tenancy;
#[cfg(test)]
mod typed_value_index;
#[cfg(test)]
mod value_object_index;
