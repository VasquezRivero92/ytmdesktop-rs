"""Create a Windows CycloneDX inventory from the actual locked Cargo graphs."""
import hashlib
import json
import mmap
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
OUT = ROOT / "dist" / "sbom"
APP = ROOT / "target/release/ytmdesktop.exe"
SETUP = ROOT / "installer/target/release/YoutubeMusicDesktop-Setup.exe"


def checksum(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def graph(directory, package):
    lock = tomllib.loads((directory / "Cargo.lock").read_text(encoding="utf8"))
    packages = {}
    for entry in lock["package"]:
        key = entry["name"], entry["version"]
        packages.setdefault(key, []).append(entry)
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "--offline", "--target", TARGET, "-p", package,
         "--edges", "normal,build", "--prefix", "depth", "--format", "{p}"],
        cwd=directory, encoding="utf8",
    )
    parts, edges, stack = {}, {}, []
    for line in tree.splitlines():
        match = re.match(r"^(\d+)([\w-]+) v(\S+)", line)
        if not match:
            raise ValueError(f"Unexpected cargo tree entry: {line}")
        depth, name, version = match.groups()
        depth = int(depth)
        entry, = packages[name, version]
        ref = f"pkg:cargo/{name}@{version}"
        component = {"type": "library", "bom-ref": ref, "name": name, "version": version}
        if "source" in entry:
            if entry["source"] != "registry+https://github.com/rust-lang/crates.io-index":
                raise ValueError(f"Unrecognized package source for {name}")
            component["purl"] = ref
            component["hashes"] = [{"alg": "SHA-256", "content": entry["checksum"]}]
        parts[ref] = component
        edges.setdefault(ref, set())
        if depth > len(stack) or (depth == 0 and stack):
            raise ValueError("Invalid cargo tree depth")
        del stack[depth:]
        if stack:
            edges[stack[-1]].add(ref)
        stack.append(ref)
    root = stack[0]
    if parts[root]["name"] != package:
        raise ValueError("Wrong package root")
    parts[root]["type"] = "application"
    return root, parts, edges


def write_bom(executable, root, parts, edges):
    parts[root]["hashes"] = [{"alg": "SHA-256", "content": checksum(executable)}]
    if parts.keys() != edges.keys() or any(children - parts.keys() for children in edges.values()):
        raise ValueError("Missing component in dependency graph")
    document = {
        "bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
        "metadata": {"component": parts[root]},
        "components": [parts[key] for key in sorted(parts) if key != root],
        "dependencies": [
            {"ref": key, "dependsOn": sorted(edges[key])} for key in sorted(edges)
        ],
    }
    path = OUT / f"{executable.name}.cdx.json"
    path.write_text(json.dumps(document, indent=2) + "\n", encoding="utf8")
    print(f"{path.name}: {len(parts)} components including the root")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    app, libs, links = graph(ROOT, "ytmd-app")
    setup, parts, edges = graph(ROOT / "installer", "ytmd-installer")
    with SETUP.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as image:
        if image.find(APP.read_bytes()) < 0:
            raise ValueError("Installer does not embed this application build")
    write_bom(APP, app, libs, links)
    # The installer includes the compiled app via include_bytes!.
    for key, component in libs.items():
        if key in parts and parts[key] != component:
            raise ValueError(f"Conflicting package identities for {key}")
        parts[key] = component
        edges.setdefault(key, set()).update(links[key])
    edges[setup].add(app)
    write_bom(SETUP, setup, parts, edges)


if __name__ == "__main__":
    main()
