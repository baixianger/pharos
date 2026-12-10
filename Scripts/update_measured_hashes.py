#!/usr/bin/env python3
"""Recompute every measured_pg include_bytes hash from the working tree."""
import hashlib, pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent
business = root / "rust/crates/pharos-server/src/business"
target = business / "measured_pg.rs"
pattern = re.compile(r'include_bytes!\("([^"]+)"\),"([0-9a-f]{64})"')
text = target.read_text()
changed = []


def replace(match):
    rel, old = match.group(1), match.group(2)
    path = (business / rel).resolve()
    new = hashlib.sha256(path.read_bytes()).hexdigest()
    if new != old:
        changed.append((rel, old, new))
    return f'include_bytes!("{rel}"),"{new}"'


updated = pattern.sub(replace, text)
target.write_text(updated)
for rel, old, new in changed:
    print(f"{rel}: {old[:12]} -> {new[:12]}")
print(f"{len(changed)} hash(es) updated")
if changed and "--check" in sys.argv:
    sys.exit(1)
