# Atp Cleaner — Crate Notes

**Declarative TOML rules, a parallel scanner, and the executor that stages what it finds.**

Source: `crates/atp-cleaner/src/`

## Purpose
Turns the `rules/*.toml` rule packs into reclaimable bytes, then executes a selected subset through quarantine.

## Module map
- **`rule.rs`** — `RuleEngine` and `CleanerRule`. Loads embedded rules plus disk rules (`/usr/share`, bundled, `$XDG_CONFIG_HOME`), deduplicates by id so user rules override shipped ones, and rejects any rule targeting protected paths at load time.
- **`scanner.rs`** — `ParallelScanner`: expands globs per rule with Rayon, sums bytes, samples paths for the UI and flags rules blocked by running applications.
- **`executor.rs`** — `CleanerExecutor::execute_clean`: separates rules blocked by running apps, stages plain moves, and filters cookie databases in place when a rule declares a keep-list, backing the untouched database into the same session first.
- **`cookie_filter.rs`** — `filter_cookie_database`: deletes only the cookies whose host is outside the keep-list, after copying the original into quarantine so Undo restores it byte for byte.

## Invariants
- A rule that names a protected path fails to load; the scanner re-checks every matched path before staging.
- Scan totals are the union of matched files, so a file matched by two rules cannot inflate the reclaimable figure the health score reasons over.
- Cookie filtering refuses an empty keep-list, because that would silently clear every domain.

## Verify
```bash
cargo test -p atp-cleaner
cargo clippy -p atp-cleaner --all-targets
```
