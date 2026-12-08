//! The `User-Agent` the broker names itself with on every request it sends.
//!
//! RFC 9110 section 10.1.5: a user agent SHOULD send a `User-Agent` field in
//! each request unless specifically configured not to. The broker is the user
//! agent of every request it makes, whether it notifies, forwards to a Context
//! Source, retrieves a remote `@context` or probes its own readiness, and the
//! value is fixed: no configuration key changes or removes it.

use headers::UserAgent;

/// `andromeda/<version>`, the version spelled as `andromeda -V` prints it.
///
/// Every workspace package inherits the workspace version, so the version this
/// crate compiles with is the release the binary reports. The initialiser is
/// evaluated as the crate compiles: a value that is not a legal field value
/// fails the build.
pub static BROKER_USER_AGENT: UserAgent = UserAgent::from_static(concat!("andromeda/", env!("CARGO_PKG_VERSION")));

#[cfg(test)]
mod tests {
    use crate::user_agent::BROKER_USER_AGENT;

    #[test]
    fn the_broker_names_itself_andromeda_at_the_workspace_version() {
        pretty_assertions::assert_eq!(BROKER_USER_AGENT.as_str(), format!("andromeda/{}", env!("CARGO_PKG_VERSION")));
    }
}
