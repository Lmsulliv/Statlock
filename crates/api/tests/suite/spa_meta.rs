//! Serving the web app: real files, the page shell for everything else, and the
//! link-preview tags put into the shell for each path.

use api::meta::{Tags, render_index};
use regex::Regex;
use rusqlite::params;

use crate::http::Server;
use crate::world::{ME, World};

pub const SHELL: &str = r#"<!doctype html>
<html><head>
<title>Deadlock Stat Tracker</title>
<!-- seo:start -->
<meta property="og:title" content="Deadlock Stat Tracker" />
<meta property="og:description" content="Statistically honest Deadlock performance analytics." />
<!-- seo:end -->
</head><body><div id="root"></div></body></html>"#;

pub const SITE: &str = "Deadlock Stat Tracker";
const BADGE_IMAGE: &str = r#"property="og:image" content="https://assets-bucket.deadlock-api.com/assets-api-res/images/ranks/rank5/badge_lg.png""#;

pub fn og_title(html: &str) -> &str {
    let tag = Regex::new(r#"<meta property="og:title" content="([^"]*)""#).unwrap();
    tag.captures(html).expect("an og:title").get(1).unwrap().as_str()
}

/// Ritualist 2 for ME: badge 52 on the ladder in use in June 2026.
pub fn add_rank(world: &World) {
    world.exec(
        "INSERT INTO account_rank_history(account_id, match_id, badge, recorded_at)
         VALUES (?, 900, 52, '2026-06-10T00:00:00+00:00')",
        [ME],
    );
}

/// Give the world a built web app: a shell, a file at the top, one asset, and a secret
/// next to the folder that must never be served.
pub fn add_dist(world: &mut World) {
    let root = world.db.path.parent().unwrap().to_path_buf();
    let dist = root.join("dist");
    std::fs::create_dir_all(dist.join("assets")).unwrap();
    std::fs::write(dist.join("index.html"), SHELL).unwrap();
    std::fs::write(dist.join("favicon.ico"), "icon").unwrap();
    std::fs::write(dist.join("assets/app.js"), "let x").unwrap();
    std::fs::write(root.join("secret.txt"), "secret").unwrap();
    world.config.frontend_dist = dist;
}

fn spa() -> Server {
    let mut world = World::seeded();
    add_dist(&mut world);
    Server::new(world)
}

fn render(world: &World, path: &str) -> String {
    render_index(&world.ctx(), SHELL, path, None)
}

fn my_page() -> String {
    format!("player/{ME}")
}

// ── The tags ─────────────────────────────────────────────────────────────────

#[test]
fn an_ordinary_page_gets_the_generic_tags() {
    let out = render(&World::seeded(), "");
    let expected = r#"<!-- seo:start -->
    <meta name="description" content="Statistically honest Deadlock performance analytics." />
    <meta property="og:title" content="Deadlock Stat Tracker" />
    <meta property="og:description" content="Statistically honest Deadlock performance analytics." />
    <meta property="og:site_name" content="Deadlock Stat Tracker" />
    <meta property="og:type" content="website" />
    <meta name="twitter:card" content="summary" />
    <meta name="twitter:title" content="Deadlock Stat Tracker" />
    <meta name="twitter:description" content="Statistically honest Deadlock performance analytics." />
    <!-- seo:end -->"#;
    assert!(out.contains(expected), "{out}");
    assert!(out.ends_with(r#"</head><body><div id="root"></div></body></html>"#));
}

#[test]
fn a_player_page_is_titled_with_the_name_and_rank() {
    let world = World::seeded();
    assert_eq!(og_title(&render(&world, &my_page())), format!("{ME} — {SITE}"));
    assert_eq!(og_title(&render(&world, &format!("player/{ME}/heroes"))), format!("{ME} — {SITE}"));
    assert_eq!(og_title(&render(&world, &format!("player/{ME}x"))), SITE);
    add_rank(&world);
    assert!(render(&world, &my_page()).contains("1 · Ritualist 2. Statistically honest"));
}

#[test]
fn only_a_ranked_player_gets_an_image() {
    let world = World::seeded();
    let unranked = render(&world, &my_page());
    assert!(!unranked.contains("og:image"));
    assert!(unranked.contains(r#"name="twitter:card" content="summary""#));
    add_rank(&world);
    let ranked = render(&world, &my_page());
    assert!(ranked.contains(BADGE_IMAGE), "{ranked}");
    assert!(ranked.contains(r#"name="twitter:card" content="summary_large_image""#));
}

#[test]
fn a_tag_block_with_an_image_uses_the_large_card() {
    let image = Some("https://cdn.example.com/banner.png");
    let out = Tags { title: "t", description: "d", url: None, image }.to_string();
    assert!(out.contains(r#"property="og:image" content="https://cdn.example.com/banner.png""#));
    assert!(out.contains(r#"name="twitter:card" content="summary_large_image""#));
}

#[test]
fn a_private_label_never_reaches_the_tags() {
    let world = World::seeded();
    world.exec("INSERT INTO account_labels(user_id, account_id, display_name) VALUES (1, ?, 'SecretNickname')", [ME]);
    assert!(!render(&world, &my_page()).contains("SecretNickname"));
}

#[test]
fn an_unknown_player_gets_the_generic_tags() {
    let world = World::seeded();
    assert_eq!(og_title(&render(&world, "player/424242")), SITE);
    assert_eq!(og_title(&render(&world, "player/99999999999999999999999")), SITE);
}

#[test]
fn a_persona_is_escaped() {
    let world = World::seeded();
    world.exec(
        "INSERT INTO steam_personas(account_id, persona_name, fetched_at) VALUES (?, ?, '2026-06-15')",
        params![ME, "<b>x</b>&\"'"],
    );
    let out = render(&world, &my_page());
    assert_eq!(og_title(&out), format!("&lt;b&gt;x&lt;/b&gt;&amp;&quot;&#x27; — {SITE}"));
    assert!(!out.contains("<b>x</b>"));
}

#[test]
fn a_page_without_the_markers_is_unchanged() {
    let world = World::seeded();
    let plain = "<html><head><title>x</title></head></html>";
    assert_eq!(render_index(&world.ctx(), plain, &my_page(), None), plain);
}

#[test]
fn a_failed_lookup_falls_back_to_the_generic_tags() {
    let world = World::seeded();
    world.exec("DROP TABLE account_rank_history", []);
    assert_eq!(og_title(&render(&world, &my_page())), SITE);
}

#[test]
fn the_page_url_is_included_only_when_the_public_address_is_known() {
    let mut world = World::seeded();
    assert!(!render(&world, "").contains("og:url"));
    world.config.base_url = Some("https://stats.example.com".to_string());
    assert!(render(&world, "heroes").contains(r#"property="og:url" content="https://stats.example.com/heroes""#));
}

// ── The routes ───────────────────────────────────────────────────────────────

#[test]
fn a_shared_player_link_unfurls_from_the_raw_html() {
    let server = spa();
    add_rank(&server.world);
    let reply = server.client().get(&format!("/player/{ME}"));
    assert_eq!(reply.header("content-type"), Some("text/html; charset=utf-8"));
    assert_eq!(og_title(&reply.body), format!("{ME} — {SITE}"));
    assert!(reply.body.contains(BADGE_IMAGE));
}

#[test]
fn the_root_and_deep_links_serve_the_shell() {
    let server = spa();
    for path in ["/", "/improvement", "/items/12?x=1", "/api"] {
        let reply = server.client().get(path);
        assert_eq!(reply.status, 200, "{path}");
        assert!(reply.body.contains(r#"<div id="root">"#), "{path}");
        assert_eq!(og_title(&reply.body), SITE, "{path}");
    }
}

#[test]
fn real_files_are_served() {
    let server = spa();
    assert_eq!(server.client().get("/favicon.ico").body, "icon");
    let script = server.client().get("/assets/app.js");
    assert_eq!((script.body.as_str(), script.header("content-type")), ("let x", Some("text/javascript")));
    let missing = server.client().get("/assets/gone.js");
    assert_eq!((missing.status, missing.detail()), (404, "Not Found".to_string()));
}

#[test]
fn a_path_out_of_the_build_folder_never_serves_a_file() {
    let server = spa();
    let absolute = server.world.db.path.parent().unwrap().join("secret.txt");
    for path in [
        "/../secret.txt".to_string(),
        "/%2e%2e/secret.txt".to_string(),
        "/..%2fsecret.txt".to_string(),
        "/assets/..%2f..%2fsecret.txt".to_string(),
        "/assets/%2e%2e/%2e%2e/secret.txt".to_string(),
        format!("/{}", absolute.display()),
        "/%00".to_string(),
    ] {
        let reply = server.client().get(&path);
        assert!(!reply.body.contains("secret"), "{path}: {}", reply.body);
    }
}

#[test]
fn an_unknown_api_path_is_a_json_404_with_and_without_the_web_app() {
    for server in [spa(), Server::local()] {
        let reply = server.client().get("/api/does-not-exist");
        assert_eq!(reply.status, 404);
        assert!(reply.detail().eq_ignore_ascii_case("not found"));
    }
    assert_eq!(Server::local().client().get("/improvement").status, 404);
}
