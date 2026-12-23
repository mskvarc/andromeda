# Type design

## Domain values have types

`String` and `&str` are only for text a person reads, such as an error message, a free-form description or a log line. Every value that means something to the broker has a type of its own, and that holds for parameters, return types, fields, enum payloads and map keys alike. A `HashMap<String, _>` needs a typed key.

- A URL is a `url::Url`.
- An IRI is an `IriBuf` or a borrowed `Iri` from `iri-rs`, and an IRI reference is an `IriRefBuf`.
- A URN is an `urn_rs::Urn`. A `urn:ngsi-ld:<Kind>:<id>` URN is built with the lexicon's `ngsi_ld_urn` and read through its namespace and namespace-specific string, never by a string prefix.
- A language tag is an `endonym::tag::LanguageTag`, and an RFC 4647 extended language range an `endonym::range::ExtendedRange`.
- A media type is a `mediatype::MediaType`.
- Everything the specification gives a grammar has a validated type in `andromeda-ngsi-ld-lexicon`, such as `Identifier`, `Uri`, `Name`, `Scope`, `ScopePath`, `TenantName`, `NgsiLdDateTime` and `NonEmptyText`. The resources built from them live in `andromeda-ngsi-ld-model`. Follow the patterns of both crates when you add a type.
- Anything else with structure gets a newtype.

Short owned text inside a newtype is usually a `compact_str::CompactString`.

A value of such a type can only be made from valid input, so the check happens once, when the value is made, and no later step can forget it. Date-times, dates and times are read and written only by the lexicon's `time` module, which accepts exactly the forms of ETSI GS CIM 009 v1.9.1 clause 4.6.3 and spells every instant the broker sends. Parsing a time with `chrono` directly, a strftime template or a regular expression fails the gate `time_handling`, in tests as well.

## Decoding

A request body is decoded straight into the typed model of its operation, such as an entity, a subscription, a registration or a query. It's never parsed into a general JSON tree and then searched. Anything the model can't hold stops the decode at that member, and the error names the member. So a JSON `null`, a member written twice or a value of the wrong kind is refused, a refused request changes nothing, and a batch judges each entity on its own. A query parameter the specification doesn't define is refused with `InvalidRequest`, so a misspelt parameter can't quietly do nothing.

## Constants

A constant is validated at compile time, never parsed when the broker starts.

- An IRI constant uses `iri_rs::iri!`.
- A URN constant uses `urn_rs::urn!`. Declare it `static` when a caller keeps the text it lends, because every use of a `const` is a temporary.
- A URL constant uses `url_macro::url!`.
- A string newtype gets an infallible `from_static(&'static str)` constructor in the crate that owns it.
- A fixed token such as an entity's `type` discriminator is a zero-sized type declared with the lexicon's `constant_string!` macro, which takes the constant the token is fixed to. For a class the core `@context` names, that is the compact term the vocabulary generates.
- Production code spells no JSON-LD keyword, core `@context` term, NGSI-LD Null or `urn:ngsi-ld:` namespace itself, match arms included. It names them through `andromeda-ngsi-ld-vocabulary`, whose `keyword` module holds the keywords, whose generated `compact` and `expanded` modules hold the terms of the core `@context`, whose `NULL_URI` is the Null and whose `urn_namespace` module holds the namespace. A literal stays only where the compiler requires one, such as the argument of `#[serde(rename = "...")]`.

## JSON

Production code holds JSON in exactly three forms.

1. A typed model, such as an entity, a temporal representation, a subscription, a registration, a snapshot, a notification, a discovery result, problem details or a context.
2. Bytes, which serde visitors decode straight into the typed model and write straight from it.
3. A `JsonLiteral` from `andromeda-json-literal`, for JSON the specification treats as opaque data, such as a JsonProperty value, an `@json` literal or a GeoJSON foreign member. It is held as validated text.

`sonic_rs::Value`, `sonic_rs::ValueRef`, `sonic_rs::Object`, `sonic_rs::Array`, `json!`, `sonic_rs::to_value`, `sonic_rs::from_value`, `sonic_rs::get_by_schema`, `sonic_rs::OwnedLazyValue` and `sonic_rs::to_lazyvalue` don't appear in production code, and the same names reached through `sonic_rs::value` are refused too. The JSON-LD processor's own tree (`jstrict`, `jsonld_syntax::Value`) is used only inside the engine in `andromeda-jsonld` and inside `andromeda-json-literal`. Tests may use `json!` to build fixtures and to compare parsed bodies, and a test whose subject is a number spelling, a member order or an escape compares text instead of a parsed value. The gate `untyped_json` enforces this with no baseline. A general JSON tree allocates per node, searches an object member by member, keeps duplicate keys and can be made arbitrarily deep, so a deep document would become a risk to the process. Keeping JSON typed is also why a JsonProperty comes back holding the JSON it was written with. The members of an object in it may come back in another order, because the value is stored as `jsonb`, which keeps no key order.

sonic-rs is the only JSON library. The gate `json_library` fails on a `serde_json` dependency or name anywhere in the workspace, on the `json` feature of `reqwest` or `sqlx`, on the `serde-json` feature of `bigdecimal` or of a jsonld crate, on `axum::Json` and `sqlx::types::Json*` (each runs the other library inside), and on a sonic-rs feature a production table may not enable. The one crate whose name begins the same way and is allowed is `serde_json_canonicalizer`, which writes the RFC 8785 canonical text of a document. Third-party crates that bring their own `serde_json` internally never receive JSON from Andromeda code.

A few mechanisms carry what the specification needs across that one library. A walker over untyped JSON reads tokens with `JsonTokens` from `andromeda-ngsi-ld-number`, which hands every number as its exact text and builds no tree, because sonic-rs's `deserialize_any` yields an `f64` and loses `-0`, `1E2` and `1e400`. A number is written with `SpelledNumber` and read as `JsonNumber`, through sonic-rs's raw-number token, so `1.50` stays `1.50`. `sonic_rs::RawNumber` is never used on client JSON, because it accepts a quoted number as a number, and `reader_tokens` in `andromeda-ngsi-ld-number` is the one module that spells sonic-rs's private member names (gate `json_library`). JSON carried as data is a `RawJson` from `andromeda-json-literal`, held as shared text (`Arc<str>`), validated once, or trusted when PostgreSQL already validated it as a `json` or `jsonb` column, and written back verbatim. A `JsonPiece` reads such text in place without copying it. The broker accepts `JSON_NESTING_LIMIT` (127) nested containers and refuses the 128th, in every request body and every JSON literal, and sonic-rs's own limit of 254 levels is only the backstop for texts no walk reads. A sonic-rs error never reaches a client as sonic-rs writes it, because its message spans several lines and quotes the input, so `JsonErrorText` writes the first line with its position, and it words the nesting refusal with the broker's own limit, because sonic-rs words it as more than 128 layers. Production code decodes sonic-rs only from text. It never calls `sonic_rs::from_slice`, `sonic_rs::from_reader`, `Deserializer::from_slice` or `Deserializer::from_reader`, because the parser hands a string it skips or reads as raw text over before the UTF-8 of the whole text is checked, which is a panic in a debug build and undefined behaviour in a release build. Bytes go through `json_text` in `andromeda-ngsi-ld-number`, which returns them as validated text, and then through `sonic_rs::from_str` or `Deserializer::from_str` (gate `json_library`). Test code is exempt. A `JsonLiteral`, a `RawJson`, a `JsonNumber` and a held member are read as written only from sonic-rs's reader, so none of them sits inside `#[serde(flatten)]`, `#[serde(untagged)]` or an internally tagged enum, where serde's buffer hands over a number or a string instead of the text, and every wrapper of a deserializer forwards `deserialize_newtype_struct` with the same name and the borrowed and escaped string visits unchanged.

## Name stages of the query languages

A query language names attributes and entity types, and a name has two stages. In the written stage it is what the client wrote: a term, a compact IRI or an absolute IRI, checked against the clause 4.6.2 name grammar and held as an `AttributeName` or an `EntityTypeName`. In the expanded stage it is the absolute IRI the `@context` of the request expands it to, held as an `AttributeIri` or an `EntityTypeIri`. An `AttributeIri` stays within the identifier byte bound, so it is always a valid written name too. An `EntityTypeIri` carries no bound, because an expanded type selection is not bounded, so a place that stores or compacts one checks the bound where the written name is needed.

The trees of a language are one type over both stages, generic over the `NameStage` marker `Written` or `Expanded`, and carry no stage in their name: `Filter<S>` (clause 4.9), `TypeSelection<S>` (clause 4.17), `EntityConstraint<S>` (one selector of clause 5.2.33) and `GeoConstraint<S>` (clause 4.10). A type with a single stage carries no marker either, except `Compiled`, which names an expanded tree together with what a request admits or derives for it, such as the reference geometry of a geo-query, the collation of an ordering or the spelling an `aggrGroupBy` key was written in. A language whose written and expanded trees differ in shape, such as a projection list, has one type for each stage and names them `Written` and `Expanded`.

A tree crosses from one stage to the other in three places.

- Expansion turns the written stage into the expanded one through the `@context`: the free functions `expand_filter`, `expand_value_path`, `expand_type_selection` and `expand_entity_constraints`. Each can refuse, because a term may expand to nothing, to something that is no absolute IRI, or to a name past the identifier bound.
- Compaction turns the expanded stage back into the terms of a reader's `@context`: `compact_filter`, `compact_type_selection` and their relatives. A response is spelled this way, so a client reads its own terms back. A type is compacted leaf by leaf, never as one name for the whole selection.
- A stored text is checked into the expanded stage. A resource stores a filter or a type selection as its clause 4.9 or 4.17 text, which spells every name as an absolute IRI, and parsing that text yields the written stage because the text says nothing of its stage. `into_expanded` is the check that makes it the expanded stage and refuses a name that is no absolute IRI. `into_written` goes the other way and keeps the IRIs as text.

A stored Subscription holds the expanded stage, so matching never needs the creator's `@context`, and the request it was made from stays in the written stage. A conversion between stages is a free function named `expand_<tree>` or `compact_<tree>` after the tree it takes, or a method named `into_<stage>` when it consumes the tree and `to_<stage>` when it borrows it.

`MemberPath` keeps the client's spelling in both stages. The members after a `.` or inside a trailing `[…]` group are not attribute terms that an expansion could rewrite: a `JsonProperty` value is opaque JSON whose object keys stay as its writer chose them, a `LanguageProperty` target language is a language tag and never a term, and a Context Source Property is the raw JSON its registrant wrote. A member path therefore holds the names the members address and the names the client wrote side by side, and a text that leaves the broker is written from the second, so a forwarded filter reads as it was sent.

## Derives

A trait that can be derived is derived. Look for the derive before you write an `impl`.

| Need | Use |
|---|---|
| `Display`, `FromStr`, `&'static str`, variant iteration and counts on an enum | `strum` (`Display`, `EnumString`, `IntoStaticStr`, `EnumIter`, `EnumCount`, `EnumDiscriminants`) |
| `Display`, `From`, `Into`, `FromStr`, `TryFrom`, `AsRef`, `Deref`, `Constructor` and `IsVariant` | `derive_more` |
| A `Debug` that leaves out a field | `derive_more::Debug` with `#[debug(skip)]` |
| `Error` with its source chained | `thiserror` |
| `Default` on an enum | `#[default]` on the variant |
| `Clone`, `Copy`, `Default`, `PartialEq`, `Eq` and `Hash` | the standard derives |
| A secret that must never be printed | `secrecy::SecretString` |
| Skipping `None` fields when serializing | `serde_with::skip_serializing_none` |
| A builder | `typed-builder` |
| A set of flags | `enumset` |

Derive only what is true of the type. A struct with more than three or four fields, or with optional ones, gets a builder. When building it can fail validation, the type has a constructor that returns a `Result` instead. A hand-written `impl` of a derivable trait carries a comment saying why no derive fits.

## Serialization casing

Who owns the wire format decides the casing.

- JSON that crosses the NGSI-LD API boundary is camelCase throughout, including every member and value Andromeda adds itself, such as those of an extension. A token the specification defines keeps exactly the spelling ETSI GS CIM 009 v1.9.1 gives it, such as `Property`, `GeoProperty`, `observedAt`, `datasetId` and `keyValues`. Where that spelling looks inconsistent, it still wins, and the code cites the clause. The same holds for query parameter values and every enum that maps to a token of the specification.
- Andromeda's own side, meaning configuration, CLI values, internal enums and formats Andromeda defines outside the API, uses kebab-case values with `#[serde(rename_all = "kebab-case")]` and `#[strum(serialize_all = "kebab-case")]`. Keys keep their default casing.

When it isn't clear which side a type is on, treat it as crossing the API until shown otherwise.

## HTTP headers

Every header the broker reads or writes has a typed form in `andromeda-http-headers`. Most of them, including `Link`, `Accept`, `Warning` and the `NGSILD-*` headers, implement `headers::Header`. A language preference, whether it comes from `Accept-Language`, the `lang` query parameter or the `lang` member of a Query or a Subscription, is a `LanguageFilter` ranked by quality, which reads and writes itself as the clause 4.15 string. Never read or build a header from a raw string.

Andromeda writes header names in lowercase, and field names in lowercase where a header lists them, as `Vary` does. This is a house convention. Field names are case-insensitive (RFC 9110 section 5.1), so no test asserts their casing and every test looks headers up case-insensitively.
