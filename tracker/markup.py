"""Asset-description markup -> plain text.

The assets API writes item text as HTML fragments (highlight spans, line breaks,
inline SVG icons). This is the ONLY place that markup is handled: text is cleaned
once, on load, so nothing downstream ever holds HTML and the frontend has nothing
to render unsafely. Parsing and keeping only the text is safer than an allow-list
of tags, because a tag nobody thought of is dropped rather than let through.
"""
import re
from html.parser import HTMLParser

_SKIPPED_ELEMENTS = {"svg", "script", "style"}   # their contents are not prose


class _TextExtractor(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self._skip_depth = 0
        self._pending_alt: str | None = None

    def handle_starttag(self, tag, attrs):
        if tag in _SKIPPED_ELEMENTS:
            self._skip_depth += 1
        elif tag == "br":
            self._flush_alt()
            self.parts.append("\n")
        elif tag == "img":
            self._flush_alt()
            self._pending_alt = dict(attrs).get("alt")

    def handle_endtag(self, tag):
        if tag in _SKIPPED_ELEMENTS and self._skip_depth:
            self._skip_depth -= 1

    def handle_data(self, data):
        if self._skip_depth:
            return
        if data.strip():
            # An icon is normally followed by a label with the same words.
            if self._pending_alt and data.strip().lower().startswith(self._pending_alt.lower()):
                self._pending_alt = None
            self._flush_alt()
        # Only <br> breaks a line; newlines in the source are just wrapping.
        self.parts.append(re.sub(r"\s+", " ", data))

    def close(self):
        super().close()
        self._flush_alt()

    def _flush_alt(self) -> None:
        if self._pending_alt:
            self.parts.append(self._pending_alt)
        self._pending_alt = None


def to_plain_text(markup: str | None) -> str | None:
    """The readable text of an HTML fragment, or None when there is none."""
    if not markup:
        return None
    parser = _TextExtractor()
    parser.feed(markup)
    parser.close()
    lines = [re.sub(r" +", " ", line).strip() for line in "".join(parser.parts).split("\n")]
    return "\n".join(lines).strip() or None
