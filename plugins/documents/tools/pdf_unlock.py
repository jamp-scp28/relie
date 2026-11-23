"""Removes the password from PDFs you can open (bank statements locked with a national ID, etc.).

Usage (from the workspace root):  pdf_unlock.py <file.pdf | folder> <password>

For each locked PDF: checks the password, copies the locked original to trash/<timestamp>-locked/ (backup),
saves an unlocked copy in its place and checks it opens without a password. PDFs that aren't locked are skipped;
a wrong password leaves the file untouched. Prints one line per file and JSON totals at the end.

Only files inside the workspace or the linked folders this agent was given (RELIE_LINKS, set by Relie) are touched.
"""
import glob
import json
import os
import shutil
import sys
import time

import pymupdf


def allowed_roots():
    roots = [os.path.realpath(os.getcwd())]
    try:
        roots += [os.path.realpath(p) for p in json.loads(os.environ.get("RELIE_LINKS", "{}")).values()]
    except (ValueError, AttributeError):
        pass
    return roots


def inside(path, roots):
    real = os.path.realpath(path)
    return any(real == r or real.startswith(r + os.sep) for r in roots)


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    target, password = sys.argv[1], sys.argv[2]
    roots = allowed_roots()
    if not inside(target, roots):
        sys.exit(f"Refused: {target} is outside the workspace and the linked folders you were given")
    files = sorted(glob.glob(os.path.join(target, "*.pdf"))) if os.path.isdir(target) else [target]
    backup_dir = os.path.join("trash", time.strftime("%Y%m%d-%H%M%S") + "-locked")
    totals = {"unlocked": 0, "not_locked": 0, "wrong_password": 0, "failed": 0}
    for path in files:
        try:
            doc = pymupdf.open(path)
            if not doc.needs_pass:
                print("not locked:", path)
                totals["not_locked"] += 1
                continue
            if not doc.authenticate(password):
                print("WRONG PASSWORD (left as is):", path)
                totals["wrong_password"] += 1
                continue
            os.makedirs(backup_dir, exist_ok=True)
            shutil.copy2(path, os.path.join(backup_dir, os.path.basename(path)))
            tmp = path + ".unlocking"
            doc.save(tmp, encryption=pymupdf.PDF_ENCRYPT_NONE)
            doc.close()
            check = pymupdf.open(tmp)
            ok = not check.needs_pass and check.page_count > 0
            check.close()
            if not ok:
                os.remove(tmp)
                raise RuntimeError("unlocked copy didn't verify")
            os.replace(tmp, path)
            print("unlocked:", path)
            totals["unlocked"] += 1
        except Exception as e:  # one bad file must not stop the rest
            print(f"FAILED: {path}: {e}")
            totals["failed"] += 1
    print(json.dumps({**totals, "backups": backup_dir if totals["unlocked"] else None}))


if __name__ == "__main__":
    main()
