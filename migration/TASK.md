# Task: prepare rust-migration for re-merge into main

Branch: `rust-migration` only. Do NOT touch `main`, `.github/workflows/*`, production settings, or secrets. Do not change any source code.

## Why
PR #3 was merged into main as `454c0ad`, then reverted on main by `b0f892b` (nested routes 404'd). The routing fix is now on this branch (`e5002cb`). Because main already "contains" the old commits, a new PR would not re-apply them. main has nothing else beyond `454c0ad` + `b0f892b` (verified: `454c0ad` tree == `a81900e` tree).

## Do exactly this
1. `git fetch --unshallow origin || git fetch origin` then `git fetch origin main`.
2. `git merge -s ours origin/main -m "Merge main into rust-migration (supersede revert b0f892b) for re-merge"`
3. Check: `git diff e5002cb HEAD --stat` must show ONLY `migration/TASK.md` (no source change). If not empty, stop and report.
4. Run `cd rust && cargo test --workspace` and `npx vitest run` (just report counts; do not fix anything).
5. `git -c user.name=opencode-bot -c user.email=228001403+sjournalfx-cmyk@users.noreply.github.com push origin HEAD:rust-migration` (the merge commit must be pushed by you; the workflow's own commit step will see no changes).

## Report
New HEAD sha, confirmation the tree equals `e5002cb`, test counts.
