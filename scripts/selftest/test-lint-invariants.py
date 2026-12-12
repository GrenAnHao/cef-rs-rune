#!/usr/bin/env python3
"""Self-tests for cef-rs-rune scripts/lint-invariants.py using isolated fixtures."""
from __future__ import annotations

import importlib.util
from pathlib import Path
import sys
import tempfile

sys.dont_write_bytecode = True

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
LINT_PATH = REPO_ROOT / "scripts" / "lint-invariants.py"

spec = importlib.util.spec_from_file_location("rune_lint_invariants", LINT_PATH)
assert spec and spec.loader
lint_mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lint_mod)

COMP_REV = "9ddc3a795b8c83d312053d1353505978834a5c75"
RUNE_REV = "ad96031c446920414335fa83d6bab767a2e0927b"
CEF_REV = "7b6bf84e76e919790bd61df077e29dc4132eb5e2"


def make_minimal_passing_tree(base: Path) -> Path:
    (base / ".cargo").mkdir(parents=True)
    (base / ".github" / "workflows").mkdir(parents=True)
    (base / "scripts").mkdir(parents=True)
    (base / "src").mkdir(parents=True)
    (base / "helper" / "scripts").mkdir(parents=True)
    (base / "examples" / "rune-demo" / "scripts").mkdir(parents=True)
    (base / "docs" / "images").mkdir(parents=True)

    patches = "\n".join(
        f'{c} = {{ git = "https://github.com/anomalyco/rune", rev = "{RUNE_REV}" }}'
        for c in sorted(lint_mod.EXPECTED_RUNE_PATCH_CRATES)
    )
    (base / "Cargo.toml").write_text(
        '[workspace]\nmembers = [".", "helper", "examples/rune-demo"]\n'
        '[workspace.dependencies]\n'
        f'cef-rs-core = {{ git = "https://github.com/GrenAnHao/cef-rs-component", rev = "{COMP_REV}" }}\n'
        f'cef-rs-runtime = {{ git = "https://github.com/GrenAnHao/cef-rs-component", rev = "{COMP_REV}" }}\n'
        f'cef-rs-ui = {{ git = "https://github.com/GrenAnHao/cef-rs-component", rev = "{COMP_REV}" }}\n'
        f'cef-rs-component = {{ git = "https://github.com/GrenAnHao/cef-rs-component", rev = "{COMP_REV}" }}\n'
        f'rune = {{ git = "https://github.com/anomalyco/rune", rev = "{RUNE_REV}" }}\n'
        f'rune-core = {{ git = "https://github.com/anomalyco/rune", rev = "{RUNE_REV}" }}\n'
        f'rune-media = {{ git = "https://github.com/anomalyco/rune", rev = "{RUNE_REV}" }}\n'
        '[package]\nname = "cef-rs-rune"\nversion = "0.1.0"\npublish = false\n'
        f'[patch.crates-io]\n{patches}\n',
        encoding="utf-8",
    )
    (base / "helper" / "Cargo.toml").write_text('[package]\nname = "cef-rs-rune-helper"\npublish = false\n', encoding="utf-8")
    (base / "examples" / "rune-demo" / "Cargo.toml").write_text('[package]\nname = "cef-rs-rune-examples"\npublish = false\n', encoding="utf-8")
    (base / ".cargo" / "config.toml").write_text('[env]\nCEF_PATH = { value = ".cef/156.0.31_windows_x86_64", relative = true }\n', encoding="utf-8")
    (base / "scripts" / "common.ps1").write_text(f'$PocRevision = "{CEF_REV}"\n$PocCefVersion = "156.0.31"\n', encoding="utf-8")
    (base / "scripts" / "cargo-run.ps1").write_text("# runner\n", encoding="utf-8")
    (base / "helper" / "scripts" / "cargo-run.ps1").write_text('& (Join-Path $PSScriptRoot "../../scripts/cargo-run.ps1") @args\nexit $LASTEXITCODE\n', encoding="utf-8")
    (base / "examples" / "rune-demo" / "scripts" / "cargo-run.ps1").write_text('& (Join-Path $PSScriptRoot "../../../scripts/cargo-run.ps1") @args\nexit $LASTEXITCODE\n', encoding="utf-8")
    (base / ".github" / "workflows" / "ci.yml").write_text(f"CEF_VERSION: 156.0.31\nCEF_RS_REV: {CEF_REV}\n", encoding="utf-8")
    (base / ".github" / "workflows" / "release.yml").write_text(
        f"CEF_VERSION: 156.0.31\nCEF_RS_REV: {CEF_REV}\nrune-cef-demo rune-cef-example rune-cef-playground\n",
        encoding="utf-8",
    )
    (base / ".gitignore").write_text("/target/\n__pycache__/\n", encoding="utf-8")
    (base / "Cargo.lock").write_text("# lock\n", encoding="utf-8")
    (base / "src" / "lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
    (base / "docs" / "images" / "demo.png").write_bytes(b"PNG")
    (base / "README.md").write_text(
        f"# cef-rs-rune\nCEF 156.0.31 `{CEF_REV}` `{COMP_REV}` `{RUNE_REV}`\n"
        '<img src="docs/images/demo.png" />\n',
        encoding="utf-8",
    )
    return base


def assert_fails_with(base: Path, needle: str, check_docs: bool = False) -> None:
    errs = lint_mod.run_checks(base, check_docs=check_docs)
    assert any(needle in e for e in errs), f"Expected error containing {needle!r}, got {errs}"


def main() -> int:
    real_errs = lint_mod.run_checks(REPO_ROOT, check_docs=True)
    assert not real_errs, f"Real cef-rs-rune workspace failed core+docs invariants: {real_errs}"

    with tempfile.TemporaryDirectory() as tmp:
        root = make_minimal_passing_tree(Path(tmp) / "repo")
        errs = lint_mod.run_checks(root, check_docs=True)
        assert not errs, f"Baseline synthetic repo failed: {errs}"

        with tempfile.TemporaryDirectory() as t1:
            r = make_minimal_passing_tree(Path(t1) / "r")
            txt = (r / "Cargo.toml").read_text(encoding="utf-8").replace(
                f'cef-rs-core = {{ git = "https://github.com/GrenAnHao/cef-rs-component", rev = "{COMP_REV}" }}',
                'cef-rs-core = { git = "https://github.com/GrenAnHao/cef-rs-component", rev = "0000000" }',
            )
            (r / "Cargo.toml").write_text(txt, encoding="utf-8")
            assert_fails_with(r, "must share one pinned rev")

        with tempfile.TemporaryDirectory() as t2:
            r = make_minimal_passing_tree(Path(t2) / "r")
            txt = (r / "Cargo.toml").read_text(encoding="utf-8").replace(
                f'winit = {{ git = "https://github.com/anomalyco/rune", rev = "{RUNE_REV}" }}',
                'winit = { git = "https://github.com/anomalyco/rune", rev = "deadbeef" }',
            )
            (r / "Cargo.toml").write_text(txt, encoding="utf-8")
            assert_fails_with(r, "[patch.crates-io] must share one pinned rev")

        with tempfile.TemporaryDirectory() as t3:
            r = make_minimal_passing_tree(Path(t3) / "r")
            (r / "helper" / "Cargo.toml").write_text('[package]\nname = "cef-rs-rune-helper"\npublish = true\n', encoding="utf-8")
            assert_fails_with(r, "publish = false")

        with tempfile.TemporaryDirectory() as t4:
            r = make_minimal_passing_tree(Path(t4) / "r")
            (r / "src" / "bad.rs").write_text("fn boom() { std::process::exit(1); }\n", encoding="utf-8")
            assert_fails_with(r, "std::process::exit")

        with tempfile.TemporaryDirectory() as t5:
            r = make_minimal_passing_tree(Path(t5) / "r")
            (r / "src" / "bad.rs").write_text("static mut X: u32 = 0;\n", encoding="utf-8")
            assert_fails_with(r, "static mut")

        with tempfile.TemporaryDirectory() as t6:
            r = make_minimal_passing_tree(Path(t6) / "r")
            (r / "README.md").write_text(f'156.0.31 {CEF_REV} {COMP_REV} {RUNE_REV} <img src="docs/images/missing.png" />\n', encoding="utf-8")
            assert_fails_with(r, "Broken relative doc link/asset", check_docs=True)

        with tempfile.TemporaryDirectory() as t7:
            r = make_minimal_passing_tree(Path(t7) / "r")
            (r / "README.md").write_text(f"156.0.31 {CEF_REV} {RUNE_REV}\n", encoding="utf-8")
            assert_fails_with(r, "cef-rs-component rev", check_docs=True)

        with tempfile.TemporaryDirectory() as t8:
            r = make_minimal_passing_tree(Path(t8) / "r")
            (r / "AGENTS.md").write_text("x" * 2600, encoding="utf-8")
            assert_fails_with(r, "exceeds 2500-byte cap", check_docs=True)

        with tempfile.TemporaryDirectory() as t9:
            r = make_minimal_passing_tree(Path(t9) / "r")
            (r / "helper" / "scripts" / "cargo-run.ps1").write_text("x" * 300, encoding="utf-8")
            assert_fails_with(r, "thin forwarder")

        with tempfile.TemporaryDirectory() as t10:
            r = make_minimal_passing_tree(Path(t10) / "r")
            txt = (r / "Cargo.toml").read_text(encoding="utf-8").replace(
                'members = [".", "helper", "examples/rune-demo"]',
                'members = [".", "helper", "examples/rune-demo", "examples/extra"]',
            )
            (r / "Cargo.toml").write_text(txt, encoding="utf-8")
            (r / "examples" / "extra").mkdir(parents=True)
            (r / "examples" / "extra" / "Cargo.toml").write_text(
                '[package]\nname = "extra"\npublish = false\n', encoding="utf-8"
            )
            assert_fails_with(r, "Missing package runner: examples/extra/scripts/cargo-run.ps1")

        with tempfile.TemporaryDirectory() as t11:
            r = make_minimal_passing_tree(Path(t11) / "r")
            (r / ".github" / "workflows" / "release.yml").write_text(
                f"CEF_VERSION: 156.0.31\nCEF_RS_REV: {CEF_REV}\nrune-cef-demo rune-cef-example\n",
                encoding="utf-8",
            )
            assert_fails_with(r, "rune-cef-playground")

    passed = 11
    print(f"SELFTEST_LINT_INVARIANTS_OK ({passed}/{passed} cases passed)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
