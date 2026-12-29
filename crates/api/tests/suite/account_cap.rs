//! The per-user account cap. The self account from the first login counts toward it.

use api::service::accounts::MAX_ACCOUNTS_PER_USER;
use serde_json::json;

use crate::http::{Client, Server};
use crate::world::ME;

fn add(client: &mut Client, account_id: i64) -> crate::http::Reply {
    client.post("/api/accounts", json!({ "account_id": account_id }))
}

/// The user starts with one linked account, so MAX - 1 more reach the cap.
fn fill_to_the_cap(client: &mut Client, first: i64) {
    for i in 0..MAX_ACCOUNTS_PER_USER - 1 {
        assert_eq!(add(client, first + i).status, 202);
    }
}

#[test]
fn one_account_over_the_cap_is_409() {
    let server = Server::local();
    let mut client = server.client();
    fill_to_the_cap(&mut client, 8_000_001);
    let reply = add(&mut client, 8_009_999);
    assert_eq!(reply.status, 409);
    assert!(reply.detail().contains(&MAX_ACCOUNTS_PER_USER.to_string()));
}

#[test]
fn adding_a_linked_account_again_at_the_cap_is_fine() {
    let server = Server::local();
    let mut client = server.client();
    fill_to_the_cap(&mut client, 8_000_001);
    assert_eq!(add(&mut client, 8_000_001).status, 202);
    assert_eq!(add(&mut client, ME).status, 202);
}

#[test]
fn the_self_account_from_login_counts() {
    let server = Server::with_login();
    let mut client = server.signed_in(555);
    fill_to_the_cap(&mut client, 7_000_001);
    assert_eq!(add(&mut client, 7_009_999).status, 409);
}
