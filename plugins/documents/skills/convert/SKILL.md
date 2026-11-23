# Skill: Convert documents
**Description:** Converts Typst (.typ), Markdown, HTML, DOCX, ODT, LaTeX... to DOCX, ODT, Markdown or HTML on this PC with pandoc. Typst reports keep their computed citations, references, headings, tables and images.

## Instructions
Convert **only** through this tool, from the workspace root:

`convert.ps1 "<path>" [docx|odt|md|html] [link] [-Overwrite]`

| User says | Command |
|---|---|
| "convert the file "reports/q1/summary.typ" in @docs to docx" | `"reports/q1/summary.typ" docx docs` |
| "pass library/Notes/notes.md to Word" (workspace file) | `"library/Notes/notes.md" docx` |

- The result is saved next to the source with the new extension (`report.docx`).
- If that file already exists the tool refuses: ask the user before re-running with `-Overwrite` (it may be their own edited copy).
- For Typst, the page layout (header/footer images, margins, page breaks) doesn't carry into Word; say so if `notes` mention it.
- In a folder with a Typst template, headings only become Word headings if the folder's `apa-template.typ` has the HTML-aware heading rules (`target() == "html"`). If the converted document has no headings, tell the user that template copy is older.
- PDF can't be converted with this tool.

To send the result to Google Drive afterwards, use the google-drive skill (needs @drive).

## Reply
Output file path and size, plus any `notes`.
