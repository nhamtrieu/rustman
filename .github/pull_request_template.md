## Summary

<!-- What does this change and why? Link the issue it fixes, e.g. "Fixes #123". -->

## How it was tested

<!-- Commands you ran and what you checked by hand. For UI changes, add a screenshot or a short recording. -->

- [ ] `cargo build --locked`
- [ ] `cargo test --locked`
- [ ] Tried it in the app

## Checklist

- [ ] One change per pull request
- [ ] Tests added or updated for logic that can be tested without the UI
- [ ] Old `workspace.json` / collection files still load (or are migrated in `src/storage.rs`)
- [ ] No tokens or passwords in logs, exported files or files written to Git
- [ ] README updated if the change is visible to users
