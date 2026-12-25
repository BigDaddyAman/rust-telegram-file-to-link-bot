use anyhow::{Context, Result, bail, ensure};
use ipnet::IpNet;
use std::{collections::HashSet, env, path::PathBuf};

pub const MIB: u64 = 1024 * 1024;

pub struct Config {
    pub api_id: i32,
    pub api_hash: String,
    pub bot_token: String,
    pub bot_id: i64,
    pub base_url: String,
    pub database_url: String,
    pub redis_url: String,
    pub port: u16,
    pub rate_limit: u64,
    pub window: u64,
    pub allowed: Option<HashSet<i64>>,
    pub max_mb: Option<u64>,
    pub transfers: usize,
    pub capacity: usize,
    pub transfers_per_user: usize,
    pub pending_per_user: usize,
    pub reserve: u64,
    pub uploads: PathBuf,
    pub bucket: Option<String>,
    pub endpoint: Option<String>,
    pub force_path_style: bool,
    pub presign_downloads: bool,
    pub region: String,
    pub railway: bool,
    pub trusted_proxies: Vec<IpNet>,
    pub shutdown_grace: std::time::Duration,
}

fn optional(key: &str) -> Option<String> {
    env::var(key).ok().filter(|s| !s.is_empty())
}

fn required(key: &str) -> Result<String> {
    optional(key).with_context(|| format!("{key} is required"))
}

fn number(key: &str, default: u64) -> Result<u64> {
    match env::var(key) {
        Ok(value) => value
            .trim()
            .parse()
            .with_context(|| format!("{key} must be a non-negative integer")),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(e) => Err(e.into()),
    }
}

fn auto_path_style(endpoint: Option<&str>, bucket: Option<&str>) -> bool {
    let Some(endpoint) = endpoint else {
        return false;
    };
    if bucket.is_some_and(|name| name.contains('.')) {
        return true;
    }
    let Ok(uri) = endpoint.parse::<axum::http::Uri>() else {
        return true;
    };
    let Some(host) = uri.host() else {
        return true;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let aws = (host.starts_with("s3.") || host.starts_with("s3-"))
        && (host.ends_with(".amazonaws.com") || host.ends_with(".amazonaws.com.cn"));
    let use_virtual_hosting = aws
        || host.ends_with(".storageapi.dev")
        || host.ends_with(".r2.cloudflarestorage.com")
        || host.ends_with(".digitaloceanspaces.com");
    !use_virtual_hosting
}

impl Config {
    pub fn load() -> Result<Self> {
        let cwd = env::current_dir()?;
        let mut uploads = cwd.join("uploads");
        match dotenvy::dotenv() {
            Ok(path) => {
                if let Some(root) = path.parent()
                    && cwd.parent() == Some(root)
                    && root.join("config.py").is_file()
                    && root.join("bot/bot.py").is_file()
                {
                    uploads = root.join("uploads");
                }
            }
            Err(e) if e.not_found() => {}
            Err(e) => return Err(e.into()),
        }
        std::fs::create_dir_all(&uploads)?;
        let uploads = uploads.canonicalize()?;
        #[cfg(windows)]
        let uploads = {
            let path = uploads.to_string_lossy();
            if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
                PathBuf::from(format!(r"\\{rest}"))
            } else {
                PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(&path))
            }
        };
        let port: u16 = optional("PORT")
            .unwrap_or_else(|| "8000".into())
            .parse()
            .context("Invalid PORT")?;
        let railway = optional("RAILWAY_ENVIRONMENT_ID").is_some();
        let mut trusted_proxies = Vec::new();
        if let Some(list) = optional("TRUSTED_PROXIES") {
            for entry in list.split(',').map(str::trim) {
                let net = if entry.contains('/') {
                    entry
                        .parse::<IpNet>()
                        .context("Invalid network in TRUSTED_PROXIES")?
                } else {
                    IpNet::from(
                        entry
                            .parse::<std::net::IpAddr>()
                            .context("Invalid address in TRUSTED_PROXIES")?
                            .to_canonical(),
                    )
                };
                ensure!(
                    net.prefix_len() > 0,
                    "TRUSTED_PROXIES cannot trust every address"
                );
                trusted_proxies.push(net);
            }
        }
        let grace = number("SHUTDOWN_GRACE_SECONDS", 60)?;
        ensure!(grace > 0, "SHUTDOWN_GRACE_SECONDS must be positive");
        let url = match optional("BASE_URL").or_else(|| optional("RAILWAY_PUBLIC_DOMAIN")) {
            Some(url) => url.trim().to_owned(),
            None if railway => bail!("Set BASE_URL or add a public Railway domain"),
            None => format!("http://localhost:{port}"),
        };
        let url = if url.starts_with("http://") || url.starts_with("https://") {
            url
        } else {
            format!("https://{url}")
        };
        let uri = url.parse::<axum::http::Uri>().context("Invalid BASE_URL")?;
        ensure!(
            uri.host().is_some_and(|host| !host.is_empty())
                && uri.query().is_none()
                && !url.contains(['#', '@'])
                && !url
                    .split_once("://")
                    .is_some_and(|(_, rest)| rest.contains("://")),
            "BASE_URL must be an HTTP or HTTPS URL without credentials, query or fragment"
        );
        let bucket = match optional("STORAGE_BACKEND").as_deref() {
            None | Some("local") => None,
            Some("s3") => Some(required("AWS_S3_BUCKET_NAME")?),
            _ => bail!("STORAGE_BACKEND must be local or s3"),
        };
        let endpoint = optional("AWS_ENDPOINT_URL");
        let presign_downloads = match optional("DOWNLOAD_MODE").as_deref() {
            None | Some("presigned") => bucket.is_some(),
            Some("proxy") => false,
            _ => bail!("DOWNLOAD_MODE must be presigned or proxy"),
        };
        let force_path_style = match optional("AWS_S3_ADDRESSING_STYLE").as_deref() {
            None | Some("auto") => auto_path_style(endpoint.as_deref(), bucket.as_deref()),
            Some("path") => true,
            Some("virtual") => false,
            _ => bail!("AWS_S3_ADDRESSING_STYLE must be auto, path or virtual"),
        };
        let transfers = number("MAX_CONCURRENT_TRANSFERS", 3)?;
        let transfers_per_user = number("MAX_CONCURRENT_UPLOADS_PER_USER", 1)?;
        let pending_per_user = number("MAX_PENDING_UPLOADS_PER_USER", 3)?;
        ensure!(
            transfers_per_user > 0,
            "MAX_CONCURRENT_UPLOADS_PER_USER must be positive"
        );
        let window = number("GLOBAL_RATE_LIMIT_WINDOW", 10)?;
        ensure!(
            transfers > 0 && window > 0,
            "Transfer count and rate limit window must be positive"
        );
        let capacity = transfers
            .checked_add(number("MAX_PENDING_UPLOADS", 6)?)
            .context("Queue capacity overflow")?;
        ensure!(capacity <= (usize::MAX - 16) as u64, "Queue too large");
        let max_mb = env::var("MAX_FILE_MB")
            .ok()
            .map(|s| s.trim().parse::<u64>())
            .transpose()
            .context("Invalid MAX_FILE_MB")?;
        ensure!(max_mb != Some(0), "MAX_FILE_MB must be positive or unset");
        let allowed = optional("ALLOWED_USER_IDS")
            .map(|s| {
                s.split(',')
                    .map(|id| id.trim().parse())
                    .collect::<Result<HashSet<i64>, _>>()
            })
            .transpose()
            .context("Invalid ALLOWED_USER_IDS")?;
        let bot_token = required("BOT_TOKEN")?;
        let bot_id = bot_token
            .split_once(':')
            .and_then(|(id, _)| id.parse::<i64>().ok())
            .filter(|id| *id > 0)
            .context("Invalid BOT_TOKEN format")?;
        Ok(Self {
            api_id: required("API_ID")?
                .trim()
                .parse()
                .context("Invalid API_ID")?,
            api_hash: required("API_HASH")?,
            bot_token,
            bot_id,
            database_url: required("DATABASE_URL")?,
            redis_url: required("REDIS_URL")?,
            base_url: url.trim_end_matches('/').to_owned(),
            port,
            rate_limit: number("GLOBAL_RATE_LIMIT_REQUESTS", 60)?,
            window,
            allowed,
            max_mb,
            transfers: transfers as usize,
            capacity: capacity as usize,
            transfers_per_user: transfers_per_user.min(transfers) as usize,
            pending_per_user: pending_per_user.min(capacity - transfers) as usize,
            reserve: number("MIN_FREE_DISK_MB", 128)?
                .checked_mul(MIB)
                .context("Disk reserve overflow")?,
            uploads,
            bucket,
            endpoint,
            force_path_style,
            presign_downloads,
            region: optional("AWS_DEFAULT_REGION").unwrap_or_else(|| "auto".into()),
            railway,
            trusted_proxies,
            shutdown_grace: std::time::Duration::from_secs(grace),
        })
    }

    pub fn backend(&self) -> &'static str {
        if self.bucket.is_some() { "s3" } else { "local" }
    }
}
