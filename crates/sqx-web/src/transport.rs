use super::*;

pub fn serve(addr: &str, store: DataStore, questdb: Option<QuestdbClient>, external_host: Option<&str>) -> std::io::Result<()> {
    let addresses:Vec<_>=addr.to_socket_addrs()?.collect();
    if addresses.is_empty() || addresses.iter().any(|a|!a.ip().is_loopback()) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,"The embedded research server only supports loopback addresses; remote authenticated serving is not implemented."));
    }
    // Opt-in host that a trusted loopback reverse proxy (Tailscale `tailscale
    // serve`) may present. It must be a bare hostname: a scheme, port or path
    // would silently weaken the exact-match gate, so those are rejected up front.
    let external_host = match external_host {
        None => None,
        Some(ext) => {
            let ext = ext.trim();
            if ext.is_empty() || ext.chars().any(|c| c == '/' || c == ':' || c.is_whitespace()) {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput,"--external-host must be a bare hostname (no scheme, port or path)"));
            }
            Some(ext.to_ascii_lowercase())
        }
    };
    // Bind before hashing this executable. Debug builds keep their debug info
    // in the binary, and reading that whole file here left the process alive
    // but not accepting connections. Research writes still resolve
    // engine_identity() and fail closed before anything is published.
    println!("SqxLabs web app: http://{addr} ({} symbols)", store.len());
    let databank = std::fs::read_to_string("data/databank.json")
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(&t).ok())
        .unwrap_or_default();
    let state = Arc::new(State { assistant_gate: std::sync::Mutex::new(()), archive: sqx_project::archive::Archive::new("data/research"), store: RwLock::new(store), databank: RwLock::new(databank), questdb, external_host });
    let listener = TcpListener::bind(addresses.as_slice())?;
    let connections=Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for stream in listener.incoming() {
        match stream {
            Ok(mut s) => {
                use std::sync::atomic::Ordering;
                if connections.fetch_update(Ordering::SeqCst,Ordering::SeqCst,|n|(n<16).then_some(n+1)).is_err(){
                    s.set_write_timeout(Some(std::time::Duration::from_secs(1)))?;
                    let _=http_response(&mut s,"503 Service Unavailable","text/plain","Concurrent request limit reached");
                    continue;
                }
                let permit=ConnectionPermit(Arc::clone(&connections));
                let st = Arc::clone(&state);
                std::thread::spawn(move || {
                    let _permit=permit;
                    let _ = handle(s, &st);
                });
            }
            Err(e) => eprintln!("accept error: {e}"),
        }
    }
    Ok(())
}


impl Drop for ConnectionPermit {
    fn drop(&mut self){self.0.fetch_sub(1,std::sync::atomic::Ordering::SeqCst);}
}

pub(super) const MAX_HTTP_BODY:usize=100*1024*1024;
pub(super) const MAX_HTTP_HEADERS:usize=16*1024;

pub(super) fn http_response(stream:&mut TcpStream,status:&str,ctype:&str,payload:&str)->std::io::Result<()> {
    write!(stream,"HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\n\r\n{payload}",payload.len())?;
    stream.flush()
}
