#!/usr/bin/env python3
"""Collects the licences of everything that is built into Jotnib.

    packaging/licenses.py Licenses.txt aarch64-apple-darwin [more targets]

Each text comes once, with the names of all libraries that it is for. Ends with
an error if there is a library whose licence does not go with the GPL 3.
"""

import json
import re
import subprocess
import sys
import textwrap
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "crates" / "jotnib" / "assets"
# Licences that allow a library to be part of a program under the GPL 3.
FINE = set(
    """0BSD Apache-2.0 Apache-2.0-WITH-LLVM-exception BSD-2-Clause BSD-3-Clause BSL-1.0
    CC0-1.0 GPL-3.0-or-later ISC LGPL-2.1-or-later MIT MIT-0 MPL-2.0 NCSA Unicode-3.0
    Unlicense Zlib""".split()
)
# For libraries that name this licence, but bring no file with it.
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""
A_LICENSE = re.compile(r"^(licen[cs]e|copying|notice|unlicense|copyright)", re.IGNORECASE)


def libraries(target):
    """Every package that ends up in the program for one target."""
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    command += ["--filter-platform", target]
    output = subprocess.run(command, cwd=ROOT, check=True, capture_output=True).stdout
    data = json.loads(output)
    packages = {package["id"]: package for package in data["packages"]}
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    start = next(id for id, package in packages.items() if package["name"] == "jotnib")
    found, todo = set(), [start]
    while todo:
        id = todo.pop()
        if id in found:
            continue
        found.add(id)
        for dependency in nodes[id]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                todo.append(dependency["pkg"])
    ours = set(data["workspace_members"])
    return {id: packages[id] for id in found - ours}


def is_fine(expression):
    """Whether one way to read a licence goes with the GPL 3."""
    expression = expression.replace(" WITH ", "-WITH-").replace("/", " OR ")
    words = re.findall(r"\(|\)|[^\s()]+", expression)
    code = [word.lower() if word in ("AND", "OR") else word for word in words]
    code = [word if word in ("(", ")", "and", "or") else str(word in FINE) for word in code]
    return eval(" ".join(code), {"__builtins__": {}}, {"True": True, "False": False})


def read(file):
    content = file.read_bytes()
    try:
        return content.decode("utf-8")
    except UnicodeDecodeError:
        return content.decode("cp1252")


def texts(package):
    folder = Path(package["manifest_path"]).parent
    files = [file for file in folder.iterdir() if A_LICENSE.match(file.name)]
    # Some keep them all in a folder.
    for inner in [file for file in files if file.is_dir()]:
        files += inner.iterdir()
    texts = (read(file).strip() for file in sorted(files) if file.is_file())
    return [text for text in texts if len(text) > 40]


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    output, *targets = sys.argv[1:]
    packages = {}
    for target in targets:
        packages.update(libraries(target))
    by_text, without, wrong = defaultdict(list), [], []
    for package in sorted(packages.values(), key=lambda it: (it["name"], it["version"])):
        name = f"{package['name']} {package['version']}"
        if not is_fine(package["license"] or ""):
            wrong.append(f"{name}: {package['license']}")
        own = texts(package)
        if not own:
            without.append((name, package))
        for text in own:
            # The same text often has other breaks between its lines.
            key = re.sub(r"\W+", " ", text).lower()
            by_text[key].append((name, text))
    if wrong:
        sys.exit("These licences do not go with the GPL 3:\n" + "\n".join(wrong))

    line = "=" * 80
    lines = []
    say = lambda *parts: lines.extend(parts)
    say(
        "Jotnib contains the work of many others. Thank you!",
        "",
        "Jotnib itself is made by lloydsato. It is free software under the GNU General",
        "Public License, version 3 or later. What follows are the licences of the",
        "libraries, the font and the icons that it is built with.",
    )
    for name, file in (
        ("The font JetBrains Mono", ASSETS / "fonts" / "OFL.txt"),
        ("The icons of Lucide", ASSETS / "icons" / "LICENSE"),
    ):
        say("", line, name, line, "", read(file).strip())
    for entries in sorted(by_text.values(), key=lambda entries: (-len(entries), entries[0][0])):
        names = ", ".join(dict.fromkeys(name for name, _ in entries))
        say("", line, textwrap.fill(names, 80), line, "", entries[0][1])
    plain = [entry for entry in without if "MIT" in entry[1]["license"]]
    others = [entry for entry in without if "MIT" not in entry[1]["license"]]
    for entries, title, text in (
        (plain, "Libraries under the MIT licence that bring no file with it", MIT),
        (others, "Libraries that only name their licence, which is also above", ""),
    ):
        if not entries:
            continue
        say("", line, title, line, "")
        for name, package in entries:
            # Without addresses for mail.
            authors = [re.sub(r"\s*<[^>]*>", "", author) for author in package["authors"]]
            say(f"Copyright (c) {', '.join(authors) or 'the authors of ' + package['name']}")
            say(f"    {name}, {package['license']}, {package['repository']}")
        if text:
            say("", text)
    Path(output).write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
