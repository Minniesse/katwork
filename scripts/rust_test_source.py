"""Lexical helpers for the Rust test checks."""

import re

RAW_PREFIX = re.compile(r'(?:br|cr|r)(#*)"')


def strip(src):
    """Blank comments, string and char literals, keeping every newline and offset."""
    out = list(src)
    n, i = len(src), 0

    def blank(a, b):
        for k in range(a, b):
            if out[k] != '\n':
                out[k] = ' '

    while i < n:
        c = src[i]
        if src.startswith('//', i):
            j = src.find('\n', i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif src.startswith('/*', i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith('/*', j):
                    depth += 1
                    j += 2
                elif src.startswith('*/', j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c in 'rbc' and RAW_PREFIX.match(src, i) and not (
                i and (src[i - 1].isalnum() or src[i - 1] == '_')):
            raw = RAW_PREFIX.match(src, i)
            hashes = len(raw.group(1))
            end = src.find('"' + '#' * hashes, raw.end())
            end = n if end < 0 else end + 1 + hashes
            blank(i, end)
            i = end
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == '\\' else 1
            blank(i, min(j + 1, n))
            i = j + 1
        elif c == "'":
            m = re.match(r"'(?:\\.[^']*|[^'\\])'", src[i:i + 12])
            if m:
                blank(i, i + m.end())
                i += m.end()
            else:
                i += 1
        else:
            i += 1
    return ''.join(out)


def match_close(code, open_at, open_ch, close_ch):
    depth = 0
    for k in range(open_at, len(code)):
        if code[k] == open_ch:
            depth += 1
        elif code[k] == close_ch:
            depth -= 1
            if depth == 0:
                return k
    return len(code) - 1


def item_end(code, start, *, field=False):
    """The end of the item that starts at `start`: its closing brace, or its `;`."""
    depth = 0
    for k in range(start, len(code)):
        c = code[k]
        if c in '([':
            depth += 1
        elif c in ')]':
            depth -= 1
        elif depth == 0 and field and c in ',}':
            return k if c == ',' else k - 1
        elif depth == 0 and c == ';':
            return k
        elif depth == 0 and c == '{':
            return match_close(code, k, '{', '}')
    return len(code) - 1
