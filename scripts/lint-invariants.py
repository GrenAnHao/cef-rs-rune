#!/usr/bin/env python3
"""Enforce structural, dependency-pin, hygiene, and doc invariants for cef-rs-rune."""
from __future__ import annotations

import argparse
from pathlib import Path
import re
import sys
import tomllib


EXPECTED_CEF_VERSION = "156.0.31"
EXPECTED_CEF_RS_REV = "7b6bf84e76e919790bd61df077e29dc4132eb5e2"
EXPECTED_RUNE_PATCH_CRATES = {
    "winit",
    "sctk-adwaita",
    "parley_engine",
    "wgpu-hal",
    "naga",
}
COMPONENT_DEP_CRATES = (
    "cef-rs-core",
    "cef-rs-runtime",
    "cef-rs-ui",
    "cef-rs-component",
)
RUNE_DEP_CRATES = ("rune", "rune-core", "rune-media")
REQUIRED_RELEASE_BINS = (
    "rune-cef-demo",
    "rune-cef-example",
    "rune-cef-playground",
)


def strip_rust_comments_and_strings(src: str) -> str:
    """Strip Rust comments and string literals while preserving line numbers."""
    out: list[str] = []
    i = 0
    n = len(src)
    while i < n:
        ch = src[i]
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            while i < n and src[i] != "\n":
                i += 1
            continue
        if ch == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if src[i] == "\n":
                        out.append("\n")
                    i += 1
            continue
        if (ch == "r" or (ch == "b" and i + 1 < n and src[i + 1] == "r")) and i + 1 < n:
            j = i + (2 if ch == "b" else 1)
            hashes = 0
            while j < n and src[j] == "#":
                hashes += 1
                j += 1
            if j < n and src[j] == '"':
                start = i
                j += 1
                end_seq = '"' + ("#" * hashes)
                idx = src.find(end_seq, j)
                end = n if idx == -1 else idx + len(end_seq)
                chunk = src[start:end]
                out.append("".join("\n" if c == "\n" else " " for c in chunk))
                i = end
                continue
        if ch == '"' or (ch == "b" and i + 1 < n and src[i + 1] == '"'):
            start = i
            i += 2 if ch == "b" else 1
            while i < n:
                if src[i] == "\\":
                    i += 2
                    continue
                if src[i] == '"':
                    i += 1
                    break
                i += 1
            chunk = src[start:i]
            out.append("".join("\n" if c == "\n" else " " for c in chunk))
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def strip_cfg_test_blocks(code: str) -> str:
    """Remove `#[cfg(test)] mod ... { ... }` blocks."""
    out: list[str] = []
    i = 0
    n = len(code)
    cfg_test_re = re.compile(r"#\[\s*cfg\s*\(\s*(?:test|all\s*\(\s*test\b[^)]*\))\s*\)\s*\]")
    while i < n:
        m = cfg_test_re.search(code, i)
        if not m:
            out.append(code[i:])
            break
        out.append(code[i : m.start()])
        j = m.end()
        brace_pos = code.find("{", j)
        semi_pos = code.find(";", j)
        if semi_pos != -1 and (brace_pos == -1 or semi_pos < brace_pos):
            i = semi_pos + 1
            continue
        if brace_pos == -1:
            break
        depth = 1
        k = brace_pos + 1
        while k < n and depth > 0:
            if code[k] == "{":
                depth += 1
            elif code[k] == "}":
                depth -= 1
            k += 1
        out.append("".join("\n" if c == "\n" else " " for c in code[m.start() : k]))
        i = k
    return "".join(out)


def check_pinned_versions_and_deps(root: Path, errors: list[str]) -> tuple[str | None, str | None]:
    root_toml = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    ws = root_toml.get("workspace", {})
    ws_deps = ws.get("dependencies", {})

    comp_revs: dict[str, str | None] = {}
    for crate in COMPONENT_DEP_CRATES:
        spec = ws_deps.get(crate)
        comp_revs[crate] = spec.get("rev") if isinstance(spec, dict) else None
    unique_comp = set(comp_revs.values())
    if None in unique_comp or len(unique_comp) != 1:
        errors.append(f"Cargo.toml workspace.dependencies cef-rs-* must share one pinned rev: {comp_revs}")
    comp_rev = next(iter(unique_comp)) if len(unique_comp) == 1 else None

    rune_revs: dict[str, str | None] = {}
    for crate in RUNE_DEP_CRATES:
        spec = ws_deps.get(crate)
        rune_revs[crate] = spec.get("rev") if isinstance(spec, dict) else None
    patches = root_toml.get("patch", {}).get("crates-io", {})
    missing_patches = sorted(EXPECTED_RUNE_PATCH_CRATES - set(patches.keys()))
    if missing_patches:
        errors.append(f"Cargo.toml [patch.crates-io] missing required Rune overrides: {missing_patches}")
    for patch_name in sorted(EXPECTED_RUNE_PATCH_CRATES & set(patches.keys())):
        spec = patches.get(patch_name)
        rune_revs[f"patch.{patch_name}"] = spec.get("rev") if isinstance(spec, dict) else None
    unique_rune = set(rune_revs.values())
    if None in unique_rune or len(unique_rune) != 1:
        errors.append(f"Cargo.toml Rune deps and [patch.crates-io] must share one pinned rev: {rune_revs}")
    rune_rev = next(iter(unique_rune)) if len(unique_rune) == 1 else None

    cargo_cfg = tomllib.loads((root / ".cargo" / "config.toml").read_text(encoding="utf-8"))
    cef_path_val = cargo_cfg.get("env", {}).get("CEF_PATH", {})
    cef_path_str = str(cef_path_val.get("value", "")) if isinstance(cef_path_val, dict) else str(cef_path_val)
    if EXPECTED_CEF_VERSION not in cef_path_str:
        errors.append(f".cargo/config.toml CEF_PATH must reference {EXPECTED_CEF_VERSION}")

    common_ps1 = (root / "scripts" / "common.ps1").read_text(encoding="utf-8")
    if EXPECTED_CEF_RS_REV not in common_ps1 or EXPECTED_CEF_VERSION not in common_ps1:
        errors.append("scripts/common.ps1 must pin both CEF_VERSION and cef-rs revision")

    for wf_name in ("ci.yml", "release.yml"):
        wf_path = root / ".github" / "workflows" / wf_name
        if wf_path.is_file():
            wf_text = wf_path.read_text(encoding="utf-8")
            if EXPECTED_CEF_VERSION not in wf_text or EXPECTED_CEF_RS_REV not in wf_text:
                errors.append(f".github/workflows/{wf_name} must pin CEF {EXPECTED_CEF_VERSION} and rev {EXPECTED_CEF_RS_REV}")
            if wf_name == "release.yml":
                for bin_name in REQUIRED_RELEASE_BINS:
                    if bin_name not in wf_text:
                        errors.append(f".github/workflows/release.yml must package `{bin_name}`")

    return comp_rev, rune_rev


def workspace_members(root: Path) -> list[str]:
    root_toml = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    members = root_toml.get("workspace", {}).get("members", [])
    if isinstance(members, list) and members:
        return [str(m) for m in members]
    return [".", "helper", "examples/rune-demo"]


def check_publish_false(root: Path, errors: list[str]) -> None:
    for member in workspace_members(root):
        rel = "Cargo.toml" if member == "." else f"{member}/Cargo.toml"
        manifest_path = root / rel
        if not manifest_path.is_file():
            errors.append(f"Missing package manifest: {rel}")
            continue
        data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        if data.get("package", {}).get("publish") is not False:
            errors.append(f"{rel} must set `publish = false`")


def check_single_cargo_runner(root: Path, errors: list[str]) -> None:
    root_runner = root / "scripts" / "cargo-run.ps1"
    if not root_runner.is_file():
        errors.append("Missing scripts/cargo-run.ps1")
        return
    for member in workspace_members(root):
        if member == ".":
            continue
        rel = f"{member}/scripts/cargo-run.ps1"
        runner = root / rel
        if not runner.is_file():
            errors.append(f"Missing package runner: {rel}")
            continue
        size = runner.stat().st_size
        txt = runner.read_text(encoding="utf-8")
        if size > 250 or "scripts/cargo-run.ps1" not in txt or "$LASTEXITCODE" not in txt:
            errors.append(f"Package runner {rel} must be a thin forwarder (<=250 B) to scripts/cargo-run.ps1")


def check_no_process_hijack_or_static_mut(root: Path, errors: list[str]) -> None:
    src_dir = root / "src"
    if not src_dir.exists():
        return
    static_mut_re = re.compile(r"\bstatic\s+mut\b")
    for rs in sorted(src_dir.rglob("*.rs")):
        rel = rs.relative_to(root).as_posix()
        parts = set(rs.relative_to(src_dir).parts)
        if "bin" in parts or "tests" in parts or rs.name == "tests.rs":
            continue
        stripped = strip_cfg_test_blocks(strip_rust_comments_and_strings(rs.read_text(encoding="utf-8")))
        for pattern, label in (
            ("std::process::exit", "std::process::exit"),
            ("fast_exit(", "fast_exit("),
            ("orderly_exit(", "orderly_exit("),
        ):
            if pattern in stripped:
                errors.append(f"Library source {rel} must not call {label}")
        if static_mut_re.search(stripped):
            errors.append(f"Library source {rel} must not use `static mut`")


def check_lockfile_and_hygiene(root: Path, errors: list[str]) -> None:
    if not (root / "Cargo.lock").is_file():
        errors.append("Missing Cargo.lock")
    for stray_log in root.glob("*.log"):
        errors.append(f"Stray log file in repo root: {stray_log.name}")
    if (root / "scripts" / "__pycache__").exists():
        errors.append("Remove scripts/__pycache__ from source tree")
    gi = (root / ".gitignore").read_text(encoding="utf-8")
    for required in ("/target/", "__pycache__/"):
        if required not in gi:
            errors.append(f".gitignore must include {required}")


def check_docs_hygiene(root: Path, comp_rev: str | None, rune_rev: str | None, errors: list[str]) -> None:
    agents_md = root / "AGENTS.md"
    if agents_md.is_file() and agents_md.stat().st_size > 2500:
        errors.append(f"AGENTS.md exceeds 2500-byte cap ({agents_md.stat().st_size} bytes)")

    md_link_re = re.compile(r"\]\(([^)#\s]+)(?:#[^)\s]*)?\)")
    html_ref_re = re.compile(r'(?:src|href)="([^"#\s]+)(?:#[^"\s]*)?"')
    for md in sorted(root.rglob("*.md")):
        rel = md.relative_to(root).as_posix()
        if any(part in {".git", ".cef", ".deps", ".cargo-home", ".codegraph", "target"} for part in md.relative_to(root).parts):
            continue
        text = md.read_text(encoding="utf-8", errors="replace")
        for pat in (md_link_re, html_ref_re):
            for m in pat.finditer(text):
                href = m.group(1)
                if href.startswith(("http://", "https://", "mailto:", "file://")):
                    continue
                target = (md.parent / href).resolve()
                if not target.exists():
                    errors.append(f"Broken relative doc link/asset in {rel}: {href}")

    readme = root / "README.md"
    if readme.is_file():
        rtext = readme.read_text(encoding="utf-8")
        if EXPECTED_CEF_VERSION not in rtext or EXPECTED_CEF_RS_REV not in rtext:
            errors.append("README.md must match pinned CEF version and cef-rs revision")
        if comp_rev and comp_rev not in rtext:
            errors.append(f"README.md must match Cargo.toml cef-rs-component rev {comp_rev}")
        if rune_rev and rune_rev not in rtext:
            errors.append(f"README.md must match Cargo.toml rune rev {rune_rev}")


def run_checks(root: Path, check_docs: bool = False) -> list[str]:
    errors: list[str] = []
    comp_rev, rune_rev = check_pinned_versions_and_deps(root, errors)
    check_publish_false(root, errors)
    check_single_cargo_runner(root, errors)
    check_no_process_hijack_or_static_mut(root, errors)
    check_lockfile_and_hygiene(root, errors)
    if check_docs:
        check_docs_hygiene(root, comp_rev, rune_rev, errors)
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description="Validate cef-rs-rune repository invariants.")
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--check-docs", action="store_true", help="Also check doc links, image assets, AGENTS.md cap, and README pins.")
    args = parser.parse_args()
    root = args.root.resolve()
    errors = run_checks(root, check_docs=args.check_docs)
    if errors:
        for err in errors:
            print(f"INVARIANT_FAIL: {err}", file=sys.stderr)
        return 1
    mode = "core+docs" if args.check_docs else "core"
    print(f"INVARIANT_OK ({mode})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
