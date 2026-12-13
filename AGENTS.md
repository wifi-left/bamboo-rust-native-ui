# Agent notes

## Git workflow

- After every round of changes: `git add -A` and create a **local** commit.
- Never push to a remote. Commits are local checkpoints, recoverable with
  `git restore` / `git reset`.
- Use the milestone-style subject (`M3: ...`, `M2.5: ...`) and list the areas
  touched in the body.
- `docs/HANDOFF.md`, `TODO.md` and `docs/archive/` are **local, untracked
  notes** (see `.gitignore`). Update them on disk for the next session, but do
  not expect them in the commit. The documentation lives in `docs/en/`.
- Before committing, verify: `cargo build` (0 warnings), `cargo test`, and a
  plain startup smoke of the showcase on Windows (open the window, confirm it
  stays up, close it). Do **not** run `showcase --self-test` or
  `showcase --a11y-dump` on Windows (user decision 2026-11-30).

## Agent skills

### Issue tracker

Issues and specs live as local markdown under `.scratch/<feature>/`. See `docs/agents/issue-tracker.md`.

### Triage labels

Five canonical roles map 1:1 to label strings (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` + `docs/adr/` at the repo root. See `docs/agents/domain.md`.
