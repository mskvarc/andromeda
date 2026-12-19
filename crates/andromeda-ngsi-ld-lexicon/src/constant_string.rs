//! The macro behind every NGSI-LD `type` discriminator fixed to a single token.

/// Generates a type that serializes and deserializes as one fixed string constant,
/// with the visibility written before its name.
///
/// The generated type is a unit struct deriving `Clone`, `Copy`, `Debug`,
/// `Default`, `PartialEq`, `Eq` and `Hash`, plus hand-written `Display`,
/// `Serialize` and `Deserialize`. Deserialization accepts exactly `$value` and
/// rejects anything else with `invalid_value`.
///
/// Use it for the `type` discriminators NGSI-LD fixes to a single token
/// (`Subscription`, `Notification`, `EntityMap`, …), so no other value can be
/// constructed or parsed. `$value` is a `&'static str` constant. For a class
/// the core context names it is the compact term the vocabulary generates, so
/// the discriminator is spelled where the term is.
///
/// The deserializer is a visitor rather than `<&str>::deserialize` so it works
/// through `sonic_rs::from_value` (which hands over owned strings) as well
/// as through `from_str`.
///
/// # Usage
///
/// ```ignore
/// constant_string!(pub SubscriptionType, compact_classes::SUBSCRIPTION);
/// ```
#[macro_export]
macro_rules! constant_string {
    ($vis:vis $name:ident, $value:expr) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        #[doc = "A `type` discriminator fixed to one string, written and read as that string alone."]
        $vis struct $name;

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str($value)
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, s: S) -> ::core::result::Result<S::Ok, S::Error> {
                s.serialize_str($value)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> ::core::result::Result<Self, D::Error> {
                struct ConstantVisitor;

                impl ::serde::de::Visitor<'_> for ConstantVisitor {
                    type Value = $name;

                    fn expecting(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                        ::core::write!(f, "the string \"{}\"", $value)
                    }

                    fn visit_str<E: ::serde::de::Error>(self, v: &str) -> ::core::result::Result<$name, E> {
                        if v == $value {
                            ::core::result::Result::Ok($name)
                        } else {
                            ::core::result::Result::Err(E::invalid_value(::serde::de::Unexpected::Str(v), &$value))
                        }
                    }
                }

                d.deserialize_str(ConstantVisitor)
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use sonic_rs::{Value, error::Category};

    /// The discriminator the sample type is fixed to.
    const SAMPLE: &str = "Sample";

    constant_string!(SampleType, SAMPLE);

    #[test]
    fn a_constant_string_serialises_to_exactly_its_literal() {
        pretty_assertions::assert_eq!(sonic_rs::to_string(&SampleType).expect("serialises"), "\"Sample\"");
    }

    #[test]
    fn a_constant_string_displays_as_its_literal() {
        pretty_assertions::assert_eq!(SampleType.to_string(), "Sample");
    }

    #[test]
    fn a_constant_string_deserialises_from_its_literal_through_both_serde_entry_points() {
        let from_str: SampleType = sonic_rs::from_str("\"Sample\"").expect("parses from a string");
        pretty_assertions::assert_eq!(from_str, SampleType);
        let from_value: SampleType = sonic_rs::from_value(&Value::from("Sample")).expect("parses from a value");
        pretty_assertions::assert_eq!(from_value, SampleType);
    }

    #[test]
    fn a_constant_string_rejects_anything_but_its_literal() {
        let refusals = [
            sonic_rs::from_str::<SampleType>("\"Other\""),
            sonic_rs::from_value::<SampleType>(&Value::from("Other")),
            sonic_rs::from_value::<SampleType>(&Value::new()),
            sonic_rs::from_value::<SampleType>(&Value::from(1)),
            sonic_rs::from_value::<SampleType>(&Value::from(true)),
        ];
        for (row, refused) in refusals.into_iter().enumerate() {
            pretty_assertions::assert_eq!(refused.map_err(|error| error.classify()), Err(Category::TypeUnmatched), "row {row}");
        }
    }
}
