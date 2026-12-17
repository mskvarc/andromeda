//! What a written `unitCode` admits, and why a string is refused.
//!
//! Clause 4.5.2.2 makes `unitCode` "a string representing the measurement
//! unit" that "shall be encoded using the UNECE/CEFACT Common Codes for Units
//! of Measurement", and Table 5.2.5-1 repeats the requirement. Reference [15]
//! of ETSI GS CIM 009 v1.9.1 pins Recommendation 20 Revision 9. Admission
//! takes every code the `cefact-units` library lists, whatever its status in
//! any revision: the status is informative and plays no part in admission.

use cefact_units::UnitCode;
use thiserror::Error;

/// Why a written `unitCode` member is not usable.
///
/// Every variant describes what the client wrote, because the refusal reaches
/// the client as the detail of a `BadRequestData` problem.
#[derive(Clone, Copy, Debug, Eq, Error, Hash, PartialEq)]
pub enum UnitCodeRefusal {
    /// The expanded member was not a single `@value` string entry.
    #[error("'unitCode' shall be a single string holding a UN/CEFACT common code, not a reified attribute or a repeated member")]
    Malformed,
    /// The member names no UN/CEFACT common code at all.
    #[error("'unitCode' is not a UN/CEFACT common code")]
    NotACommonCode,
}

/// Resolve one written UN/CEFACT common code, matched case-sensitively.
///
/// # Errors
///
/// Returns [`UnitCodeRefusal::NotACommonCode`] when `code` names no code the
/// library lists.
pub fn resolve_unit_code(code: &str) -> Result<UnitCode, UnitCodeRefusal> {
    UnitCode::from_code(code).ok_or(UnitCodeRefusal::NotACommonCode)
}

#[cfg(test)]
mod tests {
    use crate::unit_code_resolution::{UnitCodeRefusal, resolve_unit_code};
    use cefact_units::{Revision, Status, UnitCode};

    /// Reference [15] pins Revision 9; the status a code has there plays no
    /// part in admission.
    #[test]
    fn a_code_revision_9_lists_resolves_whatever_its_status_there() {
        for (code, status) in [("KMH", Status::Current), ("A1", Status::Deprecated), ("KTM", Status::Deleted)] {
            pretty_assertions::assert_eq!(
                resolve_unit_code(code).map(|unit: UnitCode| unit.status_in(Revision::new(9))),
                Ok(Some(status)),
                "{code}"
            );
        }
    }

    /// Recommendation 20 common codes are upper case, so `kgm` names none.
    #[test]
    fn a_string_naming_no_common_code_is_refused() {
        for raw in ["Celsius", "kgm", "km/h", "", "NOTACODE"] {
            pretty_assertions::assert_eq!(resolve_unit_code(raw), Err(UnitCodeRefusal::NotACommonCode), "{raw}");
        }
    }
}
