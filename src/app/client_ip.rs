use crate::config::Config;
use axum::http::HeaderMap;
use std::net::IpAddr;

fn forwarded_ip(peer: IpAddr, headers: &HeaderMap, config: &Config) -> Option<IpAddr> {
    let mut current = peer;
    let values = headers.get_all("x-forwarded-for");
    let chain: Vec<_> = values.iter().collect();
    for value in chain.into_iter().rev() {
        for hop in value.to_str().ok()?.rsplit(',') {
            if !config
                .trusted_proxies
                .iter()
                .any(|network| network.contains(&current))
            {
                return Some(current);
            }
            current = hop.trim().parse::<IpAddr>().ok()?.to_canonical();
        }
    }
    Some(current)
}

pub fn client_ip(peer: IpAddr, headers: &HeaderMap, config: &Config) -> IpAddr {
    let peer = peer.to_canonical();
    if !config.trusted_proxies.is_empty() {
        if !config
            .trusted_proxies
            .iter()
            .any(|network| network.contains(&peer))
        {
            return peer;
        }
        if headers.contains_key("x-forwarded-for") {
            return forwarded_ip(peer, headers, config).unwrap_or(peer);
        }
        return real_ip(headers).unwrap_or(peer);
    }
    let private = match peer {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback() || ip.is_unicast_link_local(),
    };
    if config.railway && private && headers.get("x-railway-edge").is_some_and(|h| !h.is_empty()) {
        return real_ip(headers).unwrap_or(peer);
    }
    peer
}

fn real_ip(headers: &HeaderMap) -> Option<IpAddr> {
    let values = headers.get_all("x-real-ip");
    let mut iter = values.iter();
    let value = iter.next()?;
    if iter.next().is_some() {
        return None;
    }
    Some(
        value
            .to_str()
            .ok()?
            .trim()
            .parse::<IpAddr>()
            .ok()?
            .to_canonical(),
    )
}
