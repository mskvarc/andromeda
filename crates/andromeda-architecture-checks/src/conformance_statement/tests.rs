use crate::{
    conformance_statement::{PRO_FORMA, STATEMENT, statement_violations},
    suite_test::{Running, SuiteTest, test_id::SuiteTestId},
};
use pretty_assertions::assert_eq;
use toml_edit::DocumentMut;

const PUBLISHED: &str = r#"
[pro_forma]
document = "ETSI TS 104 187"
version = "V1.1.1 (2026-10)"

[[group]]
id = "A.5.1"
title = "Features"

[[group]]
id = "A.5.2"
title = "API Operation"

[[table]]
id = "A.5.1.1"
group = "A.5.1"
title = "Architecture"
items = [
    { n = 1, feature = "Centralized architecture", clauses = "4.3.2", mnemonic = "CENTRALIZED" },
    { n = 2, feature = "JSON-LD merge patch behaviour", clauses = "5.5.8", mnemonic = "JSONLD_MERGE_PATCH", marks = ["R1"] },
]

[[table]]
id = "A.5.2.22"
group = "A.5.2"
title = "Temporal Entity by id"
items = [{ n = 1, feature = "/temporal/entities/{entityId}", subfeature = "DELETE", clauses = "5.6.16; 6.19.3.2", published_clauses = "5.6.16; 6.18.3.2", mnemonic = "TemEntDel", marks = ["C2"] }]

[[correction]]
id = "C1"
kind = "correction"
title = "Version of the reference specification"
applies_to = "A.3"
published = "[1] ETSI GS CIM 009 (V1.6.1)"
handling = "Every answer is given against ETSI GS CIM 009 V1.9.1."
reason = "The Clauses column follows the numbering of V1.9.1."

[[correction]]
id = "C2"
kind = "correction"
title = "HTTP clause of Delete Temporal Evolution of an Entity"
applies_to = "A.5.2.22/1, Clauses column"
reason = "Clause 6.18 is the resource temporal/entities/."

[[correction]]
id = "R1"
kind = "remark"
title = "Description of A.5.1.1/2"
applies_to = "A.5.1.1/2"
observation = "The item reads JSON-LD merge patch behaviour, but clause 5.5.8 is Partial Update Patch Behaviour."
handling = "The item is answered for clause 5.5.8, as cited."
"#;

const ANSWERED: &str = r#"
[statement]
answered_against = "ETSI GS CIM 009 V1.9.1"

[identification.iut]
name = "Andromeda"

[identification.contact]
name = "Contact"
email = "contact@example.org"

[global]
all_mandatory_implemented = "Yes"

[answers."A.5.1.1/1"] # Centralized architecture
support = "Y"
evidence = ["n_ent_cre_0001", "e019_01_06_01"]

[answers."A.5.1.1/2"] # JSON-LD merge patch behaviour
support = "Y"
evidence = ["n_att_upd_0001"]

[answers."A.5.2.22/1"] # /temporal/entities/{entityId} DELETE
support = "N"
evidence = ["n_tmp_del_0001"]
notes = "Andromeda keeps the temporal evolution of an entity it deletes."
"#;

const SUITE: [&str; 4] = [
    "n_ent_cre_0001_a_minimal_entity_is_created_and_reads_back",
    "e019_01_06_01_query_with_full_scope",
    "n_att_upd_0001_a_patched_attribute_reads_back",
    "n_tmp_del_0001_deleting_the_temporal_evolution_is_refused",
];

fn suite_test(name: &str, running: Running) -> SuiteTest {
    SuiteTest {
        id: SuiteTestId::of_test_name(name).unwrap(),
        path: "tools/andromeda-test-suite/tests/ngsi_ld/a.rs".to_owned(),
        line: 1,
        name: name.to_owned(),
        running,
    }
}

fn suite() -> Vec<SuiteTest> {
    SUITE.iter().map(|name| suite_test(name, Running::Runs)).collect()
}

fn check(pro_forma: &str, statement: &str, tests: &[SuiteTest]) -> Vec<String> {
    statement_violations(&pro_forma.parse::<DocumentMut>().unwrap(), &statement.parse::<DocumentMut>().unwrap(), tests)
}

fn edited(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "the fixture holds {from} once");
    text.replacen(from, to, 1)
}

fn statement_edited(from: &str, to: &str) -> Vec<String> {
    check(PUBLISHED, &edited(ANSWERED, from, to), &suite())
}

fn pro_forma_edited(from: &str, to: &str) -> Vec<String> {
    check(&edited(PUBLISHED, from, to), ANSWERED, &suite())
}

fn in_pro_forma(violation: &str) -> String {
    format!("{PRO_FORMA}: {violation}")
}

fn in_statement(violation: &str) -> String {
    format!("{STATEMENT}: {violation}")
}

#[test]
fn a_statement_answering_every_item_with_tests_the_suite_runs_passes() {
    assert_eq!(check(PUBLISHED, ANSWERED, &suite()), Vec::<String>::new());
}

#[test]
fn an_item_out_of_published_order_is_refused_and_its_answer_names_no_item() {
    assert_eq!(
        pro_forma_edited("{ n = 2, feature", "{ n = 3, feature"),
        [
            in_pro_forma("A.5.1.1/3: items are numbered 1, 2, 3 in published order"),
            in_statement("A.5.1.1/2: answers an item the pro forma does not have"),
            in_statement("A.5.1.1/3: the item has no answer"),
        ]
    );
}

#[test]
fn an_item_without_an_answer_is_refused() {
    assert_eq!(
        statement_edited(
            "[answers.\"A.5.1.1/1\"] # Centralized architecture\nsupport = \"Y\"\nevidence = [\"n_ent_cre_0001\", \"e019_01_06_01\"]\n",
            ""
        ),
        [in_statement("A.5.1.1/1: the item has no answer")]
    );
}

#[test]
fn an_answer_for_an_item_the_pro_forma_does_not_have_is_refused() {
    let statement = format!("{ANSWERED}\n[answers.\"A.5.1.1/3\"] # Federated architecture\nsupport = \"Y\"\nevidence = [\"n_ent_cre_0001\"]\n");
    assert_eq!(
        check(PUBLISHED, &statement, &suite()),
        [in_statement("A.5.1.1/3: answers an item the pro forma does not have")]
    );
}

#[test]
fn a_support_other_than_y_or_n_is_refused() {
    assert_eq!(
        statement_edited(
            "support = \"Y\"\nevidence = [\"n_att_upd_0001\"]",
            "support = \"O\"\nevidence = [\"n_att_upd_0001\"]"
        ),
        [in_statement("A.5.1.1/2: support is neither Y nor N")]
    );
}

#[test]
fn an_answer_holding_a_key_the_template_does_not_read_is_refused() {
    assert_eq!(
        statement_edited("evidence = [\"n_att_upd_0001\"]", "evidence = [\"n_att_upd_0001\"]\nnote = \"Misspelt.\""),
        [in_statement("A.5.1.1/2: holds a key other than support, evidence, notes")]
    );
}

#[test]
fn a_mark_naming_no_correction_or_remark_is_refused() {
    assert_eq!(
        pro_forma_edited("marks = [\"R1\"]", "marks = [\"R9\"]"),
        [in_pro_forma("A.5.1.1/2: marks R9, which is no correction or remark")]
    );
}

#[test]
fn a_subfeature_that_is_no_http_method_is_refused() {
    let pro_forma = edited(PUBLISHED, "subfeature = \"DELETE\"", "subfeature = \"HEAD\"");
    let statement = edited(ANSWERED, "{entityId} DELETE", "{entityId} HEAD");
    assert_eq!(
        check(&pro_forma, &statement, &suite()),
        [in_pro_forma("A.5.2.22/1: the subfeature is no HTTP method")]
    );
}

#[test]
fn a_table_naming_a_group_the_pro_forma_does_not_list_is_refused() {
    assert_eq!(
        pro_forma_edited("group = \"A.5.1\"", "group = \"A.5.3\""),
        [in_pro_forma("A.5.1.1: names the group A.5.3, which the pro forma does not list")]
    );
}

#[test]
fn an_item_a_correction_marks_without_its_published_clauses_is_refused() {
    assert_eq!(
        pro_forma_edited("published_clauses = \"5.6.16; 6.18.3.2\", ", ""),
        [in_pro_forma(
            "A.5.2.22/1: a correction marks the item, which keeps the published Clauses in published_clauses"
        )]
    );
}

#[test]
fn published_clauses_on_an_item_no_correction_marks_are_refused() {
    assert_eq!(
        pro_forma_edited("clauses = \"4.3.2\",", "clauses = \"4.3.2\", published_clauses = \"4.3.1\","),
        [in_pro_forma("A.5.1.1/1: gives published_clauses, which only an item a correction marks keeps")]
    );
}

#[test]
fn published_clauses_that_repeat_the_clauses_are_refused() {
    assert_eq!(
        pro_forma_edited("published_clauses = \"5.6.16; 6.18.3.2\"", "published_clauses = \"5.6.16; 6.19.3.2\""),
        [in_pro_forma("A.5.2.22/1: published_clauses repeats clauses")]
    );
}

#[test]
fn an_answer_citing_no_test_is_refused() {
    assert_eq!(
        statement_edited("evidence = [\"n_att_upd_0001\"]", "evidence = []"),
        [in_statement("A.5.1.1/2: evidence names 0 tests, not one to three")]
    );
}

#[test]
fn an_answer_citing_more_than_three_tests_is_refused() {
    assert_eq!(
        statement_edited(
            "evidence = [\"n_att_upd_0001\"]",
            "evidence = [\"n_att_upd_0001\", \"n_ent_cre_0001\", \"e019_01_06_01\", \"n_tmp_del_0001\"]"
        ),
        [in_statement("A.5.1.1/2: evidence names 4 tests, not one to three")]
    );
}

#[test]
fn an_answer_citing_a_test_twice_is_refused() {
    assert_eq!(
        statement_edited("evidence = [\"n_att_upd_0001\"]", "evidence = [\"n_att_upd_0001\", \"n_att_upd_0001\"]"),
        [in_statement("A.5.1.1/2: evidence names n_att_upd_0001 twice")]
    );
}

#[test]
fn an_evidence_entry_that_is_a_test_name_or_no_text_is_refused() {
    assert_eq!(
        statement_edited(
            "evidence = [\"n_att_upd_0001\"]",
            "evidence = [\"n_att_upd_0001_a_patched_attribute_reads_back\", 1]"
        ),
        [
            in_statement("A.5.1.1/2: evidence entry \"n_att_upd_0001_a_patched_attribute_reads_back\" is no test id such as n_ent_cre_0001"),
            in_statement("A.5.1.1/2: evidence entry 1 is no test id such as n_ent_cre_0001"),
        ]
    );
}

#[test]
fn an_item_answered_n_without_a_note_is_refused() {
    assert_eq!(
        statement_edited("notes = \"Andromeda keeps the temporal evolution of an entity it deletes.\"\n", ""),
        [in_statement("A.5.2.22/1: an item answered N gives no note saying why")]
    );
}

#[test]
fn a_remark_giving_published_text_is_refused() {
    assert_eq!(
        pro_forma_edited("kind = \"remark\"", "kind = \"remark\"\npublished = \"JSON-LD merge patch behaviour\""),
        [in_pro_forma("R1: a remark gives an observation and a handling, and no published text")]
    );
}

#[test]
fn a_correction_both_recording_a_handling_and_correcting_items_is_refused() {
    assert_eq!(
        pro_forma_edited(
            "applies_to = \"A.5.2.22/1, Clauses column\"",
            "applies_to = \"A.5.2.22/1, Clauses column\"\nobservation = \"Clause 6.18 is another resource.\"\nhandling = \"The clause is corrected.\""
        ),
        [in_pro_forma(
            "C2: a correction either records a handling, beside the published text or an observation, or corrects the Clauses of the items that mark it"
        )]
    );
}

#[test]
fn a_correction_neither_recording_a_handling_nor_correcting_items_is_refused() {
    assert_eq!(
        pro_forma_edited("handling = \"Every answer is given against ETSI GS CIM 009 V1.9.1.\"\n", ""),
        [in_pro_forma(
            "C1: a correction either records a handling, beside the published text or an observation, or corrects the Clauses of the items that mark it"
        )]
    );
}

#[test]
fn a_correction_without_a_reason_is_refused() {
    assert_eq!(
        pro_forma_edited("reason = \"Clause 6.18 is the resource temporal/entities/.\"\n", ""),
        [in_pro_forma("C2: a correction gives its reason")]
    );
}

#[test]
fn a_finding_of_neither_kind_is_refused() {
    assert_eq!(
        pro_forma_edited("id = \"C1\"\nkind = \"correction\"", "id = \"C1\"\nkind = \"erratum\""),
        [in_pro_forma("C1: kind is neither correction nor remark")]
    );
}

#[test]
fn an_a4_answer_other_than_yes_or_no_is_refused() {
    assert_eq!(
        statement_edited("all_mandatory_implemented = \"Yes\"", "all_mandatory_implemented = \"Mostly\""),
        [in_statement("A.4: all_mandatory_implemented is neither Yes nor No")]
    );
}

#[test]
fn an_empty_identification_field_is_refused_by_its_path() {
    assert_eq!(
        statement_edited("name = \"Contact\"", "name = \"\""),
        [in_statement("identification.contact.name: is not filled in")]
    );
}

#[test]
fn an_answer_whose_header_names_another_item_is_refused() {
    assert_eq!(
        statement_edited("# Centralized architecture", "# Distributed architecture"),
        [in_statement(
            "A.5.1.1/1: the header names the item Distributed architecture, which the pro forma names Centralized architecture"
        )]
    );
}

#[test]
fn an_answer_whose_header_names_no_item_is_refused() {
    assert_eq!(
        statement_edited(" # JSON-LD merge patch behaviour", ""),
        [in_statement(
            "A.5.1.1/2: the header does not name the item, JSON-LD merge patch behaviour, in a comment after it"
        )]
    );
}

#[test]
fn an_answer_citing_a_test_the_suite_does_not_have_is_refused_naming_the_item_and_the_id() {
    let tests = suite().into_iter().filter(|test| test.id.as_str() != "n_att_upd_0001").collect::<Vec<_>>();
    assert_eq!(
        check(PUBLISHED, ANSWERED, &tests),
        [in_statement("A.5.1.1/2: cites n_att_upd_0001, which names no test of the suite")]
    );
}

#[test]
fn an_answer_citing_an_ignored_test_is_refused_naming_the_item_and_the_id() {
    let tests = suite()
        .into_iter()
        .map(|test| {
            if test.id.as_str() == "n_att_upd_0001" {
                SuiteTest {
                    running: Running::Ignored,
                    ..test
                }
            } else {
                test
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        check(PUBLISHED, ANSWERED, &tests),
        [in_statement("A.5.1.1/2: cites n_att_upd_0001, which names an ignored test")]
    );
}

#[test]
fn a_test_renamed_in_its_descriptive_part_alone_keeps_its_citations() {
    let tests = suite()
        .into_iter()
        .map(|test| {
            if test.id.as_str() == "n_att_upd_0001" {
                suite_test("n_att_upd_0001_an_attribute_patched_in_place_reads_back", Running::Runs)
            } else {
                test
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(check(PUBLISHED, ANSWERED, &tests), Vec::<String>::new());
}
