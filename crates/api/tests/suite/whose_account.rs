//! Whose account a read without `account_id` is about: the viewer's own. A visitor who isn't
//! logged in has none, so gets the empty state and never the operator's stats.

use serde_json::{Value, json};

use crate::http::Server;
use crate::world::{HERO_ME, ME};

/// A Steam account that is not user 1's.
const OTHER: i64 = 555;

#[test]
fn a_signed_in_viewer_gets_their_own_account() {
    let server = Server::with_login();
    let mut other = server.signed_in(OTHER);
    assert_eq!(other.get("/api/overview").ok()["account_id"], OTHER);
    // ME has games in the seeded world and OTHER has none.
    assert_eq!(other.get("/api/heroes").ok(), other.get(&format!("/api/heroes?account_id={OTHER}")).ok());
    assert_ne!(other.get("/api/heroes").ok(), other.get(&format!("/api/heroes?account_id={ME}")).ok());

    let mut me = server.signed_in(ME);
    assert_eq!(me.get("/api/overview").ok()["account_id"], ME);
}

#[test]
fn a_signed_out_visitor_gets_the_empty_state() {
    let server = Server::with_login();
    let body = server.client().get("/api/overview").ok();
    assert_eq!(body["account_id"], Value::Null);
    assert_eq!(body["last_matches"], json!([]));
    assert_ne!(
        server.client().get(&format!("/api/items?hero_id={HERO_ME}")).ok(),
        server.client().get(&format!("/api/items?hero_id={HERO_ME}&account_id={ME}")).ok()
    );
    assert_eq!(server.world.db.count("SELECT COUNT(*) FROM discovery_requests"), 0);
    // A shared link that names an account still works.
    assert_eq!(server.client().get(&format!("/api/overview?account_id={ME}")).ok()["account_id"], ME);
}

#[test]
fn with_login_off_it_is_the_local_users() {
    assert_eq!(Server::local().client().get("/api/overview").ok()["account_id"], ME);
}
