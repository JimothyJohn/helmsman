"""Drive the playground's browser build against a real accounts service and
chat, and leave a screenshot per step to look at: what the native tests
(crates/helmsman-canvas src/ui_tests/accounts.rs) cannot see.

usage: HELMSMAN_ACCOUNTS_RELAY_BIN=/path/to/agent-relay-local \
           /opt/homebrew/bin/python3 -I scripts/playground-accounts-smoke.py \
           [--site DIR] [--out DIR]

DIR (default target/e2e/site) holds the playground built with
    HELMSMAN_ACCOUNTS_URL=http://localhost:8788 HELMSMAN_FREE_CHAT_URL=http://localhost:8787 \
        scripts/build-playground.sh target/e2e/site/playground /playground/
and a copy of the site's docs/account/ beside it (target/e2e/site/account/).
The ports are fixed because the build names them. The script serves DIR on
http://localhost:8790 and starts `agent-relay-local demo` (the chat on 8787,
the accounts in the same memory on 8788) requiring an account, its upstream
a closed port so no turn leaves the machine, and a mail directory under OUT
(default target/e2e/shots). Everything it starts is stopped at the end.

The journey: signed out, Describe says sign-in is needed; sign in through
/account/; back in the playground the badge shows the person; a project
made in the playground appears in the account's program list; a reload
brings it back from the account (a fresh browser profile signed in the
same way gets it too); another browser changes it and the first sees the
newer copy; another change on both sides at once keeps both; sign out
(the account's programs leave this browser); sign in again (they return);
a save held at the network while signing out shows "Signing out…", and a
page closed or reloaded inside that wait leaves nobody signed in.

Exit status: 1 when a check failed (printed, with its screenshot), else 0.
"""

import argparse
import functools
import http.server
import json
import urllib.parse
import os
import re
import shutil
import socketserver
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
SITE = "http://localhost:8790"
API = "http://localhost:8788"
CHAT = "http://localhost:8787"
W, H, S = 1400, 860, 2  # the layout in points; the viewport is twice that in CSS px
KEY = "helmsman-canvas/editor"
DEADLINE = 20


def layout(pane="claude"):
    lefts = "claude,code,io,devices,files,help"
    return f"dock=2 left=1 right=1 lefts={lefts} pane={pane} scan=0 trend=1 msgs=0 light=0"


class Quiet(http.server.SimpleHTTPRequestHandler):
    extensions_map = {**http.server.SimpleHTTPRequestHandler.extensions_map, ".wasm": "application/wasm", ".js": "text/javascript"}

    def log_message(self, *a):
        pass


def until(what, fn, secs=DEADLINE):
    end = time.monotonic() + secs
    last = None
    while time.monotonic() < end:
        try:
            last = fn()
            if last:
                return last
        except Exception as e:  # noqa: BLE001
            last = e
        time.sleep(0.2)
    raise AssertionError(f"timed out waiting for {what} (last: {last!r})")


def port_free(p):
    import socket

    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", p)) != 0


class Env:
    def __init__(self, relay_bin, site, out):
        self.bin, self.site, self.out = relay_bin, site, out
        self.mail = out / "mail"
        self.relay = None
        self.httpd = None

    def start(self):
        for p in (8787, 8788, 8790):
            if not port_free(p):
                sys.exit(f"port {p} is in use; nothing started")
        shutil.rmtree(self.mail, ignore_errors=True)
        self.mail.mkdir(parents=True)
        env = {
            "PATH": "/usr/bin:/bin",
            "HOME": str(self.out),
            "OPENROUTER_API_KEY": "not-a-real-key",
            "RELAY_UPSTREAM_URL": "http://127.0.0.1:9",
            "RELAY_BIND": "127.0.0.1:8787",
            "RELAY_ACCOUNTS_BIND": "127.0.0.1:8788",
            "RELAY_DEMO_REQUIRE": "account",
            "RELAY_ACCOUNTS_ORIGINS": SITE,
            "RELAY_DEMO_ORIGINS": SITE,
            "RELAY_ACCOUNTS_INSECURE_COOKIE": "1",
            "RELAY_ACCOUNTS_MAIL_DIR": str(self.mail),
        }
        self.log = open(self.out / "relay.log", "w")
        self.relay = subprocess.Popen([self.bin, "demo"], env=env, cwd=self.out, stdout=self.log, stderr=subprocess.STDOUT)
        until("the relay", lambda: not port_free(8787) and not port_free(8788))
        handler = functools.partial(Quiet, directory=str(self.site))
        socketserver.TCPServer.allow_reuse_address = True
        self.httpd = socketserver.ThreadingTCPServer(("127.0.0.1", 8790), handler)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def stop(self):
        if self.httpd:
            self.httpd.shutdown()
            self.httpd.server_close()
        if self.relay and self.relay.poll() is None:
            self.relay.terminate()
            try:
                self.relay.wait(10)
            except subprocess.TimeoutExpired:
                self.relay.kill()
                self.relay.wait()

    def code_for(self, email, after):
        def find():
            for f in sorted(self.mail.glob("*-signin-code.txt"), reverse=True):
                if f.stat().st_mtime < after:
                    continue
                t = f.read_text()
                if f"To: {email}" in t:
                    return re.search(r"\b(\d{6,8})\b", t.split("Subject:")[1]).group(1)
            return None

        return until(f"a code for {email}", find)


class Run:
    def __init__(self, env, browser, out, name):
        self.env, self.out, self.name = env, out, name
        self.ctx = browser.new_context(viewport={"width": W * 2, "height": H * 2}, device_scale_factor=S, color_scheme="dark")
        self.page = self.ctx.new_page()
        self.n = 0
        self.console = []
        self.page.on("console", lambda m: self.console.append((m.type, m.text)))
        self.page.on("pageerror", lambda e: self.console.append(("pageerror", str(e))))
        self.failed = []

    def shot(self, what):
        self.n += 1
        p = self.out / f"{self.name}-{self.n:02d}-{what}.png"
        self.page.screenshot(path=str(p))
        return p

    def expect(self, ok, msg, shot=None):
        if not ok:
            p = self.shot(shot or "failed")
            self.failed.append(f"[{self.name}] {msg} (see {p.name})")
            print(f"FAIL {self.name}: {msg} ({p.name})")
        else:
            print(f"ok   {self.name}: {msg}")

    def click(self, x, y):
        # The canvas maps the pointer one to one onto its points.
        self.page.mouse.move(x, y)
        self.page.wait_for_timeout(150)
        self.page.mouse.click(x, y)

    def open_playground(self, lay=None):
        self.page.goto(SITE + "/__seed", wait_until="load")
        self.page.evaluate(f"localStorage.setItem({json.dumps(KEY)}, {json.dumps(lay or layout())})")
        self.page.goto(SITE + "/playground/", wait_until="load")
        self.page.wait_for_timeout(4000)

    def api(self, method, path, body=None, raw=None, headers=None):
        """A request from this browser's own page (its cookies, its Origin)."""
        return self.page.evaluate(
            """async ([url, method, body, raw, headers]) => {
                const h = Object.assign({}, headers || {});
                let b;
                if (raw !== null) { b = new TextEncoder().encode(raw); h['content-type'] = 'application/zip'; }
                else if (body !== null) { b = JSON.stringify(body); h['content-type'] = 'application/json'; }
                const r = await fetch(url, {method, body: b, headers: h, credentials: 'include'});
                const t = await r.text();
                return {status: r.status, etag: r.headers.get('etag'), text: t};
            }""",
            [API + "/accounts/v1" + path, method, body, raw, headers],
        )

    def sign_in(self, email):
        """Through the site's /account/ page, as a person does."""
        self.page.goto(SITE + "/account/?accounts=" + API, wait_until="load")
        self.page.get_by_label("Email address").wait_for()
        self.page.get_by_label("Email address").fill(email)
        t0 = time.time() - 1
        self.page.get_by_role("button", name="Send code").click()
        self.page.get_by_label(re.compile(r"-digit code")).wait_for()
        code = self.env.code_for(email, t0)
        self.page.get_by_label(re.compile(r"-digit code")).fill(code)
        self.page.get_by_role("button", name="Sign in", exact=True).click()
        until("signed in", lambda: self.api("GET", "/me")["status"] == 200)
        self.shot("account-page-signed-in")

    def close(self):
        self.ctx.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--site", default=str(ROOT / "target/e2e/site"))
    ap.add_argument("--out", default=str(ROOT / "target/e2e/shots"))
    ap.add_argument("--step", default="all")
    a = ap.parse_args()
    relay_bin = os.environ.get("HELMSMAN_ACCOUNTS_RELAY_BIN")
    if not relay_bin:
        print("skipped: HELMSMAN_ACCOUNTS_RELAY_BIN is not set")
        return 0
    out = Path(a.out)
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    env = Env(relay_bin, Path(a.site), out)
    failed = []
    try:
        env.start()
        with sync_playwright() as pw:
            browser = pw.chromium.launch()
            try:
                failed += journey(env, browser, out)
            finally:
                browser.close()
    finally:
        env.stop()
    for f in failed:
        print(f)
    return 1 if failed else 0


# Points of the 1400 x 860 layout (the native harness's hit rects at that
# size, src/ui_tests/accounts.rs; the badge's x moves with the name).
TAB_DESCRIBE = (32, 114)
TAB_CODE = (74, 114)
TAB_FILES = (196, 114)
TAB_SIGNALS = (347, 607)  # the bottom pane's two tabs
TAB_MESSAGES = (347, 648)
INFO_FILTER = (386, 692)  # the Messages tab's info count (a toggle that hides info)
SIGN_IN = (1302, 40)
SAVE = (1284, 111)
BADGE = (1258, 40)
SIGN_OUT = (1218, 105)


def stored_text(r):
    """Everything this browser's localStorage holds, as one string."""
    return r.page.evaluate("Object.keys(localStorage).map(k => k + '=' + localStorage.getItem(k)).join('\\n')")


def journey(env, browser, out):
    a = Run(env, browser, out, "a")
    turns = []
    a.page.on("request", lambda q: turns.append(q.url) if "/demo/v1/messages" in q.url else None)
    # 1. Signed out.
    a.open_playground()
    a.shot("signed-out")
    a.click(*TAB_DESCRIBE)
    a.page.wait_for_timeout(800)
    a.shot("describe-signed-out")
    me = a.api("GET", "/me")
    a.expect(me["status"] == 401, "signed out at the service")
    # 2. Sign in through /account/, back to the playground.
    a.sign_in("alice@acme.com")
    home = json.loads(a.api("GET", "/me")["text"])["home"]
    a.open_playground()
    a.shot("signed-in-badge")
    a.click(*TAB_DESCRIBE)
    a.page.wait_for_timeout(800)
    a.shot("describe-signed-in")
    # 3. A program made in the playground: Save on the example keeps the
    #    person's own copy, which goes to the account.
    a.click(*TAB_CODE)
    a.page.wait_for_timeout(800)
    a.click(130, 300)
    a.page.keyboard.press("Meta+ArrowDown")
    a.page.keyboard.type("\n(* made in A *)")
    a.page.wait_for_timeout(500)
    a.shot("edited-example")
    a.click(*SAVE)
    a.page.wait_for_timeout(1500)
    a.shot("after-save")
    a.click(*TAB_FILES)
    a.page.wait_for_timeout(800)
    a.shot("saved-own-copy")
    progs = until("the program in the account", lambda: json.loads(a.api("GET", f"/spaces/{home}/programs")["text"])["programs"])
    a.expect(len(progs) == 1, f"one program in the account after Save: {[p['name'] for p in progs]}")
    prog = progs[0]
    name, pid = prog["name"], prog["id"]
    print(f"     program {name!r} {pid} v{prog['version']}")
    # A program with a long name of the account's own, made elsewhere: the
    # Files row shows that name cut short and the pane keeps its width.
    long = "Press line " + "two station " * 8 + "end"
    r = a.page.evaluate(
        """async ([src, dst]) => { const b = await (await fetch(src, {credentials: 'include'})).arrayBuffer();
             const r = await fetch(dst, {method: 'POST', body: b, credentials: 'include',
               headers: {'content-type': 'application/zip'}});
             return {status: r.status, text: await r.text()}; }""",
        [API + f"/accounts/v1/spaces/{home}/programs/{pid}",
         API + f"/accounts/v1/spaces/{home}/programs?name=" + urllib.parse.quote(long)])
    a.expect(r["status"] == 201, f"a long-named program made in the account ({r['status']})")
    # 4. A reload: the program is still there, and a fresh browser signed in
    #    as the same person gets it from the account.
    a.open_playground(layout("files"))
    until("the long-named program here", lambda: "Press" in stored_text(a) or "press" in stored_text(a), 30)
    a.page.wait_for_timeout(800)
    a.shot("reloaded-long-name")
    b = Run(env, browser, out, "b")
    b.sign_in("alice@acme.com")
    b.open_playground(layout("files"))
    got = until("the program in the fresh browser", lambda: name in stored_text(b), 30) if True else None
    b.shot("fresh-browser-files")
    a.expect(bool(got), "a fresh browser signed in as the same person has the program")
    # 5. Changed in the second browser; the first sees the newer copy.
    def change(run, marker):
        cur = json.loads(run.api("GET", f"/spaces/{home}/programs")["text"])["programs"]
        version = [p for p in cur if p["id"] == pid][0]["version"]
        raw = run.page.evaluate(
            """async (url) => { const r = await fetch(url, {credentials: 'include'});
                 const b = new Uint8Array(await r.arrayBuffer()); let s = '';
                 for (const x of b) s += String.fromCharCode(x); return btoa(s); }""",
            API + f"/accounts/v1/spaces/{home}/programs/{pid}")
        import base64, io, zipfile
        zin = zipfile.ZipFile(io.BytesIO(base64.b64decode(raw)))
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zout:
            for it in zin.infolist():
                data = zin.read(it.filename)
                if it.filename.endswith(".st"):
                    data = data.replace(b"END_PROGRAM", f"(* {marker} *)\nEND_PROGRAM".encode(), 1)
                zout.writestr(it.filename, data)
        b64 = base64.b64encode(buf.getvalue()).decode()
        r = run.page.evaluate(
            """async ([url, b64, v]) => { const bin = atob(b64); const u = new Uint8Array(bin.length);
                 for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
                 const r = await fetch(url, {method: 'PUT', body: u, credentials: 'include',
                   headers: {'content-type': 'application/zip', 'if-match': '"' + v + '"'}});
                 return {status: r.status, text: await r.text()}; }""",
            [API + f"/accounts/v1/spaces/{home}/programs/{pid}", b64, version])
        run.expect(r["status"] == 200, f"{marker}: saved over version {version} ({r['status']})")
    change(b, "changed in B")
    seen = None
    try:
        seen = until("the first browser to see B's change", lambda: "changed in B" in stored_text(a), 150)
    except AssertionError as e:
        print(f"     {e}")
    a.click(*TAB_CODE)
    a.page.wait_for_timeout(800)
    a.shot("after-b-change")
    a.expect(bool(seen), "the first browser has the newer copy from the account")
    # 6. Changed on both sides at once: both are kept.
    change(b, "second change in B")
    a.click(*TAB_CODE)
    a.page.wait_for_timeout(800)
    a.click(130, 300)
    a.page.keyboard.press("Meta+ArrowDown")
    a.page.keyboard.type("\n(* edited in A *)")
    a.page.wait_for_timeout(300)
    # Typing the comment a key at a time logs compile errors for the
    # half-typed line, which turn the Messages tab red. Looking at the tab
    # marks them seen, so the shots after the conflict show whether the
    # conflict itself turns it red again (it must not) and the error count
    # here is the one the conflict must leave as it is.
    a.click(*TAB_MESSAGES)
    a.page.wait_for_timeout(500)
    a.shot("messages-before-save")
    a.click(*TAB_SIGNALS)
    a.page.wait_for_timeout(300)
    a.click(*SAVE)
    a.page.wait_for_timeout(1000)
    a.shot("a-edited-and-saved")
    def conflicted():
        names = [p["name"] for p in json.loads(a.api("GET", f"/spaces/{home}/programs")["text"])["programs"]]
        return [n for n in names if "(conflict" in n] and names
    names = None
    try:
        names = until("a conflict copy in the account", conflicted, 150)
    except AssertionError as e:
        print(f"     {e}")
    a.click(*TAB_FILES)
    a.page.wait_for_timeout(800)
    a.shot("both-kept")
    a.expect(bool(names), f"both copies kept: {names}")
    # The conflict is a notice: the Messages tab shows what the log holds
    # after it (FEATURES.md: no red tab, no error count for a conflict).
    a.click(*TAB_MESSAGES)
    a.page.wait_for_timeout(600)
    a.shot("messages-after-conflict")
    a.click(*INFO_FILTER)
    a.page.wait_for_timeout(400)
    a.shot("messages-errors-only")
    a.click(*INFO_FILTER)
    for kind, text in a.console:
        if kind in ("error", "pageerror", "warning"):
            print(f"     console {kind}: {text[:300]}")
    a.click(*TAB_SIGNALS)
    a.page.wait_for_timeout(300)
    # 7. Sign out from the badge's menu.
    a.click(*BADGE)
    a.page.wait_for_timeout(600)
    a.shot("badge-menu")
    a.click(*SIGN_OUT)
    a.page.wait_for_timeout(1500)
    a.shot("signed-out-again")
    me = a.api("GET", "/me")
    a.expect(me["status"] == 401, f"signed out at the service after Sign out ({me['status']})")
    # The account is the true copy and this browser a cache: what was in
    # step with the account leaves this browser at Sign out, and comes back
    # at the next sign-in (FEATURES.md, the playground's account, R1).
    gone = None
    try:
        gone = until("the account's program to leave this browser", lambda: name not in stored_text(a), 30)
    except AssertionError as e:
        print(f"     {e}")
    a.click(*TAB_FILES)
    a.page.wait_for_timeout(800)
    a.shot("files-after-sign-out")
    a.expect(bool(gone), f"the saved program {name!r} leaves this browser at Sign out")
    print("     stored after sign-out: " + stored_text(a).replace("\n", " | ")[:600])
    a.click(*TAB_DESCRIBE)
    a.page.wait_for_timeout(800)
    a.shot("describe-after-sign-out")
    a.sign_in("alice@acme.com")
    a.open_playground(layout("files"))
    back = None
    try:
        back = until("the program back in this browser", lambda: name in stored_text(a), 60)
    except AssertionError as e:
        print(f"     {e}")
    a.page.wait_for_timeout(800)
    a.shot("files-signed-in-again")
    a.expect(bool(back), f"signed in again, {name!r} comes back from the account")
    # 8. The sign-out wait, and a page shut or reloaded inside it. A save
    #    of the open program is held at the network (its PUT never
    #    answers), so Sign out waits on it and shows "Signing out…".
    def held_save_then_sign_out(marker):
        held = []
        def hold(route):
            # The open project is the example again, so Save makes the
            # person's own copy (POST); a linked one would PUT.
            if route.request.method in ("PUT", "POST") and "/programs" in route.request.url:
                held.append(route)  # never answered: the save stays in flight
            else:
                route.continue_()
        a.page.route("**/accounts/v1/spaces/**", hold)
        a.click(*TAB_CODE)
        a.page.wait_for_timeout(800)
        a.click(130, 300)
        a.page.keyboard.press("Meta+ArrowDown")
        a.page.keyboard.insert_text(f"\n(* {marker} *)")
        a.page.wait_for_timeout(300)
        a.click(*SAVE)
        # Playwright runs the route handler only inside its own calls.
        until("the save to be in flight", lambda: (a.page.wait_for_timeout(200), held)[1], 30)
        a.click(*BADGE)
        a.page.wait_for_timeout(600)
        a.click(*SIGN_OUT)
        a.page.wait_for_timeout(700)
        return held
    def none_signed_in(how):
        me = a.api("GET", "/me")
        a.expect(me["status"] == 401, f"{how}: the service's session is ended ({me['status']})")
        st = stored_text(a)
        a.expect("(conflict" not in st and "Press line" not in st,
                 f"{how}: no account program in this browser")
        print(f"     {how}: stored " + st.replace("\n", " | ")[:500])
    held_save_then_sign_out("held while signing out")
    a.shot("signing-out")
    # (a) The page is closed inside the wait; a new one in the same browser.
    a.page.close()
    a.page = a.ctx.new_page()
    a.page.on("console", lambda m: a.console.append((m.type, m.text)))
    a.page.on("pageerror", lambda e: a.console.append(("pageerror", str(e))))
    a.open_playground(layout("files"))
    a.page.wait_for_timeout(2000)
    a.shot("new-page-after-closing-in-the-wait")
    none_signed_in("closed in the wait")
    # (b) Signed in again, the same, and the page reloaded inside the wait.
    a.sign_in("alice@acme.com")
    a.open_playground(layout("files"))
    until("the program back again", lambda: "(conflict" in stored_text(a), 60)
    held_save_then_sign_out("held again")
    a.shot("signing-out-again")
    a.page.unroute("**/accounts/v1/spaces/**")
    a.page.reload(wait_until="load")
    a.page.wait_for_timeout(5000)
    a.shot("reloaded-in-the-wait")
    none_signed_in("reloaded in the wait")
    b.close()
    return a.failed + [f"[a] turns sent: {turns}"] if turns else a.failed


if __name__ == "__main__":
    sys.exit(main())
