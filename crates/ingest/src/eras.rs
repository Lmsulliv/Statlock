//! Era candidates: Steam News posts that may mark a new patch era.
//!
//! The system proposes and the user decides, so it flags generously and dismissing is
//! one click: a count of change lines can't tell a one-line urn rework from forty
//! number tweaks (docs/presentation-spec.md).

use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use regex::Regex;
use rusqlite::Connection;
use serde::Deserialize;
use tracker::http::{HttpGet, archive_response};
use tracker::time::{to_iso, unix_to_iso};

use crate::Result;

const STEAM_NEWS_URL: &str =
    "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid=1422450&count=30&maxlength=0";
/// Valve's own Community Announcements. The feed also carries press articles.
const VALVE_FEED: &str = "steam_community_announcements";
pub const SCORE_THRESHOLD: usize = 1;

/// A change line in the post's BBCode-like markup.
static CHANGE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[p\]\s*-\s").expect("valid regex"));

#[derive(Deserialize, Default)]
#[serde(default)]
struct News {
    appnews: AppNews,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AppNews {
    newsitems: Vec<Post>,
}

#[derive(Deserialize)]
struct Post {
    feedname: Option<String>,
    title: Option<String>,
    contents: Option<String>,
    url: Option<String>,
    date: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostScore {
    pub change_lines: usize,
    pub score: usize,
}

/// Score a post by its change lines. A hero release has none and still changes the game,
/// so any post that is not a "Minor Update" scores at least the threshold.
pub fn score_post(title: &str, contents: &str) -> PostScore {
    let change_lines = CHANGE_LINE.find_iter(contents).count();
    let score = if title.starts_with("Minor Update") { change_lines } else { change_lines.max(SCORE_THRESHOLD) };
    PostScore { change_lines, score }
}

/// Read Steam News and store the posts worth a look as pending candidates. Returns how
/// many are new; a post already stored is ignored.
pub fn detect_era_candidates(conn: &Connection, client: &dyn HttpGet, now: DateTime<Utc>) -> Result<usize> {
    let response = client.get(STEAM_NEWS_URL)?;
    archive_response(conn, STEAM_NEWS_URL, response.status, &response.body, &to_iso(now))?;
    if response.status != 200 {
        tracing::warn!("era detection: Steam News HTTP {}", response.status);
        return Ok(0);
    }
    let news: News = match serde_json::from_str(&response.body) {
        Ok(news) => news,
        Err(e) => {
            tracing::warn!("era detection: unusable 200 body ({e})");
            return Ok(0);
        }
    };

    let tx = conn.unchecked_transaction()?;
    let mut inserted = 0;
    for post in news.appnews.newsitems.iter().filter(|post| post.feedname.as_deref() == Some(VALVE_FEED)) {
        inserted += store_if_era_worthy(&tx, post)?;
    }
    tx.commit()?;
    Ok(inserted)
}

fn store_if_era_worthy(conn: &Connection, post: &Post) -> rusqlite::Result<usize> {
    let title = post.title.as_deref().unwrap_or("");
    let PostScore { change_lines, score } = score_post(title, post.contents.as_deref().unwrap_or(""));
    if score < SCORE_THRESHOLD {
        return Ok(0);
    }
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO era_candidates
           (post_url, post_title, posted_at, change_lines, score, status)
         VALUES (?, ?, ?, ?, ?, 'pending')",
        (&post.url, &post.title, unix_to_iso(post.date), change_lines as i64, score as f64),
    )?;
    if inserted > 0 {
        tracing::info!("era candidate flagged: {title:?} (score {score})");
    }
    Ok(inserted)
}
