#!/usr/bin/env python3
"""Collects the interface text from the app's source into crates/phosphor/lang/strings.json (the list the language
packs translate). format! placeholders become {0}, {1}… in order. Run after changing UI text; the i18n test reports
strings a language pack doesn't have yet."""
import json, os, re, sys

ROOT = os.path.join(os.path.dirname(__file__), "..", "..")
SRCS = [os.path.join(ROOT, "crates", c, "src") for c in ("phosphor", "phosphor-engine")]
OUT = os.path.join(ROOT, "crates", "phosphor", "lang", "strings.json")

LIT = re.compile(r'(?<![A-Za-z0-9_#])"((?:[^"\\\n]|\\.)*)"')
PLACE = re.compile(r"\{\{|\}\}|\{[^{}]*\}")
# Calls whose string arguments are never shown (logs, ids, keys, paths, errors for developers).
SKIP_CALL = re.compile(r"(log::\w+!|info!|warn!|error!|debug!|trace!|eprintln!|println!|panic!|assert\w*!|unreachable!|expect\(|Id::new\(|id_salt\(|\.get_temp|env::var|var_os\(|Command::new\(|\.arg\(|\.args\(|include_str!|concat!|\.join\(|with_extension|ends_with\(|starts_with\(|contains\(|strip_prefix\(|strip_suffix\(|split\(|find\(|replace\(|matches!|ui\.push_id|push_id\()")

# The words before and after a number field (`.prefix("fade ")`, `.suffix(" frames")`) are drawn on their own.
AROUND = re.compile(r'\.(?:prefix|suffix)\("([^"{}]*)"\)')
# Single words that look like ids but are shown.
ONE_WORD = {"to", "none", "closed"}

def unescape(s):
    return s.replace('\\"', '"').replace("\\n", "\n").replace("\\t", "\t").replace("\\\\", "\\").replace("\\'", "'")

def shown(text):
    t = text.strip()
    if len(t) < 2 or not re.search(r"[A-Za-z]{2}", t):
        return False
    if re.fullmatch(r"[a-z0-9_.:/\-]+", t):  # ids, keys, file names, paths
        return False
    if re.fullmatch(r"[A-Z0-9_]+", t) and len(t) > 4 and "_" in t:  # ENV_NAMES
        return False
    if t.startswith(("/", "http", "HTTP/", "X-", "#", "--", "fs_", "vs_", "isf:", "ffgl", "wgsl", "@", "{\"", "<", "PHOSPHOR_")):
        return False
    if re.fullmatch(r"[1-5]\d\d (OK|Accepted|Created|Bad Request|Unauthorized|Forbidden|Not Found|Gone|Too Many Requests|Service Unavailable)", t):  # HTTP statuses
        return False
    if re.search(r"\.(rs|wgsl|glsl|json|ron|png|mov|mp4|txt|fs|vs)$", t):
        return False
    if any(c in t for c in ("vec4", "vec2", "uniform", "::", "=>", "(uv", "$a(", "$0")) or re.search(r"\bfn \w+\(|\blet (mut )?[\w$]+ ?[:=]", t):  # shader code
        return False
    if t.startswith(("return ", "fn ")):
        return False
    return True

def template(s):
    n = [0]
    def rep(m):
        g = m.group(0)
        if g in ("{{", "}}"):
            return g[0]
        r = "{%d}" % n[0]
        n[0] += 1
        return r
    return PLACE.sub(rep, s)

def in_tests(text, pos):
    """Inside a `#[cfg(test)] mod …tests` (code may follow one: it ends at its closing brace)."""
    i = text.rfind("#[cfg(test)]\nmod ", 0, pos)
    return i != -1 and "\n}\n" not in text[i:pos]

def main():
    keys = set()
    for dirpath, _, files in (w for src in SRCS for w in os.walk(src)):
        for f in files:
            if not f.endswith(".rs") or f in ("tests.rs", "gpu_tests.rs", "mcp.rs", "bench_windows.rs") or "shaders" in dirpath and f.endswith(".wgsl"):
                continue
            text = open(os.path.join(dirpath, f), encoding="utf-8").read()
            keys.update(w for w in (m.group(1).strip() for m in AROUND.finditer(text) if not in_tests(text, m.start())) if re.fullmatch(r"[a-z][a-z ]{2,}", w))
            for m in LIT.finditer(text):
                if in_tests(text, m.start()):
                    continue
                line_start = text.rfind("\n", 0, m.start()) + 1
                before = text[line_start:m.start()]
                if before.lstrip().startswith("//") or SKIP_CALL.search(before[-60:]):
                    continue
                raw = unescape(m.group(1))
                fmt = "format!(" in before[-40:] or "{" in raw
                s = template(raw) if fmt else raw
                # (A number and plain words, "{0} outputs", is shown text even though "outputs" alone looks like an id.)
                if shown(re.sub(r"\{\d+\}", "", s)) or re.fullmatch(r"\{0\} [a-z][a-z /]*", s):
                    keys.add(s)
    keys |= ONE_WORD
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    json.dump(sorted(keys), open(OUT, "w", encoding="utf-8"), ensure_ascii=False, indent=0)
    print(f"{len(keys)} strings -> {OUT}")

if __name__ == "__main__":
    main()
