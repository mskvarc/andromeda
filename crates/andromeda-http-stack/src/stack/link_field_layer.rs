//! The layout of a response's link-values over `Link` field lines.

use andromeda_configuration::schema::link_field_layout::LinkFieldLayout;
use andromeda_http_headers::link::field_layout::apply_link_field_layout;
use andromeda_http_middleware::exchange_hook::ExchangeHook;
use axum::http::{Request, Response};

/// Lays out the link-values of every response over `Link` field lines as
/// configured.
///
/// Applied to the assembled response, so the `@context` link and the
/// pagination links each handler writes are laid out once, whichever handler
/// wrote them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ResponseLinkLayout(
    /// The layout every response's links take.
    pub(crate) LinkFieldLayout,
);

impl ExchangeHook for ResponseLinkLayout {
    type Carried = LinkFieldLayout;

    fn on_request<B>(&self, _request: &mut Request<B>) -> LinkFieldLayout {
        self.0
    }

    fn on_response<B>(carried: LinkFieldLayout, response: &mut Response<B>) {
        apply_link_field_layout(carried, response.headers_mut());
    }
}
