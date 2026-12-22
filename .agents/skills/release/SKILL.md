---
name: release
description: Prepare and publish a DB Hero release: version bump, lockfile, release notes, README/PLAN updates and the tag-triggered CI build. Use when the user asks to cut or prepare a release.
---

# Release DB Hero

[build.md](../../../build.md#ci-and-releases) describes CI. The Build workflow publishes a release when a tag matching `vMAJOR.MINOR.PATCH` is pushed: it runs the full checks, verifies the tag against `db-hero --version`, and publishes the Windows, Linux and macOS packages together with `SHA256SUMS.txt`.

## Checklist

1. **Version** — bump `version` in the root `Cargo.toml` (`[package] name = "db-hero"`). Workspace crates carry their own `version`; keep them in sync when they are bumped too. Let Cargo update `Cargo.lock` for the version change and keep the lockfile.
2. **Release notes** — add `docs/releases/MAJOR.MINOR.PATCH.md` in English, in the style of the existing files: a short intro, then a section per feature with what the user can do and any limits.
3. **README** — replace the "New in X.Y.Z" section with links to the release notes and the user guide anchors; update the Databases table if drivers or presets were added.
4. **Guide** — update `docs/guide.md` for user-visible behavior changes.
5. **PLAN.md** (Russian) — add a row to "История выпусков", update the header line, driver tables and the "Возможности" section when capabilities changed. Add the architecture or workflow changes to [ARCHITECTURE.md](../../../ARCHITECTURE.md) / [AGENTS.md](../../../AGENTS.md) when they affect the code layout.
6. **Tests** — run the full local suite including `--features ui-tests`, plus the live scripts for changed drivers (skill `build-and-test`).
7. **Publish** — only when the user asks:
   ```sh
   git tag vX.Y.Z && git push origin vX.Y.Z
   ```
   A manual workflow run rehearses the checks without publishing.

Do not create or edit GitHub release pages by hand; the workflow publishes the packages.
