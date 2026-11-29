use super::*;

pub(super) fn handle(mut stream: TcpStream, state: &State) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut buf=Vec::new();let mut tmp=[0u8;4096];
    let hdr_end=loop {
        let n=stream.read(&mut tmp)?;if n==0{return Ok(());}buf.extend_from_slice(&tmp[..n]);
        if let Some(end)=buf.windows(4).position(|w|w==b"\r\n\r\n") {
            if end>MAX_HTTP_HEADERS{return http_response(&mut stream,"431 Request Header Fields Too Large","text/plain","Header limit exceeded");}
            break end;
        }
        if buf.len()>MAX_HTTP_HEADERS{return http_response(&mut stream,"431 Request Header Fields Too Large","text/plain","Header limit exceeded");}
    };
    let head=match std::str::from_utf8(&buf[..hdr_end]){Ok(s)=>s.to_owned(),Err(_)=>return http_response(&mut stream,"400 Bad Request","text/plain","Invalid headers")};
    let mut lines=head.split("\r\n");let parts:Vec<_>=lines.next().unwrap_or("").split_whitespace().collect();
    if parts.len()!=3 || parts[2]!="HTTP/1.1" || !parts[1].starts_with('/') || parts[1].starts_with("//") {
        return http_response(&mut stream,"400 Bad Request","text/plain","Invalid request line");
    }
    let (method,path)=(parts[0],parts[1]);
    let mut headers=std::collections::BTreeMap::new();
    for line in lines {
        let Some((key,value))=line.split_once(':')else{return http_response(&mut stream,"400 Bad Request","text/plain","Malformed header");};
        let key=key.to_ascii_lowercase();
        if key.trim()!=key || headers.insert(key,value.trim().to_string()).is_some(){return http_response(&mut stream,"400 Bad Request","text/plain","Duplicate or malformed headers");}
    }
    let port=stream.local_addr()?.port();
    let peer_ip=stream.peer_addr()?.ip();
    if let Some(reason)=gate_decision(
        headers.get("host").map(|s|s.as_str()).unwrap_or_default(),
        headers.get("origin").map(|s|s.as_str()),
        headers.get("sec-fetch-site").map(|s|s.as_str()),
        peer_ip,
        port,
        state.external_host.as_deref(),
    ) {
        return http_response(&mut stream,"403 Forbidden","text/plain",reason);
    }
    if headers.contains_key("transfer-encoding") {return http_response(&mut stream,"400 Bad Request","text/plain","Transfer encoding is not supported");}
    if method!="GET" && method!="POST" {return http_response(&mut stream,"405 Method Not Allowed","text/plain","Unsupported method");}
    if method=="POST" && !headers.get("content-type").is_some_and(|s|s.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json")) {
        return http_response(&mut stream,"415 Unsupported Media Type","text/plain","POST requires application/json");
    }
    let length=match headers.get("content-length"){
        Some(s)=>match s.parse::<usize>(){Ok(n)=>n,Err(_)=>return http_response(&mut stream,"400 Bad Request","text/plain","Invalid content length")},
        None if method=="POST"=>return http_response(&mut stream,"411 Length Required","text/plain","Content length required"),
        None=>0,
    };
    if length>MAX_HTTP_BODY {return http_response(&mut stream,"413 Payload Too Large","text/plain","Request exceeds 100 MB");}
    let mut body=buf[hdr_end+4..].to_vec();
    if body.len()>length{return http_response(&mut stream,"400 Bad Request","text/plain","Unexpected trailing request bytes");}
    while body.len()<length {
        let remaining=(length-body.len()).min(tmp.len());let n=stream.read(&mut tmp[..remaining])?;
        if n==0{return http_response(&mut stream,"400 Bad Request","text/plain","Incomplete request body");}body.extend_from_slice(&tmp[..n]);
    }
    let body=match std::str::from_utf8(&body){Ok(s)=>s,Err(_)=>return http_response(&mut stream,"400 Bad Request","text/plain","Invalid UTF-8 body")};
    let (status,ctype,payload)=route(method,path,body,state);
    http_response(&mut stream,status,ctype,&payload)
}
