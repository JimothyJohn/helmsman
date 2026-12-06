"""Drive the site's /account/ page in headless Chromium against a real
accounts server and report what the offline tests (crates/helmsman-canvas
tests/account_page.rs) cannot see: the journeys a person takes.

usage: HELMSMAN_ACCOUNTS_RELAY_BIN=/path/to/agent-relay-local \
           python3 -I scripts/account-smoke.py [--docs DIR] [--out DIR]
       make account-smoke

The accounts service is the relay's (agent-relay-local, `accounts`
subcommand, docs/accounts-protocol.md in that repo). The binary comes only
from HELMSMAN_ACCOUNTS_RELAY_BIN. When it is unset this script prints one
line saying it was skipped and exits 0: it never looks for the binary in a
sibling checkout, and it is not a failure to be without it. When it is set
and does not name an executable file, or Playwright is missing, that is a
failure.

Serves DIR (default docs/) on a free loopback port and starts the service
on another, in memory, with the page's origin as its only origin, the
insecure cookie (plain HTTP) and a mail directory under OUT (default
target/account-smoke/) where each sign-in code, invitation and domain
confirmation lands as a file. The page is pointed at the service with
?accounts=, which it honours only on a localhost origin. Both processes
are stopped at the end, whatever happened.

The journeys: sign in by code (wrong code, tries left, the emailed link,
the keyboard alone), your name, an organization, an invitation and the
wrong person opening it, roles, a domain confirmed from a mailbox and a
link that cannot be used twice, a second person at the domain, removal and
restoring, a guest's view, the habits Helmsman keeps, signing out
everywhere, deleting the account, a hostile organization or person name,
the override that must be ignored off localhost, a service that does not
answer, and a 360 px wide screen on every screen.

Exit status: 1 when any check failed (each is printed with the page's text
and a screenshot path under OUT), else 0.
"""

import argparse
import functools
import http.server
import json
import os
import re
import shutil
import socket
import socketserver
import subprocess
import sys
import threading
import time
import traceback
import urllib.request
import uuid
from pathlib import Path
from urllib.parse import urlparse

ROOT = Path(__file__).resolve().parent.parent
XSS_ORG = "<img src=x onerror=window.__xss=1>"
XSS_NAME = "<b>bold</b><script>window.__xss=1</script>"
DEADLINE = 15  # seconds a condition may take


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a):
        pass


def until(what, fn, secs=DEADLINE):
    """Wait for fn() to be truthy, by polling to a deadline."""
    end = time.monotonic() + secs
    while True:
        v = fn()
        if v:
            return v
        if time.monotonic() > end:
            raise AssertionError(f"timed out waiting for {what}")
        time.sleep(0.05)


class Env:
    def __init__(self, relay_bin, docs, out):
        self.relay_bin = relay_bin
        self.docs = docs
        self.out = out
        self.web_port = free_port()
        self.api_port = free_port()
        self.mail = out / "mail"
        self.web = None
        self.relay = None
        self.log = None

    @property
    def page(self):
        return f"http://127.0.0.1:{self.web_port}/account/"

    @property
    def api(self):
        return f"http://127.0.0.1:{self.api_port}"

    @property
    def url(self):
        return f"{self.page}?accounts={self.api}"

    def start(self):
        shutil.rmtree(self.out, ignore_errors=True)
        self.mail.mkdir(parents=True)
        handler = functools.partial(Quiet, directory=str(self.docs))
        socketserver.ThreadingTCPServer.allow_reuse_address = True
        self.web = socketserver.ThreadingTCPServer(("127.0.0.1", self.web_port), handler)
        self.web.daemon_threads = True
        threading.Thread(target=self.web.serve_forever, daemon=True).start()
        self.start_relay()

    def start_relay(self):
        env = {
            "PATH": os.environ.get("PATH", ""),
            "RELAY_ACCOUNTS_ORIGINS": f"http://127.0.0.1:{self.web_port}",
            "RELAY_ACCOUNTS_INSECURE_COOKIE": "1",
            "RELAY_ACCOUNTS_MAIL_DIR": str(self.mail),
            "RELAY_ACCOUNTS_BIND": f"127.0.0.1:{self.api_port}",
        }
        self.log = open(self.out / "relay.log", "ab")
        # cwd is OUT so no .env of any checkout is read
        self.relay = subprocess.Popen(
            [self.relay_bin, "accounts"], env=env, cwd=self.out,
            stdout=self.log, stderr=self.log, stdin=subprocess.DEVNULL)

        def up():
            if self.relay.poll() is not None:
                raise AssertionError(f"the accounts service exited ({self.relay.returncode}); see {self.out}/relay.log")
            try:
                with socket.create_connection(("127.0.0.1", self.api_port), timeout=0.5):
                    return True
            except OSError:
                return False
        until("the accounts service to listen", up)

    def fresh_relay(self):
        """A new, empty service: one check's people never meet another's, and the
        service's per-address limits (20 codes an hour for one client address) are
        counted for one check at a time."""
        self.stop_relay()
        for f in self.mail.glob("*.txt"):
            f.unlink()
        self.start_relay()

    def stop_relay(self):
        if self.relay and self.relay.poll() is None:
            self.relay.terminate()
            try:
                self.relay.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.relay.kill()
                self.relay.wait()

    def stop(self):
        self.stop_relay()
        if self.web:
            self.web.shutdown()
            self.web.server_close()
        if self.log:
            self.log.close()

    # ---- the mail directory
    def mails(self, to, kind):
        out = []
        for f in sorted(self.mail.glob(f"*-{kind}.txt")):
            t = f.read_text()
            if t.startswith(f"To: {to}\n"):
                out.append(t)
        return out

    def next_mail(self, to, kind, before):
        got = until(f"a {kind} mail to {to}", lambda: len(self.mails(to, kind)) > before and self.mails(to, kind))
        return got[-1]

    def api_call(self, ctx, method, path, body=None):
        """A request with the browser context's own session cookie."""
        r = ctx.request.fetch(
            self.api + path, method=method,
            headers={"Origin": f"http://127.0.0.1:{self.web_port}", "content-type": "application/json"},
            data=json.dumps(body) if body is not None else None)
        txt = r.text()
        return r.status, (json.loads(txt) if txt else None)


# ---- page helpers


def app_text(pg):
    # the section that holds the confirmation card, the banner and the app
    return pg.evaluate("document.querySelector('#app').parentNode.innerText")


def say(pg, pattern, secs=DEADLINE):
    """Wait until the page's banner or app text matches pattern (a regex)."""
    rx = re.compile(pattern, re.I | re.S)
    try:
        until(f"the page to say /{pattern}/", lambda: rx.search(app_text(pg)), secs)
    except AssertionError as e:
        raise AssertionError(f"{e}\n--- the page said:\n{app_text(pg)}") from None


def not_say(pg, pattern):
    rx = re.compile(pattern, re.I | re.S)
    t = app_text(pg)
    assert not rx.search(t), f"the page says /{pattern}/ and should not:\n{t}"


def request_code(env, pg, email):
    before = len(env.mails(email, "signin-code"))
    pg.get_by_label("Email address").fill(email)
    pg.get_by_role("button", name="Send code").click()
    mail = env.next_mail(email, "signin-code", before)
    pg.get_by_label("Eight-digit code").wait_for()
    return re.search(r"\n\s+(\d{8})\n", mail).group(1)


def sign_in(env, pg, email):
    pg.goto(env.url)
    code = request_code(env, pg, email)
    pg.get_by_label("Eight-digit code").fill(code)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, rf"Signed in as {re.escape(email)}")


def mail_link(mail, frag):
    m = re.search(rf"(http://\S+#{frag}=\S+)", mail)
    assert m, f"no #{frag}= link in the mail:\n{mail}"
    return m.group(1)


def go_to_org(pg, name):
    pg.get_by_role("button", name=re.compile(re.escape(name))).first.click()
    say(pg, r"Your role")


def no_h_scroll(r, pg, where):
    """Soft: every screen of a walk is measured, and each that scrolls sideways is reported."""
    w = pg.evaluate("[document.documentElement.scrollWidth, document.documentElement.clientWidth]")
    r.expect(w[0] <= w[1], f"{where}: scrollWidth {w[0]} > clientWidth {w[1]} at 360 px")


class Run:
    def __init__(self, env, browser, out):
        self.env, self.browser, self.out = env, browser, out
        self.failed = []
        self.passed = []
        self.ctxs = []
        self.soft_failures = []

    def expect(self, ok, msg):
        """A check that does not stop the journey: reported when it ends."""
        if not ok:
            self.soft_failures.append(msg)

    def ctx(self, **kw):
        c = self.browser.new_context(**kw)
        self.ctxs.append(c)
        c.page_errors = []

        def newpage(*a, **k):
            p = c.new_page(*a, **k)
            p.on("pageerror", lambda e: c.page_errors.append(str(e)))
            # the page's own policy refusing something of the page's own is a defect
            p.on("console", lambda m: c.page_errors.append("CSP: " + m.text) if "Content Security Policy" in m.text else None)
            return p
        c.newpage = newpage
        return c

    def check(self, name, fn):
        self.ctxs = []
        self.soft_failures = []
        pages = []
        try:
            self.env.fresh_relay()
            fn(self)
            assert not self.soft_failures, "\n".join(self.soft_failures)
            for c in self.ctxs:
                assert not c.page_errors, f"uncaught page error: {c.page_errors}"
            self.passed.append(name)
            print(f"PASS  {name}", flush=True)
        except Exception as e:  # noqa: BLE001 - a check's failure is the report
            self.failed.append(name)
            shot = ""
            for c in self.ctxs:
                for i, p in enumerate(c.pages):
                    try:
                        f = self.out / f"fail-{re.sub(r'[^a-z0-9]+', '-', name.lower())}-{len(pages)}.png"
                        p.screenshot(path=str(f))
                        pages.append(f)
                    except Exception:  # noqa: BLE001
                        pass
            shot = ", ".join(str(p) for p in pages)
            print(f"FAIL  {name}\n      {str(e).strip().replace(chr(10), chr(10) + '      ')}\n      screenshots: {shot}", flush=True)
            if not isinstance(e, AssertionError):
                traceback.print_exc()
        finally:
            for c in self.ctxs:
                try:
                    c.close()
                except Exception:  # noqa: BLE001
                    pass


# ---- the checks


def t_sign_in_code(r):
    env = r.env
    pg = r.ctx().newpage()
    pg.goto(env.url)
    say(pg, r"Sign in")
    r.expect(not re.search(r"\ba eight", app_text(pg), re.I), f"'a eight-digit': {app_text(pg)[:400]}")
    code = request_code(env, pg, "signer@journey.test")
    r.expect(not re.search(r"\ba eight", app_text(pg), re.I), f"'a eight-digit' on the code screen: {app_text(pg)[:400]}")
    wrong = "00000000" if code != "00000000" else "11111111"
    pg.get_by_label("Eight-digit code").fill(wrong)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"4 tries left")
    pg.get_by_label("Eight-digit code").fill(wrong)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"3 tries left")
    pg.get_by_label("Eight-digit code").fill(code)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"Signed in as signer@journey\.test")


def t_rate_limited(r):
    env = r.env
    pg = r.ctx().newpage()
    pg.goto(env.url)
    request_code(env, pg, "greedy@journey.test")
    for n in range(2, 6):
        before = len(env.mails("greedy@journey.test", "signin-code"))
        pg.get_by_role("button", name="Send a new code").click()
        env.next_mail("greedy@journey.test", "signin-code", before)
    pg.get_by_role("button", name="Send a new code").click()
    say(pg, r"too many|wait|try again|later")
    t = app_text(pg)
    assert not re.search(r"rate_limited|\b429\b|retry_after", t), f"the refusal shows a code, not words:\n{t}"
    assert len(env.mails("greedy@journey.test", "signin-code")) == 5, "a sixth code was sent"


def t_name_persists(r):
    env = r.env
    pg = r.ctx().newpage()
    sign_in(env, pg, "namer@journey.test")
    pg.get_by_label("Name", exact=True).fill("Nora Namer")
    pg.get_by_role("button", name="Save name").click()
    say(pg, r"Name saved")
    pg.reload()
    say(pg, r"Signed in as namer@journey\.test")
    assert pg.get_by_label("Name", exact=True).input_value() == "Nora Namer"


def t_keyboard_only(r):
    env = r.env
    pg = r.ctx().newpage()
    pg.goto(env.url)
    pg.get_by_label("Email address").wait_for()

    def tab_to(label, limit=60):
        for _ in range(limit):
            if pg.evaluate("document.activeElement && document.activeElement.labels && document.activeElement.labels.length ? document.activeElement.labels[0].innerText : ''").strip() == label:
                return
            pg.keyboard.press("Tab")
        raise AssertionError(f"Tab never reached the field {label!r}")
    tab_to("Email address")
    before = len(env.mails("keys@journey.test", "signin-code"))
    pg.keyboard.type("keys@journey.test")
    pg.keyboard.press("Tab")
    name = pg.evaluate("document.activeElement.innerText")
    assert name.strip() == "Send code", f"Tab from the address landed on {name!r}"
    pg.keyboard.press("Enter")
    mail = env.next_mail("keys@journey.test", "signin-code", before)
    code = re.search(r"\n\s+(\d{8})\n", mail).group(1)
    pg.get_by_label("Eight-digit code").wait_for()
    tab_to("Eight-digit code")
    pg.keyboard.type(code)
    pg.keyboard.press("Tab")
    name = pg.evaluate("document.activeElement.innerText")
    assert name.strip() == "Sign in", f"Tab from the code landed on {name!r}"
    pg.keyboard.press("Enter")
    say(pg, r"Signed in as keys@journey\.test")


def t_team_journey(r):
    """Team, invitations, roles, wrong person, guest view, domain claim, members by domain, removal, habits."""
    env = r.env
    owner_ctx = r.ctx()
    owner = owner_ctx.newpage()
    sign_in(env, owner, "boss@acme.test")
    owner.get_by_label("Organization name").fill("Acme Works")
    owner.get_by_role("button", name="Create organization").click()
    say(owner, r"Acme Works created")
    say(owner, r"Your role: owner")

    # invite a member and a guest
    def invite(email, role):
        before = len(env.mails(email, "invitation"))
        owner.get_by_label("Address to invite").fill(email)
        owner.get_by_label("Role", exact=True).select_option(label=role)
        owner.get_by_role("button", name="Send invitation").click()
        return env.next_mail(email, "invitation", before)
    m_mail = invite("mia@outside.test", "Member")
    say(owner, r"mia@outside\.test")
    g_mail = invite("gus@guest.test", "Guest")
    say(owner, r"gus@guest\.test")
    m_link, g_link = mail_link(m_mail, "invitation"), mail_link(g_mail, "invitation")

    # the wrong person opens Mia's link
    gus_ctx = r.ctx()
    gus = gus_ctx.newpage()
    sign_in(env, gus, "gus@guest.test")
    gus.goto(env.page + "?accounts=" + env.api + m_link[m_link.index("#"):])
    say(gus, r"another address")
    not_say(gus, r"mia@outside\.test")  # nothing of Mia's invitation is shown to him

    # Mia, signed out, follows her link: it survives the sign-in
    mia_ctx = r.ctx()
    mia = mia_ctx.newpage()
    mia.goto(env.page + "?accounts=" + env.api + m_link[m_link.index("#"):])
    code = request_code(env, mia, "mia@outside.test")
    mia.get_by_label("Eight-digit code").fill(code)
    mia.get_by_role("button", name="Sign in", exact=True).click()
    say(mia, r"Acme Works")
    mia.get_by_role("button", name=re.compile("Accept", re.I)).click()
    say(mia, r"member of Acme Works|You joined|Your role: member|joined Acme Works")
    assert mia.evaluate("location.hash") == "", "the invitation id stays in the address after it is answered"

    # a guest accepts and sees only the name and the role
    gus.goto(env.page + "?accounts=" + env.api + g_link[g_link.index("#"):])
    say(gus, r"Acme Works")
    gus.get_by_role("button", name=re.compile("Accept", re.I)).click()
    say(gus, r"guest")
    gus.goto(env.url)
    say(gus, r"Signed in as gus@guest\.test")
    # a guest has no organization screen: the name and the role, nothing else
    t = app_text(gus)
    assert re.search(r"Acme Works\s*Guest", t, re.I), t
    assert gus.get_by_role("button", name=re.compile("Acme Works")).count() == 0, "a guest can open the organization"
    for banned in ("Members", "Invitations", "Domains", "boss@acme.test", "mia@outside.test", "Delete this organization"):
        assert banned.lower() not in t.lower(), f"a guest sees {banned!r}:\n{t}"

    # role change: Mia becomes an admin
    owner.reload()
    go_to_org(owner, "Acme Works")
    row = owner.locator("tr", has_text="mia@outside.test")
    row.get_by_role("combobox").select_option(label="Admin")
    row.get_by_role("button", name=re.compile("Change the role")).click()
    say(owner, r"mia@outside\.test.*Admin|Admin.*mia@outside\.test")
    mia.reload()
    say(mia, r"Signed in as mia@outside\.test")
    go_to_org(mia, "Acme Works")
    say(mia, r"Your role: admin")

    # a domain, confirmed from a mailbox
    owner.get_by_label("Domain", exact=True).fill("acme.test")
    owner.get_by_label("Confirm from a mailbox at the domain").check()
    before = len(env.mails("admin@acme.test", "domain-confirmation"))
    owner.get_by_role("button", name="Start the claim").click()
    conf = env.next_mail("admin@acme.test", "domain-confirmation", before)
    c_link = mail_link(conf, "confirm")
    say(owner, r"acme\.test")
    # anyone holding the link, in a browser that is signed in as nobody
    anon = r.ctx().newpage()
    anon.goto(env.page + "?accounts=" + env.api + c_link[c_link.index("#"):])
    say(anon, r"Confirm acme\.test")
    anon.get_by_role("button", name=re.compile(r"^Confirm acme", re.I)).click()
    say(anon, r"acme\.test now belongs to Acme Works")
    assert anon.evaluate("location.hash") == "", "the confirmation token stays in the address"
    # the same link again is refused, in words
    again = r.ctx().newpage()
    again.goto(env.page + "?accounts=" + env.api + c_link[c_link.index("#"):])
    say(again, r"used|no longer|expired|not found")
    not_say(again, r"now belongs to")
    t = app_text(again).split("SIGN IN")[0]
    r.expect(not re.search(r"\b(410|404|invalid_|expired_|token|not_found)\b", t), f"the refusal shows a code, not words:\n{t}")
    r.expect(re.search(r"link|confirmation", t, re.I) and re.search(r"used|expired|no longer", t, re.I),
             f"the refusal does not say that the link was used or has run out:\n{t}")
    r.expect(re.search(r"nothing (was |has )?(been )?changed|not changed|no change", t, re.I),
             f"the refusal does not say whether anything was changed (CLAUDE.md, Errors a user meets):\n{t}")

    # a second person at the domain is a member
    bea_ctx = r.ctx()
    bea = bea_ctx.newpage()
    sign_in(env, bea, "bea@acme.test")
    say(bea, r"Acme Works")
    go_to_org(bea, "Acme Works")
    say(bea, r"Your role: member")

    # remove and restore her
    owner.reload()
    go_to_org(owner, "Acme Works")
    row = owner.locator("tr", has_text="bea@acme.test")
    row.get_by_role("button", name=re.compile("Remove", re.I)).click()
    # a destructive button asks once more, in the row
    sure = row.get_by_role("button", name=re.compile(r"^(Yes|Confirm|Remove)", re.I))
    until("the second step", lambda: sure.count() >= 1)
    sure.last.click()
    say(owner, r"bea@acme\.test was removed")
    # her session ended and she cannot sign in again
    bea.reload()
    say(bea, r"Send code")
    code = request_code(env, bea, "bea@acme.test")
    bea.get_by_label("Eight-digit code").fill(code)
    bea.get_by_role("button", name="Sign in", exact=True).click()
    say(bea, r"removed")
    not_say(bea, r"Signed in as")
    say(owner, r"Removed addresses.*bea@acme\.test")
    # an admin restores
    owner.get_by_role("button", name=re.compile("Restore.*bea@acme\\.test|Restore", re.I)).first.click()
    until("bea back in the members table", lambda: owner.locator("tr", has_text="bea@acme.test").count() == 1)
    sign_in(env, bea, "bea@acme.test")


def t_habits(r):
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    sign_in(env, pg, "habit@journey.test")
    ids = []
    for i in range(2):
        hid = "h_" + uuid.uuid4().hex
        ids.append(hid)
        st, body = env.api_call(c, "PUT", f"/accounts/v1/me/habits/{hid}", {
            "kind": "wording", "text": f"habit number {i} xyzzy", "count": 3, "first_at_ms": 1, "last_at_ms": 2})
        assert st in (200, 201, 204), (st, body)
    pg.reload()
    say(pg, r"habit number 0 xyzzy")
    say(pg, r"habit number 1 xyzzy")
    # clear one
    row = pg.locator("li, tr, div", has_text="habit number 0 xyzzy").last
    row.get_by_role("button", name=re.compile("Clear|Forget|Remove", re.I)).first.click()
    say(pg, r"cleared|Nothing yet|habit number 1")
    until("habit 0 to be gone", lambda: "habit number 0 xyzzy" not in app_text(pg))
    assert "habit number 1 xyzzy" in app_text(pg)
    st, body = env.api_call(c, "GET", "/accounts/v1/me/habits")
    assert [h["text"] for h in body["habits"]] == ["habit number 1 xyzzy"], body
    # clear all
    pg.get_by_role("button", name=re.compile("Clear all|Forget all|Clear everything", re.I)).click()
    if pg.get_by_role("button", name=re.compile(r"^(Yes|Confirm)", re.I)).count():
        pg.get_by_role("button", name=re.compile(r"^(Yes|Confirm)", re.I)).first.click()
    until("all habits gone", lambda: "habit number 1 xyzzy" not in app_text(pg))
    st, body = env.api_call(c, "GET", "/accounts/v1/me/habits")
    assert body["habits"] == [], body


def t_sign_out_everywhere(r):
    env = r.env
    a_ctx, b_ctx = r.ctx(), r.ctx()
    a, b = a_ctx.newpage(), b_ctx.newpage()
    sign_in(env, a, "everywhere@journey.test")
    sign_in(env, b, "everywhere@journey.test")
    a.get_by_role("button", name="Sign out everywhere").click()
    say(a, r"Send code|Sign in")
    b.reload()
    say(b, r"Send code")
    not_say(b, r"Signed in as")


def t_sign_out_here_only(r):
    env = r.env
    a_ctx, b_ctx = r.ctx(), r.ctx()
    a, b = a_ctx.newpage(), b_ctx.newpage()
    sign_in(env, a, "here@journey.test")
    sign_in(env, b, "here@journey.test")
    a.get_by_role("button", name="Sign out", exact=True).click()
    say(a, r"Send code")
    b.reload()
    say(b, r"Signed in as here@journey\.test")


def t_delete_account(r):
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    sign_in(env, pg, "doomed@journey.test")
    btn = pg.get_by_role("button", name="Delete my account")
    assert btn.is_disabled(), "the delete button is on before anything is typed"
    pg.get_by_label(re.compile("To confirm, type your email")).fill("somebody-else@journey.test")
    assert btn.is_disabled(), "the delete button is on for the wrong address"
    pg.get_by_label(re.compile("To confirm, type your email")).fill("doomed@journey.test")
    until("the delete button to be on", btn.is_enabled)
    btn.click()
    say(pg, r"Send code|deleted|signed out")
    st, body = env.api_call(c, "GET", "/accounts/v1/me")
    assert st == 401, (st, body)


def t_hostile_names(r):
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    pg.add_init_script("window.__probe = 1")
    sign_in(env, pg, "mallory@xss.test")
    pg.get_by_label("Name", exact=True).fill(XSS_NAME)
    pg.get_by_role("button", name="Save name").click()
    say(pg, r"Name saved")
    pg.get_by_label("Organization name").fill(XSS_ORG)
    pg.get_by_role("button", name="Create organization").click()
    say(pg, re.escape("<img src=x"))
    say(pg, re.escape("<b>bold</b>"))  # the owner's row in the member list shows the name
    inv = "viewer@xss.test"
    before = len(env.mails(inv, "invitation"))
    pg.get_by_label("Address to invite").fill(inv)
    pg.get_by_label("Role", exact=True).select_option(label="Guest")
    pg.get_by_role("button", name="Send invitation").click()
    mail = env.next_mail(inv, "invitation", before)
    link = mail_link(mail, "invitation")
    # the owner's own screens, then the invitee's
    v = r.ctx().newpage()
    sign_in(env, v, inv)
    v.goto(env.page + "?accounts=" + env.api + link[link.index("#"):])
    say(v, re.escape("<img src=x"))
    for p in (pg, v):
        assert p.evaluate("window.__xss") is None, "a name ran as script"
        assert p.locator("#app img[src='x'], #app script, #app b").count() == 0, "markup became elements"
    pg.goto(env.url)
    say(pg, r"Signed in as")
    t = app_text(pg)
    assert pg.get_by_label("Name", exact=True).input_value() == XSS_NAME, t
    assert pg.evaluate("window.__xss") is None
    go_to_org(pg, XSS_ORG)
    assert pg.evaluate("window.__xss") is None
    assert pg.locator("#app img").count() == 0
    v.goto(env.url)
    say(v, re.escape("<img src=x"))
    assert v.evaluate("window.__xss") is None


def t_override_ignored(r):
    env = r.env
    # served from a name that is not localhost: ?accounts= to the real service must be ignored
    c = r.ctx()
    seen = []
    pg = c.newpage()

    def stub(route):
        seen.append(route.request.url)
        cors = {"access-control-allow-origin": route.request.headers.get("origin", ""),
                "access-control-allow-credentials": "true",
                "access-control-allow-methods": "GET, POST, PUT, PATCH, DELETE",
                "access-control-allow-headers": "content-type, if-match, if-none-match"}
        if route.request.method == "OPTIONS":
            route.fulfill(status=204, headers=cors)
            return
        route.fulfill(status=401, content_type="application/json", headers=cors,
                      body='{"type":"error","error":{"type":"signed_out","message":"You are signed out.","retryable":false}}')
    c.route(re.compile(r"https://api\.helmsman\.advin\.io/.*"), stub)
    hits = []
    pg.on("request", lambda q: hits.append(q.url))
    r.page_test = f"http://page.test:{env.web_port}/account/"
    pg.goto(f"{r.page_test}?accounts={env.api}")
    say(pg, r"Sign in")
    until("a request to the page's own service", lambda: any("api.helmsman.advin.io" in u for u in hits))
    bad = [u for u in hits if u.startswith(env.api)]
    assert not bad, f"the page talked to the override from a non-localhost origin: {bad}"
    for evil in ("https://evil.example", "http://localhost.evil.example:1", "http://127.0.0.1@evil.example", "javascript:alert(1)"):
        hits.clear()
        pg.goto(f"{r.page_test}?accounts={evil}")
        say(pg, r"Sign in")
        until("a request to the page's own service", lambda: any("api.helmsman.advin.io" in u for u in hits))
        assert not [u for u in hits if urlparse(u).hostname == "evil.example"], (evil, hits)
    # and from localhost, a non-local override is ignored too
    pg2 = c.newpage()
    hits2 = []
    pg2.on("request", lambda q: hits2.append(q.url))
    pg2.goto(f"{env.page}?accounts=https://evil.example")
    say(pg2, r"Sign in")
    until("the page's own service to be asked", lambda: any("api.helmsman.advin.io" in u for u in hits2))
    assert not [u for u in hits2 if urlparse(u).hostname == "evil.example"], hits2


def narrow_walk(r, who, colleague, org_name, domain):
    env = r.env
    c = r.ctx(viewport={"width": 360, "height": 740})
    pg = c.newpage()
    pg.goto(env.url)
    say(pg, r"Send code")
    no_h_scroll(r, pg, "the sign-in screen")
    code = request_code(env, pg, who)
    no_h_scroll(r, pg, "the code screen")
    pg.get_by_label("Eight-digit code").fill(code)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"Signed in as")
    no_h_scroll(r, pg, "the account screen")
    pg.get_by_label("Organization name").fill(org_name)
    pg.get_by_role("button", name="Create organization").click()
    say(pg, r"Your role")
    no_h_scroll(r, pg, "the organization screen")
    pg.get_by_label("Address to invite").fill(colleague)
    pg.get_by_label("Role", exact=True).select_option(label="Member")
    pg.get_by_role("button", name="Send invitation").click()
    say(pg, re.escape(colleague))
    no_h_scroll(r, pg, "the organization screen with an invitation")
    pg.get_by_label("Domain", exact=True).fill(domain)
    pg.get_by_role("button", name="Start the claim").click()
    say(pg, re.escape(domain))
    no_h_scroll(r, pg, "the organization screen with a pending claim")
    # a link that is refused
    pg.goto(f"{env.page}?accounts={env.api}#confirm=" + "0" * 64)
    until("the refused link to be answered", lambda: re.search(r"\w", app_text(pg)) and "Loading" not in app_text(pg))
    no_h_scroll(r, pg, "a refused confirmation link")


def t_narrow_screen(r):
    narrow_walk(r, "narrow@journey.test", "colleague.name@company-name.example", "Narrow Works with a long name 1234",
                "narrow-example-domain.example")


def t_narrow_long_address(r):
    narrow_walk(r, "narrow.long.address.for.the.layout.test@subdomain.long-company-name.example",
                "a.very.long.address.of.a.colleague@another-quite-long-domain-name.example",
                "A rather long organization name to push the layout around 12345678901234",
                "narrow-example-domain-with-a-very-long-name-for-the-layout.example")


def t_unreachable(r):
    """A read that cannot be answered says nothing was changed (it changed nothing); a write that
    cannot be answered must not say so (it may have gone through), and keeps what was typed."""
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    sign_in(env, pg, "stopped@journey.test")
    env.stop_relay()
    pg.get_by_label("Name", exact=True).fill("Never Saved")
    pg.get_by_role("button", name="Save name").click()
    say(pg, r"did not answer|could not reach|may or may not")
    t = app_text(pg)
    r.expect(not re.search(r"nothing (was |has )?(been )?changed|not changed|no change", t, re.I),
             f"a write that got no answer claims nothing changed:\n{t}")
    assert pg.get_by_label("Name", exact=True).input_value() == "Never Saved", "the typed name was dropped"
    pg.reload()
    say(pg, r"could not reach")
    not_say(pg, r"Signed in as")


def t_unreachable_keeps_the_code(r):
    env = r.env
    pg = r.ctx().newpage()
    pg.goto(env.url)
    code = request_code(env, pg, "slowcode@journey.test")
    env.stop_relay()
    pg.get_by_label("Eight-digit code").fill(code)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"did not answer|could not reach|may or may not")
    t = app_text(pg)
    r.expect(not re.search(r"nothing (was |has )?(been )?changed|not changed|no change", t, re.I),
             f"a sign-in that got no answer claims nothing changed:\n{t}")
    assert pg.get_by_label("Eight-digit code").input_value() == code, "the typed code was dropped"
    not_say(pg, r"Signed in as")


# ---- helpers for the round-two journeys: the setup goes through the API with a
# browser context's own cookies, the thing under test through the page


def track(env, pg):
    """Every request the page makes to the service, as (METHOD, /path)."""
    log = []
    pg.on("request", lambda q: log.append((q.method, q.url[len(env.api):])) if q.url.startswith(env.api) else None)
    return log


def writes(log, since=0):
    return [x for x in log[since:] if x[0] not in ("GET", "OPTIONS")]


def at(env, frag, **q):
    base = env.page + "?accounts=" + env.api
    return base + frag


def api_login(env, ctx, email):
    """Sign a browser context in through the API (the marker cookie is the context's own)."""
    before = len(env.mails(email, "signin-code"))
    st, body = env.api_call(ctx, "POST", "/accounts/v1/signin/start", {"email": email})
    assert st == 202, (st, body)
    mail = env.next_mail(email, "signin-code", before)
    code = re.search(r"\n\s+(\d{8})\n", mail).group(1)
    st, body = env.api_call(ctx, "POST", "/accounts/v1/signin/verify", {"email": email, "code": code})
    assert st == 200, (st, body)
    return body


def api_org(env, ctx, name):
    st, body = env.api_call(ctx, "POST", "/accounts/v1/orgs", {"name": name})
    assert st == 201, (st, body)
    return body["id"]


def api_join(env, r, owner_ctx, org, email, role):
    """Invite an address, and have it accept in a context of its own, signed in."""
    before = len(env.mails(email, "invitation"))
    st, body = env.api_call(owner_ctx, "POST", f"/accounts/v1/orgs/{org}/invitations", {"email": email, "role": role})
    assert st == 201, (st, body)
    inv = body["id"]
    c = r.ctx()
    api_login(env, c, email)
    st, body = env.api_call(c, "POST", f"/accounts/v1/invitations/{inv}/accept", {})
    assert st == 200, (st, body)
    return c


def api_person(env, ctx, org, email):
    st, body = env.api_call(ctx, "GET", f"/accounts/v1/orgs/{org}/members")
    assert st == 200, (st, body)
    return next(m["person_id"] for m in body["members"] if m["email"] == email)


def api_verify_domain(env, ctx, org, domain):
    before = len(env.mails(f"admin@{domain}", "domain-confirmation"))
    st, body = env.api_call(ctx, "POST", f"/accounts/v1/orgs/{org}/domains", {"domain": domain, "method": "mailbox", "mailbox": "admin"})
    assert st == 201, (st, body)
    tok = mail_link(env.next_mail(f"admin@{domain}", "domain-confirmation", before), "confirm").split("=", 1)[1]
    st, body = env.api_call(ctx, "POST", "/accounts/v1/domains/confirm", {"token": tok})
    assert st == 200, (st, body)


def press_then_yes(pg, first, yes=r"^Yes"):
    """A button that asks first: press it, then answer the question."""
    first.click()
    b = pg.get_by_role("button", name=re.compile(yes, re.I))
    until("the question's Yes button", lambda: b.count() >= 1)
    b.first.click()


# ---- round two: the links, and what asks twice


def t_link_same_browser(r):
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    pg.goto(env.url)
    code = request_code(env, pg, "linker@journey.test")
    link = mail_link(env.mails("linker@journey.test", "signin-code")[-1], "email")
    pg2 = c.newpage()
    log = track(env, pg2)
    done = []
    pg2.on("requestfinished", lambda q: done.append(q.url) if q.url.endswith("/accounts/v1/me") else None)
    pg2.goto(at(env, link[link.index("#"):]))
    until("the page to have asked who is signed in", lambda: done)
    say(pg2, r"Press Sign in")
    assert pg2.get_by_label("Eight-digit code").input_value() == code, "the link did not fill the code"
    assert "linker@journey.test" in app_text(pg2), "the link did not fill the address"
    assert not [x for x in log if "signin" in x[1]], f"the page sent a sign-in request by itself: {log}"
    not_say(pg2, r"Signed in as")
    pg2.get_by_role("button", name="Sign in", exact=True).click()
    say(pg2, r"Signed in as linker@journey\.test")
    assert [x for x in log if x[1].endswith("/signin/verify")], log
    assert pg2.evaluate("location.hash") == "", f"the fragment is still in the address: {pg2.url}"
    assert "code=" not in pg2.url and "email=" not in pg2.url, pg2.url
    pg2.reload()
    say(pg2, r"Signed in as linker@journey\.test")


def t_link_from_another_browser(r):
    """Login CSRF: someone else's address and code, in a link, in a browser that did not ask for it."""
    env = r.env
    attacker = r.ctx()
    ap = attacker.newpage()
    ap.goto(env.url)
    code = request_code(env, ap, "attacker@evil.test")
    link = mail_link(env.mails("attacker@evil.test", "signin-code")[-1], "email")
    victim = r.ctx()
    vp = victim.newpage()
    log = track(env, vp)
    done = []
    vp.on("requestfinished", lambda q: done.append(q.url) if q.url.endswith("/accounts/v1/me") else None)
    vp.goto(at(env, link[link.index("#"):]))
    until("the page to have asked who is signed in", lambda: done)
    say(vp, r"Press Sign in")
    assert not [x for x in log if "signin" in x[1]], f"the page sent the stranger's code by itself: {log}"
    vp.get_by_role("button", name="Sign in", exact=True).click()
    say(vp, r"different browser|another browser|other browser")
    t = app_text(vp)
    assert "Signed in as" not in t, t
    r.expect(re.search(r"new code|Send a new code", t, re.I), f"it does not say what to do:\n{t}")
    r.expect(not re.search(r"other_browser|403", t), f"it shows a code, not words:\n{t}")
    st, body = env.api_call(victim, "GET", "/accounts/v1/me")
    assert st == 401, f"the victim's browser holds a session: {st} {body}"
    # no try was spent: the real owner of the code can still use it
    ap.get_by_label("Eight-digit code").fill(code)
    ap.get_by_role("button", name="Sign in", exact=True).click()
    say(ap, r"Signed in as attacker@evil\.test")


def t_hostile_link(r):
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    pg.add_init_script("window.__probe = 1")
    cases = [
        "#email=%3Cimg%20src%3Dx%20onerror%3Dwindow.__xss%3D1%3E%0A%1B%5B31mred&code=12%0A3456",
        "#email=a%3Cimg%20src%3Dx%20onerror%3Dwindow.__xss%3D1%3E%40x.test&code=%3Cscript%3Ewindow.__xss%3D1%3C%2Fscript%3E",
        "#email=%22%3E%3Cscript%3Ewindow.__xss%3D1%3C%2Fscript%3E%40x.test&code=12345678",
        "#email=bob%00%40x.test%0D%0Abcc%3Aevil%40x.test&code=1234%00",
        "#invitation=%3Cimg%20src%3Dx%20onerror%3Dwindow.__xss%3D1%3E",
        "#confirm=%3Cimg%20src%3Dx%20onerror%3Dwindow.__xss%3D1%3E%0A%1B%5B31m",
        "#email=" + "a" * 5000 + "%40x.test&code=" + "9" * 5000,
    ]
    for frag in cases:
        pg.goto(at(env, frag))
        until("the page to settle", lambda: pg.evaluate("document.querySelector('#app').children.length") > 0)
        # let the answer to anything it asked for arrive
        pg.wait_for_function("!document.body.innerText.includes('Loading')")
        t = app_text(pg)
        assert pg.evaluate("window.__xss") is None, f"{frag[:40]}: a link ran as script"
        assert pg.locator("main img, main script, main svg, main iframe").count() == 0 or pg.locator("main img[src='x']").count() == 0, "markup became elements"
        assert pg.locator("img[src='x']").count() == 0, "markup became elements"
        for bad in ("<img", "onerror", "<script", "evil@x.test", "\x1b", "\x00", "\r"):
            assert bad not in t, f"{frag[:40]}: {bad!r} is rendered:\n{t[:600]}"
        vals = pg.evaluate("[...document.querySelectorAll('#app input')].map(i => i.value)")
        for v in vals:
            assert not re.search(r"[\x00-\x1f\x7f<>]", v), f"{frag[:40]}: a field holds {v!r}"
            assert len(v) <= 254, f"{frag[:40]}: a field holds {len(v)} characters"
        assert pg.evaluate("document.documentElement.scrollWidth <= document.documentElement.clientWidth"), f"{frag[:40]}: scrolls sideways"


def t_confirm_link(r):
    env = r.env
    oc = r.ctx()
    owner = oc.newpage()
    sign_in(env, owner, "boss@confirm.test")
    owner.get_by_label("Organization name").fill("Confirm Works")
    owner.get_by_role("button", name="Create organization").click()
    say(owner, r"Your role: owner")
    owner.get_by_label("Domain", exact=True).fill("confirm.test")
    owner.get_by_label("Confirm from a mailbox at the domain").check()
    before = len(env.mails("admin@confirm.test", "domain-confirmation"))
    owner.get_by_role("button", name="Start the claim").click()
    link = mail_link(env.next_mail("admin@confirm.test", "domain-confirmation", before), "confirm")
    org = oc.pages and env.api_call(oc, "GET", "/accounts/v1/me")[1]["memberships"][0]["org"]["id"]

    def status():
        return env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}/domains")[1]["domains"][0]["status"]
    assert status() == "pending"

    anon = r.ctx().newpage()
    log = track(env, anon)
    anon.goto(at(env, link[link.index("#"):]))
    say(anon, r"Confirm confirm\.test")
    t = app_text(anon)
    assert "Confirm Works" in t and "confirm.test" in t, f"the preview shows neither organization nor domain:\n{t}"
    assert "boss@confirm.test" in t, f"the card does not say who asked:\n{t}"
    assert not re.search(r"undefined|null|\bNaN\b", t), t
    assert any(x[1].endswith("/domains/confirm/preview") for x in log), log
    assert not [x for x in log if x[1].endswith("/domains/confirm")], f"opening the link confirmed it: {log}"
    assert not writes([x for x in log if not x[1].endswith("/preview")]), f"opening the link wrote: {log}"
    assert status() == "pending", "opening the link changed the claim"
    # Do not confirm changes nothing
    n = len(log)
    anon.get_by_role("button", name=re.compile("Do not confirm", re.I)).click()
    until("the card to go", lambda: "Do not confirm" not in app_text(anon))
    assert not writes(log, n), f"Do not confirm sent something: {log[n:]}"
    assert status() == "pending", "Do not confirm changed the claim"
    assert not [x for x in log if x[1].endswith("/domains/confirm")]
    # open it again, and confirm on the press
    anon.goto(at(env, link[link.index("#"):]))
    say(anon, r"Confirm confirm\.test")
    n = len(log)
    anon.get_by_role("button", name=re.compile(r"^Confirm confirm", re.I)).click()
    say(anon, r"confirm\.test now belongs to Confirm Works")
    assert [x for x in log[n:] if x[1].endswith("/domains/confirm")], log[n:]
    assert status() == "verified"
    assert anon.evaluate("location.hash") == ""
    # a second open says it is used
    again = r.ctx().newpage()
    again.goto(at(env, link[link.index("#"):]))
    say(again, r"used|no longer|expired")
    t = app_text(again)
    assert "Confirm confirm.test" not in t
    r.expect(re.search(r"used", t, re.I), f"a used link does not say it was used:\n{t}")
    r.expect(not re.search(r"\b(404|410|not_found|invalid_)\b", t), f"a code, not words:\n{t}")


def t_leave_and_sole_owner(r):
    env = r.env
    oc = r.ctx()
    api_login(env, oc, "owner@leave.test")
    org = api_org(env, oc, "Leave Team")
    mc = api_join(env, r, oc, org, "mem@leave.test", "member")
    # a member leaves: ends on "You left Leave Team" with no error
    mp = mc.newpage()
    mp.goto(env.url)
    say(mp, r"Signed in as mem@leave\.test")
    go_to_org(mp, "Leave Team")
    press_then_yes(mp, mp.get_by_role("button", name=re.compile(r"^Leave Leave Team")))
    say(mp, r"You left Leave Team")
    assert mp.locator("[role=alert], .banner.bad").count() == 0, f"an error is shown after leaving:\n{app_text(mp)}"
    st, body = env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}/members")
    assert "mem@leave.test" not in [m["email"] for m in body["members"]], body
    # the only owner with someone else there cannot leave
    mc2 = api_join(env, r, oc, org, "mem2@leave.test", "member")
    op = oc.newpage()
    op.goto(env.url)
    say(op, r"Signed in as owner@leave\.test")
    go_to_org(op, "Leave Team")
    n = 0
    first = op.get_by_role("button", name=re.compile(r"^Leave Leave Team"))
    first.click()
    yes = op.get_by_role("button", name=re.compile(r"^Yes", re.I))
    if yes.count():
        yes.first.click()
    say(op, r"only owner|last owner|sole owner|another owner|make someone else")
    leave_hint = op.locator("div.blk", has=op.get_by_role("button", name=re.compile(r"^Leave Leave Team"))).inner_text()
    r.expect(not re.search(r"while others are members", leave_hint, re.I),
             f"the standing line under Leave says the only owner cannot leave 'while others are members', and the result says it cannot leave alone either:\n{leave_hint}")
    st, body = env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}")
    assert st == 200, "the only owner left"
    # the only owner alone cannot leave and is told to delete the organization
    oc2 = r.ctx()
    api_login(env, oc2, "solo@leave.test")
    org2 = api_org(env, oc2, "Solo Team")
    sp = oc2.newpage()
    sp.goto(env.url)
    say(sp, r"Signed in as solo@leave\.test")
    go_to_org(sp, "Solo Team")
    sp.get_by_role("button", name=re.compile(r"^Leave Solo Team")).click()
    yes = sp.get_by_role("button", name=re.compile(r"^Yes", re.I))
    if yes.count():
        yes.first.click()
    say(sp, r"delete")
    t = app_text(sp)
    assert re.search(r"delete (the|this|your) organization|delete it", t, re.I), f"it does not tell the owner to delete the organization:\n{t}"
    assert "You left" not in t
    st, body = env.api_call(oc2, "GET", f"/accounts/v1/orgs/{org2}")
    assert st == 200, "the only owner left"


def t_asks_twice(r):
    """Self-demotion and merge: the first press sends nothing."""
    env = r.env
    oc = r.ctx()
    api_login(env, oc, "boss@twice.test")
    org = api_org(env, oc, "Twice Works")
    co = api_join(env, r, oc, org, "co@outside.test", "member")
    me = env.api_call(oc, "GET", "/accounts/v1/me")[1]["person"]["id"]
    co_id = api_person(env, oc, org, "co@outside.test")
    st, body = env.api_call(oc, "PATCH", f"/accounts/v1/orgs/{org}/members/{co_id}", {"role": "owner"})
    assert st == 200, (st, body)
    pg = oc.newpage()
    log = track(env, pg)
    pg.goto(env.url)
    say(pg, r"Signed in as boss@twice\.test")
    go_to_org(pg, "Twice Works")
    row = pg.locator("tr", has_text="boss@twice.test")
    row.get_by_role("combobox").select_option(label="Admin")
    n = len(log)
    row.get_by_role("button", name=re.compile("Change the role")).click()
    until("a question", lambda: pg.get_by_role("button", name=re.compile(r"^Yes", re.I)).count() >= 1)
    assert not writes(log, n), f"the first press of a self-demotion sent: {log[n:]}"
    st, body = env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}/members")
    assert next(m["role"] for m in body["members"] if m["person_id"] == me) == "owner", "demoted on the first press"
    pg.get_by_role("button", name=re.compile(r"^Yes", re.I)).first.click()
    until("the demotion to be sent", lambda: [x for x in log[n:] if x[0] == "PATCH"])
    until("the role to change", lambda: next(m["role"] for m in env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}/members")[1]["members"] if m["person_id"] == me) == "admin")

    # merge: a domain organization and a team whose people are all at the domain
    dc = r.ctx()
    api_login(env, dc, "boss@merge.test")
    dom = api_org(env, dc, "Merge Home")
    api_verify_domain(env, dc, dom, "merge.test")
    # the boss is a member by domain now; make a team with only domain addresses (the boss, owner of both)
    team = api_org(env, dc, "Merge Team")
    pg2 = dc.newpage()
    log2 = track(env, pg2)
    pg2.goto(env.url)
    say(pg2, r"Signed in as boss@merge\.test")
    go_to_org(pg2, "Merge Home")
    say(pg2, r"An organization you own")
    pg2.get_by_label("An organization you own").select_option(label="Merge Team")
    n = len(log2)
    pg2.get_by_role("button", name=re.compile(r"^Merge into Merge Home")).click()
    until("the question", lambda: pg2.get_by_role("button", name=re.compile(r"^Yes, merge", re.I)).count() == 1)
    assert not writes(log2, n), f"the first press of Merge sent: {log2[n:]}"
    assert env.api_call(dc, "GET", f"/accounts/v1/orgs/{team}")[0] == 200, "the team was merged on the first press"
    pg2.get_by_role("button", name=re.compile(r"^Yes, merge", re.I)).click()
    until("the merge to be sent", lambda: [x for x in log2[n:] if x[1].endswith("/merge")])
    until("the team to be gone", lambda: env.api_call(dc, "GET", f"/accounts/v1/orgs/{team}")[0] == 404)


def t_remove_buttons(r):
    env = r.env
    oc = r.ctx()
    api_login(env, oc, "own1@roles.test")
    org = api_org(env, oc, "Roles Works")
    o2 = api_join(env, r, oc, org, "own2@roles.test", "member")
    st, _ = env.api_call(oc, "PATCH", f"/accounts/v1/orgs/{org}/members/{api_person(env, oc, org, 'own2@roles.test')}", {"role": "owner"})
    assert st == 200
    a1 = api_join(env, r, oc, org, "adm1@roles.test", "admin")
    api_join(env, r, oc, org, "adm2@roles.test", "admin")
    api_join(env, r, oc, org, "mem@roles.test", "member")

    def remove_buttons(pg):
        go_to_org(pg, "Roles Works")
        say(pg, r"Joined")
        return {e: pg.locator("tr", has_text=e).get_by_role("button", name=re.compile("^Remove")).count()
                for e in ("own1@roles.test", "own2@roles.test", "adm1@roles.test", "adm2@roles.test", "mem@roles.test")}
    ap = a1.newpage()
    ap.goto(env.url)
    say(ap, r"Signed in as adm1@roles\.test")
    got = remove_buttons(ap)
    assert got["own1@roles.test"] == 0 and got["own2@roles.test"] == 0, f"an admin is offered Remove on an owner: {got}"
    assert got["adm2@roles.test"] == 1 and got["mem@roles.test"] == 1, f"an admin is not offered Remove on an admin or a member: {got}"
    assert got["adm1@roles.test"] == 0, f"an admin is offered Remove on themselves: {got}"
    # an owner is offered it on the other owner
    op = oc.newpage()
    op.goto(env.url)
    say(op, r"Signed in as own1@roles\.test")
    got = remove_buttons(op)
    assert got["own2@roles.test"] == 1 and got["adm1@roles.test"] == 1, f"an owner is not offered Remove on an owner and an admin: {got}"


def t_eight_digits(r):
    env = r.env
    c = r.ctx(viewport={"width": 360, "height": 740})
    pg = c.newpage()
    pg.goto(env.url)
    code = request_code(env, pg, "narrow8@journey.test")
    assert len(code) == 8, code
    f = pg.get_by_label("Eight-digit code")
    f.fill(code)
    no_h_scroll(r, pg, "the code screen with eight digits typed")
    box = f.bounding_box()
    assert box and box["x"] >= 0 and box["x"] + box["width"] <= 360, f"the code field leaves the screen: {box}"
    shown = pg.evaluate("(() => { const i = document.querySelector('input.code'); return i.scrollWidth <= i.clientWidth; })()")
    assert shown, "the eight digits do not fit in their field"
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"Signed in as narrow8@journey\.test")


def t_six_digits_refused(r):
    env = r.env
    pg = r.ctx().newpage()
    log = track(env, pg)
    pg.goto(env.url)
    code = request_code(env, pg, "short@journey.test")
    for typed in ("123456", code[:7], "abcdefgh", "1234 5678", ""):
        n = len(log)
        pg.get_by_label("Eight-digit code").fill(typed)
        pg.get_by_role("button", name="Sign in", exact=True).click()
        say(pg, r"eight digits")
        assert not [x for x in log[n:] if "signin" in x[1]], f"{typed!r}: a request was sent: {log[n:]}"
        t = app_text(pg)
        assert not re.search(r"tries left|wrong_code|\b4\d\d\b", t), f"{typed!r}: {t}"
    # no try was spent by those: the real code still signs in with all five
    pg.get_by_label("Eight-digit code").fill(code)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"Signed in as short@journey\.test")


def t_wait_messages(r):
    """rate_limited on making an organization, on invitations and on confirmations is said as a wait."""
    env = r.env
    oc = r.ctx()
    api_login(env, oc, "busy@limits.test")
    for i in range(5):
        api_org(env, oc, f"Org {i}")
    pg = oc.newpage()
    pg.goto(env.url)
    say(pg, r"Signed in as busy@limits\.test")
    pg.get_by_label("Organization name").fill("The sixth")
    pg.get_by_role("button", name="Create organization").click()
    say(pg, r"wait|try again|later|tomorrow|too many")
    t = app_text(pg)
    assert not re.search(r"rate_limited|\b429\b|retry_after", t), f"a raw code is shown:\n{t}"
    st, body = env.api_call(oc, "GET", "/accounts/v1/me")
    assert len(body["memberships"]) == 5, "a sixth organization was made"
    assert "The sixth" not in [m["org"]["name"] for m in body["memberships"]]
    # invitations: 50 an hour for one organization
    org = body["memberships"][0]["org"]["id"]
    for i in range(50):
        st, b = env.api_call(oc, "POST", f"/accounts/v1/orgs/{org}/invitations", {"email": f"g{i}@inv.test", "role": "guest"})
        assert st == 201, (i, st, b)
    pg.reload()
    say(pg, r"Signed in as")
    go_to_org(pg, body["memberships"][0]["org"]["name"])
    say(pg, r"Address to invite")
    pg.get_by_label("Address to invite").fill("one-too-many@inv.test")
    pg.get_by_role("button", name="Send invitation").click()
    say(pg, r"wait|try again|later|too many")
    t = app_text(pg)
    assert not re.search(r"rate_limited|\b429\b|retry_after", t), f"a raw code is shown:\n{t}"
    assert not env.mails("one-too-many@inv.test", "invitation"), "an invitation was sent past the limit"
    # confirmations: 10 an hour for one organization
    for i in range(10):
        st, b = env.api_call(oc, "POST", f"/accounts/v1/orgs/{org}/domains", {"domain": f"d{i}.example", "method": "mailbox", "mailbox": "admin"})
        assert st == 201, (i, st, b)
    pg.get_by_label("Domain", exact=True).fill("eleventh.example")
    pg.get_by_label("Confirm from a mailbox at the domain").check()
    pg.get_by_role("button", name="Start the claim").click()
    say(pg, r"wait|try again|later|too many")
    t = app_text(pg)
    assert not re.search(r"rate_limited|\b429\b|retry_after", t), f"a raw code is shown:\n{t}"
    assert not env.mails("admin@eleventh.example", "domain-confirmation"), "a confirmation was sent past the limit"


def t_confirm_card_without_asker(r):
    """A preview with no asked_by (an older service) still reads well."""
    env = r.env
    pg = r.ctx().newpage()

    def preview(route):
        route.fulfill(status=200, content_type="application/json",
                      headers={"access-control-allow-origin": route.request.headers.get("origin", ""),
                               "access-control-allow-credentials": "true"},
                      body=json.dumps({"domain": "old.example", "org": {"id": "o_" + "0" * 32, "name": "Old Works"}, "mailbox": "admin"}))
    pg.route(re.compile(r".*/accounts/v1/domains/confirm/preview$"), preview)
    pg.goto(at(env, "#confirm=" + "a" * 64))
    say(pg, r"Confirm old\.example")
    t = app_text(pg)
    assert "Old Works" in t, t
    assert not re.search(r"undefined|null|\bNaN\b|\bat Old Works", t), f"the card shows a hole where the asker was:\n{t}"


def t_delete_org_release_and_require(r):
    env = r.env
    oc = r.ctx()
    api_login(env, oc, "boss@settings.test")
    org = api_org(env, oc, "Settings Works")
    api_verify_domain(env, oc, org, "settings.test")
    pg = oc.newpage()
    log = track(env, pg)
    pg.goto(env.url)
    say(pg, r"Signed in as boss@settings\.test")
    go_to_org(pg, "Settings Works")
    say(pg, r"settings\.test\s*VERIFIED|VERIFIED")
    # require organization sign-in
    sw = pg.get_by_role("switch", name=re.compile("Require organization sign-in", re.I))
    until("the switch to be on offer", sw.is_enabled)
    sw.check()
    until("the setting to be kept", lambda: env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}")[1]["require_org_sign_in"] is True)
    pg.reload()
    say(pg, r"Signed in as")
    go_to_org(pg, "Settings Works")
    assert pg.get_by_role("switch", name=re.compile("Require organization sign-in", re.I)).is_checked(), "the switch is off after a reload"
    pg.get_by_role("switch", name=re.compile("Require organization sign-in", re.I)).uncheck()
    until("the setting to be cleared", lambda: env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}")[1]["require_org_sign_in"] is False)
    # release the domain
    n = len(log)
    press_then_yes(pg, pg.get_by_role("button", name=re.compile(r"^Release")))
    until("the claim to be released", lambda: env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}/domains")[1]["domains"] == [])
    assert [x for x in log[n:] if x[0] == "DELETE" and "/domains/" in x[1]], log[n:]
    # delete the organization
    n = len(log)
    first = pg.get_by_role("button", name=re.compile(r"^Delete organization"))
    first.click()
    until("the question", lambda: pg.get_by_role("button", name=re.compile(r"^Yes", re.I)).count() >= 1)
    assert env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}")[0] == 200, "deleted on the first press"
    assert not writes(log, n), f"the first press sent: {log[n:]}"
    pg.get_by_role("button", name=re.compile(r"^Yes", re.I)).first.click()
    until("the organization to be gone", lambda: env.api_call(oc, "GET", f"/accounts/v1/orgs/{org}")[0] == 404)
    say(pg, r"deleted|Settings Works")
    assert pg.locator("[role=alert], .banner.bad").count() == 0, f"an error after deleting:\n{app_text(pg)}"


CHECKS = [
    ("sign in by code: wrong code shows the tries left", t_sign_in_code),
    ("eight digits fit the code field at 360 px", t_eight_digits),
    ("a six-digit, short or lettered code is refused by the page, with no request", t_six_digits_refused),
    ("the sixth organization in a day, the 51st invitation and the 11th confirmation say to wait", t_wait_messages),
    ("a confirmation preview with no asker still reads well", t_confirm_card_without_asker),
    ("a sixth code in an hour is refused in plain words", t_rate_limited),
    ("a link opened in the same browser fills the code and waits for Sign in", t_link_same_browser),
    ("a stranger's link in another browser does not sign in, and says why", t_link_from_another_browser),
    ("a hostile link is never rendered", t_hostile_link),
    ("a domain link previews, changes nothing until Confirm, and is used once", t_confirm_link),
    ("leaving an organization, and the only owner", t_leave_and_sole_owner),
    ("self-demotion and merge need a second press", t_asks_twice),
    ("Remove is offered to an admin on admins and members, never on an owner", t_remove_buttons),
    ("require organization sign-in, release a domain, delete an organization", t_delete_org_release_and_require),
    ("a name is kept over a reload", t_name_persists),
    ("the keyboard alone signs in", t_keyboard_only),
    ("a team: invitations, roles, the wrong person, a guest, a domain, removal and restoring", t_team_journey),
    ("habits are listed and cleared", t_habits),
    ("sign out here ends only this browser", t_sign_out_here_only),
    ("sign out everywhere ends another browser's session", t_sign_out_everywhere),
    ("delete the account with a typed confirmation", t_delete_account),
    ("hostile names render as text", t_hostile_names),
    ("the ?accounts= override is ignored off localhost", t_override_ignored),
    ("360 px wide: no sideways scroll on any screen", t_narrow_screen),
    ("360 px wide: long addresses and long names do not scroll sideways", t_narrow_long_address),
    ("a write the service does not answer does not claim nothing changed", t_unreachable),
    ("a sign-in the service does not answer keeps the typed code", t_unreachable_keeps_the_code),
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--docs", default=str(ROOT / "docs"))
    ap.add_argument("--out", default=str(ROOT / "target" / "account-smoke"))
    ap.add_argument("--only", default="", help="run only checks whose name contains this")
    args = ap.parse_args()
    relay_bin = os.environ.get("HELMSMAN_ACCOUNTS_RELAY_BIN", "")
    if not relay_bin:
        print("account-smoke: SKIPPED (HELMSMAN_ACCOUNTS_RELAY_BIN is not set; it names the agent-relay-local binary "
              "that serves the accounts protocol, and nothing else is looked for)")
        return 0
    if not (os.path.isfile(relay_bin) and os.access(relay_bin, os.X_OK)):
        print(f"account-smoke: FAILED: HELMSMAN_ACCOUNTS_RELAY_BIN={relay_bin} is not an executable file")
        return 1
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("account-smoke: FAILED: Playwright is not installed for this python (pip install playwright; python3 -m playwright install chromium)")
        return 1
    out = Path(args.out).resolve()
    env = Env(relay_bin, Path(args.docs).resolve(), out)
    rc = 1
    try:
        env.start()
        with sync_playwright() as p:
            browser = p.chromium.launch(args=[f"--host-resolver-rules=MAP page.test 127.0.0.1"])
            try:
                run = Run(env, browser, out)
                for name, fn in CHECKS:
                    if args.only in name:
                        run.check(name, fn)
            finally:
                browser.close()
        print(f"\naccount-smoke: {len(run.passed)} passed, {len(run.failed)} failed")
        rc = 1 if run.failed else 0
    except Exception:  # noqa: BLE001
        traceback.print_exc()
        rc = 1
    finally:
        env.stop()
    return rc


if __name__ == "__main__":
    sys.exit(main())
