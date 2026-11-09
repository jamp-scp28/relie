# Skill: Study cards (Learn)
**Description:** Turns study material into spaced-repetition cards for Relie's study sessions (work-clock pauses, /study). Each subject is a folder in `library/Learn/`; you write the cards, Relie schedules them.

## Layout
```
library/Learn/<Subject>/          e.g. Italian, Git, Rust (one folder per thing to learn)
  README.md                       brief + index (skill project-wiki), plus a "Units" list in learning order
  log.md                          append-only history
  sources/NN-<topic>.<ext>        the material: what the user dropped in, or a lesson you wrote
  cards/NN-<topic>.md             the cards made from sources/NN-<topic>.* (same name, .md)
```
- **A source is "ingested" when `cards/<same name>.md` exists.** Relie lists sources without one as pending, so always name the cards file exactly after its source (`sources/03-past-tense.pdf` → `cards/03-past-tense.md`).
- The `NN-` prefix is the learning order: Relie introduces new cards file by file, top to bottom. Start at `01`; continue numbering after the last unit.
- Files dropped in the subject folder outside `sources/`: move them into `sources/` with a `NN-` name first.
- Never rename or delete a cards file or change card ids that exist: the user's progress is keyed by them. To retire a card, delete just that card. To fix one, edit its text and keep its id.

## Cards file format
```markdown
# Cards: <topic>
Source: sources/01-greetings.md

### it-greet-01 · recall
Q: How do you say "good evening"?
A: Buonasera
Note: From mid-afternoon on; "buona notte" only when going to bed.

### it-greet-02 · cloze
Q: {{Piacere}}, sono Ana.
Note: "Nice to meet you": the standard reply when introduced.
```
- One card per `### <id> · <type>` heading. Ids: `<subject-short>-<unit-short>-NN`, unique within the subject, never reused.
- `Q:` / `A:` / `Note:` may span several lines (code blocks are fine). `Note:` is shown after the answer: the why, a mnemonic or an example. Keep it to 1–2 lines.
- Types:
  - `recall`: question → answer; the user thinks of it (or types it) and grades themselves. Use for meanings, definitions, "what does X do", "how do you say".
  - `cloze`: a sentence with the key part in `{{ }}`. The user types the missing words and Relie checks them exactly (case and end punctuation ignored), so the gap must have **one unambiguous answer**, 1–3 words. Give enough context in the sentence (or a hint in parentheses) that only one answer fits.

## What makes good cards
- **One fact per card.** Short questions, short answers (an answer longer than one line usually means two cards).
- **Production over recognition.** For languages, ask mostly native → target ("How do you say…?") plus cloze sentences in the target language; add a few target → native cards for recognition.
- **Cover the source, in its order**, about 8–20 cards per unit. Skip trivia the user won't need; include the examples that make a rule stick.
- **Software:** ask about behaviour and commands ("What does `git rebase --onto A B` do?", "Which command shows the staged diff?"), predict-the-output, and cloze in real snippets (`git {{switch}} -c feature`).
- Write in the language the user uses with you; target-language text stays in the target language.

## Ingest (pending sources)
For each pending source, in `NN` order:
1. Read it (`pdf_extractor.py` for PDFs).
2. Write `cards/<same name>.md` following the format above.
3. Add the source and its cards file to the subject's README index and Units list, and append a `log.md` entry (`## [date] ingest | <source>` + how many cards).

## Making material ("teach me X", "next unit")
1. Create `library/Learn/<Subject>/` if needed with README.md (what is being learned, the user's level and goal, Units) and log.md.
2. Write the lesson as `sources/NN-<topic>.md`: a short explanation with examples, readable in 3–5 minutes. Facts must be correct; when unsure, check before you write.
3. Ingest it right away (cards file, README, log).

Reply with one line per unit: what was added and how many cards.
