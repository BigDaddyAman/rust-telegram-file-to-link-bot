# Contributing to Telegram File Link Bot for Rust

For a bug, open an issue with the steps to reproduce it, the result you expected, and what happened instead. Include the Rust version, operating system, storage backend, and deployment method. A small sample file or a redacted log can help.

**Found a security issue?** Follow the [private reporting instructions](SECURITY.md) before posting anything publicly.

## Propose a change

Small fixes and documentation edits can go straight to a pull request. For larger changes, open an issue first. Explain what someone is trying to do and where the current bot gets in their way.

This project focuses on turning Telegram uploads into direct download links. Improvements to transfer reliability, storage compatibility, accessibility, and setup are welcome. Torrent mirroring and download-count restrictions fall outside the current scope.

## Set up a development copy

1. Fork [rust-telegram-file-to-link-bot](https://github.com/BigDaddyAman/rust-telegram-file-to-link-bot), clone your fork, and create a branch for the change.
2. Follow [Run locally](README.md#run-locally) from the directory containing `Cargo.toml`.
3. Use a separate Telegram bot, database, Redis instance, and storage location. The cleanup worker can delete expired files as soon as the app starts.
4. Set `ALLOWED_USER_IDS` to your own Telegram ID while developing. Send `/start` and upload a small file to confirm your setup.

## Where to make changes

| Path | Responsibility |
| --- | --- |
| [src/bot/](src/bot/) | Telegram commands, upload handling, and link delivery |
| [src/api/](src/api/) | HTTP downloads, byte ranges, and error responses |
| [src/app/](src/app/) | Storage, upload recovery, cleanup, and client IP handling |
| [src/cache/](src/cache/) | Redis rate limits, download tracking, and expiration markers |
| [src/db/](src/db/) | PostgreSQL schema and storage checks |
| [src/config.rs](src/config.rs) | Environment variables and startup validation |
| [templates/](templates/) and [static/](static/) | Download status pages and styles |

The binary embeds the HTML and CSS at build time. Rebuild after editing them. When adding assets, check that the Docker build includes them.

## Check your changes

Run these commands from the Rust project root.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Add a regression test for a bug when practical. For changes that need Telegram or storage, describe the manual checks you ran. Pick the ones that cover your change.

- **Uploads:** Send a file with spaces or Unicode in its name. Download it and compare the name and contents with the original.
- **Expiration:** Send `/mode ttl 1`, then upload a small file. Check that the link stops working after one minute and the worker removes the stored file. Send `/mode reset` afterward.
- **Downloads:** Request a byte range and check for `206 Partial Content`. Try an invalid range and check for `416`.
- **Storage:** Check that existing links still work after a restart. For S3 changes, name the provider and URL style you used.

## Open a pull request

Keep the change focused. Describe the user-visible effect, how you checked it, and any steps existing deployments need to take. If you changed configuration, update [`.env.example`](.env.example) and the [README](README.md) together.

Remove real credentials, personal information, and working download links from examples and screenshots. Include `Cargo.lock` when a dependency change updates it.

By submitting a contribution, you agree to license it under the project’s [Apache License 2.0](LICENSE). Keep the original [attribution notice](NOTICE) with the project.
