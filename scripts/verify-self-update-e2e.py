#!/usr/bin/env python3
"""Cross-platform end-to-end verification harness for redstart-server self-update.

Exercises:
  A. CLI `redstart-server update --check`, `REDSTART_DISABLE_SELF_UPDATE=1`, and `update --no-restart`
  B. Live running HTTP escape hatch (`GET /healthz`, `GET /api/server/update/check`,
     `POST /api/server/update` -> 202 Accepted -> atomic Unix rename / Windows `.exe.old` swap ->
     bounded graceful shutdown -> restarted 9.9.9 `/healthz` + stale `.exe.old` cleanup)
  C. `REDSTART_DISABLE_SELF_UPDATE=1` live HTTP opt-out (omits `self_update`, returns 409)
  D. Tampered `SHA256SUMS.txt` rejection (leaves original binary untouched & removes staged temp)
"""

import argparse
import functools
import http.server
import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path


def pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class MockReleasesHandler(http.server.BaseHTTPRequestHandler):
    def __init__(self, *args, ctx=None, **kwargs):
        self.ctx = ctx
        super().__init__(*args, **kwargs)

    def log_message(self, fmt, *args):
        pass

    def _send(self, status: int, body: bytes, content_type: str = "application/json"):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        c = self.ctx
        base = f"http://127.0.0.1:{self.server.server_port}"
        archive_name = c["archive_name"]
        tag = c["tag"]
        path = self.path.split("?", 1)[0]

        if path in (
            "/repos/bradwestness/redstart/releases/latest",
            f"/repos/bradwestness/redstart/releases/tags/{tag}",
        ):
            payload = {
                "tag_name": tag,
                "draft": False,
                "prerelease": False,
                "assets": [
                    {"name": archive_name, "browser_download_url": f"{base}/download/{archive_name}"},
                    {"name": "SHA256SUMS.txt", "browser_download_url": f"{base}/download/SHA256SUMS.txt"},
                ],
            }
            self._send(200, json.dumps(payload).encode())
        elif path == "/repos/bradwestness/redstart/releases":
            payload = [{
                "tag_name": tag,
                "draft": False,
                "prerelease": False,
                "assets": [
                    {"name": archive_name, "browser_download_url": f"{base}/download/{archive_name}"},
                    {"name": "SHA256SUMS.txt", "browser_download_url": f"{base}/download/SHA256SUMS.txt"},
                ],
            }]
            self._send(200, json.dumps(payload).encode())
        elif path == "/download/SHA256SUMS.txt":
            sums = c["bad_sums"] if c["tamper"] else c["good_sums"]
            self._send(200, sums.encode(), "text/plain")
        elif path == f"/download/{archive_name}":
            self._send(200, c["archive_bytes"], "application/octet-stream")
        else:
            self._send(404, b'{"error":"not found"}')


def start_mock_server(tag: str, archive_path: Path, sums_path: Path, tamper: bool = False):
    archive_bytes = archive_path.read_bytes()
    good_sums = sums_path.read_text(encoding="utf-8")
    bad_sums = f"{'0' * 64}  {archive_path.name}\n"
    ctx = {
        "tag": tag,
        "archive_name": archive_path.name,
        "archive_bytes": archive_bytes,
        "good_sums": good_sums,
        "bad_sums": bad_sums,
        "tamper": tamper,
    }
    handler = functools.partial(MockReleasesHandler, ctx=ctx)
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    thread = threading.Thread(target=srv.serve_forever, daemon=True)
    thread.start()
    return srv, f"http://127.0.0.1:{srv.server_port}"


def run_checked(cmd, env=None, timeout: int = 60) -> subprocess.CompletedProcess:
    res = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=timeout)
    if res.returncode != 0:
        raise RuntimeError(
            f"Command {cmd} failed with exit {res.returncode}\n"
            f"--- stdout ---\n{res.stdout}\n--- stderr ---\n{res.stderr}"
        )
    return res


def run_version(exe: Path) -> str:
    return run_checked([str(exe), "--version"], timeout=15).stdout.strip()


def http_json(method: str, url: str, headers=None, body: bytes | None = None, timeout: int = 30):
    req = urllib.request.Request(url, data=body, method=method, headers=headers or {})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            return resp.status, (json.loads(raw) if raw.strip() else {})
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(raw) if raw.strip() else {}
        except Exception:
            parsed = {"raw": raw}
        return e.code, parsed


def wait_healthy(port: int, timeout_s: float = 15.0):
    deadline = time.time() + timeout_s
    while time.time() < deadline:
        try:
            code, data = http_json("GET", f"http://127.0.0.1:{port}/healthz", timeout=2)
            if code == 200 and data.get("status") == "ok":
                return
        except Exception:
            pass
        time.sleep(0.2)
    raise RuntimeError(f"redstart-server failed to become healthy on port {port}")


def start_server(exe: Path, port: int, token: str, api_base: str, work_dir: Path, disable_update: bool = False):
    env = os.environ.copy()
    env["REDSTART_BIND"] = f"127.0.0.1:{port}"
    env["REDSTART_TOKEN"] = token
    env["REDSTART_CWD"] = str(work_dir)
    env["REDSTART_DB_PATH"] = str(work_dir / "state.db")
    env["REDSTART_TEST_UPDATE_API_BASE"] = api_base
    if disable_update:
        env["REDSTART_DISABLE_SELF_UPDATE"] = "1"
    else:
        env.pop("REDSTART_DISABLE_SELF_UPDATE", None)
    # Use a harmless dummy command so no external ACP agent CLI is required.
    dummy_cmd = "cmd /c exit 0" if os.name == "nt" else "true"
    env["REDSTART_CMD"] = dummy_cmd
    log_path = work_dir / f"server-{port}.log"
    log_f = open(log_path, "wb")
    proc = subprocess.Popen([str(exe)], env=env, stdout=log_f, stderr=subprocess.STDOUT)
    return proc, log_f, log_path


def stop_server(proc: subprocess.Popen, log_f):
    try:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=8)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
    finally:
        log_f.close()


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--old-bin", required=True)
    p.add_argument("--archive", required=True)
    p.add_argument("--sums", required=True)
    p.add_argument("--new-tag", default="v9.9.9")
    p.add_argument("--old-version", default="0.1.0")
    p.add_argument("--new-version", default="9.9.9")
    args = p.parse_args()

    old_bin = Path(args.old_bin).resolve()
    archive = Path(args.archive).resolve()
    sums = Path(args.sums).resolve()
    exe_name = "redstart-server.exe" if os.name == "nt" else "redstart-server"

    good_srv, good_base = start_mock_server(args.new_tag, archive, sums, tamper=False)
    bad_srv, bad_base = start_mock_server(args.new_tag, archive, sums, tamper=True)

    with tempfile.TemporaryDirectory(
        prefix="redstart-self-update-e2e-",
        ignore_cleanup_errors=True,
    ) as tmp:
        tmp_path = Path(tmp)

        # --- Test A: CLI check, disable guard, and in-place CLI update ---
        print("==> [Test A] CLI update --check, disable guard, and update --no-restart")
        cli_dir = tmp_path / "cli"
        cli_dir.mkdir()
        cli_exe = cli_dir / exe_name
        shutil.copy2(old_bin, cli_exe)
        assert f"redstart-server {args.old_version}" in run_version(cli_exe)

        env = os.environ.copy()
        env["REDSTART_TEST_UPDATE_API_BASE"] = good_base
        env.pop("REDSTART_DISABLE_SELF_UPDATE", None)

        chk = run_checked([str(cli_exe), "update", "--check"], env=env, timeout=30)
        print(chk.stdout.strip())
        assert "Update available" in chk.stdout, chk.stdout
        assert args.new_tag in chk.stdout, chk.stdout

        disabled_env = env.copy()
        disabled_env["REDSTART_DISABLE_SELF_UPDATE"] = "1"
        dis = subprocess.run([str(cli_exe), "update", "--no-restart"], env=disabled_env, capture_output=True, text=True, timeout=30)
        assert dis.returncode != 0, "Expected non-zero exit when REDSTART_DISABLE_SELF_UPDATE=1"
        assert f"redstart-server {args.old_version}" in run_version(cli_exe)

        upd = run_checked([str(cli_exe), "update", "--no-restart"], env=env, timeout=60)
        print(upd.stdout.strip())
        new_ver = run_version(cli_exe)
        print(f"CLI swapped binary --version: {new_ver}")
        assert f"redstart-server {args.new_version}" in new_ver, new_ver

        # --- Test B: Live running HTTP escape hatch + graceful drain + Windows .exe.old swap ---
        print("==> [Test B] Live HTTP self-update escape hatch (202 Accepted -> swap -> graceful exit -> 9.9.9)")
        http_dir = tmp_path / "http"
        http_dir.mkdir()
        http_exe = http_dir / exe_name
        shutil.copy2(old_bin, http_exe)
        token = secrets.token_hex(32)
        auth = {"Authorization": f"Bearer {token}"}
        port = pick_free_port()

        proc, log_f, log_path = start_server(http_exe, port, token, good_base, http_dir)
        try:
            wait_healthy(port)

            code, unauth_h = http_json("GET", f"http://127.0.0.1:{port}/healthz")
            assert code == 200 and "server_version" not in unauth_h and "capabilities" not in unauth_h, unauth_h

            code, auth_h = http_json("GET", f"http://127.0.0.1:{port}/healthz", headers=auth)
            assert code == 200 and auth_h.get("server_version") == args.old_version, auth_h
            assert "self_update" in (auth_h.get("capabilities") or []), auth_h

            code, _ = http_json("GET", f"http://127.0.0.1:{port}/api/server/update/check")
            assert code == 401, f"Expected 401 unauth check, got {code}"
            code, _ = http_json(
                "POST",
                f"http://127.0.0.1:{port}/api/server/update",
                headers={"Content-Type": "application/json"},
                body=b"{}",
            )
            assert code == 401, f"Expected 401 unauth post, got {code}"

            csrf_headers = {**auth, "Origin": "https://evil.example", "Content-Type": "application/json"}
            code, _ = http_json("POST", f"http://127.0.0.1:{port}/api/server/update", headers=csrf_headers, body=b"{}")
            assert code == 403, f"Expected 403 cross-origin CSRF, got {code}"

            code, chk_json = http_json("GET", f"http://127.0.0.1:{port}/api/server/update/check", headers=auth)
            assert code == 200 and chk_json.get("update_available") is True and chk_json.get("latest_version") == args.new_version, chk_json

            code, apply_json = http_json(
                "POST",
                f"http://127.0.0.1:{port}/api/server/update",
                headers={**auth, "Content-Type": "application/json"},
                body=b"{}",
                timeout=90,
            )
            print(f"POST /api/server/update -> HTTP {code}: {apply_json}")
            assert code == 202, f"Expected 202 Accepted, got {code}: {apply_json}"
            assert apply_json.get("updated") is True and apply_json.get("restarting") is True, apply_json
            assert apply_json.get("to_version") == args.new_version, apply_json

            # Old process should trigger programmatic graceful shutdown and exit cleanly on its own.
            rc = proc.wait(timeout=15)
            print(f"Old 0.1.0 server exited cleanly after respawn signal (rc={rc})")
            assert rc == 0, f"Expected clean rc=0 graceful shutdown, got {rc}\n{log_path.read_text(errors='replace')}"
        finally:
            stop_server(proc, log_f)

        old_backup = http_dir / f"{exe_name}.old"
        if os.name == "nt":
            assert old_backup.exists(), "Expected Windows .exe.old backup file after live locked-exe swap"

        swapped_ver = run_version(http_exe)
        print(f"HTTP swapped binary --version: {swapped_ver}")
        assert f"redstart-server {args.new_version}" in swapped_ver, swapped_ver

        # Restart swapped 9.9.9 binary and verify /healthz + Windows .exe.old cleanup on startup.
        port2 = pick_free_port()
        proc2, log_f2, _ = start_server(http_exe, port2, token, good_base, http_dir)
        try:
            wait_healthy(port2)
            code, auth_h2 = http_json("GET", f"http://127.0.0.1:{port2}/healthz", headers=auth)
            assert code == 200 and auth_h2.get("server_version") == args.new_version, auth_h2
            if os.name == "nt":
                # Give startup cleanup a brief moment if needed.
                for _ in range(10):
                    if not old_backup.exists():
                        break
                    time.sleep(0.2)
                assert not old_backup.exists(), "Expected cleanup_stale_old_binary() to delete .exe.old on startup"
                print("Verified Windows .exe.old was cleaned up on 9.9.9 startup!")
        finally:
            stop_server(proc2, log_f2)

        # --- Test C: REDSTART_DISABLE_SELF_UPDATE=1 live HTTP opt-out ---
        print("==> [Test C] REDSTART_DISABLE_SELF_UPDATE=1 live HTTP guard")
        port3 = pick_free_port()
        proc3, log_f3, _ = start_server(http_exe, port3, token, good_base, http_dir, disable_update=True)
        try:
            wait_healthy(port3)
            code, auth_h3 = http_json("GET", f"http://127.0.0.1:{port3}/healthz", headers=auth)
            assert code == 200 and "self_update" not in (auth_h3.get("capabilities") or []), auth_h3
            code, rej = http_json(
                "POST",
                f"http://127.0.0.1:{port3}/api/server/update",
                headers={**auth, "Content-Type": "application/json"},
                body=b"{}",
            )
            assert code == 409, f"Expected 409 when disabled, got {code}: {rej}"
        finally:
            stop_server(proc3, log_f3)

        # --- Test D: Tampered SHA256SUMS.txt rejection ---
        print("==> [Test D] Tampered SHA256SUMS.txt rejection without clobbering binary")
        tamper_dir = tmp_path / "tamper"
        tamper_dir.mkdir()
        tamper_exe = tamper_dir / exe_name
        shutil.copy2(old_bin, tamper_exe)
        tamper_env = env.copy()
        tamper_env["REDSTART_TEST_UPDATE_API_BASE"] = bad_base
        bad_res = subprocess.run([str(tamper_exe), "update", "--no-restart"], env=tamper_env, capture_output=True, text=True, timeout=60)
        assert bad_res.returncode != 0, "Expected tampered SHA-256 update to fail"
        combined = bad_res.stdout + bad_res.stderr
        assert "SHA-256 checksum mismatch" in combined, combined
        assert f"redstart-server {args.old_version}" in run_version(tamper_exe)
        leftovers = [p.name for p in tamper_dir.iterdir()]
        assert leftovers == [exe_name], f"Unexpected leftover files after failed update: {leftovers}"

    good_srv.shutdown()
    bad_srv.shutdown()
    print("ALL SELF-UPDATE E2E CHECKS PASSED!")


if __name__ == "__main__":
    main()
