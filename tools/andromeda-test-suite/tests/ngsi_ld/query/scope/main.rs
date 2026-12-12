//! The ngsi-ld tree, its `query` area, its `scope` part: one test per scenario of the broker's NGSI-LD behaviour, each
//! a sequence of requests and the requirements on their answers, in the shared default tenant unless the test names a
//! private one.

mod n_qry_scp_0001;
mod n_qry_scp_0002;
mod n_qry_scp_0003;
mod n_qry_scp_0004;
mod n_qry_scp_0005;
mod n_qry_scp_0006;
mod n_qry_scp_0007;
mod n_qry_scp_0008;
mod n_qry_scp_0009;
mod n_qry_scp_4001;
mod n_qry_scp_4002;
mod n_qry_scp_4003;
mod n_qry_scp_4004;
mod o_qry_scp_9001;
