/// Pure serving gate: decide whether one request may proceed. Returns the
/// rejection reason, or `None` to allow. Kept as a pure function so the
/// security scenarios can be asserted without binding sockets.
///
/// `host` is the raw `Host` header, `origin`/`sec_fetch_site` the raw headers,
/// `peer_ip` the TCP source address, `local_port` the loopback listen port, and
/// `external_host` the opt-in `--external-host` value (already normalized).

pub(super) fn gate_decision(
    host: &str,
    origin: Option<&str>,
    sec_fetch_site: Option<&str>,
    peer_ip: std::net::IpAddr,
    local_port: u16,
    external_host: Option<&str>,
) -> Option<&'static str> {
    // The source must always be loopback. Tailscale's `tailscale serve` proxies
    // to the local loopback port, so no listener on a real interface is ever
    // needed. This check is not optional and fails closed: a non-loopback peer
    // is rejected regardless of any other setting.
    if !peer_ip.is_loopback() {
        return Some("Remote connections are not allowed");
    }

    let host = host.to_ascii_lowercase();
    let mut allowed = vec![
        format!("localhost:{local_port}"),
        format!("127.0.0.1:{local_port}"),
        format!("[::1]:{local_port}"),
    ];
    if local_port == 80 {
        allowed.extend(["localhost".to_string(), "127.0.0.1".to_string(), "[::1]".to_string()]);
    }
    if let Some(ext) = external_host {
        // Exact match only: the configured hostname, bare or with the local
        // port. No wildcard, no prefix/suffix match.
        allowed.push(format!("{ext}:{local_port}"));
        allowed.push(ext.to_string());
    }
    if !allowed.contains(&host) {
        return Some("Unrecognized local Host");
    }

    // Cross-site protection. Browsers send `Origin` on cross-origin requests;
    // with `--external-host` the app is reachable on a real hostname for the
    // first time, so a present `Origin` must name exactly the host being served
    // (http or https). No wildcards and no different host are accepted.
    let origin_ok = match origin {
        None => true,
        Some(origin) => {
            let origin = origin.trim_end_matches('/').to_ascii_lowercase();
            origin == format!("http://{host}") || origin == format!("https://{host}")
        }
    };
    if !origin_ok || sec_fetch_site.is_some_and(|site| site == "cross-site") {
        return Some("Cross-origin requests are not allowed");
    }

    None
}
