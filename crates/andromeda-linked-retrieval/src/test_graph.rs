//! A representation and a source over plain test nodes, shared by the
//! traversal, encounter and plan tests.

use crate::{
    candidate::LinkedCandidate,
    edge::{DeclaredTypes, LinkedEdge},
    graph::LinkedGraph,
    held::HeldIdentifiers,
    keyword::Keyword,
    representation::LinkedRepresentation,
    source::{LevelRead, LinkedSource, RemoteReach, RemoteRead},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::attribute::one_or_many::OneOrMany;
use andromeda_ngsi_ld_query::projection::{attribute_iri_index::AttributeIriIndex, expanded_projection_term::ExpandedProjectionTerm};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailureKind;
use enumset::EnumSet;
use indexmap::IndexMap;
use iri_rs::IriBuf;
use std::{
    collections::{HashMap, HashSet},
    future::{Future, ready},
    mem::take,
    num::{NonZeroU32, NonZeroUsize},
    sync::{
        Mutex,
        MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::sleep;

/// The identifier `urn:ngsi-ld:T:<raw>`.
pub(crate) fn id(raw: &str) -> Identifier {
    format!("urn:ngsi-ld:T:{raw}").parse().expect("valid URI")
}

/// An attribute name.
pub(crate) fn name(raw: &str) -> AttributeName {
    raw.parse().expect("valid attribute name")
}

/// One Relationship of a test node.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    /// The attribute naming the target.
    pub(crate) attribute: AttributeName,
    /// The target.
    pub(crate) target: Identifier,
    /// The `objectType` of the Relationship.
    pub(crate) declared: DeclaredTypes,
}

/// One test entity.
#[derive(Debug, Clone)]
pub(crate) struct Node {
    /// Its identifier.
    pub(crate) id: Identifier,
    /// The Relationships its spelling shows.
    pub(crate) links: Vec<Link>,
    /// Its other attribute keys.
    pub(crate) properties: Vec<AttributeName>,
    /// Relationships only the level read reports, as a narrowed spelling hides
    /// them.
    pub(crate) hidden: Vec<Link>,
}

/// A node named `raw` whose Relationships are `(attribute, target)` pairs.
pub(crate) fn node(raw: &str, links: &[(&str, &str)]) -> Node {
    Node {
        id: id(raw),
        links: links
            .iter()
            .map(|(attribute, target)| Link {
                attribute: name(attribute),
                target: id(target),
                declared: DeclaredTypes::default(),
            })
            .collect(),
        properties: Vec::new(),
        hidden: Vec::new(),
    }
}

impl Node {
    /// The node with every Relationship annotated with an `objectType`.
    pub(crate) fn annotated(self) -> Node {
        self.declaring("Thing")
    }

    /// The node with every Relationship annotated with the `objectType` `declared`.
    pub(crate) fn declaring(mut self, declared: &str) -> Node {
        for link in &mut self.links {
            link.declared = DeclaredTypes::of(Some(&OneOrMany::One(declared.parse().expect("valid term"))));
        }
        self
    }

    /// The node carrying `properties` beside its Relationships.
    pub(crate) fn with_properties(mut self, properties: &[&str]) -> Node {
        self.properties = properties.iter().map(|property| name(property)).collect();
        self
    }

    /// The node showing no Relationship, while its level read reports them.
    pub(crate) fn hiding_its_links(mut self) -> Node {
        self.hidden = take(&mut self.links);
        self
    }

    /// The edges `links` name from this node.
    fn edges_of<'l>(&self, links: impl Iterator<Item = &'l Link>) -> impl Iterator<Item = LinkedEdge> {
        links.map(|link| LinkedEdge {
            from: self.id.clone(),
            attribute: link.attribute.clone(),
            target: link.target.clone(),
            declared: link.declared.clone(),
        })
    }
}

/// The representation of test nodes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Nodes;

impl LinkedRepresentation for Nodes {
    type Node = Node;

    fn identifier(node: &Node) -> Option<Identifier> {
        Some(node.id.clone())
    }

    fn edges(node: &Node, out: &mut Vec<LinkedEdge>) {
        out.extend(node.edges_of(node.links.iter()));
    }

    fn attribute_keys(node: &Node) -> impl Iterator<Item = &str> {
        node.links
            .iter()
            .map(|link| link.attribute.as_str())
            .chain(node.properties.iter().map(AttributeName::as_str))
    }

    fn keyword_members(_node: &Node) -> EnumSet<Keyword> {
        Keyword::Id | Keyword::Type
    }
}

/// What the remainder of the system answers for one identifier.
#[derive(Debug, Clone)]
pub(crate) enum RemoteAnswer {
    /// These nodes.
    Nodes(Vec<Node>),
    /// It cannot be reached.
    Unreachable,
}

/// One call the traversal made into the test source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Call {
    /// A local read of these identifiers.
    Read(Vec<Identifier>),
    /// A remote fetch.
    Fetch {
        /// The identifier fetched.
        id: Identifier,
        /// The depth asked for.
        depth: u32,
        /// The identifiers passed on as held.
        held: Vec<Identifier>,
    },
}

/// A source over fixed local and remote nodes that records every call.
#[derive(Debug)]
pub(crate) struct FakeSource {
    /// The nodes the local store holds.
    local: HashMap<Identifier, Node>,
    /// What the remainder of the system answers.
    remote: HashMap<Identifier, RemoteAnswer>,
    /// How long the holder of an identifier takes to answer; one not listed
    /// answers at once.
    delays: HashMap<Identifier, Duration>,
    /// How many fetches the source carries at once, `None` when the remainder
    /// is not consulted.
    limit: Option<NonZeroUsize>,
    /// How far a remote holder resolves.
    reach: RemoteReach,
    /// Every call made.
    calls: Mutex<Vec<Call>>,
    /// How many fetches are running.
    running: AtomicUsize,
    /// The most fetches that ran at once.
    peak: AtomicUsize,
}

/// How many fetches a federated test source carries at once unless a test
/// limits it, the default of `federation.forwarding.max_concurrent`.
const UNLIMITED_FETCHES: NonZeroUsize = NonZeroUsize::MIN.saturating_add(15);

impl FakeSource {
    /// A source holding `local` and consulting nothing else.
    pub(crate) fn local(local: impl IntoIterator<Item = Node>) -> FakeSource {
        FakeSource {
            local: local.into_iter().map(|node| (node.id.clone(), node)).collect(),
            remote: HashMap::new(),
            delays: HashMap::new(),
            limit: None,
            reach: RemoteReach::Subgraph,
            calls: Mutex::new(Vec::new()),
            running: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }

    /// The source, consulting a remainder that answers `remote`.
    pub(crate) fn federated(mut self, remote: impl IntoIterator<Item = (&'static str, RemoteAnswer)>) -> FakeSource {
        self.remote = remote.into_iter().map(|(raw, answer)| (id(raw), answer)).collect();
        self.limit = Some(UNLIMITED_FETCHES);
        self
    }

    /// The source, holding a remainder it never consults.
    pub(crate) const fn without_federation(mut self) -> FakeSource {
        self.limit = None;
        self
    }

    /// The source, carrying at most `limit` fetches at once.
    pub(crate) fn limited_to(mut self, limit: usize) -> FakeSource {
        self.limit = Some(NonZeroUsize::new(limit).expect("a positive limit"));
        self
    }

    /// The source, the holders of the listed identifiers answering after the
    /// listed number of milliseconds.
    pub(crate) fn answering_after(mut self, delays: impl IntoIterator<Item = (&'static str, u64)>) -> FakeSource {
        self.delays = delays.into_iter().map(|(raw, millis)| (id(raw), Duration::from_millis(millis))).collect();
        self
    }

    /// The source, its remote holders answering for one entity only.
    pub(crate) const fn single_entity_holders(mut self) -> FakeSource {
        self.reach = RemoteReach::SingleEntity;
        self
    }

    /// Every call made so far.
    pub(crate) fn calls(&self) -> MutexGuard<'_, Vec<Call>> {
        self.calls.lock().expect("the call log is never poisoned")
    }

    /// The remote fetches made so far.
    pub(crate) fn fetches(&self) -> Vec<Call> {
        self.calls().iter().filter(|call| matches!(call, Call::Fetch { .. })).cloned().collect()
    }

    /// The most fetches that ran at once.
    pub(crate) fn peak_fetches(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }
}

impl LinkedSource for FakeSource {
    type Representation = Nodes;
    type Error = LinkedResolutionFailureKind;

    fn read_level(&self, candidates: &[LinkedCandidate]) -> impl Future<Output = Result<LevelRead<Node>, LinkedResolutionFailureKind>> + Send {
        self.calls().push(Call::Read(candidates.iter().map(|candidate| candidate.id.clone()).collect()));
        let mut read = LevelRead {
            nodes: IndexMap::new(),
            edges: Vec::new(),
        };
        for candidate in candidates {
            if let Some(node) = self.local.get(&candidate.id) {
                read.edges.extend(node.edges_of(node.links.iter().chain(node.hidden.iter())));
                read.nodes.insert(node.id.clone(), node.clone());
            }
        }
        ready(Ok(read))
    }

    fn fetch_remote(&self, candidate: &LinkedCandidate, depth: NonZeroU32, held: HeldIdentifiers<'_>) -> impl Future<Output = RemoteRead<Node>> + Send {
        self.calls().push(Call::Fetch {
            id: candidate.id.clone(),
            depth: depth.get(),
            held: held.identifiers().cloned().collect(),
        });
        let read = match self.remote.get(&candidate.id) {
            Some(RemoteAnswer::Nodes(nodes)) => {
                let mut edges = Vec::new();
                for node in nodes {
                    Nodes::edges(node, &mut edges);
                }
                RemoteRead {
                    nodes: nodes.clone(),
                    edges,
                    failures: Vec::new(),
                }
            }
            Some(RemoteAnswer::Unreachable) => RemoteRead::unreachable(&candidate.id, &"the holder cannot be reached"),
            None => RemoteRead::nothing(),
        };
        let delay = self.delays.get(&candidate.id).copied();
        let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(running, Ordering::SeqCst);
        async move {
            if let Some(delay) = delay {
                sleep(delay).await;
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            read
        }
    }

    fn remote_fetch_limit(&self) -> Option<NonZeroUsize> {
        self.limit
    }

    fn remote_reach(&self, _candidate: &LinkedCandidate) -> impl Future<Output = RemoteReach> + Send {
        ready(self.reach)
    }
}

/// The graph a traversal of `depth` hops from `roots` would have built over
/// `nodes`, every node resolved.
pub(crate) fn graph(roots: &[Node], nodes: Vec<Node>, depth: u32) -> LinkedGraph<Node> {
    let mut edges = Vec::new();
    for entity in roots.iter().chain(nodes.iter()) {
        Nodes::edges(entity, &mut edges);
    }
    LinkedGraph {
        roots: roots.iter().map(|root| root.id.clone()).collect(),
        nodes: nodes.into_iter().map(|node| (node.id.clone(), node)).collect(),
        held_elsewhere: HashSet::new(),
        edges,
        failures: Vec::new(),
        depth: NonZeroU32::new(depth).expect("a positive depth"),
    }
}

/// The index mapping every key to `https://example.com/<key>`.
pub(crate) fn index(keys: &[&str]) -> AttributeIriIndex {
    let mut index = AttributeIriIndex::new();
    for key in keys {
        index.insert(name(key), iri(key));
    }
    index
}

/// `https://example.com/<key>`.
pub(crate) fn iri(key: &str) -> IriBuf {
    IriBuf::new(format!("https://example.com/{key}")).expect("valid IRI")
}

/// The projection term naming `key`, nesting `linked`.
pub(crate) fn term(key: &str, linked: Vec<ExpandedProjectionTerm>) -> ExpandedProjectionTerm {
    ExpandedProjectionTerm::Attribute { iri: iri(key), linked }
}
