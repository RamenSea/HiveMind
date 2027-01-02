"""Exercise the owner CLI with two databases in a fresh, private cluster."""

import json
import select
from pathlib import Path
import subprocess
import tempfile


def proof(binary, directory):
    cli = binary.with_name("hm")
    home = directory / "cluster"
    env = {"HIVEMIND_DB_HOME": str(home)}
    psql = next(path for path in (
        "/opt/homebrew/opt/postgresql@16/bin/psql",
        "/usr/local/opt/postgresql@16/bin/psql",
        "/usr/lib/postgresql/16/bin/psql",
    ) if Path(path).is_file())

    def run(*args, sql="", denied=False):
        result = subprocess.run(
            args, input=sql, env=env, capture_output=True, text=True, timeout=45
        )
        if (result.returncode != 0) != denied:
            raise RuntimeError(f"Unexpected result for {args}: {result.stderr}")
        return result.stdout.strip()

    def direct(user, db, sql, denied=False):
        return run(psql, "-XwAtq", "-h", home, "-p", "55432", "-U", user, "-d", db,
                   "-v", "ON_ERROR_STOP=1", sql=sql, denied=denied)

    def admin(sql):
        return direct("hm_owner", "postgres", sql)

    run(binary, "init")
    run(binary, "init", denied=True)
    run(binary, "start")
    try:
        assert admin("SHOW listen_addresses") == ""
        first, second = run(binary, "create"), run(binary, "create")
        assert first != second
        run(binary, "connect", first,
            sql="CREATE TABLE sample(n INT); INSERT INTO sample VALUES (4)")
        assert direct(first, first, "SELECT n FROM sample") == "4"
        direct(first, second, "SELECT 1", denied=True)
        direct(first, "postgres", "SELECT 1", denied=True)
        direct(first, first, "CREATE ROLE privileged SUPERUSER", denied=True)
        run(binary, "delete", first, "--confirm", second, denied=True)
        run(binary, "delete", "postgres", "--confirm", "postgres", denied=True)
        assert len(json.loads(run(binary, "list"))) == 2
        admin(f"UPDATE public.allocations SET db_oid=0 WHERE id='{first}'")
        listed = {row["id"]: row for row in json.loads(run(binary, "list"))}
        assert listed[first]["state"] == "quarantine" and listed[first]["bytes"] is None
        assert listed[second]["state"] == "ready" and listed[second]["bytes"] > 0
        run(binary, "delete", first, "--confirm", first, denied=True)
        assert direct(first, first, "SELECT n FROM sample") == "4"
        admin(f"UPDATE public.allocations SET db_oid=(SELECT oid FROM pg_database "
              f"WHERE datname='{first}') WHERE id='{first}'")

        # Keep psql open with a live session while the allocation is suspended.
        with subprocess.Popen([binary, "connect", first], env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as client:
            try:
                client.stdin.write("\\pset tuples_only on\nSELECT 1;\n\\echo connected\n")
                client.stdin.flush()
                if not select.select([client.stdout], [], [], 10)[0]:
                    raise RuntimeError("Session failed to connect")
                assert admin(f"SELECT count(*) FROM pg_stat_activity WHERE datname='{first}'") == "1"
                run(binary, "suspend", first)
                assert admin(f"SELECT count(*) FROM pg_stat_activity WHERE datname='{first}'") == "0"
                direct(first, first, "SELECT 1", denied=True)
            finally:
                client.kill()
                client.wait(timeout=5)

        run(binary, "resume", first)
        assert direct(first, first, "SELECT n FROM sample") == "4"
        admin(f"UPDATE public.allocations SET state='suspending' WHERE id='{second}'")
        run(binary, "stop")
        run(binary, "start")
        direct(second, second, "SELECT 1", denied=True)
        assert direct(first, first, "SELECT n FROM sample") == "4"
        run(binary, "delete", second, "--confirm", second)
        rows = json.loads(run(binary, "list"))
        assert len(rows) == 1 and rows[0]["id"] == first and rows[0]["bytes"] > 0
        run(binary, "delete", first, "--confirm", first)
        assert json.loads(run(binary, "list")) == []
        created = json.loads(run(cli, "admin", "db", "create", "--json"))["data"]["id"]
        run(cli, "admin", "db", "delete", created, denied=True)
        run(cli, "admin", "db", "delete", created, "--confirm", first, denied=True)
        assert json.loads(run(cli, "--json", "admin", "db", "list"))["data"][0]["id"] == created
        run(cli, "admin", "db", "delete", created, "--confirm", created)
        assert json.loads(run(binary, "list")) == []
    finally:
        run(binary, "stop")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable assertions")
    subprocess.run(["cargo", "build", "-p", "hivemind-db", "-p", "hivemind"], check=True)
    meta = subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--no-deps"])
    target = Path(json.loads(meta)["target_directory"])
    with tempfile.TemporaryDirectory(prefix="hm-db-", dir="/tmp") as tmp:
        proof(target / "debug" / "hivemind-db", Path(tmp).resolve())
    print("PostgreSQL isolation, suspension, restart, recovery and deletion passed.")
