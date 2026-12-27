//! The outbound HTTP client every broker-initiated request goes out on.
//!
//! A subscription endpoint and a registration endpoint are both supplied by a
//! client, so an unguarded broker is an SSRF proxy for anything its network
//! reaches. This crate owns the whole defence: which addresses count as private
//! or reserved ([`address_class`]), which addresses an operator allows or denies
//! on top of that ([`address_policy`]), the connect-time resolver that vets every
//! address `reqwest` connects to ([`resolver`]), the pre-send guard that also
//! covers IP-literal URLs the resolver never sees ([`endpoint_guard`]), the
//! client builders that disable redirects for an endpoint, since a redirect
//! would walk a request past a guard that only vets the original URL, and that
//! keep a client whose policy refuses any address off every proxy, since a
//! proxy resolves the host the resolver has to see ([`client`]), and the
//! redirect policy that vets every hop of a client that follows them
//! ([`redirect_policy`]). A request of a safe method whose connection closed
//! before any answer began is sent once more ([`safe_resend`]). A body is read
//! no further than the broker holds of one ([`response_body`]), and the bodies
//! held at once share one budget ([`response_budget`]).
//!
//! Every HTTP request the broker binary sends goes out on a client built here,
//! the `health` command's probe over the local socket included, so each of them
//! names the broker with the same `User-Agent` ([`user_agent`]).

pub mod address_class;
pub mod address_policy;
pub mod client;
pub mod endpoint_guard;
pub mod endpoint_refusal;
pub mod redirect_policy;
pub mod resolver;
pub mod response_body;
pub mod response_budget;
pub mod safe_resend;
pub mod user_agent;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: ["andromeda-configuration"],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: ["bytes", "reqwest", "tokio"],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
