"""Tests: asset-description markup -> plain text (tracker/markup.py)."""
import pytest

from tests.fakes import fixture_text
from tracker.markup import to_plain_text


@pytest.mark.parametrize("markup, expected", [
    ('Deal <span class="highlight">bonus damage</span>.', "Deal bonus damage."),
    ("First.<br><br>Second.", "First.\n\nSecond."),
    ("First. <br/> Second.", "First.\nSecond."),
    ("wrapped\n   source\ttext", "wrapped source text"),
    ("gain <svg viewBox='0 0 1 1'>\n<path d='M1'/>\n</svg>\n<span>heal</span> now", "gain heal now"),
    ("Tom &amp; Jerry &lt;3", "Tom & Jerry <3"),
    ("a <script>alert(1)</script>b", "a b"),
    ("a <b onclick='x()'>bold", "a bold"),          # unclosed tag
])
def test_markup_becomes_plain_text(markup, expected):
    assert to_plain_text(markup) == expected


def test_image_alt_survives_when_nothing_else_says_it():
    assert to_plain_text('gain <img src="x" alt="spirit resist"/> now') == "gain spirit resist now"
    assert to_plain_text('gain <img src="x" alt="spirit resist"/>') == "gain spirit resist"


def test_image_alt_is_not_repeated_before_its_own_label():
    markup = 'gain <img src="x" alt="Spirit resist"/> <span>spirit resist</span>, too'
    assert to_plain_text(markup) == "gain spirit resist, too"


def test_an_image_without_alt_is_dropped():
    assert to_plain_text('gain <img src="x"/>speed') == "gain speed"


@pytest.mark.parametrize("empty", [None, "", "   ", "<br>", "<svg><path d='M1'/></svg>"])
def test_nothing_to_show_is_none(empty):
    assert to_plain_text(empty) is None


def test_the_fixture_really_contains_the_markup_we_strip():
    """Guards the loader tests: they prove nothing if the fixture is already clean."""
    raw = fixture_text("assets_items_details.json")
    assert all(tag in raw for tag in ("<span", "<svg", "<img", "<br>"))
