//! What the sources a temporal read was sent to make of the Attributes it
//! names (clause 5.7.4.4).
//!
//! A source asked for aggregates judges the Attributes it is asked for by what it
//! recorded, and refuses the request with 400 over one it cannot aggregate. A
//! registration is asked for the Attributes it declares alone, so its answer says
//! nothing of another.

use crate::{
    answer_standing::AnswerStanding,
    outcome::ForwardReadOutcome,
    read_fan_out::{LinkedAnswer, SourceAnswer, read_outcome},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::{ContextSourceRegistration, info::RegistrationInfo};
use indexmap::IndexMap;

/// What a source makes of the request it was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judgement {
    /// It answered, so it refuses none of the Attributes.
    Accepted,
    /// It refused the request with 400.
    Refused,
    /// It failed, or supports no aggregated representation, which says nothing of
    /// the Attributes.
    Withheld,
}

/// One registration a read was sent to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskedSource {
    /// The registration.
    pub registration: Identifier,
    /// The Attributes it declares, by their expanded names; `None` when it
    /// declares none and covers every one.
    pub declared: Option<Vec<AttributeName>>,
    /// What its source makes of the read.
    pub judgement: Judgement,
}

impl AskedSource {
    /// Whether the source was asked about the Attribute of the expanded name
    /// `attribute`, when the read names it.
    fn covers(&self, attribute: &AttributeName) -> bool {
        self.declared.as_ref().is_none_or(|declared| declared.contains(attribute))
    }
}

/// What the sources asked about some Attributes together make of one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointJudgement {
    /// A source that was asked about it doesn't refuse, so it may have recorded it.
    Open,
    /// Every source that was asked about it refuses, and one was asked about others
    /// too: a refusal doesn't say over which Attribute it is.
    Undecided,
    /// Every source that was asked about it was asked about nothing else, and
    /// refuses. That holds when none was asked.
    Refused,
}

/// What `asked`, the sources asked about the Attributes `named` together, make of
/// `attribute`, one of those.
#[must_use]
pub fn judged_together(asked: &[AskedSource], named: &[AttributeName], attribute: &AttributeName) -> JointJudgement {
    let alone = |source: &AskedSource| !named.iter().any(|other| other != attribute && source.covers(other));
    asked
        .iter()
        .filter(|source| source.covers(attribute))
        .fold(JointJudgement::Refused, |held, source| match (held, source.judgement) {
            (JointJudgement::Open, _) | (_, Judgement::Accepted | Judgement::Withheld) => JointJudgement::Open,
            (JointJudgement::Refused, Judgement::Refused) if alone(source) => JointJudgement::Refused,
            (JointJudgement::Undecided | JointJudgement::Refused, Judgement::Refused) => JointJudgement::Undecided,
        })
}

/// The registrations a temporal read is about to be sent to.
#[derive(Debug)]
pub(crate) struct AskedRegistrations {
    /// How many reads they are sent.
    reads: usize,
    /// The Attributes each declares, as [`AskedSource::declared`] says them.
    declared: IndexMap<Identifier, Option<Vec<AttributeName>>>,
}

impl AskedRegistrations {
    /// The registrations of `reads`, one for each read it is sent.
    pub(crate) fn of<'r>(reads: impl Iterator<Item = &'r ContextSourceRegistration>) -> AskedRegistrations {
        let mut asked = AskedRegistrations {
            reads: 0,
            declared: IndexMap::new(),
        };
        for registration in reads {
            asked.reads += 1;
            // clone: the registrations move into the fan-out that reads their answers back
            asked.declared.insert(registration.id.clone(), declared_by(registration));
        }
        asked
    }

    /// The outcome `answers` make, with what each source made of its reads.
    pub(crate) fn outcome<T: LinkedAnswer>(self, answers: Vec<SourceAnswer<T>>) -> ForwardReadOutcome<T> {
        let asked = self
            .declared
            .into_iter()
            .map(|(registration, declared)| {
                let standings = answers
                    .iter()
                    .filter(|answer| answer.registration == registration)
                    .map(|answer| answer.standing);
                AskedSource {
                    judgement: judgement_of(standings),
                    registration,
                    declared,
                }
            })
            .collect();
        let mut outcome = read_outcome(answers, self.reads);
        outcome.sources.asked = asked;
        outcome
    }
}

/// The Attributes `registration` declares; `None` when an information entry
/// declares none.
fn declared_by(registration: &ContextSourceRegistration) -> Option<Vec<AttributeName>> {
    let information = &registration.coverage.information;
    if information.iter().any(|entry| entry.attribute_names().next().is_none()) {
        return None;
    }
    Some(information.iter().flat_map(RegistrationInfo::attribute_names).cloned().collect())
}

/// What a source makes of a request it was sent in one or more reads, which end
/// as `standings`: a read it refuses is a refusal of the request.
fn judgement_of(standings: impl Iterator<Item = AnswerStanding>) -> Judgement {
    standings
        .map(AnswerStanding::judgement)
        .fold(Judgement::Accepted, |held, judgement| match (held, judgement) {
            (Judgement::Refused, _) | (_, Judgement::Refused) => Judgement::Refused,
            (Judgement::Withheld, _) | (_, Judgement::Withheld) => Judgement::Withheld,
            (Judgement::Accepted, Judgement::Accepted) => Judgement::Accepted,
        })
}

#[cfg(test)]
mod tests {
    use crate::{
        answer_standing::AnswerStanding,
        asked_source::{AskedSource, JointJudgement, Judgement, judged_together, judgement_of},
    };
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use std::slice;

    fn named(name: &str) -> AttributeName {
        name.parse().expect("a valid attribute name")
    }

    fn source(declared: Option<&[&str]>, judgement: Judgement) -> AskedSource {
        AskedSource {
            registration: "urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("a valid identifier"),
            declared: declared.map(|names| names.iter().map(|name| named(name)).collect()),
            judgement,
        }
    }

    /// One answer that names the attribute and refuses nothing shows that its
    /// source recorded it, and a source that says nothing may have.
    #[test]
    fn an_attribute_is_refused_only_where_every_source_asked_about_it_refuses() {
        for (asked, judged) in [
            (vec![], JointJudgement::Refused),
            (vec![source(None, Judgement::Refused)], JointJudgement::Refused),
            (
                vec![source(None, Judgement::Refused), source(None, Judgement::Refused)],
                JointJudgement::Refused,
            ),
            (vec![source(None, Judgement::Refused), source(None, Judgement::Accepted)], JointJudgement::Open),
            (vec![source(None, Judgement::Refused), source(None, Judgement::Withheld)], JointJudgement::Open),
            (vec![source(None, Judgement::Withheld)], JointJudgement::Open),
        ] {
            assert_eq!(judged_together(&asked, &[named("missing")], &named("missing")), judged, "{asked:?}");
        }
    }

    /// A source refuses a whole request over one of the attributes it names.
    #[test]
    fn a_refusal_of_several_attributes_decides_none_of_them() {
        let names = [named("level"), named("missing")];
        for (asked, judged) in [
            (vec![source(None, Judgement::Refused)], JointJudgement::Undecided),
            (vec![source(Some(&["missing"]), Judgement::Refused)], JointJudgement::Refused),
            (
                vec![source(Some(&["missing"]), Judgement::Refused), source(None, Judgement::Refused)],
                JointJudgement::Undecided,
            ),
            (vec![source(None, Judgement::Refused), source(None, Judgement::Accepted)], JointJudgement::Open),
        ] {
            assert_eq!(judged_together(&asked, &names, &named("missing")), judged, "{asked:?}");
        }
    }

    #[test]
    fn a_registration_that_declares_other_attributes_is_not_asked_about_one() {
        let of_level = source(Some(&["level"]), Judgement::Accepted);
        let names = [named("level"), named("missing")];
        assert_eq!(judged_together(slice::from_ref(&of_level), &names, &named("missing")), JointJudgement::Refused);
        assert_eq!(judged_together(slice::from_ref(&of_level), &names, &named("level")), JointJudgement::Open);
    }

    /// Clause 6.3.7: a 501, like the 422 of an unsupported operation, is about the
    /// representation, and no attribute.
    #[test]
    fn only_a_400_refuses_the_attributes_of_a_request() {
        for (standings, judgement) in [
            (vec![AnswerStanding::Answered], Judgement::Accepted),
            (vec![AnswerStanding::Refused(400)], Judgement::Refused),
            (vec![AnswerStanding::Refused(422)], Judgement::Withheld),
            (vec![AnswerStanding::Refused(501)], Judgement::Withheld),
            (vec![AnswerStanding::ErrorStatus(500)], Judgement::Withheld),
            (vec![AnswerStanding::Answered, AnswerStanding::NoAnswer], Judgement::Withheld),
            (vec![AnswerStanding::NoAnswer, AnswerStanding::Refused(400)], Judgement::Refused),
        ] {
            assert_eq!(judgement_of(standings.clone().into_iter()), judgement, "{standings:?}");
        }
    }
}
