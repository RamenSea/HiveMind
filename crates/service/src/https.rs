use super::*;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, Method, StatusCode as Status},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use axum_server::{accept::Accept, tls_rustls::RustlsConfig};
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone)]
struct Admission(Arc<tokio::sync::Semaphore>);

impl<I> Accept<I, Router> for Admission {
    type Stream = I;
    type Service = Router;
    type Future = std::future::Ready<std::io::Result<(I, Router)>>;

    fn accept(&self, stream: I, service: Router) -> Self::Future {
        let permit = self.0.clone().try_acquire_owned();
        std::future::ready(match permit {
            Ok(permit) => Ok((stream, service.layer(axum::Extension(Arc::new(permit))))),
            Err(_) => Err(std::io::ErrorKind::WouldBlock.into()),
        })
    }
}

struct Session {
    grant: String,
    expires: Duration,
    phase: mcp::Phase,
}
struct Gateway {
    issuer: String,
    token: String,
    grants: oauth::Grants,
    sessions: Mutex<HashMap<String, Session>>,
    workers: tokio::sync::Semaphore,
}

fn unauthorized(g: &Gateway) -> Response {
    let challenge = format!(
        "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\", scope=\"{}\"",
        g.issuer,
        oauth::SCOPE
    );
    (Status::UNAUTHORIZED, [("www-authenticate", challenge)]).into_response()
}
fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}
async fn guard(State(g): State<Arc<Gateway>>, req: Request, next: Next) -> Response {
    let issuer = g.issuer.as_str();
    let host = &issuer["https://".len()..];
    let authority = req.uri().authority().map(|a| a.as_str());
    let headers = req.headers();
    let origin = one(headers, "origin");
    if authority.is_some_and(|a| a != host)
        || (headers.contains_key("host") || authority.is_none())
            && one(headers, "host") != Some(host)
        || (headers.contains_key("origin")
            || (req.uri().path() == "/authorize" && req.method() == Method::POST))
            && origin != Some(issuer)
    {
        return Status::FORBIDDEN.into_response();
    }
    let Ok(_permit) = g.workers.try_acquire() else {
        return Status::TOO_MANY_REQUESTS.into_response();
    };
    let mut resp = match tokio::time::timeout(Duration::from_secs(10), next.run(req)).await {
        Ok(r) => r,
        Err(_) => return Status::REQUEST_TIMEOUT.into_response(),
    };
    resp.headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    resp.headers_mut()
        .insert("referrer-policy", "same-origin".parse().unwrap());
    resp.headers_mut()
        .insert("x-content-type-options", "nosniff".parse().unwrap());
    resp
}
fn dispatch(g: &Gateway, headers: &HeaderMap, body: &[u8]) -> Response {
    let Some(bearer) = one(headers, "authorization").and_then(|h| {
        let (scheme, token) = h.split_once(' ')?;
        scheme
            .eq_ignore_ascii_case("Bearer")
            .then(|| token.trim_start_matches(' '))
    }) else {
        return unauthorized(g);
    };
    let grant = oauth::key(bearer);
    let expiry = g
        .grants
        .lock()
        .ok()
        .and_then(|tokens| tokens.get(&grant).copied());
    let Some(expires) = expiry.filter(|t| *t > crate::transport::elapsed()) else {
        return unauthorized(g);
    };
    if let Err(e) = transport::request(&g.token, "session_status", json!({})) {
        if e.0 != "denied" {
            return Status::SERVICE_UNAVAILABLE.into_response();
        }
        return unauthorized(g);
    }
    if !one(headers, "content-type").is_some_and(|t| {
        t.split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
    }) {
        return Status::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let Ok(mut sessions) = g.sessions.lock() else {
        return Status::INTERNAL_SERVER_ERROR.into_response();
    };
    let now = crate::transport::elapsed();
    if expires <= now
        || !g
            .grants
            .lock()
            .is_ok_and(|tokens| tokens.contains_key(&grant))
    {
        return unauthorized(g);
    }
    sessions.retain(|_, s| s.expires > now);
    let Some(sid) = one(headers, "mcp-session-id") else {
        if headers.contains_key("mcp-session-id") {
            return Status::BAD_REQUEST.into_response();
        }
        if sessions.len() >= 128 {
            return Status::TOO_MANY_REQUESTS.into_response();
        }
        let mut phase = mcp::Phase::Start;
        let reply = mcp::reply(&g.token, &mut phase, body);
        if phase != mcp::Phase::Negotiated {
            return (Status::BAD_REQUEST, Json(reply)).into_response();
        }
        let sid = id();
        sessions.insert(
            sid.clone(),
            Session {
                grant,
                expires,
                phase,
            },
        );
        return ([("mcp-session-id", sid)], Json(reply)).into_response();
    };
    if one(headers, "mcp-protocol-version") != Some(mcp::VERSION) {
        return Status::BAD_REQUEST.into_response();
    }
    let Some(session) = sessions.get_mut(sid).filter(|s| s.grant == grant) else {
        return Status::NOT_FOUND.into_response();
    };
    match mcp::reply(&g.token, &mut session.phase, body) {
        Some(reply) => Json(reply).into_response(),
        None => Status::ACCEPTED.into_response(),
    }
}
async fn rpc(State(g): State<Arc<Gateway>>, headers: HeaderMap, body: Bytes) -> Response {
    tokio::task::spawn_blocking(move || dispatch(&g, &headers, &body))
        .await
        .unwrap_or_else(|_| Status::INTERNAL_SERVER_ERROR.into_response())
}
async fn metadata(State(g): State<Arc<Gateway>>) -> Json<Value> {
    Json(
        json!({"resource":format!("{}/mcp",g.issuer),"authorization_servers":[g.issuer],"scopes_supported":[oauth::SCOPE],"bearer_methods_supported":["header"]}),
    )
}
pub fn run(token: String, args: Vec<OsString>) -> Result<()> {
    let [port, callback, cert, key, path] = args.as_slice() else {
        return Err("usage".into());
    };
    let parse = |s: &OsString| {
        s.to_str()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|p| *p >= 1024)
            .ok_or("invalid")
    };
    let port = parse(port)?;
    let callback = parse(callback)?;
    if callback == port {
        return Err("invalid".into());
    }
    transport::private(Path::new(key), false)?;
    transport::request(&token, "session_status", json!({}))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(16)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let tls = RustlsConfig::from_pem_file(cert, key).await?;
        let mut config = tls.get_inner();
        Arc::make_mut(&mut config).alpn_protocols = vec![b"http/1.1".to_vec()];
        let tls = RustlsConfig::from_config(config);
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = std::net::TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let issuer = format!("https://{addr}");
        let redirect = format!("http://127.0.0.1:{callback}/callback");
        let approval = oauth::secret();
        let g = Arc::new(Gateway {
            issuer,
            token,
            grants: Default::default(),
            sessions: Default::default(),
            workers: tokio::sync::Semaphore::new(16),
        });
        let app = Router::new()
            .route("/mcp", post(rpc))
            .route("/.well-known/oauth-protected-resource/mcp", get(metadata))
            .with_state(g.clone())
            .merge(oauth::router(
                &g.issuer,
                &redirect,
                &approval,
                g.grants.clone(),
            ))
            .layer(DefaultBodyLimit::max(65536))
            .layer(middleware::from_fn_with_state(g, guard));
        let mut f = transport::create(Path::new(path))?;
        f.write_all(approval.as_bytes())?;
        f.sync_all()?;
        let admission = Admission(Arc::new(tokio::sync::Semaphore::new(32)));
        let deadline = Duration::from_secs(3);
        let mut server = axum_server::from_tcp_rustls(listener, tls)?
            .map(|a| a.handshake_timeout(deadline).acceptor(admission))
            .http1_only()
            .first_request_timeout(deadline);
        server
            .http_builder()
            .http1()
            .header_read_timeout(deadline)
            .keep_alive(false);
        server.serve(app.into_make_service()).await?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_capacity_returns_only_after_service_drops() {
        let admission = Admission(Arc::new(tokio::sync::Semaphore::new(1)));
        let accept = || admission.accept((), Router::new()).into_inner();
        let (_, connection) = accept().unwrap();
        let in_flight = connection.clone();
        drop(connection);
        assert!(accept().is_err());
        drop(in_flight);
        assert!(accept().is_ok());
    }
}
