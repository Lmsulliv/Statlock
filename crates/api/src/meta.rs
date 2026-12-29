//! Link previews: the Open Graph and Twitter tags in the page shell.
//!
//! Crawlers don't run JavaScript, so the tags must be in the HTML we send. The built
//! index.html has generic ones between two marker comments, and each request gets that
//! block replaced with tags for its path.

use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use crate::service::accounts::player_profile;
use crate::service::ranks::RankPoint;
use crate::{Ctx, Result, privacy};

const SITE_NAME: &str = "Deadlock Stat Tracker";
const TAGLINE: &str = "Statistically honest Deadlock performance analytics.";
/// The preview image of the pages that aren't about a player: an absolute URL, or None
/// for no image, because an empty tag shows as a broken one.
const STATIC_OG_IMAGE: Option<&str> = None;

const BLOCK_START: &str = "<!-- seo:start -->";
const BLOCK_END: &str = "<!-- seo:end -->";

static PLAYER_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^player/([0-9]+)(?:/|$)").expect("valid regex"));

/// The text made safe to put in HTML, attribute values included.
fn escape(text: &str) -> String {
    // The ampersand goes first, or it would escape the other replacements.
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#x27;")
}

/// The block of tags for one page. Formatting it gives the HTML, markers included.
#[derive(Debug, Clone, Copy)]
pub struct Tags<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub url: Option<&'a str>,
    /// With an image, the preview card switches to the large layout.
    pub image: Option<&'a str>,
}

impl fmt::Display for Tags<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let card = if self.image.is_some() { "summary_large_image" } else { "summary" };
        let tags = [
            ("name", "description", Some(self.description)),
            ("property", "og:url", self.url),
            ("property", "og:title", Some(self.title)),
            ("property", "og:description", Some(self.description)),
            ("property", "og:site_name", Some(SITE_NAME)),
            ("property", "og:type", Some("website")),
            ("name", "twitter:card", Some(card)),
            ("name", "twitter:title", Some(self.title)),
            ("name", "twitter:description", Some(self.description)),
            ("property", "og:image", self.image),
        ];
        f.write_str(BLOCK_START)?;
        for (attribute, name, content) in tags {
            if let Some(content) = content {
                write!(f, "\n    <meta {attribute}=\"{name}\" content=\"{}\" />", escape(content))?;
            }
        }
        write!(f, "\n    {BLOCK_END}")
    }
}

/// The page's public address, or None when we don't know our own: no tag is better than
/// a wrong one.
fn page_url(ctx: &Ctx<'_>, path: &str) -> Option<String> {
    ctx.config.base_url.as_ref().map(|base| format!("{base}/{path}"))
}

fn generic_block(ctx: &Ctx<'_>, path: &str) -> String {
    let url = page_url(ctx, path);
    Tags { title: SITE_NAME, description: TAGLINE, url: url.as_deref(), image: STATIC_OG_IMAGE }.to_string()
}

/// "Archon 3", or None for a rank we have no name for.
fn rank_phrase(point: &RankPoint) -> Option<String> {
    let name = point.rank.name.as_deref().filter(|name| !name.is_empty())?;
    Some(if point.rank.subtier == 0 { name.to_string() } else { format!("{name} {}", point.rank.subtier) })
}

/// The tags for a player's page, or None when the visitor must get the generic ones. A
/// private account and one we don't know look the same, so a preview never says which.
fn player_block(ctx: &Ctx<'_>, account_id: i64, path: &str, viewer_user_id: Option<i64>) -> Result<Option<String>> {
    if privacy::is_hidden(ctx, Some(account_id), viewer_user_id)? {
        return Ok(None);
    }
    let profile = player_profile(ctx, account_id)?;
    if !profile.has_data {
        return Ok(None);
    }
    let name = &profile.display_name;
    let rank = profile.current_rank.as_ref();
    let description = match rank.and_then(rank_phrase) {
        Some(phrase) => format!("{name} · {phrase}. {TAGLINE}"),
        None => format!("{name}. {TAGLINE}"),
    };
    let title = format!("{name} — {SITE_NAME}");
    let url = page_url(ctx, path);
    let image = rank.map(|point| point.rank.badge_url.as_str());
    let tags = Tags { title: &title, description: &description, url: url.as_deref(), image };
    Ok(Some(tags.to_string()))
}

/// index.html with the tags for `path`, which has no leading slash. A preview must never
/// cost a visitor the page, so any failure gives the generic tags, and HTML without the
/// markers comes back unchanged. `viewer_user_id` matters only for a private profile.
pub fn render_index(ctx: &Ctx<'_>, html: &str, path: &str, viewer_user_id: Option<i64>) -> String {
    let Some((before, rest)) = html.split_once(BLOCK_START) else { return html.to_string() };
    let Some((_, after)) = rest.split_once(BLOCK_END) else { return html.to_string() };
    let account_id = PLAYER_PATH.captures(path).and_then(|found| found[1].parse().ok());
    let personal = account_id.and_then(|account_id| {
        player_block(ctx, account_id, path, viewer_user_id).unwrap_or_else(|e| {
            tracing::warn!("link preview for account {account_id} fell back to the generic one: {e}");
            None
        })
    });
    let block = personal.unwrap_or_else(|| generic_block(ctx, path));
    format!("{before}{block}{after}")
}
