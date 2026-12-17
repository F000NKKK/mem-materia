#!/usr/bin/env python3
"""Check Mem Materia's declared dependency and feature boundaries."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
CORE = "mem-materia-core"
PLATFORM = "mem-materia-platform"
NATIVE = "mem-materia-backend-native"
FACADE = "mem-materia"

# Only unconditional normal dependencies are permitted; native is optional.
POLICY = {
    CORE: {},
    PLATFORM: {"cap-potentia": False},
    NATIVE: {CORE: False, PLATFORM: False},
    FACADE: {CORE: False, PLATFORM: False, NATIVE: True},
}
FEATURES = {
    NATIVE: {"runtime-dispatch": set(), "aligned-pool": set(), "sharded-pool": set()},
    FACADE: {
        "native": {f"dep:{NATIVE}"},
        "runtime-dispatch": {"native", f"{NATIVE}/runtime-dispatch"},
        "aligned-pool": {"native", f"{NATIVE}/aligned-pool"},
        "sharded-pool": {"native", f"{NATIVE}/sharded-pool"},
    },
}


def violations(metadata):
    members = set(metadata["workspace_members"])
    packages = [p for p in metadata["packages"] if p["id"] in members]
    by_name = {p["name"]: p for p in packages}
    errors = []
    if len(by_name) != len(packages) or len(packages) != len(members):
        errors.append("workspace package identities are missing or ambiguous")
    for name in sorted(POLICY.keys() - by_name.keys()):
        errors.append(f"{name}: expected workspace member missing")
    for name in sorted(by_name.keys() - POLICY.keys()):
        errors.append(f"{name}: new workspace member needs boundary review")
    for name, package in sorted(by_name.items()):
        if name not in POLICY:
            continue
        seen = set()
        for dep in package["dependencies"]:
            other = dep["name"]
            # Materia has no dev dependencies either. New test-only dependencies
            # require explicit review but are not part of the production graph.
            if dep["kind"] not in (None, "normal"):
                errors.append(f"{name}: unreviewed {dep['kind']} dependency {other}")
                continue
            if (other not in POLICY[name] or dep["target"] is not None
                    or dep["optional"] != POLICY[name].get(other)):
                errors.append(f"{name}: forbidden dependency {other}")
                continue
            if other in seen:
                errors.append(f"{name}: duplicate dependency {other}")
            seen.add(other)
            if other == "cap-potentia":
                if (dep.get("path") is not None
                        or dep.get("source") != "registry+https://github.com/rust-lang/crates.io-index"
                        or dep["features"] or dep.get("uses_default_features")
                        or dep.get("rename") is not None
                        or dep.get("req") != "^0.1.0"):
                    errors.append(f"{name}: invalid Cap Potentia registry dependency")
                continue
            if other not in by_name:
                errors.append(f"{name}: missing workspace target {other}")
                continue
            expected = Path(by_name[other]["manifest_path"]).parent
            actual = dep.get("path")
            if actual is None or Path(actual).resolve() != expected.resolve():
                errors.append(f"{name}: {other} must refer to its workspace member")
            if dep["features"]:
                errors.append(f"{name}: unexpected feature requests on {other}")
        for other in sorted(POLICY[name].keys() - seen):
            errors.append(f"{name}: required dependency declaration missing: {other}")
        actual_features = {key: set(value) for key, value in package["features"].items()}
        if not actual_features.get("default"):
            actual_features.pop("default", None)
        if actual_features != FEATURES.get(name, {}):
            errors.append(f"{name}: unexpected feature declarations {sorted(actual_features)}")
    return errors


def fixture():
    packages = [
        {
            "id": name, "name": name,
            "manifest_path": str(ROOT / "crates" / name / "Cargo.toml"),
            "dependencies": [
                {"name": dep, "kind": None, "optional": opt, "target": None,
                 "features": [], "path": None if dep == "cap-potentia" else str(ROOT / "crates" / dep),
                 "source": "registry+https://github.com/rust-lang/crates.io-index" if dep == "cap-potentia" else None,
                 "uses_default_features": dep != "cap-potentia",
                 "req": "^0.1.0" if dep == "cap-potentia" else "*"}
                for dep, opt in edges.items()
            ],
            "features": {key: sorted(value)
                         for key, value in FEATURES.get(name, {}).items()},
        }
        for name, edges in POLICY.items()
    ]
    return {"workspace_members": list(POLICY), "packages": packages}


class BoundaryTests(unittest.TestCase):
    def setUp(self):
        self.data = fixture()

    def package(self, name):
        return next(p for p in self.data["packages"] if p["name"] == name)

    def dependency(self, name, other):
        return next(d for d in self.package(name)["dependencies"] if d["name"] == other)

    def test_allowed(self):
        self.package(FACADE)["features"]["default"] = []
        self.assertEqual(violations(self.data), [])

    def test_capability_dependency_contract(self):
        for key, value in (
            ("path", "/tmp/shadow"),
            ("source", "git+https://example.invalid/repo"),
            ("features", ["extra"]),
            ("uses_default_features", True),
            ("rename", "hidden"),
            ("req", "*"),
        ):
            with self.subTest(key=key):
                self.data = fixture()
                self.dependency(PLATFORM, "cap-potentia")[key] = value
                self.assertTrue(any("invalid Cap Potentia" in e
                                    for e in violations(self.data)))

    def test_capability_dependency_only_in_platform(self):
        self.package(CORE)["dependencies"].append(
            self.dependency(PLATFORM, "cap-potentia").copy())
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_network_dependency(self):
        self.package(CORE)["dependencies"].append({
            "name": "async-lattice", "kind": None, "optional": True,
            "target": None, "features": [], "rename": "hidden",
        })
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_reverse_edge(self):
        self.package(PLATFORM)["dependencies"].append({
            "name": CORE, "kind": None, "optional": False,
            "target": None, "features": [],
        })
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_native_requires_the_workspace_core_contract(self):
        backend = self.dependency(NATIVE, CORE)
        backend["path"] = None
        self.assertTrue(any("workspace member" in e for e in violations(self.data)))
        self.package(NATIVE)["dependencies"].remove(backend)
        self.assertIn(f"{NATIVE}: required dependency declaration missing: {CORE}",
                      violations(self.data))

    def test_native_must_be_optional(self):
        self.dependency(FACADE, NATIVE)["optional"] = False
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_default_native_rejected(self):
        self.package(FACADE)["features"]["default"] = ["native"]
        self.assertTrue(any("feature declarations" in e for e in violations(self.data)))

    def test_missing_native_forwarding(self):
        self.package(FACADE)["features"]["native"] = []
        self.assertTrue(any("feature declarations" in e for e in violations(self.data)))

    def test_missing_runtime_dispatch_forwarding(self):
        self.package(FACADE)["features"]["runtime-dispatch"] = ["native"]
        self.assertTrue(any("feature declarations" in e for e in violations(self.data)))

    def test_default_runtime_dispatch_rejected(self):
        self.package(NATIVE)["features"]["default"] = ["runtime-dispatch"]
        self.assertTrue(any("feature declarations" in e for e in violations(self.data)))

    def test_target_specific_dependency_rejected(self):
        self.dependency(NATIVE, PLATFORM)["target"] = 'cfg(target_os = "linux")'
        self.assertTrue(any("forbidden" in e for e in violations(self.data)))

    def test_external_shadow(self):
        self.dependency(FACADE, CORE)["path"] = None
        self.assertTrue(any("workspace member" in e for e in violations(self.data)))

    def test_build_and_dev_dependencies_require_review(self):
        for kind in ("build", "dev"):
            with self.subTest(kind=kind):
                data = fixture()
                data["packages"][0]["dependencies"].append({"name": "libc", "kind": kind})
                self.assertTrue(any(f"unreviewed {kind}" in e for e in violations(data)))

    def test_dependency_features(self):
        self.dependency(NATIVE, PLATFORM)["features"] = ["extra"]
        self.assertTrue(any("feature requests" in e for e in violations(self.data)))

    def test_missing_required_edge(self):
        self.package(NATIVE)["dependencies"].clear()
        self.assertTrue(any("declaration missing" in e for e in violations(self.data)))

    def test_unknown_workspace_member(self):
        self.data["packages"].append({"id": "extra", "name": "extra"})
        self.data["workspace_members"].append("extra")
        self.assertTrue(any("boundary review" in e for e in violations(self.data)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(BoundaryTests)
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT, text=True,
    ))
    errors = violations(metadata)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"Architecture boundaries verified for {len(POLICY)} workspace crates.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
