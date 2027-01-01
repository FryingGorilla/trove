//! The only way out of the workspace: a web proxy in Trove that connects to
//! public addresses, and to nothing at home.
use std::io::{Error, Result};
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::Line;
use crate::ai::public_addresses;

/// The request up to its empty line. What comes after stays to be read.
async fn head(line: &mut Line) -> Result<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 32 << 10 {
            return Err(Error::other("the request is too long"));
        }
        head.push(line.read_u8().await?);
    }
    String::from_utf8(head).map_err(Error::other)
}

async fn connect(addresses: &[SocketAddr]) -> Result<TcpStream> {
    let mut problem = Error::other("no address");
    for address in addresses {
        match timeout(Duration::from_secs(8), TcpStream::connect(address)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(e)) => problem = e,
            Err(e) => problem = e.into(),
        }
    }
    Err(problem)
}

/// Where a request wants to go, and what is sent there first.
fn wanted(head: &str) -> std::result::Result<(String, u16, Option<String>), &'static str> {
    let (first, rest) = head.split_once("\r\n").ok_or("no request")?;
    let mut words = first.split(' ');
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    if method == "CONNECT" {
        let (host, port) = target.rsplit_once(':').ok_or("no port")?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        return Ok((host.into(), port.parse().map_err(|_| "no port")?, None));
    }
    let url = reqwest::Url::parse(target).map_err(|_| "not an address")?;
    if url.scheme() != "http" {
        return Err("only http and https");
    }
    let host = url.host_str().ok_or("no host")?.to_string();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let mut path = url.path().to_string();
    if let Some(query) = url.query() {
        path = format!("{path}?{query}");
    }
    // One request for each connection, so that each is checked.
    let kept = rest.split("\r\n").filter(|l| {
        let name = l.split(':').next().unwrap_or_default().to_lowercase();
        !l.is_empty()
            && !["connection", "proxy-connection", "proxy-authorization"].contains(&&*name)
    });
    let mut sent = format!("{method} {path} HTTP/1.1\r\n");
    for line in kept {
        sent.push_str(line);
        sent.push_str("\r\n");
    }
    sent.push_str("Connection: close\r\n\r\n");
    Ok((host.into(), url.port().unwrap_or(80), Some(sent)))
}

async fn refuse(line: &mut Line, why: &str) -> Result<()> {
    let text = format!("Trove's workspace: {why}\n");
    let answer = format!(
        "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{text}",
        text.len()
    );
    line.write_all(answer.as_bytes()).await
}

/// Serves one connection. `went` is told each site that it reaches.
pub async fn serve(line: &mut Line, went: impl Fn(&str)) -> Result<()> {
    let head = timeout(Duration::from_secs(30), head(line)).await??;
    let (host, port, first) = match wanted(&head) {
        Ok(found) => found,
        Err(why) => return refuse(line, why).await,
    };
    if ![80, 443].contains(&port) {
        return refuse(line, "only the web's own ports, 80 and 443").await;
    }
    let addresses = match public_addresses(&host, port).await {
        Ok(found) => found,
        Err(why) => return refuse(line, &format!("{host}: {why}")).await,
    };
    let mut site = match connect(&addresses).await {
        Ok(site) => site,
        Err(e) => return refuse(line, &format!("{host}: {e}")).await,
    };
    went(&host);
    match first {
        Some(first) => site.write_all(first.as_bytes()).await?,
        None => line.write_all(b"HTTP/1.1 200 Connected\r\n\r\n").await?,
    }
    copy_bidirectional(line, &mut site).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::wanted;

    #[test]
    fn requests_are_read_and_rewritten() {
        let (host, port, first) = wanted("CONNECT pypi.org:443 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!((host.as_str(), port, first), ("pypi.org", 443, None));
        let (host, port, _) = wanted("CONNECT [::1]:443 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!((host.as_str(), port), ("::1", 443));
        let asked = "GET http://a.example/x?y=1 HTTP/1.1\r\nHost: a.example\r\n\
                     Proxy-Connection: keep-alive\r\nAccept: */*\r\n\r\n";
        let (host, port, first) = wanted(asked).unwrap();
        assert_eq!((host.as_str(), port), ("a.example", 80));
        assert_eq!(
            first.unwrap(),
            "GET /x?y=1 HTTP/1.1\r\nHost: a.example\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        );
        assert!(wanted("GET /x HTTP/1.1\r\n\r\n").is_err());
        assert!(wanted("GET file:///etc/passwd HTTP/1.1\r\n\r\n").is_err());
        assert!(wanted("nonsense").is_err());
    }
}
