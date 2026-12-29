//! Overview and progress may file a discovery request, the one write on these otherwise
//! read-only pages. It needs SQLite's single write lock, which the worker may be holding.

use std::time::{Duration, Instant};

use api::Ctx;
use api::service::overview::maybe_request_discovery;
use rusqlite::Connection;
use tracker::db::connect;

use crate::http::Server;
use crate::world::{ME, World};

/// ME was synced long ago, so every overview or progress view files a request.
fn stale_world() -> World {
    let world = World::seeded();
    world.exec("INSERT INTO sync_state(account_id, last_synced_at) VALUES (?, '2026-01-01T00:00:00+00:00')", [ME]);
    world
}

fn nudging_paths() -> [String; 2] {
    [format!("/api/overview?account_id={ME}"), format!("/api/accounts/{ME}/progress")]
}

/// A second connection, standing in for the worker, that takes the write lock.
fn hold_write_lock(server: &Server) -> Connection {
    let holder = connect(&server.world.db.path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE; INSERT INTO worker_meta(key, value) VALUES ('holder', '1');").unwrap();
    holder
}

fn requests(server: &Server) -> i64 {
    server.world.db.count("SELECT COUNT(*) FROM discovery_requests")
}

#[test]
fn overview_then_progress_files_one_request() {
    let server = Server::new(stale_world());
    for path in nudging_paths() {
        server.client().get(&path).ok();
    }
    assert_eq!(requests(&server), 1);
}

#[test]
fn concurrent_overview_and_progress_all_succeed() {
    let server = Server::new(stale_world());
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let (mut client, path) = (server.client(), nudging_paths()[i % 2].clone());
            std::thread::spawn(move || client.get(&path).status)
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 200);
    }
    assert_eq!(requests(&server), 1);
}

/// An immediate failure would mean the connection was already inside a read transaction:
/// SQLite doesn't wait when one of those turns into a write.
#[test]
fn the_write_waits_out_a_brief_lock() {
    let server = Server::new(stale_world());
    let hold = Duration::from_millis(500);
    let holder = hold_write_lock(&server);
    let release = std::thread::spawn(move || {
        std::thread::sleep(hold);
        holder.execute_batch("ROLLBACK").unwrap();
    });

    let start = Instant::now();
    server.client().get(&format!("/api/accounts/{ME}/progress")).ok();
    let waited = start.elapsed();
    release.join().unwrap();

    assert!(waited >= hold - Duration::from_millis(100), "the write did not wait: {waited:?}");
    assert_eq!(requests(&server), 1);
}

#[test]
fn the_request_is_skipped_while_the_lock_is_held_past_the_timeout() {
    let server = Server::with_state(stale_world(), |state| {
        state.open_db = |path| {
            let conn = connect(path)?;
            conn.busy_timeout(Duration::from_millis(200))?;
            Ok(conn)
        };
    });
    let holder = hold_write_lock(&server);
    for path in nudging_paths() {
        server.client().get("/api/sync-status").ok(); // reads are unaffected
        server.client().get(&path).ok();
    }
    holder.execute_batch("ROLLBACK").unwrap();
    assert_eq!(requests(&server), 0);
}

#[test]
fn any_other_database_error_surfaces() {
    let world = stale_world();
    world.exec("DROP TABLE discovery_requests", []);
    let ctx: Ctx<'_> = world.ctx();
    let error = maybe_request_discovery(&ctx, ME).unwrap_err();
    assert!(error.to_string().contains("no such table"), "{error}");
}
