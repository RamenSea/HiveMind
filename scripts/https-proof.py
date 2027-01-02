"""Exercise loopback OAuth and MCP with an isolated daemon and a temporary TLS certificate."""

import base64
from contextlib import contextmanager
import hashlib
from html.parser import HTMLParser
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
import re
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
from urllib.parse import parse_qs, urlencode, urlsplit

ADDRESS = "127.0.0.1"
VERSION = "2025-11-25"
CLIENT = "hivemind-local"
SCOPE = "hivemind:tools"


class Consent(HTMLParser):
    request_id = None

    def handle_starttag(self, tag, attrs):
        fields = dict(attrs)
        if tag == "input" and fields.get("name") == "request_id":
            self.request_id = fields["value"]


@contextmanager
def running(command, env, ready):
    with subprocess.Popen(command, env=env) as process:
        try:
            deadline = time.monotonic() + 10
            while process.poll() is None and time.monotonic() < deadline:
                try:
                    if ready():
                        break
                except ConnectionRefusedError:
                    pass
                time.sleep(0.02)
            else:
                raise RuntimeError(f"{command[1]} failed to start")
            yield process
        finally:
            process.terminate()


def verify(port, callback, root, restart, revoke):
    issuer = f"https://{ADDRESS}:{port}"
    resource = issuer + "/mcp"
    redirect = f"http://{ADDRESS}:{callback}/callback"
    tls = ssl.create_default_context(cafile=str(root / "cert.pem"))

    def request(path, expected=200, *, form=None, body=None, headers=None):
        connection = HTTPSConnection(ADDRESS, port, context=tls, timeout=5)
        try:
            data = None
            sent = {}
            if form is not None:
                data = urlencode(form)
                sent["Content-Type"] = "application/x-www-form-urlencoded"
            if body is not None:
                data = json.dumps(body).encode()
                sent["Content-Type"] = "application/json"
                sent["Accept"] = "application/json, text/event-stream"
            sent.update(headers or {})
            connection.request("GET" if data is None else "POST", path, data, sent)
            response = connection.getresponse()
            payload = response.read()
            allowed = expected if isinstance(expected, tuple) else (expected,)
            if response.status not in allowed:
                raise RuntimeError(f"{path.split('?')[0]} expected {allowed}, got {response.status}")
            return response.headers, payload
        finally:
            connection.close()

    init = {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": VERSION, "capabilities": {}, "clientInfo": {"name": "proof", "version": "1"}
    }}
    challenge, _ = request("/mcp", 401, body=init)
    metadata = re.search(r'resource_metadata="([^"]+)"', challenge["WWW-Authenticate"])[1]
    assert metadata == issuer + "/.well-known/oauth-protected-resource/mcp"
    protected = json.loads(request(urlsplit(metadata).path)[1])
    assert protected["resource"] == resource
    assert protected["authorization_servers"] == [issuer]
    server = json.loads(request("/.well-known/oauth-authorization-server")[1])
    assert server["issuer"] == issuer
    assert server["authorization_endpoint"] == issuer + "/authorize"
    assert server["token_endpoint"] == issuer + "/token"
    assert "S256" in server["code_challenge_methods_supported"]

    def consent(bad_approval=False):
        verifier = secrets.token_urlsafe(48)
        hashed = hashlib.sha256(verifier.encode()).digest()
        state = secrets.token_urlsafe(24)
        params = dict(response_type="code", client_id=CLIENT, redirect_uri=redirect, state=state,
                      resource=resource, scope=SCOPE, code_challenge_method="S256",
                      code_challenge=base64.urlsafe_b64encode(hashed).decode().rstrip("="))
        for invalid in ({"redirect_uri": redirect + "/wrong"}, {"scope": "owner"}, {"resource": issuer}):
            request("/authorize?" + urlencode({**params, **invalid}), 400)
        parser = Consent()
        parser.feed(request("/authorize?" + urlencode(params))[1].decode())
        assert parser.request_id
        form = dict(request_id=parser.request_id, decision="allow",
                    approval=(root / "approval").read_text().strip())
        request("/authorize", 403, form=form)
        if bad_approval:
            request("/authorize", 400, form={**form, "approval": "wrong"}, headers={"Origin": issuer})
            return
        headers, _ = request("/authorize", (302, 303), form=form, headers={"Origin": issuer})
        location = headers["Location"]
        assert location.split("?")[0] == redirect
        result = parse_qs(urlsplit(location).query)
        assert result["state"] == [state]
        return dict(grant_type="authorization_code", code=result["code"][0], code_verifier=verifier,
                    client_id=CLIENT, redirect_uri=redirect, resource=resource)

    consent(bad_approval=True)
    request("/token", 400, form={**consent(), "code_verifier": secrets.token_urlsafe(48)})
    request("/token", 400, form={**consent(), "resource": issuer + "/wrong"})

    def session():
        exchange = consent()
        token = json.loads(request("/token", form=exchange)[1])
        assert token["token_type"].lower() == "bearer"
        assert 0 < token["expires_in"] <= 300
        headers = {"Authorization": "Bearer " + token["access_token"]}
        request("/mcp", 403, body=init, headers={**headers, "Origin": "https://invalid.example"})
        request("/mcp", (400, 403), body=init, headers={**headers, "Host": "invalid.example"})
        response, payload = request("/mcp", body=init, headers=headers)
        assert json.loads(payload)["result"]["protocolVersion"] == VERSION
        headers["Mcp-Session-Id"] = response["Mcp-Session-Id"]
        headers["MCP-Protocol-Version"] = VERSION
        notification = {"jsonrpc": "2.0", "method": "notifications/initialized"}
        request("/mcp", 202, body=notification, headers=headers)
        return headers, exchange

    inbox = {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
             "params": {"name": "inbox", "arguments": {}}}
    first, exchange = session()
    result = json.loads(request("/mcp", body=inbox, headers=first)[1])["result"]
    assert json.loads(result["content"][0]["text"])["messages"] == []
    def tool(name, arguments, request_id):
        body = {"jsonrpc": "2.0", "id": request_id, "method": "tools/call",
                "params": {"name": name, "arguments": arguments}}
        reply = json.loads(request("/mcp", body=body, headers=first)[1])
        assert not reply["result"]["isError"]
        return json.loads(reply["result"]["content"][0]["text"])

    tool("set_capabilities", {"capabilities": ["review"]}, 3)
    directory = tool("list_agents", {"capability": "review"}, 4)
    assert directory["agents"] == [{"agent": "alice", "role": "member", "capabilities": ["review"]}]
    request("/token", 400, form=exchange)
    request("/mcp", 401, body=inbox, headers=first)
    second, _ = session()
    request("/mcp", 404, body=inbox, headers={**second, "Mcp-Session-Id": first["Mcp-Session-Id"]})
    request("/mcp", 400, body=inbox, headers={**second, "MCP-Protocol-Version": "invalid"})
    request("/mcp", body=inbox, headers=second)
    with restart(lambda: request("/mcp", 503, body=inbox, headers=second)):
        request("/mcp", body=inbox, headers=second)
        request("/mcp", body=inbox, headers={**second, "Content-Type": "Application/JSON; charset=utf-8"})
        mixed = second["Authorization"].replace("Bearer ", "bEaReR  ")
        request("/mcp", body=inbox, headers={**second, "Authorization": mixed})
        revoke()
        request("/mcp", 401, body=inbox, headers=second)

    with socket.create_connection((ADDRESS, port), timeout=6) as tcp:
        with tls.wrap_socket(tcp, server_hostname=ADDRESS) as idle:
            assert idle.recv(1) == b""
    request("/.well-known/oauth-authorization-server")


def proof(binary, root):
    cert, key, token = root / "cert.pem", root / "key.pem", root / "agent"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                    "-subj", f"/CN={ADDRESS}", "-addext", f"subjectAltName=IP:{ADDRESS}",
                    "-keyout", key, "-out", cert], check=True, stderr=subprocess.PIPE, timeout=15)
    key.chmod(0o600)
    env = dict(os.environ, HIVEMIND_HOME=str(root), HIVEMIND_TOKEN_FILE=str(token))

    def cli(*args):
        out = subprocess.run([binary, "--json", "admin", *args], env=env, text=True,
                             stdout=subprocess.PIPE, check=True, timeout=5)
        return json.loads(out.stdout)["data"]

    def daemon_ready():
        with socket.socket(socket.AF_UNIX) as client:
            try:
                client.connect(str(root / "daemon.sock"))
            except FileNotFoundError:
                return False
            return True

    with running([binary, "admin", "service", "start"], env, daemon_ready) as daemon:
        @contextmanager
        def restart(during_outage):
            daemon.terminate()
            daemon.wait(timeout=5)
            during_outage()
            with running([binary, "admin", "service", "start"], env, daemon_ready):
                yield

        project = cli("project", "create", "HTTPS")["id"]
        cli("member", "grant", project, "alice")
        grant = cli("session", "grant", project, "alice", "--out", token)

        def revoke():
            cli("session", "revoke", project, grant["session"], "--yes")

        with socket.socket() as callback:
            callback.bind((ADDRESS, 0))
            callback_port = callback.getsockname()[1]
            with socket.socket() as listener:
                listener.bind((ADDRESS, 0))
                port = listener.getsockname()[1]

            def ready():
                with socket.create_connection((ADDRESS, port), timeout=1):
                    return True

            command = [binary, "admin", "gateway", "serve", str(port), str(callback_port), cert, key, root / "approval"]
            with running(command, env, ready):
                verify(port, callback_port, root, restart, revoke)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without Python optimization to keep assertions enabled.")
    subprocess.run(["cargo", "build", "--locked", "-p", "hivemind"], check=True)
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="hm-https-") as directory:
        proof(Path(os.getenv("CARGO_TARGET_DIR", "target")) / "debug/hm", Path(directory))
    print("HTTPS discovery, PKCE, audience, origin, host, MCP, replay and revocation passed.")
