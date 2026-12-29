//! Asset-description markup to plain text.

use tracker::markup::to_plain_text;
use tracker::testing::fixture_text;

fn check(cases: &[(&str, &str)]) {
    for (markup, expected) in cases {
        assert_eq!(to_plain_text(Some(markup)).as_deref(), Some(*expected), "{markup}");
    }
}

#[test]
fn markup_becomes_plain_text() {
    check(&[
        (r#"Deal <span class="highlight">bonus damage</span>."#, "Deal bonus damage."),
        ("First.<br><br>Second.", "First.\n\nSecond."),
        ("First. <br/> Second.", "First.\nSecond."),
        ("wrapped\n   source\ttext", "wrapped source text"),
        ("gain <svg viewBox='0 0 1 1'>\n<path d='M1'/>\n</svg>\n<span>heal</span> now", "gain heal now"),
        ("Tom &amp; Jerry &lt;3", "Tom & Jerry <3"),
        ("a <script>alert(1)</script>b", "a b"),
        ("a <b onclick='x()'>bold", "a bold"), // never closed
    ]);
}

#[test]
fn image_alt_survives_when_nothing_else_says_it() {
    check(&[
        (r#"gain <img src="x" alt="spirit resist"/> now"#, "gain spirit resist now"),
        (r#"gain <img src="x" alt="spirit resist"/>"#, "gain spirit resist"),
        (r#"<img alt="one"><img alt="two">"#, "onetwo"),
        ("<img alt=heal>", "heal"),
        ("<IMG ALT='a &amp; b'>", "a & b"),
    ]);
}

#[test]
fn image_alt_is_not_repeated_before_its_own_label() {
    check(&[(r#"gain <img src="x" alt="Spirit resist"/> <span>spirit resist</span>, too"#, "gain spirit resist, too")]);
}

#[test]
fn an_image_without_alt_is_dropped() {
    check(&[(r#"gain <img src="x"/>speed"#, "gain speed"), (r#"gain <img alt="">speed"#, "gain speed")]);
}

#[test]
fn nothing_to_show_is_none() {
    assert_eq!(to_plain_text(None), None);
    for empty in ["", "   ", "<br>", "<svg><path d='M1'/></svg>", "<!-- note -->", "&nbsp;"] {
        assert_eq!(to_plain_text(Some(empty)), None, "{empty:?}");
    }
}

#[test]
fn quotes_and_comments_may_contain_angle_brackets() {
    check(&[
        (r#"a <b title="x > y">bold</b>"#, "a bold"),
        ("a <!-- <b>hidden</b> --> b", "a b"),
        ("a<!DOCTYPE html><?xml version='1.0'?></>b", "ab"),
    ]);
}

/// A "<" inside a script opens no tag, so nothing after it may leak out or be lost.
#[test]
fn script_and_style_contents_are_never_read_as_markup() {
    check(&[
        ("a <script>if (x</svg>2) { '<br>' }</script>b", "a b"),
        ("a <STYLE>p::after { content: '<i>' }</Style >b", "a b"),
        ("a <script/>b", "a b"),
        ("a <script>never closed <b>x</b>", "a"),
    ]);
}

#[test]
fn a_self_closing_svg_hides_nothing_after_it() {
    check(&[("a <svg/>b", "a b"), ("a </svg>b", "a b"), ("a <svg><svg></svg>x</svg>b", "a b")]);
}

#[test]
fn a_plain_less_than_and_unfinished_markup_stay_readable() {
    check(&[
        ("below <50% health", "below <50% health"),
        ("a < b", "a < b"),
        ("ends in <", "ends in <"),
        ("ends in <b", "ends in <b"),
        ("ends in <!-- x", "ends in <!-- x"),
        ("ends in &", "ends in &"),
    ]);
}

#[test]
fn character_references_are_replaced() {
    check(&[
        ("&#39;&#x27;&#X27;&#39", "''''"),
        ("5&nbsp;m &times; 2 &ndash; 3&deg;", "5 m × 2 – 3°"),
        ("&quot;x&quot; &apos;y&apos; &hellip;", "\"x\" 'y' …"),
        ("&#8217;&#146;", "’’"),
        ("AT&ampT", "AT&T"),
        ("&#0;&#xD800;&#99999999999;", "\u{fffd}\u{fffd}\u{fffd}"),
        ("&amp;lt;", "&lt;"), // replaced once, not twice
    ]);
}

#[test]
fn an_unknown_reference_is_left_as_it_is() {
    check(&[("&madeup; &#; &#x; R&D &apos", "&madeup; &#; &#x; R&D &apos")]);
}

#[test]
fn non_ascii_text_never_breaks_a_boundary() {
    check(&[("é<b é='ü' ☃>☃</b>&é;<é>", "é☃&é;<é>"), ("<script>☃</☃></script>é", "é")]);
}

/// Guards the loader tests: they prove nothing if the fixture is already clean.
#[test]
fn the_fixture_really_contains_the_markup_we_strip() {
    let raw = fixture_text("assets_items_details.json");
    for tag in ["<span", "<svg", "<img", "<br>"] {
        assert!(raw.contains(tag), "{tag}");
    }
}
