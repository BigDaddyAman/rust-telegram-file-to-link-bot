![License](https://img.shields.io/badge/license-Apache%202.0-blue.svg)
![Rust](https://img.shields.io/badge/Rust-edition%202024-934525)
![Telegram](https://img.shields.io/badge/Telegram-MTProto-168ACD)
![Docker](https://img.shields.io/badge/Docker-supported-2468CE)

# Telegram File Link Bot (Rust port)

This is a **Rust port of the [original Python Telegram File Link Bot](https://github.com/BigDaddyAman/telegram-file-to-link-bot)**. It works the same way in Telegram. Send the bot a file in a private chat and it replies with a direct download link anyone can open in a browser.

The port keeps the same `/start` and `/mode` commands, link expiration, automatic cleanup, rate limiting, and choice of local or S3-compatible storage.

The bot, HTTP server, and cleanup worker run in one Rust binary. You still need PostgreSQL and Redis. **Python is no longer required, and the admin dashboard is only available in the Python version.**

[![Deploy on Railway](https://railway.com/button.svg)](https://railway.com/deploy/rust-telegram-file-to-link?referralCode=nIQTyp&utm_medium=integration&utm_source=template&utm_campaign=generic)

The Railway template stores uploads in a **private Railway Bucket by default**. You can [switch to Cloudflare R2, Amazon S3, another S3-compatible provider, or local storage](#switch-storage) at any time. Existing files stay in their original location.

[Run locally](#run-locally) · [Docker and VPS](#docker-and-vps) · [Switch from Python](#switch-from-python)

## How it works

1. Open the bot and send `/start`.
2. To make your next links last two hours, send `/mode ttl 2h`. By default, links never expire.
3. Send a document, photo, video, animation, audio file, voice message, or video note. Send photos as documents to keep their original quality.

The bot shows file sizes in B, KB, MB or GB. A small text file might show `246 B`. Upload limits still use MiB.

Here’s what you’ll see if you share a project report for two hours.

> ✅ **Your file is ready!**
>
> 📄 **Project-Report.pdf**\
> 📦 2.45 MB\
> ⏳ **Expires in** 2 hours
>
> 🔗 **Download link**  
> `https://files.example.com/file/0123456789abcdef0123456789abcdef`
>
> *Anyone with the link can download this file.*

**Share links carefully.** The Telegram allowlist controls who can upload and use bot commands. It doesn't restrict who can open a link.

## Railway setup

Click **Deploy on Railway** above and enter your `API_ID`, `API_HASH`, and `BOT_TOKEN`. The template connects the bot to PostgreSQL, Redis, and a private Railway Bucket.

The bot sends each browser a short-lived download URL so the bucket serves the file directly. You can skip the persistent volume on the bot service. Leave enough temporary disk space for each active upload.

### Why Railway?

We recommend Railway if you want to share download links without buying a domain or managing a VPS.

- **Free HTTPS certificates.** Railway [issues and renews certificates automatically](https://docs.railway.com/networking/public-networking), so you can skip the reverse proxy setup.
- **A public address for your files.** Generate a Railway domain and the bot uses it for download links automatically. You can also bring your own domain.
- **PostgreSQL and Redis in one project.** Link both services to the bot with variable references so you don’t have to copy database passwords.
- **Persistent storage.** Files in the bucket survive bot redeployments.
- **Automatic updates from GitHub.** Push to your [connected branch](https://docs.railway.com/deployments/github-autodeploys) and Railway builds and deploys the new version.

With S3 or R2, new downloads go directly from the bucket to the browser by default. Uploads to the bucket and proxied downloads still use the bot’s outbound bandwidth. Check [Railway’s pricing](https://docs.railway.com/pricing/plans) when planning for large files.

### Deploy from GitHub

1. Connect [rust-telegram-file-to-link-bot](https://github.com/BigDaddyAman/rust-telegram-file-to-link-bot) or your fork to Railway. Use the repository root as the service root. It contains [Cargo.toml](Cargo.toml) and the [Dockerfile](Dockerfile).
2. Add PostgreSQL, Redis, and a [Railway Bucket](https://docs.railway.com/storage-buckets) named `Bucket` to the project. Skip the bucket if you already have an S3 provider.
3. Add `API_ID`, `API_HASH`, and `BOT_TOKEN` to the bot service. See [Telegram credentials](#telegram-credentials).
4. Add the variables below to the bot service. Match the names in the [variable references](https://docs.railway.com/variables) to your project’s services and bucket.
5. Generate a public domain for the bot. Leave `BASE_URL` unset to use Railway’s public domain, or set it to your custom HTTPS address. Let Railway supply `PORT`.
6. Set the bot service’s healthcheck path to `/ready` and deploy.

> **Avoid rapid redeploys.** The bot signs in to Telegram each time it starts. Repeated sign-ins can trigger Telegram’s flood limits. Group configuration changes into one deployment. If the logs show [`FLOOD_WAIT_X`](https://core.telegram.org/api/errors), wait the indicated number of seconds before trying again.

```env
DATABASE_URL=${{Postgres.DATABASE_URL}}
REDIS_URL=${{Redis.REDIS_URL}}
STORAGE_BACKEND=s3
DOWNLOAD_MODE=presigned
AWS_S3_BUCKET_NAME=${{Bucket.BUCKET}}
AWS_ENDPOINT_URL=${{Bucket.ENDPOINT}}
AWS_DEFAULT_REGION=${{Bucket.REGION}}
AWS_ACCESS_KEY_ID=${{Bucket.ACCESS_KEY_ID}}
AWS_SECRET_ACCESS_KEY=${{Bucket.SECRET_ACCESS_KEY}}
AWS_S3_ADDRESSING_STYLE=auto
MAX_CONCURRENT_TRANSFERS=1
MAX_CONCURRENT_UPLOADS_PER_USER=1
MAX_PENDING_UPLOADS_PER_USER=3
SHUTDOWN_GRACE_SECONDS=60
RAILWAY_DEPLOYMENT_DRAINING_SECONDS=70
```

The bot recognizes Railway’s bucket endpoint automatically. If an older bucket’s **Credentials** tab specifies path-style URLs, set `AWS_S3_ADDRESSING_STYLE=path`. The [draining time](https://docs.railway.com/deployments/deployment-teardown) gives active transfers 10 seconds of extra time beyond the bot’s shutdown window.

### Health checks

| Path | What it checks |
| --- | --- |
| `/health` | The HTTP server is responding. Returns `200` with `{"status":"ok"}`. |
| `/ready` | The bot is accepting work, the Telegram session is connected, and PostgreSQL and Redis respond. Returns `200` with `{"status":"ready"}` or `503` with `{"status":"not_ready"}`. |

Docker and the recommended Railway configuration use `/ready`. The bot checks Telegram in the background once a minute and marks the session unavailable during reconnects. PostgreSQL and Redis share a two-second timeout and a three-second result cache. To verify storage permissions, send a small file to the bot and open its link.

## Configuration

For local development, copy [`.env.example`](.env.example) to `.env` in the Rust project root. On a hosting platform, set the same variables in the service settings. Values supplied by the host take precedence over `.env`.

### Telegram credentials

| Variable | Where to get it |
| --- | --- |
| `API_ID` | Numeric app ID from [Telegram API development tools](https://my.telegram.org/apps) |
| `API_HASH` | API hash for the same Telegram application |
| `BOT_TOKEN` | Token issued by [@BotFather](https://t.me/BotFather) |
| `ALLOWED_USER_IDS` | Optional comma-separated Telegram user IDs, such as `123456789,987654321`. Leave blank to allow everyone. |

Keep your token, API hash, and connection strings out of Git. Set your own Telegram user ID before sharing the bot if you want to keep uploads private.

### PostgreSQL and Redis

Create a database and give the bot permission to create and update tables. The bot initializes its [schema](src/db/schema.sql) at startup. PostgreSQL stores file records, download totals, and expiration preferences. Redis tracks rate limits, repeat downloads, and recently expired links.

```env
DATABASE_URL=postgresql://user:password@localhost:5432/filelink
REDIS_URL=redis://localhost:6379/0
```

Replace the example credentials and hostnames with addresses the bot can reach.

### Public URL

| Environment | `BASE_URL` |
| --- | --- |
| Local development | Leave blank for `http://localhost:8000` with the default port. |
| Railway | Leave blank to use `RAILWAY_PUBLIC_DOMAIN`. |
| VPS or custom domain | Set the public address, such as `https://files.example.com`. |

A localhost link only works on the machine running the bot. To open a link on your phone, use an address your phone can reach.

## Storage

The Railway template sets `STORAGE_BACKEND=s3`. For local development, [`.env.example`](.env.example) defaults to `STORAGE_BACKEND=local`.

### Switch storage

Change the bot service’s variables and redeploy. Keep the same PostgreSQL database and public domain. Each deployment uses one storage location for new uploads, downloads, and cleanup.

- **Railway Bucket** — Set `STORAGE_BACKEND=s3` and use the [Railway bucket references](#deploy-from-github).
- **Cloudflare R2 or another S3 provider** — Set `STORAGE_BACKEND=s3` and replace all five bucket references with your provider’s values. Leave `AWS_S3_ADDRESSING_STYLE=auto` unless your provider requires an override. For Amazon S3, remove `AWS_ENDPOINT_URL`. See the [R2 example](#cloudflare-r2-example) and [provider table](#choose-your-provider).
- **Local disk** — Set `STORAGE_BACKEND=local`. For persistent files on Railway or Docker, mount a volume at `/app/uploads`. You can remove the AWS variables.

**Existing files stay in their original location.** Links to disconnected storage show a file offline page. Restore the original endpoint and bucket, or remount the original local volume at the same path, to use unexpired links again. Expiration timers keep running. Cleanup and pending deliveries for that location resume when it reconnects.

After switching, upload a small file and open its link. Keep the old bucket or volume while you need its files. Delete an unused Railway Bucket only after confirming it is empty and no services reference it.

### Local files

```env
STORAGE_BACKEND=local
```

The default storage directory is `uploads/` under the working directory. In Docker, mount a volume at `/app/uploads` so files survive container replacement. The bot runs as UID and GID `10001` inside the container. Existing files must be readable by that user.

### S3-compatible storage

The bot uses the Amazon S3 API. You can point it at a hosted bucket or run your own storage server with MinIO.

Create a **private bucket** and give the bot permission to upload, read, and delete objects. The link you share stays on your bot’s domain. You only need to choose a storage backend to get the default download behavior.

| Configuration | How downloads work |
| --- | --- |
| `STORAGE_BACKEND=local` | The bot streams the file from disk. |
| `STORAGE_BACKEND=s3` | The bot checks the link, confirms the object exists, and redirects the browser to a presigned S3 URL. |
| `STORAGE_BACKEND=s3` and `DOWNLOAD_MODE=proxy` | The bot streams the file from the bucket. Use this if only the bot can reach the storage endpoint or your provider does not support signed response headers. |

Leave `DOWNLOAD_MODE` unset for automatic selection. You can also set it to `presigned` explicitly. Local files always use the bot’s HTTP server.

Signed URLs work for up to five minutes, capped by the time left on the file. A link set to never expire still gets a fresh temporary URL each time someone opens it. **Share the bot link**, so recipients can reopen it if the temporary URL expires during a pause.

#### Choose your provider

Use the S3 API endpoint for your bucket’s region. Enter the bucket name separately in `AWS_S3_BUCKET_NAME`. The URLs below are examples.

| Provider | `AWS_ENDPOINT_URL` | `AWS_DEFAULT_REGION` |
| --- | --- | --- |
| Amazon S3 | Leave blank | Your bucket’s region, e.g. `us-east-1` |
| [Cloudflare R2](https://developers.cloudflare.com/r2/api/tokens/) | `https://<ACCOUNT_ID>.r2.cloudflarestorage.com` | `auto` |
| [MinIO](https://docs.min.io/aistor/reference/aistor-server/http-endpoints/) | `https://minio.example.com:9000` | Your server’s region, e.g. `us-east-1` |
| [Backblaze B2](https://www.backblaze.com/docs/cloud-storage-s3-compatible-api) | `https://s3.us-west-004.backblazeb2.com` | `us-west-004` |
| [DigitalOcean Spaces](https://docs.digitalocean.com/products/spaces/reference/aws-sdks/) | `https://nyc3.digitaloceanspaces.com` | `us-east-1` (SDK region) |
| [Wasabi](https://docs.wasabi.com/docs/what-are-the-service-urls-for-wasabi-s-different-storage-regions) | `https://s3.us-east-2.wasabisys.com` | `us-east-2` |

For MinIO, use the S3 API port (usually `9000`). The web console has a separate address. For Backblaze B2, use the application key ID as `AWS_ACCESS_KEY_ID` and the application key as `AWS_SECRET_ACCESS_KEY`.

#### Cloudflare R2 example

Choose **Object Read & Write** for the bot’s bucket and copy the S3 client credentials from Cloudflare.

```env
STORAGE_BACKEND=s3
AWS_ENDPOINT_URL=https://<ACCOUNT_ID>.r2.cloudflarestorage.com
AWS_S3_ADDRESSING_STYLE=auto
AWS_S3_BUCKET_NAME=your-bucket-name
AWS_DEFAULT_REGION=auto
AWS_ACCESS_KEY_ID=your-access-key-id
AWS_SECRET_ACCESS_KEY=your-secret-access-key
```

#### Other S3 providers

Leave `AWS_S3_ADDRESSING_STYLE` unset or choose `auto`. At startup the bot selects a URL style from the endpoint hostname.

| Endpoint | Automatic choice |
| --- | --- |
| Railway Buckets, Cloudflare R2, DigitalOcean Spaces, standard Amazon S3 endpoints | Virtual-hosted for DNS-compatible bucket names |
| MinIO, Backblaze B2, Wasabi, and unrecognized custom hosts | Path-style |
| Amazon S3 with no endpoint configured | AWS SDK default |

Custom endpoints use path-style URLs for bucket names containing dots to avoid wildcard certificate mismatches. For a custom domain or an older bucket, you can override the automatic choice.

| Setting | URL format |
| --- | --- |
| `path` | `https://endpoint/bucket/key` |
| `virtual` | `https://bucket.endpoint/key` for DNS-compatible buckets |

For [Railway Buckets](https://docs.railway.com/storage-buckets), check the **Credentials** tab and select `virtual` or `path` to match the bucket. Keep the bucket name out of `AWS_ENDPOINT_URL` in both cases.

Files below 64 MiB use a single upload. Files of 64 MiB or more use 16 MiB parts. Allow multipart creation, part uploads, completion, and abort in addition to reading and deleting objects. The bot records the multipart ID in PostgreSQL for cleanup after an interruption. Configure your bucket to discard abandoned multipart uploads as a fallback. Resuming downloads requires byte-range support.

#### How files are organized

New S3 objects use `u-<random_folder>/<random_key>`. PostgreSQL keeps the folder mapping for each bot and user. Recipients can see the bucket address and object path in a signed URL, so the folder name hides the Telegram user ID.

Existing links keep working without moving files. The bot proxies older paths containing Telegram user IDs. Random 32-character hexadecimal keys at the bucket root also support signed downloads.

## Upload limits

By default, each Telegram user can have **one active upload and three waiting**. If all transfer slots are busy, a sender can queue up to three files. The bot asks them to resend any extra files later.

Each bot instance also enforces global limits. The local example allows three active transfers and six waiting uploads across all users. The Railway example uses one active transfer to reduce temporary disk usage. When a slot opens, the oldest waiting upload whose sender has capacity starts next.

For files over 10 MiB, Grammers uses four workers to download chunks from Telegram in parallel. A temporary Telegram timeout retries the affected chunk up to three times. If the parallel transfer still fails, the bot restarts the download sequentially from the beginning. Smaller files use sequential downloads from the start. Each file occupies one transfer slot.

If Telegram delivers the same message twice, the bot uses a PostgreSQL receipt to prevent a second upload. Sending the file in a new message still creates a new link. Receipts store a hash of the bot, sender, and message IDs alongside the file ID. The hourly cleanup removes receipts older than a day once the corresponding file and pending upload are gone.

On Ctrl+C or SIGTERM, the bot stops accepting uploads and asks queued users to resend their files. Active transfers and pending replies have up to `SHUTDOWN_GRACE_SECONDS` (default 60) to finish. Give the container at least that long to stop. Unfinished uploads may need to be sent again. Published links awaiting delivery stay in PostgreSQL.

| Variable | Example | What it controls |
| --- | ---: | --- |
| `MAX_FILE_MB` | 4096 | Maximum file size in MiB. Omit the variable to remove the bot’s own size cap. |
| `MAX_CONCURRENT_TRANSFERS` | 3 | Number of active transfers. Minimum 1. |
| `MAX_PENDING_UPLOADS` | 6 | Number of waiting uploads. Set to 0 to disable the queue. |
| `MAX_CONCURRENT_UPLOADS_PER_USER` | 1 | Active transfers per sender, subject to the global limit. Minimum 1. |
| `MAX_PENDING_UPLOADS_PER_USER` | 3 | Waiting uploads per sender. Set to 0 to accept only files that can start immediately. |
| `MIN_FREE_DISK_MB` | 128 | Disk space in MiB to keep free when accepting a transfer. |

**Both storage backends need temporary disk space.** Three simultaneous 4 GiB files can require 12 GiB plus the reserve. On smaller servers, reduce the file size limit or the number of concurrent transfers.

[Telegram’s upload limits](https://telegram.org/blog/700-million-and-premium) still apply. Free accounts can send files up to 2 GB, and Premium accounts can send up to 4 GB.

## Link expiration and cleanup

Each user chooses how long their **new** links last. Changing the setting leaves existing links alone.

| Command | Result |
| --- | --- |
| `/start` | Show upload instructions |
| `/recover` | Retry delivery of your pending links without uploading the files again |
| `/mode` | Show your current expiration setting |
| `/mode ttl 30` | Expire after 30 minutes |
| `/mode ttl 2h` | Expire after 2 hours |
| `/mode ttl 1d` | Expire after 1 day |
| `/mode ttl 0` or `/mode reset` | Turn off expiration |

The longest timed setting is 30 days. The timer starts when the bot publishes the file. There is no per-file download count limit.

### Missed links

If Telegram disconnects, the bot retries the connection while the HTTP server keeps serving published files. The bot saves pending replies in PostgreSQL alongside each new file. It tries delivery up to eight times and respects Telegram’s wait times. Send `/recover` to restart retries for your pending links. This command cannot restore expired files, completed replies, or uploads that never finished.

The pending record includes the bot ID, your Telegram user ID, and the upload status message ID when available. Successful delivery or deletion of the file record clears it. If Telegram accepts a message but the connection drops before confirmation, you may receive the link twice.

Once a link expires, the server refuses new downloads. By default, the cleanup worker checks every 30 seconds, deletes expired files from disk or the bucket, then removes their database rows. Failed deletions are retried. An hourly recovery pass looks for unfinished uploads older than 24 hours.

After cleanup, Redis keeps an expiration marker for up to 24 hours so visitors can still see why the link stopped working. Once the marker is gone, the same URL shows the file unavailable page.

## Downloads and rate limits

`GET /file/{file_id}` streams the file or redirects to storage. Download clients should follow redirects. For example, use `curl -L` to follow the link. For signed downloads, the browser sends byte-range requests directly to the bucket. The bot counts redirects issued or proxied responses streamed, once per IP address and file per hour. It cannot confirm that a browser finished downloading from S3.

```env
GLOBAL_RATE_LIMIT_REQUESTS=60
GLOBAL_RATE_LIMIT_WINDOW=10
```

These settings allow 60 requests to the bot’s download route per IP in a 10-second window. Direct requests to an issued S3 URL bypass this limit. Use `DOWNLOAD_MODE=proxy` to check every request at the bot. Set `GLOBAL_RATE_LIMIT_REQUESTS=0` to disable the limit.

| HTTP status | Meaning |
| --- | --- |
| `200` / `206` | Full or partial download |
| `307` | Temporary redirect to a presigned S3 download |
| `404` | File unavailable or link unknown |
| `410` | Link expired |
| `416` | Requested byte range unavailable |
| `429` | Rate limit reached. The `Retry-After` header gives the wait in seconds. |
| `503` | The service couldn’t retrieve the file. Try again later. |

### Reverse proxies

Leave `TRUSTED_PROXIES` blank on Railway or when clients connect directly. Railway’s client IP header is used only for a private peer with the Railway edge header.

On a VPS, list the IP addresses or CIDR ranges of the proxies that connect to the bot. For example, if Nginx connects over loopback, set `TRUSTED_PROXIES=127.0.0.1,::1`. For Docker, use the proxy address seen inside the container.

An explicit list overrides Railway detection. The bot reads `X-Forwarded-For` from right to left, skipping trusted proxies. If that header is absent, it accepts a single `X-Real-IP` from a trusted peer. Configure the public-facing proxy to overwrite client-supplied forwarding headers. Only include addresses controlled by your proxies.

## Run locally

Install Rust with Cargo, a C compiler, CMake, and Perl. The [Dockerfile](Dockerfile) uses Rust 1.100.1. Start PostgreSQL and Redis, then clone the repository.

```sh
git clone https://github.com/BigDaddyAman/rust-telegram-file-to-link-bot.git
cd rust-telegram-file-to-link-bot
```

If you don't already have a `.env` file, create one from the example.

```sh
cp .env.example .env
```

In PowerShell, use `Copy-Item .env.example .env`. Fill in the Telegram credentials and connection URLs, then start the bot.

```sh
cargo run --release --locked
```

Open [localhost:8000/ready](http://localhost:8000/ready) and send `/start` in a private chat with your bot.

## Docker and VPS

Build the image from the Rust project root. The commands below use a persistent volume and bind the HTTP port to the host’s loopback interface.

Commit `Cargo.lock` with the source. Docker requires the lockfile and caches compiled dependencies in a separate layer. Source-only edits can reuse this layer without a project-specific cache ID. The builder and runtime images are pinned by digest. When updating either image, update its tag and digest together.

```sh
docker build -t rust-telegram-file-to-link-bot .
docker run -d --name filelink --restart unless-stopped --stop-timeout 70 --env-file .env -v filelink-uploads:/app/uploads -p 127.0.0.1:8000:8000 rust-telegram-file-to-link-bot
```

Inside the container, `localhost` refers to the container itself. Use reachable hostnames for PostgreSQL and Redis. If you change `PORT`, update the port mapping too.

On a VPS, point your HTTPS reverse proxy at `http://127.0.0.1:8000` and set `BASE_URL` to the public domain. The Docker image includes the HTML templates and CSS in the binary.

## Switch from Python

1. Back up PostgreSQL and the stored files. Stop the Python bot before starting Rust with the same token.
2. Reuse `API_ID`, `API_HASH`, `BOT_TOKEN`, `DATABASE_URL`, and `REDIS_URL`. Keep the same public domain for existing links.
3. For the first upgrade, keep the original absolute upload directory or S3 endpoint and bucket. The Rust bot assigns older file records to the saved storage location. If the database has no saved location, it uses the configured location for records of the same storage type.
4. Check the existing `cleanup_enabled` setting in PostgreSQL. If cleanup was paused in the Python dashboard, the Rust worker honors that setting.
5. Start the Rust bot, open an existing link, and upload a small file with a short expiry.

The bot imports an older Redis expiration preference when the user next checks `/mode` or uploads a file. You can omit the Python dashboard credentials and session settings.

## Tech stack

The [Rust crate](Cargo.toml) uses Tokio for async tasks, Grammers for Telegram MTProto, Axum for HTTP, SQLx for PostgreSQL, redis-rs for Redis, and the AWS SDK for S3-compatible storage.

## Contributing and security

See the [contributing guide](CONTRIBUTING.md) for development setup and pull request checks. To report a vulnerability, follow the [security policy](SECURITY.md).

## License

[Apache License 2.0](LICENSE). Based on [Aman’s original Python project](https://github.com/BigDaddyAman/telegram-file-to-link-bot). See [NOTICE](NOTICE) for attribution.
