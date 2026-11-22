# Skill: Apple Music Player
**Description:** Opens the Apple Music Windows app and plays, pauses/stops or skips music; "play something random" starts a radio station.

## Instructions
Everything goes through one tool, run from the workspace root:

`music.ps1 <command> [url|track]`

| User says | Command |
|---|---|
| "play music", "play something random", "put some music on" | `random` |
| "play <a specific station / playlist / album link>" | `random <https://music.apple.com/... url>` |
| "play", "resume", "continue" | `play` (auto-launches Apple Music & starts playback if no session is active) |
| "stop", "pause", "silence" | `stop` |
| "next song" / "previous song" | `next` / `previous` |
| "what's playing?" | `status` |
| "open Apple Music" | `open` |

1. Run the matching command. It opens the app by itself when needed (allow ~10 s on first launch).
2. It prints one line of JSON. Read `ok`, `playing`, `title`, `artist`.
3. Reply in one short line, e.g. `Playing "Earned It" by The Weeknd on Apple Music Hits.` or `Music stopped.`

## Know the limits (tell the user instead of retrying)
- `random` starts **Apple Music Hits**, a *live* radio station: always new songs, but live radio **can't be skipped**. If they want skips, ask for a playlist or album link and pass it to `random`.
- `next`/`previous` only work on skippable things (playlists, albums, library), not live radio.
- The app can't be shuffled from outside, and it only reports the song title while something is loaded.
- If the JSON says `"ok": false`, quote its `error` to the user. Don't try other ways to control the app.
