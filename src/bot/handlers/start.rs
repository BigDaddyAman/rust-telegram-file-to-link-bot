pub fn welcome(allowed: bool) -> &'static str {
    if !allowed {
        return "🔒 <b>This bot is private</b>

Ask the bot owner to give you access.";
    }

    "👋 <b>Hey! Send me a file.</b>

I’ll send you a link you can share. Anyone with the link can download the file in their browser.

Sending a photo? Send it as a document to keep the original quality.

Missing a download link? Send /recover to get any links I couldn’t deliver.

⏳ <b>How long should your links last?</b>
/mode → Check your settings
<code>/mode ttl 2h</code> → Make new links last 2 hours
<code>/mode reset</code> → Turn off expiry for new links"
}
