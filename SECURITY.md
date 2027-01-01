# Security policy

## Report a vulnerability privately

On GitHub, open the [Security tab](https://github.com/BigDaddyAman/rust-telegram-file-to-link-bot/security) and select **Report a vulnerability**. See [GitHub’s private reporting guide](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/report-privately) if you need help finding the form.

If the button is missing, open a public issue asking for a private security contact. Leave out the vulnerability details until you have a private channel.

Please include the following in your private report.

- The affected release or commit and how you deployed it.
- Whether you used local storage or an S3-compatible bucket, and whether a proxy sits in front of the bot.
- Steps to reproduce the problem with a small file you own.
- What you expected, what happened, and who could be affected.

Remove bot tokens, API hashes, database URLs, storage keys, Telegram user IDs, and live download links from logs and screenshots. If you exposed a credential, revoke or rotate it with the provider.

Use a deployment you control. If you encounter someone else’s data, stop and report what you observed without downloading or sharing the file.

## Supported versions

Security fixes target the latest Rust code on the default branch. If you found a problem in an older release, include its version in your report. For the Python bot, see the `SECURITY` file in the [original project](https://github.com/BigDaddyAman/telegram-file-to-link-bot).

## How access works

| Setting or action | What it protects |
| --- | --- |
| `ALLOWED_USER_IDS` | Controls who can upload files and use Telegram commands. An empty value opens the bot to everyone. |
| Download link | Anyone with the full URL can download the file. Treat the URL as private when sharing sensitive files. |
| Link expiration | Blocks new downloads once the link expires. A transfer already in progress can finish. Changing `/mode` only affects future uploads. |
| Storage cleanup | Removes expired files separately from the download check. If deletion fails, the worker retries while the link stays expired. |
| Rate limit | Limits requests to the bot by IP. Direct requests to an issued S3 URL bypass this limit. People behind the same proxy may share a limit. |

For S3, the bot issues temporary download URLs by default. Anyone with a signed URL can reuse it until it expires, for up to five minutes or the file’s remaining lifetime. Changing a bot setting does not revoke an issued URL. Keep signed URLs out of logs and screenshots. Use a browser-accessible HTTPS storage endpoint or set `DOWNLOAD_MODE=proxy` to keep downloads on the bot’s domain.

The redirect reveals the storage host, object key, and download filename. Files from the same user share an opaque folder name, so recipients can associate those paths. The bot keeps older numeric user folders behind the proxy.

Please report cases where someone can bypass these controls, read an unrelated file, or cause the bot to delete a file outside its storage location.

## Browser protections

The bot blocks framing and MIME sniffing and sends `Referrer-Policy: no-referrer`. Status pages load their stylesheet from the bot’s own domain and run no scripts. The browser permissions policy disables camera, microphone, location and payment access.

Downloads and status pages use `Cache-Control: private, no-store`. When the bot redirects a browser to a presigned URL, the storage provider serves the file and controls the final response headers.

## Before opening the bot to users

- Set a public HTTPS address and keep the bucket private. Give the bot access only to its own bucket or upload directory.
- Keep PostgreSQL and Redis on a trusted network. Use a dedicated database account for the bot.
- Keep secrets in the hosting platform’s variables or an untracked `.env` file. Share [`.env.example`](.env.example) when discussing configuration.
- Check whether your proxy or monitoring service records full download URLs. Redact the file ID before sharing logs.
- Set upload and concurrency limits that fit your disk capacity. Even S3 uploads need a temporary local copy.
