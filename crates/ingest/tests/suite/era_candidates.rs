//! Era candidates from Steam News. The numbers come from recorded posts
//! (docs/api-findings.md).

use ingest::eras::{PostScore, SCORE_THRESHOLD, detect_era_candidates, score_post};
use tracker::testing::{FakeClient, ManualClock, TestDb, fixture_text, load_fixture, ok};
use tracker::time::Clock;

fn score_of(title_prefix: &str) -> PostScore {
    let news = load_fixture("steam_news.json");
    let posts = news["appnews"]["newsitems"].as_array().unwrap();
    let post = posts.iter().find(|p| p["title"].as_str().unwrap().starts_with(title_prefix)).unwrap();
    score_post(post["title"].as_str().unwrap(), post["contents"].as_str().unwrap())
}

#[test]
fn every_kind_of_valve_patch_clears_the_threshold() {
    for (title_prefix, change_lines) in [
        ("Gameplay Update - 05-22-2026", 307),
        ("Minor Update - 06-04-2026", 14), // an urn rework: small but meaningful
        ("Apollo", 0),                     // a hero release has no change lines
    ] {
        let post = score_of(title_prefix);
        assert_eq!(post.change_lines, change_lines, "{title_prefix}");
        assert!(post.score >= SCORE_THRESHOLD, "{title_prefix}");
    }
}

#[test]
fn a_minor_update_without_change_lines_is_not_worth_flagging() {
    assert_eq!(score_post("Minor Update - 01-01-2026", "Server maintenance."), PostScore { change_lines: 0, score: 0 });
}

fn news_client(body: &str) -> FakeClient {
    let client = FakeClient::new();
    client.add("GetNewsForApp", [ok(body)]);
    client
}

fn detect(db: &TestDb, client: &FakeClient) -> usize {
    detect_era_candidates(db, client, ManualClock::default().now()).unwrap()
}

#[test]
fn flags_valve_posts_and_skips_other_feeds() {
    let db = TestDb::new();
    assert_eq!(detect(&db, &news_client(&fixture_text("steam_news.json"))), 3);

    let titles: Vec<String> = db
        .prepare("SELECT post_title FROM era_candidates ORDER BY post_title")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(titles.len(), 3); // the PC Gamer article is from another feed
    assert!(titles[0].starts_with("Apollo"));
    assert!(titles[1].starts_with("Gameplay Update - 05-22-2026"));
    assert!(titles[2].starts_with("Minor Update - 06-04-2026"));
    assert_eq!(
        db.count(&format!(
            "SELECT COUNT(*) FROM era_candidates
              WHERE status = 'pending' AND posted_at LIKE '2026-%T%+00:00'
                AND change_lines IS NOT NULL AND score >= {SCORE_THRESHOLD}"
        )),
        3
    );
}

#[test]
fn detection_is_idempotent() {
    let db = TestDb::new();
    let client = news_client(&fixture_text("steam_news.json"));
    assert_eq!(detect(&db, &client), 3);
    assert_eq!(detect(&db, &client), 0);
    assert_eq!(db.count("SELECT COUNT(*) FROM era_candidates"), 3);
}

#[test]
fn the_news_response_is_archived_raw() {
    let db = TestDb::new();
    detect(&db, &news_client(&fixture_text("steam_news.json")));
    assert_eq!(db.count("SELECT COUNT(*) FROM raw_api_responses WHERE url LIKE '%GetNewsForApp%'"), 1);
}

/// Steam News is a side source: a bad answer must not make the nightly job fail, which
/// would repeat all of it.
#[test]
fn an_unusable_news_body_finds_nothing() {
    for body in ["", "not json", "[]", "{}", r#"{"appnews": {"newsitems": [{"title": "no date"}]}}"#] {
        let db = TestDb::new();
        assert_eq!(detect(&db, &news_client(body)), 0, "{body}");
    }
}
