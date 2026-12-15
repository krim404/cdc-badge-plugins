#!/usr/bin/env python3
"""Generate catalog.json for the web installer from the shipped plugins.

The catalog lists every `plugins/*/meta.json` except the plugins in
CATALOG_EXCLUDED. Examples (`examples/`) and the excluded plugins are built
and published like the others and are installed by hand (`tools/upload.py`
in the firmware repo). Each file the installer downloads is listed with its
SHA-256 and byte size, taken from the built files in the dist directory.
"""

import argparse
import hashlib
import json
import sys
from pathlib import Path

# Plugins in plugins/ that are not offered by the web installer.
CATALOG_EXCLUDED = {"sdk_probe"}


def load_manifest(meta_path: Path) -> dict:
    with meta_path.open("r", encoding="utf-8") as f:
        return json.load(f)


def english(field) -> str:
    if isinstance(field, dict):
        return field.get("en") or next(iter(field.values()), "")
    return str(field)


def add_file(entry: dict, kind: str, path: Path, url: str) -> None:
    """Add `<kind>_url`, `<kind>_sha256` (lowercase hex) and `<kind>_size`
    (bytes) of the built file `path` to a catalog entry."""
    data = path.read_bytes()
    entry[f"{kind}_url"] = url
    entry[f"{kind}_sha256"] = hashlib.sha256(data).hexdigest()
    entry[f"{kind}_size"] = len(data)


def build_catalog(repo_root: Path, release_base_url: str, version: str,
                  dist_dir: Path) -> dict:
    plugins = []
    for plugin_dir in sorted(p for p in (repo_root / "plugins").iterdir() if p.is_dir()):
        meta_path = plugin_dir / "meta.json"
        if not meta_path.is_file():
            continue
        manifest = load_manifest(meta_path)
        plugin_id = manifest["id"]
        if plugin_id in CATALOG_EXCLUDED:
            continue
        wasm_path = dist_dir / f"{plugin_id}.wasm"
        dist_meta_path = dist_dir / f"{plugin_id}.meta.json"
        for built in (wasm_path, dist_meta_path):
            if not built.is_file():
                raise SystemExit(f"{plugin_id}: {built} is missing, run tools/build_all.sh first")
        i18n_meta = manifest.get("i18n", {}).get("meta", {})
        entry = {
            "id": plugin_id,
            "version": manifest.get("version", "0.0.0"),
            "author": manifest.get("author", ""),
            "name": english(i18n_meta.get("name", plugin_id)),
            "description": english(i18n_meta.get("description", "")),
            "host_api_level_min": manifest.get("host_api_level_min", "0.9"),
            "linear_memory_kb": manifest.get("linear_memory_kb", 64),
            "capabilities": manifest.get("capabilities", {}),
            "prerequisites": manifest.get("prerequisites", {}),
        }
        for field in ("icon", "icon_bitmap"):
            if manifest.get(field):
                entry[field] = manifest[field]
        add_file(entry, "wasm", wasm_path, f"{release_base_url}/{plugin_id}.wasm")
        add_file(entry, "meta", dist_meta_path, f"{release_base_url}/{plugin_id}.meta.json")
        lang_path = dist_dir / f"{plugin_id}.lang.json"
        if lang_path.is_file():
            add_file(entry, "lang", lang_path, f"{release_base_url}/{plugin_id}.lang.json")
        plugins.append(entry)

    return {
        "catalog_version": 1,
        "release_version": version,
        "plugins": plugins,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", default=".",
                        help="Path to the plugin repo root (default: cwd)")
    parser.add_argument("--release-base-url", required=True,
                        help="Base URL where the release assets are hosted")
    parser.add_argument("--version", default="latest",
                        help="Release version string written into the catalog")
    parser.add_argument("--out", default="catalog.json",
                        help="Output file path (default: catalog.json)")
    parser.add_argument("--dist", default="dist",
                        help="Directory holding the files built by tools/build_all.sh (default: dist)")
    args = parser.parse_args()

    repo_root = Path(args.repo_root).resolve()
    dist_dir = (repo_root / args.dist).resolve() if not Path(args.dist).is_absolute() \
        else Path(args.dist).resolve()
    catalog = build_catalog(repo_root, args.release_base_url.rstrip("/"),
                            args.version, dist_dir)

    out_path = Path(args.out)
    out_path.write_text(json.dumps(catalog, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote {out_path} with {len(catalog['plugins'])} plugins")
    return 0


if __name__ == "__main__":
    sys.exit(main())
