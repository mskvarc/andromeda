//! Whether the Context Sources a temporal read reaches hold a part of what it
//! asks for (clauses 5.7.3.4 and 5.7.4.4).

/// Whether any Context Source answered a temporal read with an Entity.
///
/// What this broker recorded is all there is to a read no source answered, and
/// only a part of one a source did. An Attribute with no history here may have
/// one at any source that was asked, whether or not it answered with an Entity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SourceAnswers {
    /// No source was asked: this broker holds the whole answer.
    #[default]
    Absent,
    /// Sources were asked and none answered with an Entity: this broker holds
    /// every part of the answer, and not all that was ever recorded.
    Silent,
    /// A source holds a part of the answer.
    Held,
}
