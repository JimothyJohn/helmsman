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
    return pg.evaluate("document.querySelector('#banner').innerText + '\\n' + document.querySelector('#app').innerText")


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
    pg.get_by_label("Six-digit code").wait_for()
    return re.search(r"\n\s+(\d{6})\n", mail).group(1)


def sign_in(env, pg, email):
    pg.goto(env.url)
    code = request_code(env, pg, email)
    pg.get_by_label("Six-digit code").fill(code)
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
    code = request_code(env, pg, "signer@journey.test")
    wrong = "000000" if code != "000000" else "111111"
    pg.get_by_label("Six-digit code").fill(wrong)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"4 tries left")
    pg.get_by_label("Six-digit code").fill(wrong)
    pg.get_by_role("button", name="Sign in", exact=True).click()
    say(pg, r"3 tries left")
    pg.get_by_label("Six-digit code").fill(code)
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


def t_email_link_and_fragment(r):
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    pg.goto(env.url)
    request_code(env, pg, "linker@journey.test")
    mail = env.mails("linker@journey.test", "signin-code")[-1]
    link = mail_link(mail, "email")
    assert "code=" in link
    pg2 = r.ctx().newpage()
    pg2.goto(link + f"&accounts={env.api}")  # the override must come before the fragment
    pg2.goto(env.page + "?accounts=" + env.api + link[link.index("#"):])
    say(pg2, r"Signed in as linker@journey\.test")
    h = pg2.evaluate("location.hash")
    assert h == "", f"the fragment is still in the address: {h!r} ({pg2.url})"
    assert "code=" not in pg2.url and "email=" not in pg2.url, pg2.url
    hist = pg2.evaluate("history.length")
    pg2.reload()
    say(pg2, r"Signed in as linker@journey\.test")
    assert pg2.evaluate("location.hash") == ""
    del hist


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
    code = re.search(r"\n\s+(\d{6})\n", mail).group(1)
    pg.get_by_label("Six-digit code").wait_for()
    tab_to("Six-digit code")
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
    mia.get_by_label("Six-digit code").fill(code)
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
    say(anon, r"acme\.test now belongs to Acme Works")
    assert anon.evaluate("location.hash") == "", "the confirmation token stays in the address"
    # the same link again is refused, in words
    again = r.ctx().newpage()
    again.goto(env.page + "?accounts=" + env.api + c_link[c_link.index("#"):])
    until("the reused link to be answered", lambda: "Loading" not in app_text(again) and re.search(r"\w", app_text(again)))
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
    bea.get_by_label("Six-digit code").fill(code)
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
    pg.get_by_label("Six-digit code").fill(code)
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
    env = r.env
    c = r.ctx()
    pg = c.newpage()
    sign_in(env, pg, "stopped@journey.test")
    env.stop_relay()
    pg.get_by_label("Name", exact=True).fill("Never Saved")
    pg.get_by_role("button", name="Save name").click()
    say(pg, r"could not reach")
    say(pg, r"nothing was changed|nothing has changed|not changed|nothing changed")
    pg.reload()
    say(pg, r"could not reach")
    not_say(pg, r"Signed in as")
    # the sign-in screen too


CHECKS = [
    ("sign in by code: wrong code shows the tries left", t_sign_in_code),
    ("a sixth code in an hour is refused in plain words", t_rate_limited),
    ("the emailed link signs in and leaves no fragment", t_email_link_and_fragment),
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
    ("the service not answering is said in plain words", t_unreachable),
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
