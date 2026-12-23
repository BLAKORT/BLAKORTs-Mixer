"""Writes THIRD-PARTY-NOTICES.md: every package in the program, with its licence text.
Run it after changing a package: python licences.py. With --check it only says whether the file is up to date."""
import json, re, subprocess, sys
from pathlib import Path

HERE = Path(__file__).parent
OUT = HERE / "THIRD-PARTY-NOTICES.md"
TARGET = "x86_64-pc-windows-msvc"
# Words that prove a file holds the licence itself, not only a link to it.
PROOF = {"MIT": "Permission is hereby granted", "Apache-2.0": "TERMS AND CONDITIONS", "ISC": "Permission to use, copy", "Zlib": "provided 'as-is'"}
PROOF |= {"BSD-2-Clause": "Redistribution and use", "BSD-3-Clause": "Redistribution and use", "Unicode-3.0": "UNICODE LICENSE V3"}
PROOF |= {"BlueOak-1.0.0": "https://blueoakcouncil.org/license/1.0.0"}  # this one allows a link
FIRST = {"anymap3": "BlueOak-1.0.0"}  # comes without the MIT text
# Packages that come without a licence file; the texts are from their projects' pages.
EGUI, ACCESSKIT = ("MIT", ["egui.txt"]), ("Apache-2.0", ["accesskit-chromium.txt"])
WITHOUT = {"profiling": ("MIT", ["profiling.txt"])}
APACHE_ONCE = {"accesskit", "accesskit_consumer", "accesskit_windows", "accesskit_winit"}  # their Apache text is the shared one
WITHOUT |= dict.fromkeys(["ecolor", "eframe", "egui", "egui-winit", "egui_glow", "emath", "epaint"], EGUI)
WITHOUT |= dict.fromkeys(APACHE_ONCE, ACCESSKIT)


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=HERE, capture_output=True, text=True, encoding="utf-8", check=True).stdout


def texts(package):
    """(the licence this app uses it under, the texts that go with it)"""
    name, folder = package["name"], Path(package["manifest_path"]).parent
    if name in WITHOUT:
        used, files = WITHOUT[name]
        return used, [HERE / "licences" / f for f in files]
    files = sorted(f for f in folder.iterdir() if re.match(r"(licen[sc]e|copying|unlicense|notice)", f.name, re.I))
    expression = package["license"].replace("/", " OR ")
    parts = [p.strip("() ") for p in expression.split(" AND ")]
    used = [next((o for o in [FIRST.get(name, "MIT"), *p.split(" OR ")] if o in p.split(" OR ") and o in PROOF), None) for p in parts]
    if None in used or not files:
        sys.exit(f"{name}: look at its licence by hand ({package['license']}, {[f.name for f in files]})")
    if len(files) == 1 or " AND " in expression and " OR " not in expression:
        chosen = files
    else:
        chosen = []
        for licence in used:
            word = licence.split("-")[0].lower()
            # The one named after the licence, else the one without a name in it.
            chosen.append(next((f for f in files if word in f.name.lower()), None) or next(f for f in files if f.stem.lower() in ("license", "copying")))
    return " and ".join(used), chosen + [f for f in files if f.name.lower().startswith("notice") and f not in chosen]


def build():
    tree = cargo("tree", "-e", "normal", "--target", TARGET, "--prefix", "none", "--format", "{p}")
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    everything = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))["packages"]
    packages = sorted((p for p in everything if (p["name"], "v" + p["version"]) in used and p["source"]), key=lambda p: (p["name"], p["version"]))
    assert len(packages) == len(used) - 1, "a package is missing"
    rows, groups, apache = [], {}, None
    for p in packages:
        label = f"{p['name']} {p['version']}"
        licence, files = texts(p)
        rows.append(f"| {label} | {licence} | {p['repository'] or 'https://crates.io/crates/' + p['name']} |")
        together = " ".join(" ".join(f.read_text(encoding="utf-8-sig").split()) for f in files)
        for one in licence.split(" and "):
            if PROOF[one].lower() not in together.lower() and p["name"] not in APACHE_ONCE:
                sys.exit(f"{label}: no text of {one} in {[f.name for f in files]}")
        for f in files:
            text = f.read_text(encoding="utf-8-sig").strip("\n").replace("\r\n", "\n")
            if "TERMS AND CONDITIONS FOR USE, REPRODUCTION" in text and "END OF TERMS AND CONDITIONS" in text:
                apache = max(apache or "", text, key=len)  # the same text everywhere: printed once
            else:
                groups.setdefault(" ".join(text.split()), [text, []])[1].append(label)
    assert apache
    out = f"""# Third-party notices

BLAKORT's Mixer is MIT licensed. It contains the {len(packages)} open source packages below, and their licences apply to their code.
Where a package offers a choice of licences, the one it is used under is listed. The full texts follow the list.

The noise removal (nnnoiseless) is based on RNNoise by Xiph.Org and Mozilla.

The program also contains the Rust standard library (MIT or Apache-2.0, https://github.com/rust-lang/rust), Copyright (c) The Rust Project Contributors. The parts it is made of: https://doc.rust-lang.org/stable/COPYRIGHT-library.html.

Not included: the fonts, which are read from Windows, and VB-CABLE, which is made by VB-Audio Software and which each user installs from https://vb-audio.com/Cable/.

| Package | Licence | Source |
|---|---|---|
""" + "\n".join(rows) + "\n\n# Licence texts\n"
    for text, names in sorted(groups.values(), key=lambda g: g[1][0]):
        out += f"\n## {', '.join(names)}\n\n```text\n{text}\n```\n"
    return out + f"\n## Apache License 2.0, for every package listed with it\n\n```text\n{apache}\n```\n"


new = build()
if "--check" in sys.argv:
    old = OUT.read_text(encoding="utf-8") if OUT.exists() else ""
    sys.exit(None if old == new else "THIRD-PARTY-NOTICES.md is out of date: run python licences.py")
OUT.write_text(new, encoding="utf-8", newline="\n")
