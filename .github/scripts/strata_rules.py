#!/usr/bin/env python3
"""Check the Strata repository rules that no off-the-shelf tool covers.

Run from the repository root. Settings live in `.strata-rules.toml`; the rules behind
each check are listed in docs/rules/README.md ("Checks without a dedicated tool").

Usage:
    python3 .github/scripts/strata_rules.py check [--source DIR]
    python3 .github/scripts/strata_rules.py sync [--source DIR]
    python3 .github/scripts/strata_rules.py pr [--base SHA] [--head SHA] [--title T] [--labels A,B]
    python3 .github/scripts/strata_rules.py soft-limits

`--source` is the directory that holds the canonical rule files: the repository itself
in `strata`, a checkout of `strata-ui/strata` (CANONICAL_URL) at the pinned ref in satellite
repositories. `pr` (alias `mr`) reads the pull request from the GitHub Actions event payload
(GITHUB_EVENT_PATH of a `pull_request` or `pull_request_target` event) and, for the archived
GitLab setup, from the predefined CI_MERGE_REQUEST_* variables, unless the options are given.
Requires Python 3.11 or newer and no third-party packages.
"""

from __future__ import annotations

import argparse
import ast
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import cast

MANIFEST = Path(".strata-rules.toml")
CANONICAL_URL = "https://github.com/strata-ui/strata.git"
CODE_SUFFIXES = frozenset(
    {".rs", ".py", ".pyi", ".ts", ".tsx", ".js", ".mjs", ".cjs", ".kdl", ".wgsl", ".c", ".h"}
    | {".toml", ".yml", ".yaml"}
)
SKIP_DIRS = frozenset({".git", ".strata-canonical", ".venv", "__pycache__", "node_modules"})
# Marker words are assembled from parts so that this file does not flag itself.
MARKER_RE = re.compile(
    r"\b(" + "|".join(("TO" + "DO", "FIX" + "ME", "X" + "XX", "HA" + "CK")) + r")\b"
)
MARKER_OK_RE = re.compile(r"\bTO" + r"DO\((#\d+|[\w.-]+/[\w.-]+#\d+)\): \S")
UNSAFE_ALLOW_RE = re.compile(r"#!?\[\s*(allow|expect)\s*\([^\]]*\bunsafe_code\b")
LINK_RE = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
HEADING_RE = re.compile(r"^#{1,6}\s+(.*?)\s*#*\s*$")
TITLE_RE = re.compile(r"^(?P<type>[a-z]+)(\([a-z0-9,-]+\))?(?P<bang>!)?: ")
# Authors exempt from the DCO check: GitHub Apps and bots such as Dependabot and
# github-actions (`<id>+<name>[bot]@users.noreply.github.com`) and the GitLab project and group
# access token bots of the archived GitLab setup. `[mr] bot_emails` adds patterns.
BOT_EMAIL_RE = re.compile(
    r"(\[bot\]@users\.noreply\.github\.com$)|(^(project|group)_\d+_bot(_\w+)?@noreply\.)"
)
HARDWARE_BACKLOG = "Hardware verification backlog"
LEVELS = frozenset({"error", "warning"})
EM_DASH = chr(0x2014)  # written as a code point so this file passes its own check
SOFT_FILE_LINES = 500
SOFT_FUNCTION_LINES = 60


class ConfigError(Exception):
    """Raised when `.strata-rules.toml` is missing or malformed."""


@dataclass(frozen=True)
class SyncEntry:
    """One canonical file, block or TOML table that this repository mirrors."""

    mode: str
    source: str
    target: str
    name: str


@dataclass(frozen=True)
class Config:
    """Parsed `.strata-rules.toml`."""

    sync: tuple[SyncEntry, ...]
    unsafe_allowed: tuple[str, ...]
    english_docs: tuple[str, ...]
    rules_paths: tuple[str, ...]
    conformance_required_for: tuple[str, ...]
    conformance_dir: str
    bot_emails: tuple[str, ...] = ()
    signoff_level: str = "error"
    hardware_level: str = "error"


@dataclass(frozen=True)
class Finding:
    """A rule violation (or a soft-limit warning) at a file position."""

    path: str
    line: int
    message: str
    level: str = "error"

    def render(self) -> str:
        """Format the finding as `path:line: level: message`."""
        return f"{self.path}:{self.line}: {self.level}: {self.message}"

    def annotation(self) -> str:
        """Format the finding as a GitHub Actions workflow command (shown on the PR diff)."""
        message = self.message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
        if self.line > 0:
            return f"::{self.level} file={self.path},line={self.line}::{message}"
        return f"::{self.level}::{message}"


def _table(data: dict[str, object], key: str) -> dict[str, object]:
    value = data.get(key, {})
    if not isinstance(value, dict):
        msg = f"[{key}] must be a table"
        raise ConfigError(msg)
    return cast("dict[str, object]", value)


def _strings(data: dict[str, object], key: str) -> tuple[str, ...]:
    value = data.get(key, [])
    if not isinstance(value, list) or not all(isinstance(v, str) for v in value):  # pyright: ignore[reportUnknownVariableType]
        msg = f"{key} must be a list of strings"
        raise ConfigError(msg)
    return tuple(cast("list[str]", value))


def _level(data: dict[str, object], key: str) -> str:
    value = data.get(key, "error")
    if value not in LEVELS:
        msg = f"{key} must be one of {sorted(LEVELS)}"
        raise ConfigError(msg)
    return str(value)


def load_config(path: Path = MANIFEST) -> Config:
    """Read and validate the manifest."""
    if not path.is_file():
        msg = f"{path} not found; run from the repository root"
        raise ConfigError(msg)
    data = cast("dict[str, object]", tomllib.loads(path.read_text(encoding="utf-8")))
    checks, mr = _table(data, "checks"), _table(data, "mr")
    raw_sync = data.get("sync", [])
    if not isinstance(raw_sync, list):
        msg = "[[sync]] must be an array of tables"
        raise ConfigError(msg)
    entries: list[SyncEntry] = []
    for raw in cast("list[object]", raw_sync):
        if not isinstance(raw, dict):
            msg = "each [[sync]] entry must be a table"
            raise ConfigError(msg)
        item = cast("dict[str, object]", raw)
        fields = [str(item.get(k, "")) for k in ("mode", "source", "target", "name")]
        if fields[0] not in {"file", "block", "table"} or not fields[1] or not fields[2]:
            msg = f"invalid [[sync]] entry: {item}"
            raise ConfigError(msg)
        entries.append(SyncEntry(*fields))
    return Config(
        sync=tuple(entries),
        unsafe_allowed=_strings(checks, "unsafe_allowed"),
        english_docs=_strings(checks, "english_docs"),
        rules_paths=_strings(mr, "rules_paths"),
        conformance_required_for=_strings(mr, "conformance_required_for"),
        conformance_dir=str(mr.get("conformance_dir", "conformance/")),
        bot_emails=_strings(mr, "bot_emails"),
        signoff_level=_level(mr, "signoff_level"),
        hardware_level=_level(mr, "hardware_level"),
    )


def repo_files() -> list[Path]:
    """List tracked files (git), or all files outside SKIP_DIRS without git."""
    git = shutil.which("git")
    if git:
        result = subprocess.run(  # noqa: S603 (fixed arguments)
            [git, "ls-files", "-z"], capture_output=True, text=True, check=False
        )
        if result.returncode == 0 and result.stdout:
            return sorted(Path(p) for p in result.stdout.split("\0") if p)
    files: list[Path] = []
    for dirpath, dirnames, filenames in os.walk("."):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS and d != "target"]
        files.extend(Path(dirpath, f).relative_to(".") for f in filenames)
    return sorted(files)


def _under(path: Path, prefixes: tuple[str, ...]) -> bool:
    text = path.as_posix()
    roots = [p.rstrip("/") for p in prefixes]
    return any(r in {"", "."} or text == r or text.startswith(r + "/") for r in roots)


def block_span(text: str, name: str) -> tuple[int, int] | None:
    """Offsets of the text between `<!-- SYNCED:name -->` and `<!-- /SYNCED:name -->`."""
    match = re.search(
        rf"<!-- SYNCED:{re.escape(name)} -->\n(.*?)<!-- /SYNCED:{re.escape(name)} -->",
        text,
        re.DOTALL,
    )
    return match.span(1) if match else None


def _lookup(data: object, dotted: str) -> object:
    for part in dotted.split("."):
        if not isinstance(data, dict):
            return None
        data = cast("dict[str, object]", data).get(part)
    return data


def check_sync(cfg: Config, source: Path, *, write: bool) -> list[Finding]:
    """Compare (or rewrite) every mirrored file, block and table with its canonical source."""
    findings: list[Finding] = []
    for entry in cfg.sync:
        src, dst = source / entry.source, Path(entry.target)
        if not src.is_file() or not dst.is_file():
            missing = (
                f"{src} (clone {CANONICAL_URL} at canonical_ref)" if not src.is_file() else dst
            )
            findings.append(Finding(entry.target, 1, f"sync: missing {missing}"))
            continue
        src_text, dst_text = src.read_text(encoding="utf-8"), dst.read_text(encoding="utf-8")
        if entry.mode == "table":
            src_table = _lookup(tomllib.loads(src_text), entry.name)
            if src_table != _lookup(tomllib.loads(dst_text), entry.name):
                # TOML cannot be rewritten without a third-party library: copy tables by hand.
                message = f"sync: [{entry.name}] differs from {entry.source}; copy it by hand"
                findings.append(Finding(entry.target, 1, message, "warning" if write else "error"))
            continue
        if entry.mode == "file":
            expected = src_text
        else:
            src_span, dst_span = block_span(src_text, entry.name), block_span(dst_text, entry.name)
            if src_span is None or dst_span is None:
                findings.append(Finding(entry.target, 1, f"sync: block '{entry.name}' missing"))
                continue
            block = src_text[src_span[0] : src_span[1]]
            expected = dst_text[: dst_span[0]] + block + dst_text[dst_span[1] :]
        if expected != dst_text:
            if write:
                dst.write_text(expected, encoding="utf-8", newline="\n")
            else:
                findings.append(
                    Finding(entry.target, 1, f"sync: differs from {entry.source}; run `sync`")
                )
    return findings


def _strip_code(text: str) -> list[str]:
    lines, fenced = [], False
    for line in text.splitlines():
        if line.lstrip().startswith("```"):
            fenced = not fenced
            lines.append("")
            continue
        lines.append("" if fenced else re.sub(r"`[^`]*`", "", line))
    return lines


def anchors(path: Path) -> set[str]:
    """GitHub heading anchors of a Markdown file.

    Runs of hyphens are kept as GitHub renders them; GitLab collapsed them, and both spellings
    are accepted while documents written for GitLab are still being rebased.
    """
    seen: dict[str, int] = {}
    for line in _strip_code(path.read_text(encoding="utf-8")):
        match = HEADING_RE.match(line)
        if match:
            slug = re.sub(r"[^\w\- ]", "", match.group(1).lower()).replace(" ", "-")
            collapsed = re.sub(r"-{2,}", "-", slug)
            if collapsed != slug:
                seen[collapsed] = seen.get(collapsed, -1) + 1
            seen[slug] = seen.get(slug, -1) + 1
    result: set[str] = set()
    for slug, count in seen.items():
        result.update([slug] + [f"{slug}-{n}" for n in range(1, count + 1)])
    return result


def check_links(cfg: Config, files: list[Path]) -> list[Finding]:
    """Relative links in English Markdown files must point to existing files and headings."""
    findings: list[Finding] = []
    for path in (f for f in files if f.suffix == ".md" and _under(f, cfg.english_docs)):
        for number, line in enumerate(_strip_code(path.read_text(encoding="utf-8")), 1):
            for target in LINK_RE.findall(line):
                if re.match(r"^[a-z][a-z0-9+.-]*:", target):
                    continue
                file_part, _, fragment = target.partition("#")
                dest = path.parent / file_part if file_part else path
                if not dest.exists():
                    findings.append(Finding(str(path), number, f"broken link: {target}"))
                elif fragment and dest.suffix == ".md" and fragment not in anchors(dest):
                    findings.append(Finding(str(path), number, f"unknown anchor: {target}"))
    return findings


def check_text_rules(cfg: Config, files: list[Path]) -> list[Finding]:
    """Marker comments need an issue, unsafe is allowed only where configured, no em dashes."""
    findings: list[Finding] = []
    for path in files:
        is_code = path.suffix in CODE_SUFFIXES
        is_doc = _under(path, cfg.english_docs)
        if not (is_code or is_doc) or not path.is_file():
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        for number, line in enumerate(text.splitlines(), 1):
            if is_code and MARKER_RE.search(line) and not MARKER_OK_RE.search(line):
                findings.append(
                    Finding(str(path), number, "marker comment must read `TODO(#123): ...`")
                )
            if (
                path.suffix == ".rs"
                and UNSAFE_ALLOW_RE.search(line)
                and not _under(path, cfg.unsafe_allowed)
            ):
                findings.append(
                    Finding(
                        str(path), number, "unsafe_code may only be allowed in FFI/platform modules"
                    )
                )
            if is_doc and EM_DASH in line:
                findings.append(
                    Finding(str(path), number, "em dash: use a comma, colon or parentheses")
                )
    return findings


def check_crate_lints(files: list[Path]) -> list[Finding]:
    """Every workspace member crate inherits `[workspace.lints]`."""
    findings: list[Finding] = []
    for path in (f for f in files if f.name == "Cargo.toml"):
        data = cast("dict[str, object]", tomllib.loads(path.read_text(encoding="utf-8")))
        if (
            "package" in data
            and "workspace" not in data
            and _lookup(data, "lints.workspace") is not True
        ):
            findings.append(Finding(str(path), 1, "add `[lints] workspace = true`"))
    return findings


def _git(*args: str) -> str:
    git = shutil.which("git") or "git"
    return subprocess.run([git, *args], capture_output=True, text=True, check=True).stdout  # noqa: S603


def check_mr(cfg: Config, base: str, head: str, title: str, labels: set[str]) -> list[Finding]:
    """Pull request rules from docs/rules/git-and-prs.md and docs/rules/testing.md."""
    findings: list[Finding] = []
    commits = _git("rev-list", "--no-merges", f"{base}..{head}").split()
    messages: list[str] = []
    for sha in commits:
        author, _, message = _git("show", "-s", "--format=%ae%n%B", sha).partition("\n")
        messages.append(message)
        is_bot = BOT_EMAIL_RE.match(author) is not None or any(
            re.search(pattern, author) for pattern in cfg.bot_emails
        )
        if not is_bot and not re.search(r"^Signed-off-by: .+ <.+>$", message, re.MULTILINE):
            text = f"commit {sha[:10]} lacks a DCO `Signed-off-by` line"
            findings.append(Finding("PR", 0, text, cfg.signoff_level))
    match = TITLE_RE.match(title)
    if (
        match
        and match["bang"]
        and not any(re.search(r"^BREAKING CHANGE: ", m, re.MULTILINE) for m in messages)
    ):
        findings.append(
            Finding("PR", 0, "title has `!` but no commit has a `BREAKING CHANGE:` footer")
        )
    changed = [Path(p) for p in _git("diff", "--name-only", f"{base}...{head}").split()]
    if any(_under(p, cfg.rules_paths) for p in changed) and "rules" not in labels:
        findings.append(Finding("PR", 0, "rule files changed: add the `rules` label"))
    if "needs-hardware-verification" in labels:
        if cfg.hardware_level == "error":
            text = (
                "label `needs-hardware-verification`: waiting for manual hardware verification "
                "(testing.md); a maintainer removes the label, then re-runs the checks"
            )
        else:
            text = (
                "label `needs-hardware-verification`: list the spec 27.3 items of this PR in the "
                f"issue '{HARDWARE_BACKLOG}' (migration exception, git-and-prs.md); "
                "merging is not blocked"
            )
        findings.append(Finding("PR", 0, text, cfg.hardware_level))
    needs_conformance = match is not None and match["type"] in {"feat", "fix"}
    if needs_conformance and any(_under(p, cfg.conformance_required_for) for p in changed):
        touched = any(_under(p, (cfg.conformance_dir,)) for p in changed)
        if not touched and "no-conformance-change" not in labels:
            findings.append(Finding("PR", 0, "behavior change without conformance test (N8)"))
    return findings


def soft_limits(files: list[Path]) -> list[Finding]:
    """Report files over 500 lines and Python functions over 60 lines (never fails)."""
    findings: list[Finding] = []
    for path in (f for f in files if f.suffix in CODE_SUFFIXES - {".toml", ".yml", ".yaml"}):
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        if (count := text.count("\n")) > SOFT_FILE_LINES:
            message = f"{count} lines (soft limit {SOFT_FILE_LINES})"
            findings.append(Finding(str(path), 1, message, "warning"))
        if path.suffix == ".py":
            for node in ast.walk(ast.parse(text)):
                if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef):
                    length = (node.end_lineno or node.lineno) - node.lineno + 1
                    if length > SOFT_FUNCTION_LINES:
                        message = f"function {node.name}: {length} lines (soft limit {SOFT_FUNCTION_LINES})"
                        findings.append(Finding(str(path), node.lineno, message, "warning"))
    return findings


def github_pull_request() -> dict[str, str]:
    """Base, head, title and labels of the pull request in the GitHub Actions event payload."""
    path = os.environ.get("GITHUB_EVENT_PATH", "")
    if not os.environ.get("GITHUB_EVENT_NAME", "").startswith("pull_request") or not path:
        return {}
    event = cast("dict[str, object]", json.loads(Path(path).read_text(encoding="utf-8")))
    pr = cast("dict[str, object]", event.get("pull_request") or {})
    base = cast("dict[str, object]", pr.get("base") or {})
    head = cast("dict[str, object]", pr.get("head") or {})
    labels = cast("list[dict[str, object]]", pr.get("labels") or [])
    return {
        "base": str(base.get("sha", "")),
        "head": str(head.get("sha", "")),
        "title": str(pr.get("title", "")),
        "labels": ",".join(str(label.get("name", "")) for label in labels),
    }


def main(argv: list[str] | None = None) -> int:
    """Command-line entry point; returns the process exit code."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0] if __doc__ else None)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("check", "sync"):
        sub.add_parser(name).add_argument("--source", type=Path, default=Path())
    env = os.environ.get
    github = github_pull_request()
    pr = sub.add_parser("pr", aliases=["mr"])
    pr.add_argument(
        "--base", default=github.get("base") or env("CI_MERGE_REQUEST_DIFF_BASE_SHA", "")
    )
    head = env("CI_MERGE_REQUEST_SOURCE_BRANCH_SHA") or env("CI_COMMIT_SHA", "")
    pr.add_argument("--head", default=github.get("head") or head)  # branch tip, not a merge ref
    pr.add_argument("--title", default=github.get("title") or env("CI_MERGE_REQUEST_TITLE", ""))
    pr.add_argument("--labels", default=github.get("labels") or env("CI_MERGE_REQUEST_LABELS", ""))
    sub.add_parser("soft-limits")
    args = parser.parse_args(argv)
    try:
        cfg = load_config()
    except ConfigError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    files = repo_files()
    if args.command == "soft-limits":
        for finding in soft_limits(files):
            print(finding.render())
        return 0
    if args.command in {"pr", "mr"}:
        if not (args.base and args.head and args.title):
            print(
                "error: pass --base, --head and --title outside pull request workflows",
                file=sys.stderr,
            )
            return 2
        labels = {label.strip() for label in str(args.labels).split(",") if label.strip()}
        findings = check_mr(cfg, str(args.base), str(args.head), str(args.title), labels)
    else:
        write = args.command == "sync"
        findings = check_sync(cfg, Path(args.source), write=write)
        if not write:
            findings += (
                check_links(cfg, files) + check_text_rules(cfg, files) + check_crate_lints(files)
            )
    annotate = os.environ.get("GITHUB_ACTIONS") == "true"
    for finding in findings:
        print(finding.annotation() if annotate else finding.render())
    return 1 if any(finding.level == "error" for finding in findings) else 0


if __name__ == "__main__":
    sys.exit(main())
