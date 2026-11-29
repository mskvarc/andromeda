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
