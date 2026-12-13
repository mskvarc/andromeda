//! The engine a `[jsonld]` table describes.

use crate::{
    context_cache::ContextCache,
    engine::{builder::JsonLdEngineBuilder, processor::JsonLdEngine},
    error::JsonLdError,
    hosted_context_recognizer::HostedContextRecognizer,
    loader::cache_lifetime::CacheLifetime,
};
use andromeda_configuration::schema::jsonld::JsonLdConfig;
use andromeda_outbound_http::address_policy::AddressPolicy;
use std::sync::Arc;

/// Build the engine `config` describes for the tenant whose stored
/// `@context`s `hosted` recognises, holding those contexts and the ones it
/// caches in `l2_cache`.
///
/// # Errors
///
/// Returns whatever [`JsonLdEngineBuilder::build`] returns: an embedded
/// context that will not parse, a preloaded file that cannot be read or
/// parsed, or an HTTP client that cannot be built.
pub fn build_engine(
    config: &JsonLdConfig,
    l2_cache: Arc<impl ContextCache + 'static>,
    hosted: Arc<dyn HostedContextRecognizer>,
) -> Result<JsonLdEngine, JsonLdError> {
    configured_builder(config, hosted).with_l2_cache(l2_cache).build()
}

/// Build the engine `config` describes for a tenant that holds no stored and
/// no cached `@context`, such as one not provisioned yet.
///
/// It answers every context admission as the engine [`build_engine`] builds
/// for such a tenant would: a reference `hosted` recognises as the tenant's
/// own is resolved as the URL it is, since there is no store to hold it, and
/// it keeps no hit counter, since there is no store to flush hits into.
///
/// # Errors
///
/// As [`build_engine`].
pub fn build_unstored_engine(config: &JsonLdConfig, hosted: Arc<dyn HostedContextRecognizer>) -> Result<JsonLdEngine, JsonLdError> {
    configured_builder(config, hosted).build()
}

/// The builder of every engine `config` describes, short of the durable cache
/// a tenant's own engine reads its stored contexts from.
fn configured_builder(config: &JsonLdConfig, hosted: Arc<dyn HostedContextRecognizer>) -> JsonLdEngineBuilder {
    let builder = JsonLdEngineBuilder::new()
        .allow_remote(config.fetch.is_enabled())
        .timeout(config.fetch.timeout.duration())
        .max_redirects(config.fetch.max_redirects)
        .addresses(AddressPolicy::new(
            config.fetch.private_addresses,
            config.fetch.allowed_addresses.clone(), // clone: the configuration keeps its lists
            config.fetch.denied_addresses.clone(),  // clone: the configuration keeps its lists
        ))
        .cache_capacity(config.cache.max_entries.get())
        .cache_ttl(CacheLifetime::from(config.cache.default_lifetime))
        .hosted_context_revalidation(CacheLifetime::from(config.cache.hosted_revalidation_interval))
        .max_context_bytes(config.fetch.max_size.as_u64())
        .hosted_contexts(hosted);
    if config.preloaded_contexts.is_empty() {
        return builder;
    }
    // clone: the configuration is borrowed and stays valid; the engine owns its preload table.
    let preloaded = config
        .preloaded_contexts
        .iter()
        .map(|context| (context.url.clone(), context.path.clone()))
        .collect();
    builder.preload_contexts(preloaded)
}

#[cfg(test)]
mod tests {
    use crate::{
        configured_engine::{build_engine, build_unstored_engine},
        hosted_context_recognizer::NoHostedContexts,
        loader::replaceable_row::ReplaceableRow,
    };
    use andromeda_configuration::schema::jsonld::JsonLdConfig;
    use sonic_rs::json;
    use std::sync::Arc;

    /// Clause 5.13.3.5 counts hits against the durable cache a tenant's
    /// stored contexts live in, so an engine built with no such cache counts
    /// none, and the one built with it does.
    #[test]
    fn the_unstored_engine_keeps_no_hit_counter_and_the_stored_one_does() {
        let config = JsonLdConfig::default();
        let unstored = build_unstored_engine(&config, Arc::new(NoHostedContexts)).expect("the default configuration builds");
        assert!(unstored.hit_counter().is_none(), "there is no store to flush hits into");
        let stored = build_engine(&config, Arc::new(ReplaceableRow::new(&json!({}))), Arc::new(NoHostedContexts)).expect("the default configuration builds");
        assert!(stored.hit_counter().is_some(), "the durable cache counts hits");
    }
}
