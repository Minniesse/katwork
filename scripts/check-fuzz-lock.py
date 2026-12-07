"""Check that fuzz/Cargo.lock holds only versions the product's Cargo.lock holds.

Run from the repository root: python3 -IB scripts/check-fuzz-lock.py

The fuzz crate has its own lock file: every package it shares with the product must be at a
version the product's lock holds, so the parsers fuzzed are the ones the server runs.
"""

import sys
import tomllib


def versions(path):
    found = {}
    with open(path, "rb") as file:
        for package in tomllib.load(file).get("package", []):
            found.setdefault(package["name"], set()).add(package["version"])
    return found


product, fuzz = versions("Cargo.lock"), versions("fuzz/Cargo.lock")
drift = sorted(
    f"{name} {sorted(fuzz[name] - product[name])}, product {sorted(product[name])}"
    for name in fuzz.keys() & product.keys()
    if not fuzz[name] <= product[name]
)
for line in drift:
    print("fuzz/Cargo.lock drifted:", line)
sys.exit(1 if drift else 0)
