"""Offline regression for workspace bump and partial publication."""
import hashlib
from io import BytesIO
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import tarfile
import unittest
from unittest.mock import patch

import release


class ReleaseTests(unittest.TestCase):
    def test_workspace_bump_updates_all_readmes_and_closes_notes(self):
        old = release.workspace()
        new = release.next_version(old, "minor")
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for path in [release.ROOT / "Cargo.toml", *release.ROOT.glob("README*.md"),
                         *release.ROOT.glob("crates/*/README*.md")]:
                target = root / path.relative_to(release.ROOT)
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, target)
            log = root / "CHANGELOG.md"
            log.write_text(f"## [Unreleased]\n\n- Planned fixture update.\n\n"
                           f"## [{old}] - 2026-01-01\n\n- Existing release.\n",
                           encoding="utf-8")
            with patch.object(release, "ROOT", root):
                files = release.bump_files(old, new, None)
            self.assertEqual(len(files), 8)
            for path, content in files.items():
                if path.name.startswith("README"):
                    self.assertIn(new, content, path)
            self.assertIn("## [Unreleased]", files[log])
            self.assertEqual(release.release_notes(files[log], old), "- Existing release.")
            self.assertEqual(release.release_notes(files[log], new), "- Planned fixture update.")

    def test_finalizes_an_already_prepared_version_without_bumping(self):
        old = release.workspace()
        closed = release.close_prepared(f"## [{old}] - Unreleased\n\n- Pending item.\n", old)
        self.assertEqual(release.release_notes(closed, old), "- Pending item.")
        self.assertIsNone(release.close_prepared(closed, old))

    def test_prepared_release_replaces_moving_link_and_restores_unreleased(self):
        version = "9.0.0"
        pending = ("# Changelog\n\n"
                   f"## [{version}] - Unreleased\n\n- Pending item.\n\n"
                   f"[{version}]: {release.REMOTE}/compare/v.8.0.0...HEAD\n")
        closed = release.close_prepared(pending, version)
        self.assertEqual(closed.count("## [Unreleased]"), 1)
        self.assertEqual(release.release_notes(closed, version), "- Pending item.")
        self.assertIn(f"[{version}]: {release.REMOTE}/releases/tag/v.{version}", closed)
        self.assertNotIn("...HEAD", closed)
        already_open = "## [Unreleased]\n\n" + pending
        self.assertEqual(release.close_prepared(already_open, version).count("## [Unreleased]"), 1)
        with self.assertRaisesRegex(ValueError, "Multiple CHANGELOG links"):
            release.close_prepared(pending + f"[{version}]: duplicate\n", version)

    def test_publish_dry_run_rejects_missing_release_notes(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "CHANGELOG.md").write_text("# Changelog\n", encoding="utf-8")
            with patch.object(release, "ROOT", root):
                with patch.object(release, "workspace", return_value="9.0.0"):
                    with patch("sys.argv", ["release.py", "--publish", "--dry-run"]):
                        with patch.object(release, "run") as run:
                            with self.assertRaisesRegex(ValueError, "dated CHANGELOG"):
                                release.main()
                            run.assert_not_called()

    def test_partial_publish_checks_all_existing_archives_before_upload(self):
        names = release.CRATES
        calls = []
        visible = {names[0]}
        def publish(*args):
            calls.append(args[-1])
            visible.add(args[-1])
        with patch.object(release, "check_published", side_effect=lambda n, v, c: n in visible):
            with patch.object(release, "run", side_effect=publish):
                release.publish_crates(names, "9.0.0", "commit")
        self.assertEqual(calls, list(names[1:]))
        with patch.object(release, "registry_archive", side_effect=[None, {"sha1": "other"}]):
            with patch.object(release, "run") as run:
                with self.assertRaisesRegex(ValueError, "another or dirty commit"):
                    release.publish_crates(names, "9.0.0", "commit")
                run.assert_not_called()

    def test_registry_checksum_and_dirty_commit_are_refused(self):
        archive = BytesIO()
        data = b'{"git":{"sha1":"commit","dirty":true}}'
        with tarfile.open(fileobj=archive, mode="w:gz") as packed:
            entry = tarfile.TarInfo("mem-materia-core-9.0.0/.cargo_vcs_info.json")
            entry.size = len(data)
            packed.addfile(entry, BytesIO(data))
        blob = archive.getvalue()
        with patch.object(release, "urlopen", side_effect=[
            BytesIO(json.dumps({"version": {"checksum": "wrong", "yanked": False}}).encode()),
            BytesIO(blob),
        ]):
            with self.assertRaisesRegex(ValueError, "checksum"):
                release.registry_archive(release.CRATES[0], "9.0.0")
        with patch.object(release, "urlopen", side_effect=[
            BytesIO(json.dumps({"version": {"checksum": hashlib.sha256(blob).hexdigest(),
                                           "yanked": False}}).encode()),
            BytesIO(blob),
        ]):
            with self.assertRaisesRegex(ValueError, "dirty commit"):
                release.check_published(release.CRATES[0], "9.0.0", "commit")

    def test_no_tag_or_release_if_registry_is_incomplete(self):
        with patch.object(release, "verify_tag", return_value=(False, False)):
            with patch.object(release, "publish_crates", side_effect=ValueError("incomplete")):
                with patch.object(release, "run") as run:
                    with self.assertRaisesRegex(ValueError, "incomplete"):
                        release.publish_release("9.0.0", release.CRATES, "notes", "commit")
                    run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
