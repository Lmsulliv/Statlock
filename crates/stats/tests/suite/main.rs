//! One test binary for the crate: a binary per file would link dozens of them.

mod ability_order;
mod bought_against;
mod continuous;
mod continuous_laning;
mod core;
mod deaths;
mod family;
mod items;
mod mix;
mod num;
mod recurring;
mod sessions;
mod simulation;
mod trends;

/// Equal apart from float rounding.
fn close(a: f64, b: f64) -> bool {
    within(a, b, (1e-6 * b.abs()).max(1e-12))
}

fn within(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}
