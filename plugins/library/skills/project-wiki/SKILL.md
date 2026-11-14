# Skill: Project wiki (library projects)
**Description:** Every top-level folder in `library/` keeps its own small wiki (a library folder is not a Relie project: projects are tags that group folders, repos and sessions), maintained by you (the agent), so any later agent can find its way in seconds: `README.md` is the brief and the index, `log.md` is the history, `wiki/` holds pages you write. The pattern is Andrej Karpathy's "LLM Wiki": raw sources stay as they are; the wiki on top of them is yours to keep current.

## Layout of a project
```
library/<Project>/
  README.md        brief + index (you keep it current)
  log.md           append-only history, newest last
  wiki/<topic>.md  pages you synthesize (summaries, facts across documents, answers worth keeping)
  <sources...>     PDFs, statements, notes, images: the raw material. Read them; don't rewrite them.
```
Subfolders are fine (e.g. `library/courses/big-data/`); the wiki belongs to the top-level folder. Hidden `.text/` folders hold PDFs' extracted text: never index them.

## README.md format
Keep the user's own wording at the top; you own the sections below it. Keep it short, an agent should read it in one go.
```markdown
# <Project>

<1–3 sentences: what this project is, for whom, what's going on now.>

## Key facts
- <facts an agent needs constantly: people, IDs, deadlines, amounts, decisions> (cite the source file)

## Index
- `bank-certificate-2025.pdf` — bank tax certificate, tax year 2025
- `wiki/withholding-2025.md` — withholding totals across all banks, 2025

## Open questions / to do
- <what's missing or pending>
```
**Every file in the project appears in the Index** by its path relative to the project (`sub/file.pdf`), with one line saying what it is. `README.md` and `log.md` themselves don't need a line.

## log.md format
One entry per change, appended at the end, never edited:
```
## [2026-10-14] ingest | savings-bank.md
Added the savings bank's 2025 tax certificate; updated Key facts (account, withholding) and wiki/withholding-2025.md.
```
Kinds: `ingest` (new source), `update` (moved/renamed/trashed, fixed facts), `query` (an answer you filed as a page), `lint`.

## Operations
- **Ingest**, when a file is added to the project, or you're asked to "organize/add" one: read it, add its Index line, update Key facts and any wiki page it affects (create one if a topic now spans several documents), append to `log.md`. If the project has no README yet, create it in the format above.
- **Query**, when asked about a project: read `README.md` first, then only the pages and sources it points to. If the answer took real work (combining documents, totals, timelines), save it as `wiki/<topic>.md`, index it, log it.
- **Lint**, when asked to check or tidy a project: every file indexed, no Index line for a file that's gone, Key facts agree with the sources, contradictions or stale facts flagged under Open questions.
- **Moves / renames / trash** inside or between projects: fix the Index of every project involved, log it.

## Bulk index (many files at once)
When asked to "index", "create an index of" or "set up the wiki for" a folder with lots of files (the user copied a batch in):
1. **List** every file (Glob/ls), skipping `README.md`, `log.md`, `wiki/`. Files already in the Index are done: skip them, so a stopped run resumes where it left off.
2. **Skim, don't read**, the cheapest way that says what a file is:
   - `.md`, `.txt`, `.csv`, code: the first ~40 lines;
   - PDF: `pdf_extractor.py "<path>"`, then only page 1 of the `.text/<name>.txt` it writes beside the PDF;
   - images, audio, video, Office files: name, folder and size are enough unless the name says nothing.
3. **Write the Index in batches of ~25**: after each batch, add those lines to the README (grouped under `### <subfolder>` headings when there are subfolders), so progress is saved as you go.
4. **Then** write the brief and Key facts from what you saw. Add wiki pages only for topics that clearly span several files.
5. **Log** one entry: `## [date] ingest | bulk: N files` with the main groups.
6. **Big folders:** a task has about 10 minutes. After ~100 files, stop at a batch boundary and reply with how many are left; the user (or the Library's Index button) says "continue" and you resume from step 1.

The same works for a **linked folder** (`@name`) when the user asks: there, write `INDEX.md` and `log.md` in the folder you were pointed at instead of `README.md` (repos have their own README; leave it alone).

## Rules
- Never delete or rewrite a source document; trash goes to `workspace/trash/` as usual.
- Facts in README and wiki pages must come from the project's files; say which file. Don't invent.
- Personal data (IDs, account numbers) stays inside the project's files; don't copy it anywhere else.
- Update the wiki when a source arrives (ingest) or when asked; don't re-ingest or reindex on every task. Reading the README to answer a question doesn't change it, unless the answer is worth filing as a page.
- The Library shows a "N not indexed" badge on projects with files missing from the Index; the user ingests them with its Index button (or by asking you).
