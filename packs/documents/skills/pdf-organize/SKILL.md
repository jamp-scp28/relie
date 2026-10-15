# Skill: PDF Organizer
**Description:** Downloads a PDF (URL or local path), reads it, assigns a category, and files it under library/<category>/. No summaries; use pdf-summary for that.

## Instructions
1. **Get the text:** run `pdf_extractor.py <url_or_path>` from the workspace root. It saves the PDF to `downloads/` (if it was a URL) and the text to `output/<name>.txt`, then prints JSON with `pdf_path` and `txt_path`.
2. **Read** just enough of the `.txt` to categorize it (first pages / table of contents).
3. **Categorize** with exactly one lowercase, kebab-case folder name. Reuse an existing folder under `library/` when one fits before creating a new one. Suggested categories:
   - `courses/<course-slug>`: course guides, annexes and rubrics (e.g. `courses/big-data`)
   - `invoices`, `contracts`, `papers`, `manuals`, `personal`, `other`
4. **File it:** `mkdir -p library/<category>` and `mv` the PDF there. Keep the original filename unless it's meaningless (e.g. `download.pdf`). In that case, rename it to a short descriptive kebab-case name.
5. **Update the project wiki** (skill project-wiki): the top-level folder you filed into is a project. Add the file's Index line to its `README.md` (create the README if missing), update Key facts it changes, append an `ingest` entry to its `log.md`.
6. **Reply** with one line per PDF: `<original> → library/<category>/<file>`.

Never delete files. If a PDF can't be read (scanned image, password-protected), leave it in `downloads/` and say why.
