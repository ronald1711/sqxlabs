
pub(super) fn query_symbol(path: &str) -> (&str, String) {
    match path.split_once('?') {
        Some((p, q)) => {
            let sym = q
                .split('&')
                .find_map(|kv| kv.strip_prefix("symbol="))
                .map(|s| s.to_string())
                .unwrap_or_default();
            (p, sym)
        }
        None => (path, String::new()),
    }
}

pub(super) fn query_param(path: &str, key: &str) -> String {
    match path.split_once('?') {
        Some((_, q)) => q
            .split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
            .map(|s| s.to_string())
            .unwrap_or_default(),
        None => String::new(),
    }
}
