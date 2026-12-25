use crate::{app::state::App, db::database};
use anyhow::Result;

pub async fn get_mode(app: &App, user: i64) -> Result<i64> {
    let key = format!("mode:{user}");
    if let Some(value) = database::setting(&app.db, &key).await? {
        return Ok(value.parse()?);
    }
    let legacy: Option<String> = redis::cmd("HGET")
        .arg(&key)
        .arg("ttl")
        .query_async(&mut app.redis.clone())
        .await?;
    let Some(ttl) = legacy else {
        return Ok(0);
    };
    let current: String = sqlx::query_scalar(
        "INSERT INTO settings (key,value) VALUES ($1,$2)
         ON CONFLICT (key) DO UPDATE SET value=settings.value RETURNING value",
    )
    .bind(key)
    .bind(ttl)
    .fetch_one(&app.db)
    .await?;
    Ok(current.parse()?)
}

fn parse_ttl(value: &str) -> Option<i64> {
    let (amount, factor) = match value.as_bytes().last()? {
        b'h' | b'H' => (&value[..value.len() - 1], 3600),
        b'd' | b'D' => (&value[..value.len() - 1], 86400),
        b'm' | b'M' => (&value[..value.len() - 1], 60),
        _ => (value, 60),
    };
    if amount.is_empty() || !amount.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(
        amount
            .parse::<i64>()
            .unwrap_or(i64::MAX)
            .saturating_mul(factor),
    )
}

pub fn format_ttl(mut seconds: i64) -> String {
    if seconds == 0 {
        return "Never".into();
    }
    let mut parts = Vec::new();
    for (unit, size) in [
        ("day", 86400),
        ("hour", 3600),
        ("minute", 60),
        ("second", 1),
    ] {
        let amount = seconds / size;
        seconds %= size;
        if amount != 0 {
            let suffix = if amount == 1 { "" } else { "s" };
            parts.push(format!("{amount} {unit}{suffix}"));
        }
    }
    parts.join(" ")
}

pub async fn command(app: &App, user: i64, text: &str) -> Result<String> {
    let mut args = text.split_whitespace().skip(1);
    let key = format!("mode:{user}");
    let Some(cmd) = args.next() else {
        let ttl = get_mode(app, user).await?;
        let current = if ttl > 0 {
            format!("Your new links expire after <b>{}</b>.", format_ttl(ttl))
        } else {
            "Your new links <b>never expire</b>.".to_owned()
        };
        return Ok(format!(
            "⏳ <b>Link settings</b>

{current}

<b>Choose how long new links last</b>
<code>/mode ttl 30</code> → 30 minutes
<code>/mode ttl 2h</code> → 2 hours
<code>/mode ttl 1d</code> → 1 day
<code>/mode ttl 0</code> → No expiry

Use <code>/mode reset</code> to turn off expiry. Links you’ve already shared stay the same."
        ));
    };
    if cmd.eq_ignore_ascii_case("reset") {
        database::set_setting(&app.db, &key, "0".into()).await?;
        return Ok("✅ Settings reset. Your new links won’t expire.".into());
    }
    if !cmd.eq_ignore_ascii_case("ttl") {
        return Ok("I don’t recognize that command. Send /mode to see your options.".into());
    }
    let (Some(value), None) = (args.next(), args.next()) else {
        return Ok(
            "Pick one time. For example, send <code>/mode ttl 2h</code> for 2 hours.".into(),
        );
    };
    let Some(ttl) = parse_ttl(value) else {
        return Ok("I couldn’t read that time. Try one of these instead.

<code>/mode ttl 30</code> → 30 minutes
<code>/mode ttl 2h</code> → 2 hours
<code>/mode ttl 1d</code> → 1 day
<code>/mode ttl 0</code> → No expiry"
            .into());
    };
    if ttl > 30 * 86400 {
        return Ok(
            "Choose up to 30 days, or send <code>/mode reset</code> for links that never expire."
                .into(),
        );
    }
    database::set_setting(&app.db, &key, ttl.to_string()).await?;
    Ok(if ttl == 0 {
        "✅ Your new links won’t expire.".into()
    } else {
        format!(
            "✅ Your new links will expire after <b>{}</b>.",
            format_ttl(ttl)
        )
    })
}
