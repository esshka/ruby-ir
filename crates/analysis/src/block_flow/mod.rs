//! Intra-method CFG and reaching definitions across synchronous Ruby iterators.
pub(crate) mod cfg;
pub(crate) mod provenance;
pub(crate) mod reaching;
pub use provenance::{Provenance, provenance};

use cfg::Graph;
use ir_core::{ExprId, Method};
use reaching::DataFlow;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Limitation {
    reason: &'static str,
    expr: Option<ExprId>,
}
type Result<T> = std::result::Result<T, Limitation>;

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BlockFlow<'a> {
    Modeled {
        #[serde(flatten)]
        graph: Graph<'a>,
        #[serde(flatten)]
        data: DataFlow<'a>,
    },
    Unknown {
        limitation: Limitation,
    },
}

pub fn block_flow(method: &Method) -> BlockFlow<'_> {
    match cfg::build(method).and_then(|graph| {
        let data = reaching::solve(method, &graph)?;
        Ok((graph, data))
    }) {
        Ok((graph, data)) => BlockFlow::Modeled { graph, data },
        Err(limitation) => BlockFlow::Unknown { limitation },
    }
}
