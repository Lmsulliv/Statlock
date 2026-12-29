use crate::world::World;
use api::scope::Scope;
use api::service::scoping::{resolved, scope_window};

/// The harness itself works: the world seeds, and a default scope resolves to me.
#[test]
fn the_seeded_world_resolves_the_self_account() {
    let world = World::seeded();
    let scope = resolved(&world.ctx(), &Scope::default()).unwrap().unwrap();
    assert_eq!(scope.account_id, Some(crate::world::ME));
    assert!(scope_window(&world.ctx(), &Scope::default()).unwrap().baseline_all_time);
}
