//! An `instanceId` in the form Andromeda gives the instances a client did not name, which a client that copies a history
//! writes as it read it (clauses 4.5.2.2 and 4.5.7).

use googletest::prelude::*;
use ngsi_ld::model::InstanceId;

/// The `instanceId` numbered `number` of those a broker could have made up.
///
/// # Errors
///
/// Returns the error of the identifier, which none has.
pub fn minted_instance_id(number: u32) -> Result<InstanceId> {
    Ok(format!("urn:ngsi-ld:attribute:instance:01a2a2f4-f7b0-71b1-8b9f-{number:012}").parse()?)
}
