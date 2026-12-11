#!/usr/bin/env python3
"""Check the workflow rules for the Craft image: python3 -IB scripts/check-craft-ci.py [workflows-dir].

Prints one line per violation and exits 1 if there is any.
"""
import sys


def main(argv):
    print("check-craft-ci: not implemented", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
