//! Pins the digests a map-creating request is fingerprinted by, and the bytes they are taken over.

use crate::fingerprint::{FingerprintedRequest, fingerprint_of, purge_fingerprint_of};
use andromeda_ngsi_ld_query::{
    entity_selection::EntitySelection,
    namespace_expander::EXAMPLE_NAMESPACE,
    projection::attrs_selection::{AttrsAdmission, expand_attrs_admitted},
};
use andromeda_ngsi_ld_request::{
    entity::GetEntityParams,
    follow_up_inputs::{ContextReference, FollowUpInputs},
    query::entity::parameters::EntityQueryParameters,
};
use pretty_assertions::assert_eq;
use sha2::{Digest, Sha256};
use std::fmt::Write;

const CONTEXT: &str = r#"["https://example.org/context.jsonld","https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"]"#;

/// The record of the query identity of an empty selection, identifiers excepted.
const EMPTY_IDENTITY: &[u8] = br#"{"entities":{"excepted":[]},"attrs":[],"q":null,"geo":null,"scope_q":null,"csf":null,"members":"unconditional"}"#;

/// The record of the inputs of a retrieval carrying none.
const EMPTY_RETRIEVAL_INPUTS: &[u8] = br#"{"context":"[\"https://example.org/context.jsonld\",\"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld\"]","lang":null,"dataset_id":[],"expand_values":[],"json_keys":[],"pick":[],"omit":[],"join":null,"join_level":null,"contained_by":[],"split_entities":null,"geometry_property":null,"ordering":null,"last_n":null}"#;

fn hex(digest: &[u8; 32]) -> String {
    digest.iter().fold(String::new(), |mut spelled, byte| {
        write!(spelled, "{byte:02x}").expect("a string takes the digits");
        spelled
    })
}

#[test]
fn golden_request_fingerprint_of_a_query_with_an_empty_selection() {
    let params = serde_urlencoded::from_str::<EntityQueryParameters>("").expect("a valid test fixture");
    let selection = EntitySelection::default();
    let inputs = FollowUpInputs::of_entity_query(&params, ContextReference::new(CONTEXT));
    let fingerprint = fingerprint_of(FingerprintedRequest::QueryEntities {
        selection: &selection,
        csf: None,
        inputs: &inputs,
    })
    .expect("a fingerprint");
    assert_eq!(fingerprint.query().digest(), &<[u8; 32]>::from(Sha256::digest(EMPTY_IDENTITY)));
    assert_eq!(
        [hex(fingerprint.query().digest()), hex(fingerprint.inputs())],
        [
            "a9da393faa01d0bdce27496fb49938b87ae6816fb94c419db7da7dc132c66804",
            "6a704af784657bbfa9ac37bfc9735e2211b66309b648f449a5e1e22c71cbf11e"
        ]
    );
    let purge = purge_fingerprint_of(&selection, None).expect("a fingerprint");
    assert_eq!(purge.digest(), fingerprint.query().digest());
}

#[tokio::test]
async fn golden_request_fingerprint_of_a_retrieval_with_attributes() {
    let params = serde_urlencoded::from_str::<GetEntityParams>("").expect("a valid test fixture");
    let attrs = expand_attrs_admitted(
        &["speed".parse().expect("an attribute name")],
        AttrsAdmission::AttributeNamesOnly,
        &EXAMPLE_NAMESPACE,
    )
    .await
    .expect("attrs expand");
    let inputs = FollowUpInputs::of_entity_retrieval(&params, ContextReference::new(CONTEXT));
    let fingerprint = fingerprint_of(FingerprintedRequest::RetrieveEntity {
        entity_type: None,
        attrs: &attrs,
        inputs: &inputs,
    })
    .expect("a fingerprint");
    assert_eq!(fingerprint.inputs(), &<[u8; 32]>::from(Sha256::digest(EMPTY_RETRIEVAL_INPUTS)));
    assert_eq!(
        fingerprint.query().digest(),
        &<[u8; 32]>::from(Sha256::digest(
            br#"{"entities":{"excepted":[]},"attrs":["https://example.com/speed"],"q":null,"geo":null,"scope_q":null,"csf":null,"members":"unconditional"}"#
        ))
    );
    assert_eq!(
        [hex(fingerprint.query().digest()), hex(fingerprint.inputs())],
        [
            "f1627766027959bdb863cafb82f4ccdd92235e8bc042f0c21aba4c1b4ad69306",
            "86878a62c77da957df3410e604a55aa08603dbb9e4aef16cde39ac2003257d75"
        ]
    );
}
