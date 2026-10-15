# Skill: Google Drive uploads (@drive)
**Mention:** @drive
**Description:** Uploads a local file (any size: decks, PDFs, videos) to the user's Google Drive, into a folder path that is created if missing. Re-uploading the same file name updates it in place (same link).

## Instructions
Upload **only** through this tool, from the workspace root. Never base64-encode a file into an MCP tool call; it doesn't fit.

`drive.ps1 upload "<path>" "<drive folder>" [link]`

| User says | Command |
|---|---|
| "upload the file "2026-2/big-data/3/slides.pptx" in @school to Courses/2026-2/Big-Data/3" | `upload "2026-2/big-data/3/slides.pptx" "Courses/2026-2/Big-Data/3" school` |
| "upload output/report.pdf to my Drive" (workspace file) | `upload "output/report.pdf" ""` (My Drive root) |
| "is Drive connected?" | `status` |

- `<path>` is relative to the linked folder named by `link` (`@school` → `school`), or to the workspace when no link.
- Folder names match existing ones regardless of case (`Courses` reuses `COURSES`); missing ones are created.
- Files go up as-is (a .pptx stays a .pptx).
- If Drive isn't signed in, the Google sign-in page opens on the user's screen: tell them **"Please sign in to Google in the browser tab that just opened"** and wait. Never ask for their password.
- If `status` says `configured: false`, tell the user to save their OAuth client JSON as `workspace/secrets/google-oauth.json` (Google Cloud Console → Credentials → their client → Download JSON).

The Google Drive MCP tools (search, read) still work for finding and reading files; use this tool for uploads.

## Reply
File name, `uploaded` or `updated`, the Drive folder and the `link`.
