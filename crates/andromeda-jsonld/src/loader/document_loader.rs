//! The loader as the JSON-LD processor reaches it: every context a document
//! names resolves through the loader's pipeline into a remote document based on
//! the URL it was finally read from.

use crate::loader::{error::LoaderError, http::HttpContextLoader};
use iri_rs::{Iri, IriBuf};
use jsonld::{LoadError, Loader, RemoteDocument};

impl Loader for HttpContextLoader {
    type Error = LoaderError;

    async fn load(&self, url: Iri<&str>) -> Result<RemoteDocument<IriBuf>, LoadError<Self::Error>> {
        let url_iri = IriBuf::from(url);
        let loaded = self.load_entry(&url_iri).await.map_err(|error| {
            LoadError::new(url_iri.clone(), (*error).clone()) // clone: the cache keeps the shared error for every other waiter, so this one is copied out
        })?;
        // The document's base is the URL it was finally read from, after
        // redirects and an alternate hop; a copy held without one is based on
        // the URL the request named.
        let base = loaded.document_url(&url_iri).clone(); // clone: the remote document owns its URL
        Ok(loaded.document.remote_document(base))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        engine::processor::JsonLdEngine,
        loader::test_origin::{TestOrigin, ok, redirect},
    };
    use jsonld::Loader;

    /// The remote document handed to the processor is based on the URL it was
    /// finally read from, the `documentUrl` JSON-LD 1.1 API section 4.1.2 step
    /// 5.2.6 processes a remote context against.
    #[tokio::test]
    async fn the_processor_is_handed_a_redirected_document_under_its_final_url() {
        let origin = TestOrigin::start().await;
        origin.stage("/moved.jsonld", redirect("/contexts/v2/wrapper.jsonld")).await;
        origin
            .stage(
                "/contexts/v2/wrapper.jsonld",
                ok("application/ld+json", r#"{"@context": ["terms.jsonld"]}"#, &[]),
            )
            .await;
        let engine = JsonLdEngine::builder().allow_remote(true).build().expect("engine builds");

        let loaded = engine
            .loader()
            .load(origin.url("/moved.jsonld").as_ref())
            .await
            .expect("the redirect is followed");

        pretty_assertions::assert_eq!(loaded.url(), Some(&origin.url("/contexts/v2/wrapper.jsonld")));
    }
}
