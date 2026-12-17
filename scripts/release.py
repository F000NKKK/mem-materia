#!/usr/bin/env python3
"""Prepare or publish the synchronized Mem Materia workspace (Python 3.11+)."""
import argparse
import hashlib
from datetime import datetime, timezone
from io import BytesIO
import json
from pathlib import Path
import re
import subprocess
import tarfile
import time
import tomllib
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
REPO = "F000NKKK/mem-materia"
REMOTE = f"https://github.com/{REPO}"
BRANCH = "master"
CRATES = ("mem-materia-core", "mem-materia-platform", "mem-materia-backend-native", "mem-materia")
VERSION = re.compile(r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)")
UNRELEASED = re.compile(r"^## \[Unreleased\][ \t]*\n", re.MULTILINE)
AGENT = f"mem-materia release ({REMOTE})"


def run(*args, capture=False, check=True):
    return subprocess.run(
        args, cwd=ROOT, check=check, text=True,
        stdout=subprocess.PIPE if capture else None,
    )


def git(*args):
    return run("git", *args, capture=True).stdout.strip()


def workspace():
    data = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    version = data["package"]["version"]
    if not VERSION.fullmatch(version):
        raise ValueError(f"Invalid workspace version: {version}")
    paths = sorted(ROOT.glob("crates/*/Cargo.toml"))
    packages = [tomllib.loads(p.read_text(encoding="utf-8"))["package"] for p in paths]
    if (len(packages) != len(CRATES)
            or {p["name"] for p in packages} != set(CRATES)
            or any(p["version"] != {"workspace": True} for p in packages)
            or any(data["dependencies"][name]["version"] != version for name in CRATES[:-1])):
        raise ValueError("Check the synchronized manifests and the workspace publication order")
    return version


def next_version(old, level):
    parts = list(map(int, old.split(".")))
    index = ("major", "minor", "patch").index(level)
    parts[index] += 1
    parts[index + 1:] = [0] * (2 - index)
    return ".".join(map(str, parts))


def release_notes(changelog, version):
    heading = re.compile(r"^## \[" + re.escape(version) + r"\] - \d{4}-\d\d-\d\d[ \t]*\n", re.MULTILINE)
    found = list(heading.finditer(changelog))
    if len(found) != 1:
        raise ValueError(f"Expected exactly one dated CHANGELOG entry for {version}")
    entries = changelog[found[0].end():]
    notes = re.split(r"^## |^\[[^]\n]+\]: ", entries, maxsplit=1, flags=re.MULTILINE)[0].strip()
    if not notes:
        raise ValueError(f"Empty release notes for {version}")
    return notes


def close_changelog(text, version, supplied=None):
    if re.search(r"^## \[" + re.escape(version) + r"\]", text, re.MULTILINE):
        raise ValueError(f"CHANGELOG already contains {version}")
    headings = list(UNRELEASED.finditer(text))
    if len(headings) > 1:
        raise ValueError("Multiple Unreleased sections")
    start = headings[0].start() if headings else text.find("\n## ") + 1
    if headings:
        tail = text[headings[0].end():]
        next_heading = re.search(r"^## |^\[[^]\n]+\]: ", tail, re.MULTILINE)
        stop = headings[0].end() + (next_heading.start() if next_heading else len(tail))
        pending = text[headings[0].end():stop].strip()
    else:
        if start == 0:
            raise ValueError("Missing versioned CHANGELOG")
        stop, pending = start, ""
    if supplied is not None and pending:
        raise ValueError("Use the existing Unreleased entries or --notes, not both")
    pending = (supplied if supplied is not None else pending).strip()
    if not pending or re.search(r"^## |^\[[^]\n]+\]: ", pending, re.MULTILINE):
        raise ValueError("Add release notes under Unreleased or supply --notes")
    date = datetime.now(timezone.utc).date().isoformat()
    result = f"{text[:start]}## [Unreleased]\n\n## [{version}] - {date}\n\n{pending}\n\n{text[stop:]}"
    result = result.rstrip() + f"\n[{version}]: {REMOTE}/releases/tag/v.{version}\n"
    if release_notes(result, version) != pending:
        raise ValueError("Could not close the CHANGELOG entry")
    return result


def close_prepared(text, version):
    """Date a version prepared by hand without bumping it a second time."""
    heading = re.compile(r"^## \[" + re.escape(version) + r"\] - Unreleased[ \t]*$", re.MULTILINE)
    date = datetime.now(timezone.utc).date().isoformat()
    result, count = heading.subn(f"## [{version}] - {date}", text)
    if count > 1:
        raise ValueError(f"Multiple prepared headings for {version}")
    if not count:
        return None
    release_notes(result, version)
    # A hand-prepared version may link to compare/...HEAD. Freeze that
    # reference to its immutable release tag, and restore the next cycle's
    # Unreleased section without duplicating an existing one.
    link = f"[{version}]:"
    canonical = f"{link} {REMOTE}/releases/tag/v.{version}"
    result, links = re.subn(r"^" + re.escape(link) + r"[^\n]*$", canonical, result,
                            flags=re.MULTILINE)
    if links > 1:
        raise ValueError(f"Multiple CHANGELOG links for {version}")
    if not links:
        result = result.rstrip() + f"\n{canonical}\n"
    unreleased = list(UNRELEASED.finditer(result))
    if len(unreleased) > 1:
        raise ValueError("Multiple Unreleased sections")
    if not unreleased:
        start = result.index(f"## [{version}]")
        result = result[:start] + "## [Unreleased]\n\n" + result[start:]
    return result


def bump_files(old, version, notes):
    root_path = ROOT / "Cargo.toml"
    before = root_path.read_text(encoding="utf-8")
    # Only replace Cargo version attributes, not similar strings in paths, URLs,
    # package names, or the Rust MSRV. All internal versions are checked again.
    pattern = r'(\bversion[ \t]*=[ \t]*")' + re.escape(old) + r'(")'
    after, count = re.subn(pattern, lambda m: m[1] + version + m[2], before)
    old_toml = tomllib.loads(before)["workspace"]
    expected = 1 + sum(
        dep.get("version") == old for dep in old_toml["dependencies"].values()
        if isinstance(dep, dict) and "path" in dep
    )
    if count != expected:
        raise ValueError("Unexpected manifest version matches")
    paths = [ROOT / "README.md", ROOT / "README.ru.md", *(ROOT / "crates").glob("*/README*.md")]
    changes = {root_path: after}
    for path in paths:
        text = path.read_text(encoding="utf-8")
        updated, count = re.subn(r"(?<!\d)(?<!\d\.)" + re.escape(old) + r"(?!\d|\.\d)", version, text)
        if not count:
            raise ValueError(f"No {old} release version in {path.relative_to(ROOT)}")
        changes[path] = updated
    changelog = ROOT / "CHANGELOG.md"
    changes[changelog] = close_changelog(changelog.read_text(encoding="utf-8"), version, notes)
    return changes


def registry_archive(crate, version):
    url = f"https://crates.io/api/v1/crates/{crate}/{version}"
    try:
        with urlopen(Request(url, headers={"User-Agent": AGENT}), timeout=20) as response:
            published = json.loads(response.read(64 * 1024))["version"]
    except HTTPError as error:
        if error.code == 404:
            return None
        raise
    if published["yanked"]:
        raise ValueError(f"{crate} {version} is yanked; refusing to tag")
    url = f"https://static.crates.io/crates/{crate}/{crate}-{version}.crate"
    with urlopen(Request(url, headers={"User-Agent": AGENT}), timeout=20) as response:
        archive = response.read(16 * 1024 * 1024 + 1)
    if len(archive) > 16 * 1024 * 1024:
        raise ValueError(f"Registry archive for {crate} is unexpectedly large")
    if hashlib.sha256(archive).hexdigest() != published["checksum"]:
        raise ValueError(f"Registry archive for {crate} failed checksum verification")
    with tarfile.open(fileobj=BytesIO(archive), mode="r:gz") as packed:
        vcs = packed.extractfile(f"{crate}-{version}/.cargo_vcs_info.json")
        if vcs is None:
            raise ValueError(f"Registry archive for {crate} has no VCS metadata")
        return json.loads(vcs.read(64 * 1024))["git"]


def check_published(crate, version, commit):
    vcs = registry_archive(crate, version)
    if vcs is None:
        return False
    if vcs["sha1"] != commit or vcs.get("dirty", False):
        raise ValueError(f"{crate} {version} was published from another or dirty commit")
    return True


def publish_crates(crates, version, commit):
    # Check every existing archive before publishing the first missing crate.
    # This also makes retries safe after a partial publication.
    missing = [crate for crate in crates if not check_published(crate, version, commit)]
    for crate in missing:
        run("cargo", "publish", "--locked", "--registry", "crates-io", "-p", crate)
        for _ in range(12):
            if check_published(crate, version, commit):
                break
            time.sleep(5)
        else:
            raise ValueError(f"{crate} {version} is not visible yet; retry with --publish")
    if not all(check_published(crate, version, commit) for crate in crates):
        raise ValueError("Not every workspace archive is published")


def clean_main():
    if git("symbolic-ref", "--short", "HEAD") != BRANCH:
        raise ValueError(f"Release must run on {BRANCH}")
    allowed = {REMOTE, REMOTE + ".git", f"git@github.com:{REPO}.git", f"ssh://git@github.com/{REPO}.git"}
    if any(git("remote", "get-url", *opts, "origin") not in allowed for opts in ((), ("--push",))):
        raise ValueError("origin is not the canonical Mem Materia repository")


def preflight():
    run("cargo", "generate-lockfile")
    run("python3", "scripts/check_architecture.py", "--self-test")
    run("python3", "-B", "scripts/test_release.py")
    run("python3", "scripts/check_architecture.py")
    run("cargo", "fmt", "--all", "--check")
    run("cargo", "test", "--locked", "--workspace", "--all-features")
    run("cargo", "test", "--locked", "--workspace", "--no-default-features")
    run("cargo", "doc", "--locked", "--workspace", "--all-features", "--no-deps")
    run("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings")
    run("cargo", "package", "--locked", "--allow-dirty", "--workspace", "--list")
    run("cargo", "package", "--locked", "--allow-dirty", "--workspace")


def remote_ref(ref):
    refs = git("ls-remote", "origin", ref).splitlines()
    return refs[0].split()[0] if refs else None


def verify_tag(tag, commit):
    ref = f"refs/tags/{tag}"
    remote_tag = remote_ref(ref + "^{}") or remote_ref(ref)
    if remote_tag and remote_tag != commit:
        raise ValueError(f"Remote tag {tag} points at a different commit")
    local = run("git", "rev-parse", "--verify", "--quiet", ref + "^{}", capture=True, check=False)
    if local.returncode == 0 and local.stdout.strip() != commit:
        raise ValueError(f"Local tag {tag} points at a different commit")
    return local.returncode == 0, remote_tag is not None


def publish_release(version, crates, notes, commit):
    tag = f"v.{version}"
    local, remote = verify_tag(tag, commit)
    publish_crates(crates, version, commit)
    if not remote:
        if not local:
            run("git", "tag", "-a", tag, commit, "-m", f"Mem Materia {version}")
        run("git", "push", "origin", f"refs/tags/{tag}")
    if not verify_tag(tag, commit)[1]:
        raise ValueError(f"Remote tag {tag} could not be verified")
    view = run("gh", "release", "view", tag, "--repo", REPO, capture=True, check=False)
    if view.returncode != 0:
        run("gh", "release", "create", tag, "--repo", REPO, "--verify-tag", "--latest",
            "--title", f"Mem Materia {version}", "--notes", notes)
    print(f"Release verified: {REMOTE}/releases/tag/{tag}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bump", choices=("patch", "minor", "major"))
    parser.add_argument("--notes", type=Path, help="override an empty or absent Unreleased section")
    parser.add_argument("--publish", action="store_true", help="publish the committed workspace and tag it")
    parser.add_argument("--finalize", action="store_true", help="date an already prepared version without bumping")
    parser.add_argument("--dry-run", action="store_true", help="print the exact plan without writing or publishing")
    args = parser.parse_args()
    if not (args.bump or args.publish or args.finalize or args.dry_run) or (args.notes and not args.bump):
        parser.error("Use --bump, --publish, --finalize, or --dry-run; --notes requires --bump")
    if args.bump and args.finalize:
        parser.error("--bump and --finalize are mutually exclusive")
    old, crates = workspace(), CRATES
    version = next_version(old, args.bump) if args.bump else old
    if args.publish and not args.dry_run:
        # Fail before touching version files when GitHub authorization is absent.
        run("gh", "auth", "status", "--hostname", "github.com")
    supplied = args.notes.read_text(encoding="utf-8") if args.notes else None
    changes = bump_files(old, version, supplied) if args.bump else {}
    if not args.bump and (args.publish or args.finalize):
        changelog = ROOT / "CHANGELOG.md"
        closed = close_prepared(changelog.read_text(encoding="utf-8"), version)
        if closed is not None:
            changes[changelog] = closed
        elif args.finalize:
            raise ValueError(f"No prepared, undated CHANGELOG entry for {version}")
    print(f"Version: {old} -> {version}; publication order: {', '.join(crates)}")
    if args.dry_run:
        if args.publish:
            changelog = ROOT / "CHANGELOG.md"
            planned = changes.get(changelog, changelog.read_text(encoding="utf-8"))
            release_notes(planned, version)
        for path in changes:
            print(f"Would update {path.relative_to(ROOT)}")
        if args.publish:
            print(f"Would publish crates.io archives, then tag and release v.{version}")
        return
    if git("status", "--porcelain"):
        raise ValueError("Start from a clean checkout; local edits must not be included")
    if args.publish:
        clean_main()
        before = git("rev-parse", "HEAD")
        # A previous bump may already be committed and need publication.
        remote = remote_ref(f"refs/heads/{BRANCH}")
        if remote != before:
            raise ValueError("Check out the exact origin/master tip before publishing")
        if args.bump and not all(registry_archive(crate, old) is not None for crate in crates):
            raise ValueError("Current release is incomplete; resume it with --publish")
        if changes and any(registry_archive(crate, version) is not None for crate in crates):
            raise ValueError("Target version already exists in crates.io; do not rewrite its release commit")
    for path, content in changes.items():
        path.write_text(content, encoding="utf-8")
    if workspace() != version:
        raise ValueError("Written version does not match the release plan")
    notes = release_notes((ROOT / "CHANGELOG.md").read_text(encoding="utf-8"), version)
    preflight()
    if not args.publish:
        print("Prepared metadata; review and commit it before running --publish.")
        return
    if changes:
        paths = [str(path.relative_to(ROOT)) for path in changes]
        run("git", "add", "--", *paths)
        run("git", "commit", "-m", f"chore(release): Mem Materia {version}", "--", *paths)
    if git("status", "--porcelain"):
        raise ValueError("Unexpected changes during release checks")
    commit = git("rev-parse", "HEAD")
    if remote_ref(f"refs/heads/{BRANCH}") != remote:
        raise ValueError(f"origin/{BRANCH} changed during release checks")
    if changes:
        run("git", "push", "origin", f"HEAD:refs/heads/{BRANCH}")
    if remote_ref(f"refs/heads/{BRANCH}") != commit:
        raise ValueError("Cannot verify the release commit on GitHub")
    publish_release(version, crates, notes, commit)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError, KeyError) as error:
        raise SystemExit(f"release: {error}")
