//! S3-compatible object storage implementing [`BlobStore`] with AWS SigV4.
//!
//! Design: ADR-0005 (revision, items 6-8) and ADR-0014.
//! * Zero external HTTP or crypto crate dependencies: uses pure `sha2::Sha256`
//!   RFC 2104 HMAC-SHA256 for AWS Signature Version 4 and `std::net::TcpStream`
//!   in [`StdHttpTransport`] for plain HTTP/loopback endpoints.
//! * HTTPS / TLS endpoints in production plug into the [`S3Transport`] trait
//!   boundary (e.g., an outer `ReqwestS3Transport` adapter in crates that already
//!   depend on `reqwest`).

use crate::blob_store::{BlobError, BlobId, BlobRef, BlobScope, BlobStore};
use sha2::{Digest, Sha256};
use std::fmt;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Pure RFC 2104 HMAC-SHA256 over `sha2::Sha256`.
pub(crate) fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}

pub(crate) fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }
    if input.len() % 4 == 1 {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    for chunk in bytes.chunks(4) {
        let v0 = val(chunk[0])?;
        let v1 = val(chunk[1])?;
        let v2 = match chunk.get(2).copied() {
            Some(b) => Some(val(b)?),
            None => None,
        };
        let v3 = match chunk.get(3).copied() {
            Some(b) => Some(val(b)?),
            None => None,
        };
        let n = (v0 << 18) | (v1 << 12) | (v2.unwrap_or(0) << 6) | v3.unwrap_or(0);
        out.push(((n >> 16) & 0xff) as u8);
        if v2.is_some() {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if v3.is_some() {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[derive(Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub prefix: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub server_side_encryption: Option<String>,
    pub max_bytes: u64,
}

impl fmt::Debug for S3Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("prefix", &self.prefix)
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"[REDACTED]")
            .field("server_side_encryption", &self.server_side_encryption)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct S3HttpRequest {
    pub method: String,
    pub path_and_query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct S3HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Transport abstraction for S3 HTTP requests.
///
/// Plain HTTP / loopback endpoints can use [`StdHttpTransport`]. Hosted TLS
/// deployments implement this trait over a TLS-capable HTTP client (e.g., a
/// `ReqwestS3Transport` wrapper in a crate that already carries `reqwest`).
pub trait S3Transport: Send + Sync {
    fn send(&self, req: S3HttpRequest) -> Result<S3HttpResponse, BlobError>;
}

#[derive(Clone, Debug)]
pub struct StdHttpTransport {
    host_port: String,
    base_path: String,
    timeout: Duration,
}

impl StdHttpTransport {
    /// Parse an `http://host[:port][/base_path]` endpoint.
    pub fn from_endpoint(endpoint: &str) -> Result<Self, BlobError> {
        let rest = endpoint.strip_prefix("http://").ok_or(BlobError::Invalid)?;
        let (authority, base_path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/').to_owned()),
            None => (rest, String::new()),
        };
        if authority.is_empty() || authority.contains('@') {
            return Err(BlobError::Invalid);
        }
        let host_port = if authority.starts_with('[') {
            if authority.contains("]:") {
                authority.to_owned()
            } else if authority.ends_with(']') {
                format!("{authority}:80")
            } else {
                return Err(BlobError::Invalid);
            }
        } else if authority.contains(':') {
            authority.to_owned()
        } else {
            format!("{authority}:80")
        };
        Ok(Self {
            host_port,
            base_path,
            timeout: Duration::from_secs(30),
        })
    }

    pub fn host_header(&self) -> &str {
        self.host_port
            .strip_suffix(":80")
            .unwrap_or(&self.host_port)
    }
}

impl S3Transport for StdHttpTransport {
    fn send(&self, req: S3HttpRequest) -> Result<S3HttpResponse, BlobError> {
        let mut stream = TcpStream::connect(&self.host_port).map_err(BlobError::Io)?;
        stream
            .set_read_timeout(Some(self.timeout))
            .map_err(BlobError::Io)?;
        stream
            .set_write_timeout(Some(self.timeout))
            .map_err(BlobError::Io)?;

        let path = format!("{}{}", self.base_path, req.path_and_query);
        let mut head = format!("{} {} HTTP/1.1\r\n", req.method, path);
        let mut has_host = false;
        let mut has_length = false;
        let mut has_conn = false;
        for (name, value) in &req.headers {
            if name.eq_ignore_ascii_case("host") {
                has_host = true;
            } else if name.eq_ignore_ascii_case("content-length") {
                has_length = true;
            } else if name.eq_ignore_ascii_case("connection") {
                has_conn = true;
            }
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        if !has_host {
            head.push_str(&format!("host: {}\r\n", self.host_header()));
        }
        if !has_length && (!req.body.is_empty() || matches!(req.method.as_str(), "PUT" | "POST")) {
            head.push_str(&format!("content-length: {}\r\n", req.body.len()));
        }
        if !has_conn {
            head.push_str("connection: close\r\n");
        }
        head.push_str("\r\n");

        stream.write_all(head.as_bytes()).map_err(BlobError::Io)?;
        if !req.body.is_empty() {
            stream.write_all(&req.body).map_err(BlobError::Io)?;
        }
        stream.flush().map_err(BlobError::Io)?;

        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(BlobError::Io)?;
        parse_http_response(&raw, req.method == "HEAD")
    }
}

fn parse_http_response(raw: &[u8], is_head: bool) -> Result<S3HttpResponse, BlobError> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| {
            BlobError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "malformed HTTP response",
            ))
        })?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| {
        BlobError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "non-UTF8 HTTP response headers",
        ))
    })?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            BlobError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "missing HTTP status code",
            ))
        })?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            let name = name.trim();
            let val = val.trim();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }

    let body_raw = &raw[split + 4..];
    let body = if is_head {
        Vec::new()
    } else if chunked {
        decode_chunked(body_raw)?
    } else if let Some(len) = content_length {
        if body_raw.len() < len {
            return Err(BlobError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated HTTP body",
            )));
        }
        body_raw[..len].to_vec()
    } else {
        body_raw.to_vec()
    };

    Ok(S3HttpResponse { status, body })
}

fn decode_chunked(mut input: &[u8]) -> Result<Vec<u8>, BlobError> {
    let mut out = Vec::new();
    loop {
        let pos = input.windows(2).position(|w| w == b"\r\n").ok_or_else(|| {
            BlobError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "malformed chunked body",
            ))
        })?;
        let size_str = std::str::from_utf8(&input[..pos])
            .ok()
            .and_then(|s| s.split(';').next())
            .map(str::trim)
            .ok_or(BlobError::Invalid)?;
        let size = usize::from_str_radix(size_str, 16).map_err(|_| BlobError::Invalid)?;
        input = &input[pos + 2..];
        if size == 0 {
            break;
        }
        if input.len() < size + 2 {
            return Err(BlobError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated chunk",
            )));
        }
        out.extend_from_slice(&input[..size]);
        input = &input[size + 2..];
    }
    Ok(out)
}

pub struct S3BlobStore<T: S3Transport> {
    config: S3Config,
    transport: T,
    host_header: String,
    base_path: String,
    trimmed_prefix: String,
}

impl S3BlobStore<StdHttpTransport> {
    pub fn open_http(config: S3Config) -> Result<Self, BlobError> {
        let transport = StdHttpTransport::from_endpoint(&config.endpoint)?;
        Self::new(config, transport)
    }
}

impl<T: S3Transport> S3BlobStore<T> {
    pub fn new(config: S3Config, transport: T) -> Result<Self, BlobError> {
        if config.endpoint.trim().is_empty()
            || config.bucket.trim().is_empty()
            || config.bucket.contains('/')
            || config.region.trim().is_empty()
            || config.access_key_id.trim().is_empty()
            || config.secret_access_key.is_empty()
            || config.max_bytes == 0
        {
            return Err(BlobError::Invalid);
        }
        let (host_header, base_path) = parse_endpoint_host_and_base(&config.endpoint)?;
        let trimmed_prefix = config.prefix.trim_matches('/').to_owned();
        Ok(Self {
            config,
            transport,
            host_header,
            base_path,
            trimmed_prefix,
        })
    }

    fn scope_prefix(&self, scope: &BlobScope) -> String {
        if self.trimmed_prefix.is_empty() {
            format!("{}/{}/", scope.tenant_dir(), scope.channel_dir())
        } else {
            format!(
                "{}/{}/{}/",
                self.trimmed_prefix,
                scope.tenant_dir(),
                scope.channel_dir()
            )
        }
    }

    fn object_key(&self, scope: &BlobScope, id: &BlobId) -> String {
        let id_str = id.as_str();
        format!("{}{}/{}", self.scope_prefix(scope), &id_str[..2], id_str)
    }

    fn object_path(&self, key: &str) -> String {
        let encoded_bucket = pct_encode_segment(&self.config.bucket);
        let encoded_key = key
            .split('/')
            .map(pct_encode_segment)
            .collect::<Vec<_>>()
            .join("/");
        format!("/{encoded_bucket}/{encoded_key}")
    }

    fn send_signed(
        &self,
        method: &str,
        rel_path: &str,
        query_params: &[(&str, &str)],
        extra_headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Result<S3HttpResponse, BlobError> {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (date_stamp, amz_date) = format_amz_timestamps(secs);
        let payload_hash = hex_lower(&Sha256::digest(&body));

        let mut canonical_params: Vec<(String, String)> = query_params
            .iter()
            .map(|(k, v)| (pct_encode_query(k), pct_encode_query(v)))
            .collect();
        canonical_params.sort();
        let canonical_query = canonical_params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");

        let canonical_uri = if self.base_path.is_empty() {
            rel_path.to_owned()
        } else {
            format!("{}{}", self.base_path, rel_path)
        };
        let path_and_query = if canonical_query.is_empty() {
            rel_path.to_owned()
        } else {
            format!("{rel_path}?{canonical_query}")
        };

        let mut headers: Vec<(String, String)> = vec![
            ("host".to_owned(), self.host_header.clone()),
            ("x-amz-content-sha256".to_owned(), payload_hash.clone()),
            ("x-amz-date".to_owned(), amz_date.clone()),
        ];
        for &(k, v) in extra_headers {
            headers.push((k.to_ascii_lowercase(), v.trim().to_owned()));
        }
        headers.sort_by(|a, b| a.0.cmp(&b.0));

        let canonical_headers = headers
            .iter()
            .map(|(k, v)| format!("{k}:{v}\n"))
            .collect::<String>();
        let signed_headers = headers
            .iter()
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>()
            .join(";");

        let canonical_request = format!(
            "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
        );
        let scope = format!("{date_stamp}/{}/s3/aws4_request", self.config.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            hex_lower(&Sha256::digest(canonical_request.as_bytes()))
        );
        let k_date = hmac_sha256(
            format!("AWS4{}", self.config.secret_access_key).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.config.region.as_bytes());
        let k_service = hmac_sha256(&k_region, b"s3");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
            self.config.access_key_id, scope, signed_headers, signature
        );
        headers.push(("authorization".to_owned(), authorization));

        self.transport.send(S3HttpRequest {
            method: method.to_owned(),
            path_and_query,
            headers,
            body,
        })
    }
}

impl<T: S3Transport> BlobStore for S3BlobStore<T> {
    fn put(&self, scope: &BlobScope, bytes: &[u8]) -> Result<BlobRef, BlobError> {
        if bytes.len() as u64 > self.config.max_bytes {
            return Err(BlobError::TooLarge);
        }
        let id = BlobId::of(bytes);
        let key = self.object_key(scope, &id);
        let path = self.object_path(&key);
        let mut extra = Vec::new();
        if let Some(ref sse) = self.config.server_side_encryption {
            extra.push(("x-amz-server-side-encryption", sse.as_str()));
        }
        let resp = self.send_signed("PUT", &path, &[], &extra, bytes.to_vec())?;
        if !(200..300).contains(&resp.status) {
            return Err(BlobError::Io(std::io::Error::other(format!(
                "S3 PUT failed with status {}",
                resp.status
            ))));
        }
        Ok(BlobRef {
            id,
            size: bytes.len() as u64,
        })
    }

    fn get(&self, scope: &BlobScope, id: &BlobId) -> Result<Vec<u8>, BlobError> {
        let key = self.object_key(scope, id);
        let path = self.object_path(&key);
        let resp = self.send_signed("GET", &path, &[], &[], Vec::new())?;
        if resp.status == 404 {
            return Err(BlobError::NotFound);
        }
        if !(200..300).contains(&resp.status) {
            return Err(BlobError::Io(std::io::Error::other(format!(
                "S3 GET failed with status {}",
                resp.status
            ))));
        }
        if resp.body.len() as u64 > self.config.max_bytes {
            return Err(BlobError::TooLarge);
        }
        if BlobId::of(&resp.body) != *id {
            return Err(BlobError::Corrupt);
        }
        Ok(resp.body)
    }

    fn exists(&self, scope: &BlobScope, id: &BlobId) -> Result<bool, BlobError> {
        let key = self.object_key(scope, id);
        let path = self.object_path(&key);
        let resp = self.send_signed("HEAD", &path, &[], &[], Vec::new())?;
        if (200..300).contains(&resp.status) {
            Ok(true)
        } else if resp.status == 404 {
            Ok(false)
        } else {
            Err(BlobError::Io(std::io::Error::other(format!(
                "S3 HEAD failed with status {}",
                resp.status
            ))))
        }
    }

    fn delete(&self, scope: &BlobScope, id: &BlobId) -> Result<bool, BlobError> {
        let key = self.object_key(scope, id);
        let path = self.object_path(&key);
        let resp = self.send_signed("DELETE", &path, &[], &[], Vec::new())?;
        if resp.status == 200 || resp.status == 204 {
            Ok(true)
        } else if resp.status == 404 {
            Ok(false)
        } else {
            Err(BlobError::Io(std::io::Error::other(format!(
                "S3 DELETE failed with status {}",
                resp.status
            ))))
        }
    }

    fn list_scope(&self, scope: &BlobScope) -> Result<Vec<BlobId>, BlobError> {
        let prefix = self.scope_prefix(scope);
        let bucket_path = format!("/{}", pct_encode_segment(&self.config.bucket));
        let mut ids = Vec::new();
        let mut continuation: Option<String> = None;

        loop {
            let mut params: Vec<(&str, &str)> = vec![("list-type", "2"), ("prefix", &prefix)];
            if let Some(ref token) = continuation {
                params.push(("continuation-token", token));
            }
            let resp = self.send_signed("GET", &bucket_path, &params, &[], Vec::new())?;
            if resp.status == 404 {
                return Ok(Vec::new());
            }
            if !(200..300).contains(&resp.status) {
                return Err(BlobError::Io(std::io::Error::other(format!(
                    "S3 ListObjectsV2 failed with status {}",
                    resp.status
                ))));
            }
            let xml = std::str::from_utf8(&resp.body).map_err(|_| {
                BlobError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "non-UTF8 S3 ListObjectsV2 XML",
                ))
            })?;
            for key in extract_xml_tags(xml, "Key") {
                if let Some(rel) = key.strip_prefix(&prefix) {
                    let mut parts = rel.split('/');
                    if let (Some(shard), Some(id_str), None) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        if shard.len() == 2 && id_str.starts_with(shard) {
                            if let Ok(id) = BlobId::parse(id_str) {
                                ids.push(id);
                            }
                        }
                    }
                }
            }
            let truncated = extract_xml_tags(xml, "IsTruncated")
                .into_iter()
                .next()
                .is_some_and(|v| v.eq_ignore_ascii_case("true"));
            if !truncated {
                break;
            }
            continuation = extract_xml_tags(xml, "NextContinuationToken")
                .into_iter()
                .next();
            if continuation.is_none() {
                break;
            }
        }

        ids.sort();
        ids.dedup();
        Ok(ids)
    }
}

fn parse_endpoint_host_and_base(endpoint: &str) -> Result<(String, String), BlobError> {
    let after_scheme = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .ok_or(BlobError::Invalid)?;
    let (authority, base) = match after_scheme.find('/') {
        Some(idx) => (
            &after_scheme[..idx],
            after_scheme[idx..].trim_end_matches('/').to_owned(),
        ),
        None => (after_scheme, String::new()),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(BlobError::Invalid);
    }
    Ok((authority.to_owned(), base))
}

fn pct_encode_segment(input: &str) -> String {
    pct_encode(input, false)
}

fn pct_encode_query(input: &str) -> String {
    pct_encode(input, true)
}

fn pct_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = matches!(
            b,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~'
        ) || (!encode_slash && b == b'/');
        if unreserved {
            out.push(b as char);
        } else {
            use fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn format_amz_timestamps(secs: u64) -> (String, String) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm (UTC, proleptic Gregorian).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };

    let date_stamp = format!("{y:04}{m:02}{d:02}");
    let amz_date = format!("{date_stamp}T{hour:02}{minute:02}{second:02}Z");
    (date_stamp, amz_date)
}

fn extract_xml_tags(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        out.push(xml_unescape(&after[..end]));
        rest = &after[end + close.len()..];
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashMap};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;

    #[derive(Clone, Debug)]
    struct RecordedReq {
        method: String,
        headers: HashMap<String, String>,
    }

    struct MockS3 {
        addr: String,
        requests: Arc<Mutex<Vec<RecordedReq>>>,
        tamper_on_get: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    }

    impl MockS3 {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let objects = Arc::new(Mutex::new(BTreeMap::new()));
            let tamper_on_get = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));

            let reqs_c = requests.clone();
            let objs_c = objects.clone();
            let tamper_c = tamper_on_get.clone();
            let stop_c = stop.clone();

            thread::spawn(move || {
                while !stop_c.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            let mut reader = BufReader::new(stream.try_clone().unwrap());
                            let mut req_line = String::new();
                            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                                continue;
                            }
                            let mut parts = req_line.split_whitespace();
                            let method = parts.next().unwrap_or("").to_owned();
                            let target = parts.next().unwrap_or("").to_owned();
                            let mut headers = HashMap::new();
                            let mut content_len = 0usize;
                            loop {
                                let mut line = String::new();
                                reader.read_line(&mut line).unwrap();
                                let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                                if trimmed.is_empty() {
                                    break;
                                }
                                if let Some((k, v)) = trimmed.split_once(':') {
                                    let k_low = k.trim().to_ascii_lowercase();
                                    let v_trim = v.trim().to_owned();
                                    if k_low == "content-length" {
                                        content_len = v_trim.parse().unwrap_or(0);
                                    }
                                    headers.insert(k_low, v_trim);
                                }
                            }
                            let mut body = vec![0u8; content_len];
                            if content_len > 0 {
                                reader.read_exact(&mut body).unwrap();
                            }
                            reqs_c.lock().unwrap().push(RecordedReq {
                                method: method.clone(),
                                headers,
                            });

                            let (path_only, query_only) =
                                target.split_once('?').unwrap_or((&target, ""));
                            let key_after_bucket = path_only
                                .strip_prefix("/test-bucket/")
                                .unwrap_or("");

                            let (status, resp_body): (u16, Vec<u8>) = match method.as_str() {
                                "PUT" => {
                                    objs_c
                                        .lock()
                                        .unwrap()
                                        .insert(key_after_bucket.to_owned(), body);
                                    (200, Vec::new())
                                }
                                "GET" if path_only == "/test-bucket" => {
                                    let prefix = query_only
                                        .split('&')
                                        .find_map(|p| p.strip_prefix("prefix="))
                                        .map(pct_decode)
                                        .unwrap_or_default();
                                    let keys: Vec<String> = objs_c
                                        .lock()
                                        .unwrap()
                                        .keys()
                                        .filter(|k| k.starts_with(&prefix))
                                        .cloned()
                                        .collect();
                                    let mut xml = String::from(
                                        "<ListBucketResult><IsTruncated>false</IsTruncated>",
                                    );
                                    for k in keys {
                                        xml.push_str(&format!("<Contents><Key>{k}</Key></Contents>"));
                                    }
                                    xml.push_str("</ListBucketResult>");
                                    (200, xml.into_bytes())
                                }
                                "GET" => match objs_c.lock().unwrap().get(key_after_bucket) {
                                    Some(data) => {
                                        if tamper_c.load(Ordering::Acquire) {
                                            (200, b"tampered".to_vec())
                                        } else {
                                            (200, data.clone())
                                        }
                                    }
                                    None => (404, Vec::new()),
                                },
                                "HEAD" => {
                                    if objs_c.lock().unwrap().contains_key(key_after_bucket) {
                                        (200, Vec::new())
                                    } else {
                                        (404, Vec::new())
                                    }
                                }
                                "DELETE" => {
                                    if objs_c.lock().unwrap().remove(key_after_bucket).is_some() {
                                        (204, Vec::new())
                                    } else {
                                        (404, Vec::new())
                                    }
                                }
                                _ => (400, Vec::new()),
                            };

                            let resp_head = format!(
                                "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                resp_body.len()
                            );
                            let _ = stream.write_all(resp_head.as_bytes());
                            if method != "HEAD" && !resp_body.is_empty() {
                                let _ = stream.write_all(&resp_body);
                            }
                            let _ = stream.flush();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self {
                addr,
                requests,
                tamper_on_get,
                stop,
            }
        }
    }

    impl Drop for MockS3 {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
        }
    }

    fn pct_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let Ok(val) = u8::from_str_radix(
                    std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""),
                    16,
                ) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn s3_config_debug_redacts_secret_access_key() {
        let cfg = S3Config {
            endpoint: "http://127.0.0.1:9000".into(),
            bucket: "b".into(),
            region: "eu-central-1".into(),
            prefix: "pharos".into(),
            access_key_id: "AKIAEXAMPLE".into(),
            secret_access_key: "super-secret-key-value".into(),
            server_side_encryption: Some("AES256".into()),
            max_bytes: 1024,
        };
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("super-secret-key-value"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn rfc2104_hmac_sha256_matches_test_vector() {
        // RFC 4231 Test Case 2 ("Jefe" / "what do ya want for nothing?")
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex_lower(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn s3_blob_store_roundtrip_sigv4_corrupt_and_isolation() {
        let server = MockS3::start();
        let cfg = S3Config {
            endpoint: format!("http://{}", server.addr),
            bucket: "test-bucket".into(),
            region: "eu-central-1".into(),
            prefix: "/pharos-blobs/".into(),
            access_key_id: "AKIDTEST".into(),
            secret_access_key: "SECRETKEYTEST".into(),
            server_side_encryption: Some("AES256".into()),
            max_bytes: 16,
        };
        let store = S3BlobStore::open_http(cfg).unwrap();
        let s1 = BlobScope::new("tenant-a", "chan-1").unwrap();
        let s2 = BlobScope::new("tenant-b", "chan-1").unwrap();

        // Size limit enforced before sending.
        assert!(matches!(
            store.put(&s1, b"0123456789abcdef0"),
            Err(BlobError::TooLarge)
        ));

        let r1 = store.put(&s1, b"hello s3").unwrap();
        assert_eq!(store.get(&s1, &r1.id).unwrap(), b"hello s3");
        assert!(store.exists(&s1, &r1.id).unwrap());

        // Cross-scope isolation.
        assert!(matches!(store.get(&s2, &r1.id), Err(BlobError::NotFound)));
        assert!(!store.exists(&s2, &r1.id).unwrap());
        assert!(!store.delete(&s2, &r1.id).unwrap());
        assert!(store.list_scope(&s2).unwrap().is_empty());

        // Verify SigV4 headers on PUT request.
        {
            let reqs = server.requests.lock().unwrap();
            let put_req = reqs.iter().find(|r| r.method == "PUT").unwrap();
            let auth = put_req.headers.get("authorization").unwrap();
            assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDTEST/"));
            assert!(auth.contains("/eu-central-1/s3/aws4_request, SignedHeaders="));
            assert!(auth.contains("x-amz-content-sha256"));
            assert!(auth.contains("x-amz-server-side-encryption"));
            assert_eq!(
                put_req.headers.get("x-amz-content-sha256").unwrap(),
                r1.id.as_str()
            );
            assert_eq!(
                put_req.headers.get("x-amz-server-side-encryption").unwrap(),
                "AES256"
            );
            assert!(put_req.headers.contains_key("x-amz-date"));
        }

        // list_scope returns only s1 objects.
        let r2 = store.put(&s1, b"second").unwrap();
        let mut expected = vec![r1.id.clone(), r2.id.clone()];
        expected.sort();
        assert_eq!(store.list_scope(&s1).unwrap(), expected);

        // Tampered response triggers BlobError::Corrupt.
        server.tamper_on_get.store(true, Ordering::Release);
        assert!(matches!(store.get(&s1, &r1.id), Err(BlobError::Corrupt)));
        server.tamper_on_get.store(false, Ordering::Release);

        // Delete removes object and list_scope updates.
        assert!(store.delete(&s1, &r1.id).unwrap());
        assert!(!store.delete(&s1, &r1.id).unwrap());
        assert!(!store.exists(&s1, &r1.id).unwrap());
        assert_eq!(store.list_scope(&s1).unwrap(), vec![r2.id]);
    }
}
