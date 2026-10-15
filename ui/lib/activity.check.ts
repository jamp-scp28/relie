// Run: node --experimental-strip-types lib/activity.check.ts  (checks the desk speech-bubble wording)
import assert from 'node:assert/strict';
import { activity } from './activity.ts';

assert.equal(activity(undefined).text, 'Thinking…');
assert.equal(activity('Looking at the skills now').text, 'Looking at the skills now');
assert.equal(activity('→ Read {"file_path":"C:\\Users\\you\\relie\\workspace\\skills\\music\\SKILL.md"}').text, 'Reading music/SKILL.md');
assert.equal(activity('→ view_file {"AbsolutePath":"C:\\ws\\skills\\pdf-organize"}').text, 'Reading skills/pdf-organize');
assert.equal(activity('→ PowerShell {"command":"powershell -NoProfile -File tools/git.ps1 probe push"}').text, 'git probe push');
assert.equal(activity('→ Bash {"command":"powershell -NoProfile -File tools/music.ps1 random"}').text, 'music random');
assert.equal(activity('→ Bash {"command":"python tools/pdf_extractor.py downloads/a.pdf"}').text, 'Extracting PDF text');
assert.equal(activity('→ mcp__stitch__list_projects {}').text, 'stitch · list_projects');
assert.equal(activity('→ mcp__claude_ai_Gmail__search {}').kind, 'service');
assert.equal(activity('→ Glob {"pattern":"library/**/*.pdf"}').text, 'Searching **/*.pdf');
assert.equal(activity('→ run_command {"CommandLine":"dir skills"}').text, '$ dir skills');
console.log('activity ok');
