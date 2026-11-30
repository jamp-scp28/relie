# Your Relie workspace

`start.ps1` copies this folder to `workspace/` the first time. That copy is yours: it is gitignored, so keep it
private (or make it a private git repo of its own).

```
workspace/
  plugins/<name>/        your private plugins: skills/<skill>/SKILL.md + tools/*.ps1|*.py, loaded like the built-in ones
  library/             your documents (Library hub); library/Learn/<Subject>/ = study material and cards
  downloads/ output/   inbox and extracted text
  trash/               what Relie moved away (it never deletes)
  secrets/             tokens, encrypted for your Windows account (Google Drive, voice API keys)
  relie.db             sessions, priorities, clock, study progress (rebuilt indexes + your history)
```

`plugins/hello` is an example: delete it, or copy it to start your own.
