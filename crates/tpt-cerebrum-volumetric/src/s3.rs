//! Minimal S3 client for volumetric object storage.
//!
//! Replaces `aws-sdk-s3`, whose dependency tree is Apache-2.0-only and so excluded by the
//! workspace licence policy. It implements what this crate uses: bucket creation, object PUT
//! and GET, path-style addressing, static credentials, and AWS Signature Version 4 signing.
//!
//! Each request opens its own HTTP/1.1 connection; there is no pooling. Volumetric traffic is
//! large objects rather than many small requests, so this keeps the client simple.
//!
//! HTTPS uses [`tpt-crypto-rustls`](https://github.com/tpt-solutions/tpt-crypto-rustls) as the
//! TLS provider and the OS trust store for root certificates. Plain `http://` endpoints (for
//! local MinIO) skip TLS.
//!
//! Not supported: session tokens (`AWS_SESSION_TOKEN`), virtual-hosted addressing, endpoint
//! paths, query-string APIs, multipart upload, and retries.

use bytes::Bytes;
use hmac::{Hmac, Mac};
use http::{Method, Request, Uri};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1::{self, SendRequest};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tpt_cerebrum_tls::TlsConnector;
use tracing::debug;

type HmacSha256 = Hmac<Sha256>;

/// Errors from the S3 client.
#[derive(Debug, thiserror::Error)]
pub enum S3Error {
    #[error("invalid S3 endpoint '{endpoint}': {reason}")]
    InvalidEndpoint { endpoint: String, reason: String },
    #[error("S3 I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("S3 HTTP error: {0}")]
    Http(#[from] hyper::Error),
    #[error("S3 request build error: {0}")]
    Build(#[from] http::Error),
    #[error("S3 TLS error: {0}")]
    Tls(String),
    #[error("S3 returned HTTP {status}: {body}")]
    Status { status: u16, body: String },
}

/// Path-style S3 client with static credentials.
#[derive(Clone)]
pub struct S3Client {
    /// `Host` header value, exactly as sent and as signed (`host` or `host:port`).
    authority: String,
    /// Host name without brackets, used for DNS and TLS server-name checks.
    server_name: String,
    port: u16,
    /// `Some` for `https://` endpoints, `None` for `http://`.
    tls: Option<TlsConnector>,
    region: String,
    access_key: String,
    secret_key: String,
}

impl S3Client {
    /// Create a client for `endpoint` (for example `https://s3.eu-west-2.amazonaws.com` or
    /// `http://localhost:9000`).
    pub fn new(
        endpoint: &str,
        region: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Self, S3Error> {
        let invalid = |reason: &str| S3Error::InvalidEndpoint {
            endpoint: endpoint.to_string(),
            reason: reason.to_string(),
        };

        let uri: Uri =
            endpoint.parse().map_err(|e: http::uri::InvalidUri| invalid(&e.to_string()))?;
        let https = match uri.scheme_str() {
            Some("https") => true,
            Some("http") => false,
            _ => return Err(invalid("scheme must be http or https")),
        };
        let host = uri.host().ok_or_else(|| invalid("missing host"))?;
        if !uri.path().is_empty() && uri.path() != "/" {
            return Err(invalid("endpoint must not include a path"));
        }
        let authority = uri
            .authority()
            .map(|a| a.as_str().to_string())
            .ok_or_else(|| invalid("missing host"))?;
        let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
        let server_name = host.trim_start_matches('[').trim_end_matches(']').to_string();

        Ok(Self {
            authority,
            server_name,
            port,
            tls: if https { Some(tls_connector()?) } else { None },
            region: region.to_string(),
            access_key: access_key.to_string(),
            secret_key: secret_key.to_string(),
        })
    }

    /// Create a bucket. Fails if it already exists; callers may ignore that.
    pub async fn create_bucket(&self, bucket: &str) -> Result<(), S3Error> {
        self.send(Method::PUT, &object_path(bucket, None), Bytes::new()).await?;
        Ok(())
    }

    /// Store `body` at `bucket/key`, replacing any existing object.
    pub async fn put_object(&self, bucket: &str, key: &str, body: Bytes) -> Result<(), S3Error> {
        self.send(Method::PUT, &object_path(bucket, Some(key)), body).await?;
        Ok(())
    }

    /// Fetch the object at `bucket/key`. A missing object is an [`S3Error::Status`] with 404.
    pub async fn get_object(&self, bucket: &str, key: &str) -> Result<Bytes, S3Error> {
        self.send(Method::GET, &object_path(bucket, Some(key)), Bytes::new()).await
    }

    async fn send(&self, method: Method, raw_path: &str, body: Bytes) -> Result<Bytes, S3Error> {
        let path = uri_encode_path(raw_path);
        let payload_hash = hex::encode(Sha256::digest(&body));
        let now = OffsetDateTime::now_utc();
        let amz_date = now
            .format(&time::macros::format_description!(
                "[year][month][day]T[hour][minute][second]Z"
            ))
            .expect("fixed format description");
        let date = now
            .format(&time::macros::format_description!("[year][month][day]"))
            .expect("fixed format description");

        let signed_headers = "host;x-amz-content-sha256;x-amz-date";
        let canonical_headers = format!(
            "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n",
            self.authority, payload_hash, amz_date
        );
        // Method, URI, empty query string, headers (each ending in \n), blank line, signed
        // headers, payload hash.
        let canonical_request = format!(
            "{}\n{}\n\n{}\n{}\n{}",
            method.as_str(),
            path,
            canonical_headers,
            signed_headers,
            payload_hash
        );
        let scope = format!("{}/{}/s3/aws4_request", date, self.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{}\n{}\n{}",
            amz_date,
            scope,
            hex::encode(Sha256::digest(canonical_request.as_bytes()))
        );
        let signature = sign(&self.secret_key, &date, &self.region, "s3", &string_to_sign);
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
            self.access_key, scope, signed_headers, signature
        );

        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", &self.authority)
            .header("x-amz-date", &amz_date)
            .header("x-amz-content-sha256", &payload_hash)
            .header("authorization", authorization)
            .header("content-length", body.len().to_string())
            .body(Full::new(body))?;

        let mut sender = self.connect().await?;
        let response = sender.send_request(request).await?;
        let status = response.status();
        let response_body = response.into_body().collect().await?.to_bytes();

        if status.is_success() {
            Ok(response_body)
        } else {
            let shown = &response_body[..response_body.len().min(512)];
            Err(S3Error::Status {
                status: status.as_u16(),
                body: String::from_utf8_lossy(shown).into_owned(),
            })
        }
    }

    async fn connect(&self) -> Result<SendRequest<Full<Bytes>>, S3Error> {
        let tcp = TcpStream::connect((self.server_name.as_str(), self.port)).await?;
        tcp.set_nodelay(true)?;
        match &self.tls {
            Some(connector) => {
                let name = ServerName::try_from(self.server_name.clone())
                    .map_err(|e| S3Error::Tls(format!("invalid server name: {e}")))?;
                let tls = connector.connect(name, tcp).await?;
                handshake(TokioIo::new(tls)).await
            }
            None => handshake(TokioIo::new(tcp)).await,
        }
    }
}

async fn handshake<T>(io: TokioIo<T>) -> Result<SendRequest<Full<Bytes>>, S3Error>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, connection) = http1::handshake(io).await?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            debug!("S3 connection ended with error: {e}");
        }
    });
    Ok(sender)
}

/// HTTPS connector: tpt-crypto-rustls with OS trust-store roots (see `tpt-cerebrum-tls`).
fn tls_connector() -> Result<TlsConnector, S3Error> {
    tpt_cerebrum_tls::connector(None).map_err(|e| S3Error::Tls(e.to_string()))
}

/// Raw (unencoded) request path `/bucket` or `/bucket/key`.
fn object_path(bucket: &str, key: Option<&str>) -> String {
    match key {
        Some(key) => format!("/{}/{}", bucket, key),
        None => format!("/{}", bucket),
    }
}

/// SigV4 canonical URI: each `/`-separated segment percent-encoded, slashes kept.
fn uri_encode_path(path: &str) -> String {
    path.split('/').map(encode_segment).collect::<Vec<_>>().join("/")
}

fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// SigV4 signature: derive the signing key from the secret, date, region and service, then
/// HMAC the string to sign with it. Returns the hex signature.
fn sign(secret_key: &str, date: &str, region: &str, service: &str, string_to_sign: &str) -> String {
    let k_date = hmac_sha256(format!("AWS4{}", secret_key).as_bytes(), date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()))
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    // HMAC-SHA256 accepts keys of any length, so `new_from_slice` cannot fail.
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    // AWS SigV4 test suite, "get-vanilla": the expected signature was cross-checked with an
    // independent HMAC-SHA256 implementation.
    #[test]
    fn signature_matches_aws_get_vanilla_vector() {
        let creq = "GET\n/\n\nhost:example.amazonaws.com\nx-amz-date:20150830T123600Z\n\nhost;x-amz-date\n\
                    e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let sts = format!(
            "AWS4-HMAC-SHA256\n20150830T123600Z\n20150830/us-east-1/service/aws4_request\n{}",
            hex::encode(Sha256::digest(creq.as_bytes()))
        );
        assert_eq!(
            hex::encode(Sha256::digest(creq.as_bytes())),
            "bb579772317eb040ac9ed261061d46c1f17a8133879d6129b6e1c25292927e63"
        );
        assert_eq!(
            sign(
                "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
                "20150830",
                "us-east-1",
                "service",
                &sts
            ),
            "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    #[test]
    fn path_encoding_keeps_slashes_and_encodes_unreserved_rules() {
        assert_eq!(uri_encode_path("/bucket/a b/c~d_e.f"), "/bucket/a%20b/c~d_e.f");
        assert_eq!(uri_encode_path("/bucket/x+y"), "/bucket/x%2By");
    }

    #[test]
    fn endpoint_parsing_rejects_bad_input() {
        assert!(S3Client::new("ftp://x", "us-east-1", "a", "b").is_err());
        assert!(S3Client::new("http://localhost:9000/some/path", "us-east-1", "a", "b").is_err());
        let c = S3Client::new("http://localhost:9000", "us-east-1", "a", "b").unwrap();
        assert_eq!(c.authority, "localhost:9000");
        assert_eq!(c.port, 9000);
        assert!(c.tls.is_none());
    }

    /// Minimal in-memory S3 stand-in: stores PUT bodies, serves them on GET, and records the
    /// Authorization header and path of each request.
    async fn serve_once_per_request(
        listener: tokio::net::TcpListener,
        seen: Arc<std::sync::Mutex<Vec<(String, String, String)>>>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut store: std::collections::HashMap<String, Vec<u8>> = Default::default();
        loop {
            let (mut sock, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut buf = Vec::new();
            let head_end = loop {
                let mut chunk = [0u8; 1024];
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(pos + 4);
                }
            };
            let Some(head_end) = head_end else { continue };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            let mut lines = head.lines();
            let request_line = lines.next().unwrap_or_default().to_string();
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_string();
            let path = parts.next().unwrap_or_default().to_string();
            let mut content_length = 0usize;
            let mut auth = String::new();
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "content-length" => content_length = v.trim().parse().unwrap_or(0),
                        "authorization" => auth = v.trim().to_string(),
                        _ => {}
                    }
                }
            }
            while buf.len() < head_end + content_length {
                let mut chunk = [0u8; 4096];
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let body = buf[head_end..(head_end + content_length).min(buf.len())].to_vec();
            seen.lock().unwrap().push((method.clone(), path.clone(), auth));

            let response = match method.as_str() {
                "PUT" => {
                    store.insert(path.clone(), body);
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                }
                "GET" => match store.get(&path) {
                    Some(data) => {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(data);
                        r
                    }
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNoSuchKey".to_vec(),
                },
                _ => b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            };
            sock.write_all(&response).await.unwrap();
            let _ = sock.shutdown().await;
        }
    }

    #[tokio::test]
    async fn put_then_get_round_trips_over_http_with_sigv4_header() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        tokio::spawn(serve_once_per_request(listener, seen.clone()));

        let client = S3Client::new(
            &format!("http://127.0.0.1:{port}"),
            "us-east-1",
            "AKIDTEST",
            "secret-test",
        )
        .unwrap();

        client.create_bucket("vol").await.unwrap();
        client
            .put_object("vol", "sub 01/raw/a+b.nii", Bytes::from_static(b"hello volume"))
            .await
            .unwrap();
        let got = client.get_object("vol", "sub 01/raw/a+b.nii").await.unwrap();
        assert_eq!(&got[..], b"hello volume");

        let missing = client.get_object("vol", "absent").await.unwrap_err();
        assert!(matches!(missing, S3Error::Status { status: 404, .. }), "{missing:?}");

        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests[0].0, "PUT");
        assert_eq!(requests[0].1, "/vol");
        assert_eq!(requests[2].1, "/vol/sub%2001/raw/a%2Bb.nii");
        for (_, _, auth) in &requests {
            assert!(
                auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDTEST/"),
                "unexpected Authorization: {auth}"
            );
            assert!(auth.contains("/us-east-1/s3/aws4_request"), "{auth}");
            assert!(auth.contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date"), "{auth}");
        }
    }

    /// Needs network access. Performs a real TLS handshake with tpt-crypto-rustls against AWS
    /// and expects an HTTP-level answer (an error status for an unknown bucket), which proves the
    /// handshake, certificate verification and HTTP exchange all completed.
    /// Run with: `cargo test -p tpt-cerebrum-volumetric -- --ignored https_handshake`
    #[tokio::test]
    #[ignore]
    async fn https_handshake_with_tpt_crypto_reaches_s3() {
        let client = S3Client::new(
            "https://s3.us-east-1.amazonaws.com",
            "us-east-1",
            "AKIDEXAMPLE",
            "not-a-real-secret",
        )
        .unwrap();
        let err =
            client.get_object("tpt-cerebrum-nonexistent-bucket-probe", "probe").await.unwrap_err();
        assert!(matches!(err, S3Error::Status { .. }), "expected HTTP status, got {err:?}");
    }
}
