//! Comparing a clause 4.9 Query Term against a structured target value.
//!
//! # What is stored here
//!
//! A stored instance keeps one typed field per scalar kind,
//! and every attribute family whose value is not a single scalar lands in
//! `value_object` as the JSON the write path derived from the expanded
//! document:
//!
//! | Family (clause 5.2.4) | `value_object` |
//! |---|---|
//! | `LanguageProperty` | the expanded `languageMap`, `[{"@language": "en", "@value": "red"}, …]` |
//! | `ListProperty` | the `valueList`, `[{"@value": 1}, {"@value": 2}, …]` |
//! | `ListRelationship` | the `objectList`, `["urn:ngsi-ld:Part:1", …]` |
//! | Relationship holding more than one object | the objects, `["urn:ngsi-ld:Part:1", …]` |
//! | `VocabProperty` carrying more than one term | the expanded `vocab`, `["http://example.org/Male", …]` |
//! | a Property whose value is an array or an object | the value itself |
//!
//! Clause 4.9 names each of those as a target value in its own right, as in "a value
//! from any of the key-value pairs held within the languageMap", "the valueList
//! array associated to such a `ListProperty`", "the array of objects associated
//! to such `ListRelationship`", so a Query Term compared only against the scalar
//! columns would match none of them.
//!
//! # How the comparison is expressed
//!
//! JSONB containment, `@>`, is the clause 4.9 rule "Is included in the target
//! value, if the latter is an array", and PostgreSQL treats a bare scalar as
//! contained in an array, so one operator serves both the elements that are
//! value nodes and the elements that are plain URIs. Two element shapes are
//! probed: the bare element a `objectList`, a `vocab` list or an array
//! Property value carries, and the `{"@value": …}` node a `languageMap` or a
//! `valueList` carries. A target language is no structured target here:
//! containment compares `@language` byte for byte, while RFC 5646 section
//! 2.1.1 compares tags case-insensitively, so a language-selected path is
//! decided over the map's entries instead.
//!
//! Containment compares JSON types, and clause 4.9 compares data types: "If
//! there is no equality between the target value data type and the Query Term
//! value data type, then it shall be considered as not matching", and, under
//! `unequal`, "considered unequal". A member's data type is its declared
//! datatype, the `valueType` of a Property or a `ListProperty` before the
//! member's own `@type`, so a JSON string may be a number, a Boolean or a time
//! value. A `JsonProperty` holds one JSON literal, which equals no scalar
//! operand, so it carries none. A number or a
//! Boolean operand is therefore probed as its JSON value and as each JSON
//! string a member declared as one is committed in (its canonical lexical
//! forms), and a String operand as its text; [`some_member_equals`] then
//! reads the members of each candidate under their declarations and decides
//! it. Every probe stays a containment test the GIN index on `value_object`
//! answers.
//!
//! Each probe is written as JSON text, every string in it escaped, and bound
//! as `jsonb` ([`jsonb_text`]), which a custom plan folds into a constant; a
//! generic plan casts it for each row the probe tests, as it would build the
//! probe with `jsonb_build_array`.
//!
//! A `DateTime`, `Date` or `Time` operand matches only a member declared as
//! a value of its form. A declared member is committed in its one served
//! spelling, so the operand is contained once: as a value node carrying the
//! form's `@type`, which decides it, or as the plain text when the instance's
//! `valueType` names the form (annex C.6). A JSON literal member holding that
//! text is contained alike, and no `valueType` declares the opaque JSON it
//! holds (clause 4.5.24.2), so the members of a candidate of the plain shape
//! are read under their declarations.

use crate::q_predicate::declared_member::some_member_equals;
use andromeda_json_literal::json_text::quoted;
use andromeda_ngsi_ld_lexicon::{
    datatype::declared_value::NumberSpelling,
    time::{
        date::NgsiLdDate,
        rendering::{instant_text, time_of_day_text},
        value::TimeValueForm,
    },
};
use andromeda_ngsi_ld_number::declared_number::DeclaredNumber;
use andromeda_ngsi_ld_query::filter::reading::{family_reading::hop_families, operand::Operand, target_kind::TargetKind};
use andromeda_ngsi_ld_vocabulary::keyword;
use andromeda_postgresql_schema::name_dictionary::EntityTypeNames;
use andromeda_postgresql_seaquery::{jsonb::jsonb_text, literal::int_literal, pg_operator::PgBinaryOperator, spliced_case::spliced_case};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, attribute_kind_code::stored_attribute_kind};
use sea_query::{CaseStatement, Condition, Expr as SeaExpr, ExprTrait, Query, QueryStatementBuilder, SimpleExpr};

/// Whether the structured value in `column` carries `operand` as its clause 4.9
/// target value, `value_type` being the instance's `valueType` key.
///
/// This is the `equal` operator over a structured target with no target
/// language: the Query Term value "is identical or equivalent to the target
/// value" or "is included in the target value, if the latter is an array". With
/// no target language specified, a `LanguageProperty`'s target value is "a
/// value from any of the key-value pairs held within the languageMap"; a
/// `ListProperty`'s is its whole `valueList`; a `ListRelationship`'s is its
/// whole `objectList`.
///
/// `family` is the instance's attribute family code. A `JsonProperty` is no
/// structured target: its value is one JSON literal, an object or an array of
/// objects, which equals no scalar operand, and a member it holds under
/// `@value` is JSON, no value node. Only a Property's and a `ListProperty`'s
/// `valueType` declares their members (clause 4.5.2).
#[must_use]
pub fn carries_operand(column: &SimpleExpr, value_type: &SimpleExpr, family: &SimpleExpr, operand: &Operand) -> Condition {
    structured(column, value_type, family, operand, Members::Read)
}

/// The containment tests of [`carries_operand`] alone, the members of a
/// candidate left unread: every row `carries_operand` keeps passes them, so
/// the rows they keep bound its rows from above.
#[must_use]
pub fn contains_operand(column: &SimpleExpr, value_type: &SimpleExpr, family: &SimpleExpr, operand: &Operand) -> Condition {
    structured(column, value_type, family, operand, Members::Unread)
}

/// Whether a structured-target test reads the members a containment test
/// offers under their declarations.
#[derive(Clone, Copy)]
enum Members {
    /// Read, so the test decides the term.
    Read,
    /// Left unread, so the test keeps every row the containment tests offer.
    Unread,
}

/// [`carries_operand`], its members read as `members` says.
fn structured(column: &SimpleExpr, value_type: &SimpleExpr, family: &SimpleExpr, operand: &Operand, members: Members) -> Condition {
    let declaring = declaring_value_type(value_type, family);
    Condition::all()
        // clone: sea-query owns every operand, and one column is read by several tests
        .add(family.clone().ne(int_literal(i64::from(AttributeKind::JsonProperty.code()))))
        .add(carried(column, &declaring, family, operand, members))
}

/// The `valueType` key that declares the members of the instance of the
/// attribute family `family`: its own `value_type` for a Property or a
/// `ListProperty`, NULL for every other family.
fn declaring_value_type(value_type: &SimpleExpr, family: &SimpleExpr) -> SimpleExpr {
    let declaring = [AttributeKind::Property, AttributeKind::ListProperty].map(|kind| int_literal(i64::from(kind.code())));
    // clone: sea-query owns every operand, and one column is read by several tests
    spliced_case(CaseStatement::new().case(family.clone().is_in(declaring), value_type.clone()))
}

/// [`carries_operand`] once the instance's family holds a structured target,
/// `value_type` being the `valueType` key that declares its members, read as
/// `members` says.
fn carried(column: &SimpleExpr, value_type: &SimpleExpr, family: &SimpleExpr, operand: &Operand, members: Members) -> Condition {
    match member_text(operand) {
        MemberText::Read { values } => {
            let candidate = values.iter().fold(Condition::any(), |candidate, value| {
                candidate.add(contains(column, bare_element(value))).add(contains(column, value_element(value)))
            });
            let read = match members {
                Members::Read => Condition::all().add(candidate).add(some_member_equals(column, value_type, operand)),
                Members::Unread => candidate,
            };
            match operand {
                Operand::Uri(uri) => Condition::any()
                    .add(read)
                    .add(listed_object(column, family, uri.against(TargetKind::RelationshipObject))),
                Operand::Number(_) | Operand::Text(_) | Operand::Boolean(_) | Operand::DateTime(_) | Operand::Date(_) | Operand::Time(_) => read,
            }
        }
        MemberText::Declared { form, value } => {
            let contained = Condition::any()
                .add(contains(column, bare_element(&value)))
                .add(contains(column, value_element(&value)));
            let plain = match members {
                Members::Read => Condition::all().add(contained).add(some_member_equals(column, value_type, operand)),
                Members::Unread => contained,
            };
            Condition::any()
                .add(contains(column, typed_element(&value, form)))
                .add(Condition::all().add(value_type_names(value_type, form)).add(plain))
        }
    }
}

/// What a member equal to a Query Term operand holds.
enum MemberText {
    /// An operand whose members are read under their declarations to decide
    /// it ([`some_member_equals`]).
    Read {
        /// The JSON text of each value a member equal to the operand may be:
        /// a number and the JSON string of each canonical lexical form of it,
        /// a Boolean and the JSON string of its spelling, a String operand's
        /// text as a JSON string.
        values: Vec<String>,
    },
    /// The time value a member declared as one of `form` holds, as `value`,
    /// the JSON string of its one committed spelling.
    Declared {
        /// The time value form the operand is written in.
        form: TimeValueForm,
        /// The operand's served spelling, as a JSON string.
        value: String,
    },
}

/// Whether the instance's `valueType` key `value_type` is the dictionary key
/// of `form`'s datatype IRI.
fn value_type_names(value_type: &SimpleExpr, form: TimeValueForm) -> SimpleExpr {
    let key = Query::select()
        .column(EntityTypeNames::EntityTypeNameKey)
        .from(EntityTypeNames::Table)
        .and_where(SeaExpr::col(EntityTypeNames::Name).eq(form.iri().as_str()))
        .to_owned();
    // clone: sea-query owns every operand, and one column is read by several tests
    value_type.clone().eq(SimpleExpr::SubQuery(None, Box::new(key.into_sub_query_statement())))
}

/// Whether the objects of an instance whose target is a Relationship's object
/// (a Relationship holding several objects, a `ListRelationship`'s
/// `objectList`) hold `object`, a URI in the spelling the write path stores a
/// Relationship's object in.
///
/// The column holds each object as a bare JSON string, so containment decides
/// it, and no declaration reads the members of a list of objects.
fn listed_object(column: &SimpleExpr, family: &SimpleExpr, object: &str) -> SimpleExpr {
    // clone: sea-query owns every operand, and one column is read by several tests
    family
        .clone()
        .is_in(hop_families().map(|family| int_literal(i64::from(stored_attribute_kind(family).code()))))
        .and(contains(column, bare_element(&quoted(object))))
}

/// `column @> element`, the containment test every comparison here is built on.
fn contains(column: &SimpleExpr, element: SimpleExpr) -> SimpleExpr {
    // clone: sea-query owns every operand, and one column is read by several tests
    column.clone().array_contains(element)
}

/// The one-element array holding the JSON text `value` as a bare JSON value,
/// which is the element shape an `objectList`, a multi-term `vocab` and an
/// array Property value carry.
fn bare_element(value: &str) -> SimpleExpr {
    jsonb_text(format!("[{value}]").as_str())
}

/// The one-element array holding the JSON text `value` as an expanded value
/// node, which is the element shape a `languageMap` and a `valueList` carry.
fn value_element(value: &str) -> SimpleExpr {
    jsonb_text(format!(r#"[{{"{}": {value}}}]"#, keyword::VALUE).as_str())
}

/// The one-element array holding the JSON text `value` as a value node
/// declaring the datatype of `form`, the shape a member typed as a time value
/// is committed in.
fn typed_element(value: &str, form: TimeValueForm) -> SimpleExpr {
    jsonb_text(format!(r#"[{{"{}": {value}, "{}": {}}}]"#, keyword::VALUE, keyword::TYPE, quoted(form.iri().as_str())).as_str())
}

/// What a member equal to `operand` holds.
///
/// A number is written as its exact decimal, so an integer beyond 2^53 and an
/// exact fraction reach the comparison as themselves and JSONB's own numeric
/// equality decides it: `2` and `2.0` are one number there, as they are in the
/// `value_number` column. A declared number is committed in the canonical
/// lexical form of its datatype ([`NumberSpelling`]), of which there are two,
/// often alike.
fn member_text(operand: &Operand) -> MemberText {
    match operand {
        Operand::Number(number) => {
            // clone: the declared number the spellings are built from owns its value
            let declared = DeclaredNumber::Finite(number.clone());
            let decimal = NumberSpelling::Decimal.spell(&declared);
            let floating = NumberSpelling::Floating.spell(&declared);
            let mut values = vec![number.to_string(), quoted(&decimal)];
            if floating != decimal {
                values.push(quoted(&floating));
            }
            MemberText::Read { values }
        }
        Operand::Boolean(value) => MemberText::Read {
            values: vec![value.to_string(), quoted(&value.to_string())],
        },
        Operand::Text(value) => MemberText::Read { values: vec![quoted(value)] },
        Operand::Uri(uri) => MemberText::Read {
            values: vec![quoted(uri.written())],
        },
        Operand::DateTime(instant) => MemberText::Declared {
            form: TimeValueForm::DateTime,
            value: quoted(&instant_text(*instant)),
        },
        Operand::Date(date) => MemberText::Declared {
            form: TimeValueForm::Date,
            value: quoted(&NgsiLdDate::from(*date).to_string()),
        },
        Operand::Time(time) => MemberText::Declared {
            form: TimeValueForm::Time,
            value: quoted(&time_of_day_text(*time)),
        },
    }
}

#[cfg(test)]
mod tests {
    use crate::q_predicate::{
        instance_row::InstanceRow,
        structured_target::{MemberText, carries_operand, declaring_value_type, member_text},
    };
    use andromeda_ngsi_ld_lexicon::time::{date::NgsiLdDate, date_time::NgsiLdDateTime, time_of_day::NgsiLdTime};
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_ngsi_ld_query::filter::reading::operand::Operand;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, literal::int_literal};
    use sea_query::{Alias, Condition, Expr as SeaExpr, Query, SelectStatement, SimpleExpr};

    /// A stand-in for the probe's `"ca"."value_object"` reference.
    fn column() -> SimpleExpr {
        SeaExpr::col(Alias::new("value_object"))
    }

    /// One condition as a probe would carry it, so the snapshot shows the
    /// placeholder numbering the operands actually get.
    fn render(condition: Condition) -> SelectStatement {
        Query::select().expr(int_literal(1)).cond_where(condition).to_owned()
    }

    #[test]
    fn an_unselected_target_probes_both_element_shapes() {
        // Clause 4.9 names an `objectList` of bare URIs and a `valueList` of
        // value nodes as targets of the same Query Term, so one comparison has
        // to reach both element shapes.
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Text("red".to_owned())));
        assert_statement_snapshot!("structured-target-an-unselected-target-probes-both-element-shapes", statement);
    }

    #[test]
    fn a_number_operand_is_probed_as_its_exact_json_number() {
        // A `valueList` of numbers must not be matched by the string spelling of
        // one: clause 4.9 makes a datatype difference a non-match, and JSONB
        // containment enforces exactly that once the operand is a JSON number.
        let statement = render(carries_operand(
            &column(),
            &value_type(),
            &family(),
            &Operand::Number(JsonNumber::from(9_007_199_254_740_993_i64)),
        ));
        assert_statement_snapshot!("structured-target-a-number-operand-is-probed-as-its-exact-json-number", statement);
    }

    #[test]
    fn a_boolean_operand_is_probed_as_a_json_boolean_and_its_spelling() {
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Boolean(true)));
        assert_statement_snapshot!("structured-target-a-boolean-operand-is-probed-as-a-json-boolean-and-its-spelling", statement);
    }

    #[test]
    fn a_string_operand_is_escaped_in_its_json_probe() {
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Text("a\"b\\c\u{1}".to_owned())));
        assert_statement_snapshot!("structured-target-a-string-operand-is-escaped-in-its-json-probe", statement);
    }

    /// Every value a probe holds is JSON, an exponent, a negative fraction and
    /// a character JSON escapes included.
    #[test]
    fn every_probed_value_is_json_text() {
        let operands = [
            Operand::Number("1e30".parse::<JsonNumber>().expect("a number")),
            Operand::Number("-0.000001".parse::<JsonNumber>().expect("a number")),
            Operand::Text("a\"b\\c\n\u{1}".to_owned()),
            Operand::Boolean(false),
        ];
        for operand in operands {
            let MemberText::Read { values } = member_text(&operand) else {
                panic!("a member read under its declaration");
            };
            for value in values {
                assert!(serde_json::from_str::<serde_json::Value>(&value).is_ok(), "{value}");
            }
        }
    }

    /// JSONB compares numbers by value, and a number is written as its exact
    /// decimal, so `2` and `2.0` give one probe.
    #[test]
    fn numbers_equal_in_value_give_one_probe() {
        let probes = ["2", "2.0"].map(|written| {
            let MemberText::Read { values } = member_text(&Operand::Number(written.parse::<JsonNumber>().expect("a number"))) else {
                panic!("a member read under its declaration");
            };
            values
        });
        assert_eq!(probes[0], probes[1]);
    }

    /// A declared number is committed as a JSON string in the canonical
    /// lexical form of its datatype, so the operand is also probed as each
    /// form, and the members of a candidate decide it.
    #[test]
    fn a_number_operand_is_probed_as_each_canonical_spelling_and_read_back() {
        let number = "1E-7".parse::<JsonNumber>().expect("a JSON number");
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Number(number)));
        assert_statement_snapshot!(
            "structured-target-a-number-operand-is-probed-as-each-canonical-spelling-and-read-back",
            statement
        );
    }

    #[test]
    fn a_number_spelled_alike_in_both_forms_is_probed_once_as_text() {
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Number(JsonNumber::from(4))));
        assert_statement_snapshot!("structured-target-a-number-spelled-alike-in-both-forms-is-probed-once-as-text", statement);
    }

    /// Clause 4.9: a JSON string declared as another data type is no String,
    /// so containment of the text only narrows the candidates.
    #[test]
    fn a_string_operand_reads_the_members_of_a_candidate_under_their_declarations() {
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Text("4".to_owned())));
        assert_statement_snapshot!(
            "structured-target-a-string-operand-reads-the-members-of-a-candidate-under-their-declarations",
            statement
        );
    }

    /// The column naming the datatype the row's `valueType` declares.
    fn value_type() -> SimpleExpr {
        SeaExpr::col(Alias::new("value_type_key"))
    }

    /// The column naming the row's attribute family.
    fn family() -> SimpleExpr {
        SeaExpr::col(Alias::new("attribute_kind"))
    }

    /// A `JsonProperty` holds one JSON literal, which equals no scalar
    /// operand.
    #[test]
    fn a_json_property_carries_no_operand() {
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Number(JsonNumber::from(4))));
        assert_statement_snapshot!("structured-target-a-json-property-carries-no-operand", statement);
    }

    /// Clause 4.5.2: the `valueType` of a Property or a `ListProperty`
    /// declares their members; no other family's does.
    #[test]
    fn only_a_property_or_a_list_property_value_type_declares_the_members() {
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Number(JsonNumber::from(4))));
        assert_statement_snapshot!(
            "structured-target-only-a-property-or-a-list-property-value-type-declares-the-members",
            statement
        );
    }

    /// A declared member is committed in its one served spelling, so the
    /// operand is contained once as a typed node, or once in each plain shape
    /// under a `valueType` naming its form.
    #[test]
    fn a_date_time_operand_is_contained_once_as_a_declared_member() {
        let instant = "2024-01-01T00:00:00.000Z".parse::<NgsiLdDateTime>().expect("valid date-time").get();
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::DateTime(instant)));
        assert_statement_snapshot!("structured-target-a-date-time-operand-is-contained-once-as-a-declared-member", statement);
    }

    #[test]
    fn a_time_operand_is_contained_in_its_served_spelling() {
        let time = "12:00:00,5Z".parse::<NgsiLdTime>().expect("valid time").get();
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Time(time)));
        assert_statement_snapshot!("structured-target-a-time-operand-is-contained-in-its-served-spelling", statement);
    }

    #[test]
    fn a_date_operand_is_contained_as_its_one_text() {
        let date = "2024-01-01".parse::<NgsiLdDate>().expect("valid date").get();
        let statement = render(carries_operand(&column(), &value_type(), &family(), &Operand::Date(date)));
        assert_statement_snapshot!("structured-target-a-date-operand-is-contained-as-its-one-text", statement);
    }

    #[test]
    fn the_declaring_value_type_of_every_instance_row_is_spliced() {
        for row in InstanceRow::one_of_each() {
            let declaring = declaring_value_type(&row.value_type_key(), &row.attribute_family());
            assert!(matches!(declaring, SimpleExpr::Keyword(_)), "{row:?}: {declaring:?}");
        }
    }
}
