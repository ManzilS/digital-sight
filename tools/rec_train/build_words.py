"""Builds words.txt (the synthetic text vocabulary) from text already on this machine:
identifiers and English words in the Python standard library's sources and docstrings.
No bench/test-set text is used, so the bench stays out of training.

  python -I tools/rec_train/build_words.py
"""
import collections
import os
import re
import sys

lib = os.path.join(os.path.dirname(sys.executable), "Lib")
if not os.path.isdir(lib):
    lib = os.path.join(sys.base_prefix, "Lib")
cnt = collections.Counter()
for root, _, files in os.walk(lib):
    if "site-packages" in root or "test" in root:
        continue
    for f in files:
        if f.endswith((".py", ".txt")):
            try:
                with open(os.path.join(root, f), encoding="utf-8", errors="ignore") as fh:
                    cnt.update(re.findall(r"[A-Za-z][A-Za-z'_-]{0,18}[A-Za-z0-9]|[A-Za-z]", fh.read()))
            except OSError:
                pass
words = [w for w, c in cnt.most_common(60000) if c >= 2]
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "words.txt")
with open(out, "w", encoding="utf-8") as f:
    f.write("\n".join(words))
print(len(words), "words ->", out)
