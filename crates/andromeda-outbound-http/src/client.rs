//! The builders every outbound HTTP client is built from.
//!
//! Every client starts from one base: the broker's `User-Agent` as a default
//! field and field names written in title case. `reqwest` fills a default field
//! only into a request that leaves it unset, so a request naming its own
//! `User-Agent` (a `receiverInfo` or `contextSourceInfo` entry) carries that
//! one alone.

use crate::{
    address_policy::AddressPolicy,
    endpoint_guard::PrivateIpGuard,
    redirect_policy::vetted_redirects,
    resolver::PrivateIpResolver,
    user_agent::BROKER_USER_AGENT,
};
use headers::HeaderMapExt;
use reqwest::{ClientBuilder, header::HeaderMap, redirect::Policy};
use std::{path::Path, time::Duration};

/// Default time an idle pooled connection is kept for reuse.
///
/// Shorter than the keep-alive timeout of common receivers (five seconds for
/// Node.js), so the broker retires an idle connection before the peer closes
/// it. A POST written onto a connection the peer has already abandoned fails
/// without a response and is not resent, since a POST is not idempotent;
/// retiring the connection first avoids that failure instead of retrying into a
/// possible duplicate.
pub const DEFAULT_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(4);

/// How an outbound client behaves, from which both the client and the pre-send
/// guard are built so the two cannot disagree.
#[derive(Debug, Clone)]
pub struct OutboundHttpPolicy {
    /// The longest a whole request may take, unless the request sets its own.
    pub timeout: Duration,
    /// How long an idle pooled connection is kept for reuse.
    pub pool_idle_timeout: Duration,
    /// Which resolved addresses a request may be made to.
    pub addresses: AddressPolicy,
}

impl OutboundHttpPolicy {
    /// A client builder with the policy applied, for the caller to add its own
    /// settings to before building.
    ///
    /// Redirects are never followed: a public endpoint answering
    /// `302 Location: http://169.254.169.254/` would otherwise walk the request
    /// past the guard, which only vets the original URL. The connect-time
    /// resolver vets the addresses the client actually connects to, closing the
    /// DNS-rebinding window between the pre-send guard's resolution and
    /// `reqwest`'s own.
    pub fn client_builder(&self) -> ClientBuilder {
        self.builder_with(Policy::none())
    }

    /// A client builder with the policy applied that follows at most
    /// `max_redirects` redirects, for a request whose target is a document
    /// rather than an endpoint, such as a remote `@context`.
    ///
    /// Each hop is vetted before it is followed: an IP-literal target by the
    /// redirect policy, a domain by the connect-time resolver. The pre-send
    /// guard still has to vet the first URL.
    pub fn redirecting_client_builder(&self, max_redirects: usize) -> ClientBuilder {
        self.builder_with(vetted_redirects(self.addresses.clone(), max_redirects))
    }

    /// The builder both client kinds share, with `redirect` deciding what a
    /// redirect does.
    ///
    /// A policy that refuses any address takes the client off every proxy, the
    /// one the `HTTP_PROXY`, `HTTPS_PROXY` or `ALL_PROXY` variable names
    /// included. A proxy resolves the target's host itself, so through one the
    /// connect-time resolver would vet only the proxy's address, and a redirect
    /// to a host name would reach whatever the proxy resolves it to. An open
    /// policy judges no address, so its client keeps the proxy the environment
    /// names.
    fn builder_with(&self, redirect: Policy) -> ClientBuilder {
        let builder = base_builder()
            .timeout(self.timeout)
            .pool_idle_timeout(self.pool_idle_timeout)
            .redirect(redirect)
            .dns_resolver(PrivateIpResolver::new(self.addresses.clone()));
        if self.addresses.is_open() { builder } else { builder.no_proxy() }
    }

    /// The pre-send guard matching this policy.
    #[must_use]
    pub fn guard(&self) -> PrivateIpGuard {
        PrivateIpGuard::new(self.addresses.clone())
    }
}

/// A client builder whose every connection goes to the local socket at
/// `socket`, a socket file on Unix and a named pipe on Windows, for the caller
/// to add its own settings to before building.
///
/// The connection never reaches the network and no name is resolved, so no
/// address policy applies; the request URL supplies only the `Host` field and
/// the target. Redirects are never followed.
pub fn local_socket_client_builder(socket: &Path) -> ClientBuilder {
    over_local_socket(base_builder().redirect(Policy::none()), socket)
}

/// `builder` with its connections taken over the Unix domain socket `socket`.
#[cfg(unix)]
fn over_local_socket(builder: ClientBuilder, socket: &Path) -> ClientBuilder {
    builder.unix_socket(socket)
}

/// `builder` with its connections taken over the named pipe `socket`.
#[cfg(windows)]
fn over_local_socket(builder: ClientBuilder, socket: &Path) -> ClientBuilder {
    builder.windows_named_pipe(socket)
}

/// The builder every outbound client starts from.
fn base_builder() -> ClientBuilder {
    let mut identity = HeaderMap::new();
    identity.typed_insert(BROKER_USER_AGENT.clone());
    ClientBuilder::new().default_headers(identity).http1_title_case_headers()
}

#[cfg(test)]
mod tests {
    use crate::{
        address_policy::AddressPolicy,
        client::{DEFAULT_POOL_IDLE_TIMEOUT, OutboundHttpPolicy},
        endpoint_refusal::EndpointRefusal,
        user_agent::BROKER_USER_AGENT,
    };
    use andromeda_configuration::{address_rule::AddressRule, schema::private_addresses::PrivateAddresses};
    use reqwest::header::USER_AGENT;
    use std::{
        net::{IpAddr, Ipv4Addr, SocketAddr},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        task::JoinHandle,
    };

    /// An origin that answers its connections in turn with `answers`, one
    /// answer per connection, each built from the origin's own address.
    async fn origin(answers: Vec<fn(SocketAddr) -> String>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        tokio::spawn(async move {
            for answer in answers {
                let Ok((mut stream, _peer)) = listener.accept().await else {
                    return;
                };
                let mut buffer = [0_u8; 1024];
                let _read = stream.read(&mut buffer).await;
                let _written = stream.write_all(answer(address).as_bytes()).await;
            }
        });
        address
    }

    /// An origin that answers one connection with `200 OK` and hands back the
    /// header section of the request it received.
    async fn recording_origin() -> (SocketAddr, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        let head = tokio::spawn(async move {
            let (mut stream, _peer) = listener.accept().await.expect("a connection");
            let mut received = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !received.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).await.expect("a readable request");
                assert!(read > 0, "the request ends inside its header section");
                received.extend_from_slice(&buffer[..read]);
            }
            let _written = stream.write_all(found(address).as_bytes()).await;
            String::from_utf8(received).expect("a UTF-8 header section")
        });
        (address, head)
    }

    /// The value of every `User-Agent` field in a request's header section.
    fn user_agents(head: &str) -> Vec<&str> {
        head.split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .filter(|(name, _value)| name.eq_ignore_ascii_case("user-agent"))
            .map(|(_name, value)| value.trim())
            .collect()
    }

    fn redirect_to(location: &str) -> String {
        format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    fn redirect_to_itself(address: SocketAddr) -> String {
        redirect_to(&format!("http://{address}/next"))
    }

    fn found(_address: SocketAddr) -> String {
        "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
    }

    fn policy(addresses: AddressPolicy) -> OutboundHttpPolicy {
        OutboundHttpPolicy {
            timeout: Duration::from_secs(5),
            pool_idle_timeout: DEFAULT_POOL_IDLE_TIMEOUT,
            addresses,
        }
    }

    /// Private addresses refused, with only the origin's own loopback address
    /// exempt.
    fn refusing_all_but_the_origin() -> AddressPolicy {
        let origin: AddressRule = "127.0.0.1".parse().expect("a well-formed rule");
        AddressPolicy::new(PrivateAddresses::Refused, vec![origin], Vec::new())
    }

    #[tokio::test]
    async fn every_network_client_kind_sends_the_broker_user_agent_once() {
        let admitting = policy(AddressPolicy::default());
        for builder in [admitting.client_builder(), admitting.redirecting_client_builder(5)] {
            let (address, head) = recording_origin().await;
            let client = builder.build().expect("a buildable client");

            client.get(format!("http://{address}/")).send().await.expect("an answer");

            let head = head.await.expect("the origin records the request");
            pretty_assertions::assert_eq!(user_agents(&head), [BROKER_USER_AGENT.as_str()]);
        }
    }

    #[tokio::test]
    async fn a_request_naming_its_own_user_agent_carries_that_one_alone() {
        let (address, head) = recording_origin().await;
        let client = policy(AddressPolicy::default()).client_builder().build().expect("a buildable client");

        client
            .get(format!("http://{address}/"))
            .header(USER_AGENT, "receiver-chosen/1")
            .send()
            .await
            .expect("an answer");

        let head = head.await.expect("the origin records the request");
        pretty_assertions::assert_eq!(user_agents(&head), ["receiver-chosen/1"]);
    }

    #[tokio::test]
    async fn a_redirect_is_returned_not_followed() {
        let address = origin(vec![|_| redirect_to("http://127.0.0.1:1/")]).await;
        let client = policy(AddressPolicy::default()).client_builder().build().expect("a buildable client");

        let response = client.get(format!("http://{address}/")).send().await.expect("the 302 itself is an answer");

        pretty_assertions::assert_eq!(response.status().as_u16(), 302);
    }

    #[tokio::test]
    async fn a_redirecting_client_follows_a_redirect_to_an_admitted_target() {
        let address = origin(vec![redirect_to_itself, found]).await;
        let client = policy(refusing_all_but_the_origin())
            .redirecting_client_builder(5)
            .build()
            .expect("a buildable client");

        let response = client.get(format!("http://{address}/")).send().await.expect("the redirect is followed");

        pretty_assertions::assert_eq!(response.status().as_u16(), 200);
        pretty_assertions::assert_eq!(response.url().path(), "/next");
    }

    #[tokio::test]
    async fn a_redirecting_client_refuses_a_redirect_to_an_ip_literal_the_policy_refuses() {
        let address = origin(vec![|_| redirect_to("http://127.0.0.2:1/")]).await;
        let client = policy(refusing_all_but_the_origin())
            .redirecting_client_builder(5)
            .build()
            .expect("a buildable client");

        let error = client.get(format!("http://{address}/")).send().await.expect_err("the hop is refused");

        let refused = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
        assert!(
            matches!(EndpointRefusal::find_in(&error), Some(EndpointRefusal::Blocked { ip }) if *ip == refused),
            "{error:?}"
        );
    }

    /// `localhost` resolves to loopback in either family, and the policy
    /// exempts neither loopback address for a domain hop: only the literal
    /// first URL, which the redirect policy never sees, reaches the origin.
    #[tokio::test]
    async fn a_redirecting_client_refuses_a_redirect_to_a_domain_resolving_where_the_policy_refuses() {
        let address = origin(vec![|address| redirect_to(&format!("http://localhost:{}/", address.port()))]).await;
        let refusing = AddressPolicy::new(PrivateAddresses::Refused, Vec::new(), Vec::new());
        let client = policy(refusing).redirecting_client_builder(5).build().expect("a buildable client");

        let error = client.get(format!("http://{address}/")).send().await.expect_err("the hop is refused");

        assert!(matches!(EndpointRefusal::find_in(&error), Some(EndpointRefusal::Blocked { .. })), "{error:?}");
    }

    #[tokio::test]
    async fn a_redirecting_client_follows_exactly_its_limit_of_redirects() {
        let address = origin(vec![redirect_to_itself, redirect_to_itself, found]).await;
        let client = policy(AddressPolicy::default())
            .redirecting_client_builder(2)
            .build()
            .expect("a buildable client");

        let response = client.get(format!("http://{address}/")).send().await.expect("two redirects are followed");

        pretty_assertions::assert_eq!(response.status().as_u16(), 200);
    }

    #[tokio::test]
    async fn a_redirecting_client_fails_a_chain_past_its_limit_without_a_refusal() {
        let address = origin(vec![redirect_to_itself, redirect_to_itself, found]).await;
        let client = policy(AddressPolicy::default())
            .redirecting_client_builder(1)
            .build()
            .expect("a buildable client");

        let error = client
            .get(format!("http://{address}/"))
            .send()
            .await
            .expect_err("the second redirect is past the limit");

        assert!(error.is_redirect(), "{error:?}");
        assert!(EndpointRefusal::find_in(&error).is_none(), "{error:?}");
    }
}
