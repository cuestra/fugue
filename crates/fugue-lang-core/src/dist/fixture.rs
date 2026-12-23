//! Shared two-process fixture.
//!
//! Milestone 3.6 does not yet ship a graph artifact over the wire, so the
//! parent test and the worker binary build the same graph from this module and
//! compare the plan revision in the handshake. The shape matches the A/B
//! diamond used by the in-process tests.

use crate::ir::{Duration, Endpoint, Graph};
use crate::sdk::{GraphBuilder, Registry};

use crate::dist::plan::{DeploymentPlan, plan};

#[derive(Clone, Debug)]
pub struct DiamondFixture {
    pub plan: DeploymentPlan,
    pub x: Endpoint,
    pub b: Endpoint,
    pub c: Endpoint,
}

pub fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register_fn1::<f64, f64, _>("test.mul2", "0.1.0", |x| x * 2.0)
        .unwrap();
    registry
        .register_fn1::<f64, f64, _>("test.inc1", "0.1.0", |x| x + 1.0)
        .unwrap();
    registry
        .register_fn2::<f64, f64, f64, _>("test.add", "0.1.0", |a, b| a + b)
        .unwrap();
    registry
}

pub fn diamond_graph(registry: &Registry) -> Graph {
    let mut builder = GraphBuilder::new("quic-diamond", registry);
    builder.declare_node("A").unwrap();
    builder.declare_node("B").unwrap();
    let x = builder.declare_input::<f64>("x", Some(0.0)).unwrap();
    let a = builder
        .instantiate("a", "test.mul2", Default::default())
        .unwrap();
    let b = builder
        .instantiate("b", "test.inc1", Default::default())
        .unwrap();
    let c = builder
        .instantiate("c", "test.add", Default::default())
        .unwrap();

    let a_in = builder.sink::<f64>(&a, "x").unwrap();
    let a_out = builder.signal::<f64>(&a, "out").unwrap();
    let b_in = builder.sink::<f64>(&b, "x").unwrap();
    let b_out = builder.signal::<f64>(&b, "out").unwrap();
    let c_a = builder.sink::<f64>(&c, "a").unwrap();
    let c_b = builder.sink::<f64>(&c, "b").unwrap();
    let c_out = builder.signal::<f64>(&c, "out").unwrap();

    builder.connect(&x, &a_in).unwrap();
    let x_to_b = builder.connect(&x, &b_in).unwrap();
    builder.connect(&a_out, &c_a).unwrap();
    let b_to_c = builder.connect(&b_out, &c_b).unwrap();
    builder
        .set_edge_timeout(&x_to_b, Duration::from_millis(500))
        .unwrap();
    builder
        .set_edge_timeout(&b_to_c, Duration::from_millis(500))
        .unwrap();
    builder.place_signal(&x, "A").unwrap();
    builder.place(&a, "A").unwrap();
    builder.place(&b, "B").unwrap();
    builder.place(&c, "A").unwrap();
    builder.export(&b_out).unwrap();
    builder.export(&c_out).unwrap();

    builder.build().unwrap()
}

pub fn diamond(registry: &Registry) -> DiamondFixture {
    let graph = diamond_graph(registry);
    let deployment = plan(&graph).expect("fixture graph plans");
    let x = graph
        .inputs
        .iter()
        .find(|endpoint| endpoint.port == "out" && endpoint.operator.as_str() == "x")
        .expect("x input")
        .clone();
    let b = graph
        .exports
        .iter()
        .find(|endpoint| endpoint.operator.as_str() == "b")
        .expect("b export")
        .clone();
    let c = graph
        .exports
        .iter()
        .find(|endpoint| endpoint.operator.as_str() == "c")
        .expect("c export")
        .clone();
    DiamondFixture {
        plan: deployment,
        x,
        b,
        c,
    }
}
