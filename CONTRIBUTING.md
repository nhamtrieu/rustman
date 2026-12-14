# Contributing to Rustman

Thanks for helping. Bug reports, feature ideas and pull requests are all welcome.
By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Reporting a bug or asking for a feature

- Search the [issues](https://github.com/nhamtrieu/rustman/issues) first: it may already be reported.
- Open a new issue with the **Bug report** or **Feature request** template.
- For a bug, say which Rustman version (Help → About Rustman, or the file name of the
  release you installed), which OS, and the steps that make it happen. A
  screenshot or a request exported as cURL helps a lot. Remove tokens and
  passwords before posting.
- **Security problems are not reported in issues**: see [SECURITY.md](SECURITY.md).

## Building from source

You need a recent stable Rust toolchain ([rustup](https://rustup.rs)).

On Linux, install the libraries that winit/wgpu need, for example on Ubuntu / Debian:

```bash
sudo apt-get install -y libxkbcommon-dev libwayland-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev
```

Then:

```bash
cargo run              # debug build
cargo run --release    # optimized build
cargo test             # the same tests CI runs
# End-to-end tests against a local echo server (optional):
RUSTMAN_TEST_URL=http://127.0.0.1:18765 cargo test
```

Set `RUSTMAN_DATA_DIR=/some/dir` to run with a separate workspace, so testing
does not touch your own collections.

The README's **Code layout** section says which file holds what.

## Pull requests

1. Fork the repository and create a branch from `main`.
2. Keep each pull request to one change; split unrelated fixes into separate ones.
3. Add or update tests for logic that can be tested without the UI (parsing,
   import/export, variables, scripts, migrations, ...).
4. Make sure `cargo build --locked` and `cargo test --locked` pass. CI runs them
   on Linux, macOS and Windows.
5. Run `cargo fmt` on the files you changed and fix new `cargo clippy` warnings.
6. Write commit messages that say what changed and why: a short subject line,
   then a body when the reason is not obvious.
7. Fill in the pull request template, including how you tested the change.
   For UI changes, add a screenshot or a short recording.

### Things to keep in mind

- **Saved data**: `workspace.json` and collection files in Git must keep loading.
  When a change alters what is saved, keep old files readable (new fields need a
  default) and, if old values must change, migrate them in `src/storage.rs`
  (`Workspace::VERSION`).
- **Postman behaviour**: Rustman aims to work like Postman. When in doubt, match
  what Postman does and mention it in the pull request.
- **Secrets**: never log tokens or passwords, and keep them out of files written
  to Git repositories.
- **Dependencies**: prefer the crates already in use; explain in the pull
  request why a new one is needed.

## Releases

The maintainer bumps the version in `Cargo.toml`, commits "Release x.y.z" on
`main` and pushes a `vx.y.z` tag. The release workflow builds the installers and
publishes them on the Releases page. Every push to `main` also refreshes the
**Nightly** build.

## License

By contributing, you agree that your contributions are released under the
[MIT License](LICENSE).
