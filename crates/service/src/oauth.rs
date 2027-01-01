use axum::{
    extract::{
        rejection::{FormRejection, QueryRejection},
        Form, Query, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use url::Url;

pub type Grants = Arc<Mutex<HashMap<String, Duration>>>;
const CLIENT: &str = "hivemind-local";
pub const SCOPE: &str = "hivemind:tools";
const TTL: u64 = 300;
const LIMIT: usize = 64;

pub fn key(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

pub fn secret() -> String {
    format!("{}{}", crate::id(), crate::id())
}

#[derive(Deserialize)]
struct Authorization {
    client_id: String,
    response_type: String,
    redirect_uri: String,
    state: String,
    resource: String,
    scope: String,
    code_challenge: String,
    code_challenge_method: String,
}

#[derive(Deserialize)]
struct Consent {
    request_id: String,
    approval: String,
    decision: String,
}

#[derive(Clone, Deserialize)]
struct Exchange {
    grant_type: String,
    client_id: String,
    code: String,
    redirect_uri: String,
    resource: String,
    code_verifier: String,
}

struct Code {
    challenge: String,
    expires: Duration,
    issued: Option<String>,
}

struct Server {
    issuer: String,
    redirect: String,
    approval: String,
    requests: Mutex<HashMap<String, (Duration, Authorization)>>,
    codes: Mutex<HashMap<String, Code>>,
    grants: Grants,
}

pub fn router(issuer: &str, redirect: &str, approval: &str, grants: Grants) -> Router {
    Router::new()
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/authorize", get(authorize).post(consent))
        .route("/token", post(token))
        .with_state(Arc::new(Server {
            issuer: issuer.to_owned(),
            redirect: redirect.to_owned(),
            approval: key(approval),
            requests: Mutex::default(),
            codes: Mutex::default(),
            grants,
        }))
}

async fn metadata(State(s): State<Arc<Server>>) -> Response {
    Json(json!({
        "issuer":s.issuer,
        "authorization_endpoint":format!("{}/authorize",s.issuer),
        "token_endpoint":format!("{}/token",s.issuer),
        "response_types_supported":["code"],
        "grant_types_supported":["authorization_code"],
        "token_endpoint_auth_methods_supported":["none"],
        "code_challenge_methods_supported":["S256"],
        "scopes_supported":[SCOPE]
    }))
    .into_response()
}

fn failure(kind: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error":kind}))).into_response()
}

impl Server {
    fn matches(&self, client: &str, redirect: &str, resource: &str) -> bool {
        client == CLIENT && redirect == self.redirect && resource == format!("{}/mcp", self.issuer)
    }

    fn begin(&self, request: Authorization, now: Duration) -> Result<String, &'static str> {
        if !self.matches(&request.client_id, &request.redirect_uri, &request.resource)
            || request.response_type != "code"
            || request.state.is_empty()
            || request.state.len() > 512
            || request.code_challenge_method != "S256"
            || request.code_challenge.len() != 43
            || URL_SAFE_NO_PAD.decode(&request.code_challenge).is_err()
        {
            return Err("invalid_request");
        }
        if request.scope != SCOPE {
            return Err("invalid_scope");
        }
        let mut requests = self.requests.lock().map_err(|_| "server_error")?;
        requests.retain(|_, (expires, _)| *expires > now);
        if requests.len() >= LIMIT {
            return Err("temporarily_unavailable");
        }
        let id = secret();
        requests.insert(id.clone(), (now + Duration::from_secs(TTL), request));
        Ok(id)
    }

    fn approve(&self, form: Consent, now: Duration) -> Result<Url, &'static str> {
        let (expires, req) = self
            .requests
            .lock()
            .map_err(|_| "server_error")?
            .remove(&form.request_id)
            .ok_or("invalid_request")?;
        if expires <= now {
            return Err("invalid_request");
        }
        let mut location = Url::parse(&self.redirect).map_err(|_| "server_error")?;
        location.query_pairs_mut().append_pair("state", &req.state);
        if form.decision == "deny" {
            location
                .query_pairs_mut()
                .append_pair("error", "access_denied");
            return Ok(location);
        }
        if form.decision != "allow"
            || form.approval.is_empty()
            || !bool::from(
                key(&form.approval)
                    .as_bytes()
                    .ct_eq(self.approval.as_bytes()),
            )
        {
            return Err("access_denied");
        }
        let mut codes = self.codes.lock().map_err(|_| "server_error")?;
        codes.retain(|_, code| code.expires > now);
        if codes.len() >= LIMIT {
            return Err("temporarily_unavailable");
        }
        let code = secret();
        codes.insert(
            key(&code),
            Code {
                challenge: req.code_challenge,
                expires: now + Duration::from_secs(60),
                issued: None,
            },
        );
        location.query_pairs_mut().append_pair("code", &code);
        Ok(location)
    }

    fn redeem(&self, form: Exchange, now: Duration) -> Result<String, &'static str> {
        if form.grant_type != "authorization_code" {
            return Err("unsupported_grant_type");
        }
        if !self.matches(&form.client_id, &form.redirect_uri, &form.resource) {
            return Err("invalid_grant");
        }
        let verifier = form.code_verifier.as_bytes();
        if !(43..=128).contains(&verifier.len())
            || !verifier
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(c))
        {
            return Err("invalid_grant");
        }
        let mut codes = self.codes.lock().map_err(|_| "server_error")?;
        let code = codes.get_mut(&key(&form.code)).ok_or("invalid_grant")?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
        if code.expires <= now || !bool::from(challenge.as_bytes().ct_eq(code.challenge.as_bytes()))
        {
            return Err("invalid_grant");
        }
        let mut grants = self.grants.lock().map_err(|_| "server_error")?;
        if let Some(prior) = &code.issued {
            grants.remove(prior);
            return Err("invalid_grant");
        }
        grants.retain(|_, expires| *expires > now);
        if grants.len() >= LIMIT {
            return Err("temporarily_unavailable");
        }
        let bearer = secret();
        let digest = key(&bearer);
        code.expires = now + Duration::from_secs(TTL);
        code.issued = Some(digest.clone());
        grants.insert(digest, code.expires);
        Ok(bearer)
    }
}

async fn authorize(
    State(s): State<Arc<Server>>,
    query: Result<Query<Authorization>, QueryRejection>,
) -> Response {
    let Ok(Query(req)) = query else {
        return failure("invalid_request");
    };
    let id = match s.begin(req, crate::transport::elapsed()) {
        Ok(id) => id,
        Err(err) => return failure(err),
    };
    let html = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8">
<title>HiveMind access</title>
<h1>Allow HiveMind access?</h1>
<p>Only continue if you started this connection in your local client and recognize its callback at <code>{}</code>.</p>
<p>For five minutes, hivemind-local can use every agent tool of this session, including reading and writing project memory, messages and leases.</p>
<form action="/authorize" method="post" autocomplete="off">
<input type="hidden" name="request_id" value="{id}">
<label>Local approval key <input type="password" name="approval" autocomplete="off"></label>
<button name="decision" value="deny">Deny</button>
<button name="decision" value="allow">Allow</button></form></html>"#,
        s.redirect
    );
    (
        [(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'; base-uri 'none'",
        )],
        Html(html),
    )
        .into_response()
}

async fn consent(
    State(s): State<Arc<Server>>,
    form: Result<Form<Consent>, FormRejection>,
) -> Response {
    let Ok(Form(input)) = form else {
        return failure("invalid_request");
    };
    match s.approve(input, crate::transport::elapsed()) {
        Ok(location) => Redirect::to(location.as_str()).into_response(),
        Err(err) => failure(err),
    }
}

async fn token(
    State(s): State<Arc<Server>>,
    headers: HeaderMap,
    form: Result<Form<Exchange>, FormRejection>,
) -> Response {
    let Ok(Form(input)) = form else {
        return failure("invalid_request");
    };
    if headers.contains_key(header::AUTHORIZATION) {
        return failure("invalid_client");
    }
    match s.redeem(input, crate::transport::elapsed()) {
        Ok(value) => (
            [(header::PRAGMA, "no-cache")],
            Json(
                json!({"access_token":value,"token_type":"Bearer","expires_in":TTL,"scope":SCOPE}),
            ),
        )
            .into_response(),
        Err(err) => failure(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALLBACK: &str = "http://127.0.0.1:12345/callback";
    const RESOURCE: &str = "https://127.0.0.1:23456/mcp";

    fn setup() -> Server {
        Server {
            issuer: "https://127.0.0.1:23456".into(),
            redirect: CALLBACK.into(),
            approval: key("approval"),
            requests: Mutex::default(),
            codes: Mutex::default(),
            grants: Grants::default(),
        }
    }
    fn request() -> Authorization {
        Authorization {
            client_id: CLIENT.into(),
            response_type: "code".into(),
            redirect_uri: CALLBACK.into(),
            state: "opaque&code=other".into(),
            resource: RESOURCE.into(),
            scope: SCOPE.into(),
            code_challenge: URL_SAFE_NO_PAD.encode(Sha256::digest("x".repeat(43))),
            code_challenge_method: "S256".into(),
        }
    }
    fn allow(request_id: String) -> Consent {
        Consent {
            request_id,
            approval: "approval".into(),
            decision: "allow".into(),
        }
    }
    fn approved(server: &Server, now: Duration) -> Exchange {
        let id = server.begin(request(), now).unwrap();
        let url = server.approve(allow(id), now).unwrap();
        let fields: Vec<_> = url.query_pairs().collect();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].1, "opaque&code=other");
        Exchange {
            grant_type: "authorization_code".into(),
            client_id: CLIENT.into(),
            code: fields[1].1.to_string(),
            redirect_uri: CALLBACK.into(),
            resource: RESOURCE.into(),
            code_verifier: "x".repeat(43),
        }
    }

    #[test]
    fn callback_pkce_and_scope_are_fixed_before_consent() {
        let s = setup();
        let now = crate::transport::elapsed();
        for bad in [
            Authorization {
                redirect_uri: format!("{CALLBACK}/extra"),
                ..request()
            },
            Authorization {
                code_challenge_method: "plain".into(),
                ..request()
            },
            Authorization {
                resource: "https://elsewhere.invalid/mcp".into(),
                ..request()
            },
            Authorization {
                scope: "admin".into(),
                ..request()
            },
        ] {
            assert!(s.begin(bad, now).is_err())
        }
        assert!(s.requests.lock().unwrap().is_empty());
    }
    #[test]
    fn stale_or_denied_consent_cannot_be_reused() {
        let s = setup();
        let now = crate::transport::elapsed();
        let id = s.begin(request(), now).unwrap();
        let denied = s
            .approve(
                Consent {
                    decision: "deny".into(),
                    ..allow(id.clone())
                },
                now,
            )
            .unwrap();
        assert!(denied
            .query_pairs()
            .any(|(k, v)| k == "error" && v == "access_denied"));
        assert!(s.approve(allow(id), now).is_err());
        let id = s.begin(request(), now).unwrap();
        assert!(s
            .approve(allow(id), now + Duration::from_secs(TTL))
            .is_err());
        assert!(s.codes.lock().unwrap().is_empty())
    }
    #[test]
    fn expires_codes_and_revokes_on_valid_replay() {
        let s = setup();
        let now = crate::transport::elapsed();
        let expired = approved(&s, now);
        assert!(s.redeem(expired, now + Duration::from_secs(60)).is_err());
        let input = approved(&s, now);
        let retry = input.clone();
        let bearer = s.redeem(input, now).unwrap();
        assert_eq!(
            s.grants.lock().unwrap()[&key(&bearer)],
            now + Duration::from_secs(TTL)
        );
        assert!(s.redeem(retry, now).is_err());
        assert!(s.grants.lock().unwrap().is_empty())
    }
}
