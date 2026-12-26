#!/usr/bin/env python3
"""Checks the docs and the website without building gf (.github/workflows/docs.yml).

- Relative links and images in *.md and website/*.html point at a tracked
  file, and their #anchors at a heading or id. The web is not asked.
- Every page of the website loads the same site.css?v=N and site.js?v=N.

Usage: python3 scripts/check-docs.py
"""

import html
import posixpath
import re
import subprocess
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parent.parent
SKIP = ("vendor/",)


class Page(HTMLParser):
    """The links and the ids of an HTML page, or of the HTML in Markdown."""

    def __init__(self, text):
        super().__init__()
        self.links, self.ids = [], set()
        self.feed(text)

    def handle_starttag(self, tag, attrs):
        for name, value in attrs:
            if not value:
                continue
            if name == "id" or (tag == "a" and name == "name"):
                self.ids.add(value)
            elif name in ("href", "src"):
                self.links.append((self.getpos()[0], value))
            elif name == "srcset":
                for part in value.split(","):
                    self.links.append((self.getpos()[0], part.split()[0]))


def without_code(text):
    """Blanks fenced blocks and code spans, keeping the line numbers."""
    lines, fence = [], None
    for line in text.split("\n"):
        mark = re.match(r"\s*(?:>\s*)?(`{3,}|~{3,})", line)
        if fence:
            if mark and mark[1].startswith(fence):
                fence = None
            lines.append("")
        elif mark:
            fence = mark[1]
            lines.append("")
        else:
            lines.append(re.sub(r"(`+)(?!`).+?(?<!`)\1(?!`)", "", line))
    return "\n".join(lines)


def heading_ids(text):
    """The anchors GitHub gives to the headings."""
    ids, seen, fenced = set(), {}, False
    for line in text.split("\n"):
        if re.match(r"\s*(```|~~~)", line):
            fenced = not fenced
        found = None if fenced else re.match(r" {0,3}#{1,6}\s+(.*?)\s*#*\s*$", line)
        if not found:
            continue
        title = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", found[1])
        title = html.unescape(re.sub(r"</?[a-zA-Z][^>]*>", "", title))
        slug = re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")
        count = seen.get(slug, 0)
        seen[slug] = count + 1
        ids.add(f"{slug}-{count}" if count else slug)
    return ids


def read(path):
    """The links (line, target) and the anchors of a file."""
    text = (ROOT / path).read_text(encoding="utf-8")
    if path.endswith(".html"):
        page = Page(text)
        return page.links, page.ids
    prose = without_code(text)
    page = Page(prose)
    links = list(page.links)
    for number, line in enumerate(prose.split("\n"), 1):
        links += [(number, t) for t in re.findall(r"\]\(<?([^)\s>]+)", line)]
        links += [(number, t) for t in re.findall(r"^\s*\[[^\]]+\]:\s*(\S+)", line)]
    return links, page.ids | heading_ids(text)


def main():
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT, check=True, capture_output=True,
    ).stdout.decode().split("\0")
    files = {f for f in listed if f and (ROOT / f).exists()}
    folders = {"."} | {str(p) for f in files for p in Path(f).parents}
    docs = {
        f: read(f)
        for f in sorted(files)
        if f.endswith((".md", ".html")) and not f.startswith(SKIP)
    }
    errors = []
    for path, (links, _) in docs.items():
        for line, target in links:
            url = urlsplit(target)
            if url.scheme or url.netloc:
                continue
            where = posixpath.normpath(
                posixpath.join(posixpath.dirname(path), unquote(url.path))
            ) if url.path else path
            if where not in files and where not in folders:
                errors.append((path, line, f"{target}: no such file"))
            elif url.fragment and where in docs and unquote(url.fragment) not in docs[where][1]:
                errors.append((path, line, f"{target}: no such heading or id"))

    for asset in ("site.css", "site.js"):
        versions = {}
        for path, (links, _) in docs.items():
            if path.startswith("website/") and path.endswith(".html"):
                used = {t for _, t in links if urlsplit(t).path == asset}
                versions[path] = ", ".join(sorted(used)) or "none"
        if len(set(versions.values())) > 1:
            told = "; ".join(f"{p}: {v}" for p, v in versions.items())
            errors.append((min(versions), 1, f"pages load different {asset}: {told}"))

    for path, line, message in errors:
        print(f"{path}:{line}: {message}")
        print(f"::error file={path},line={line}::{message}")
    print(f"{len(docs)} files checked, {len(errors)} problems")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
