// The account page: sign in with a code, your details, your organizations.
// The browser client of the accounts service; every address, name and
// message from it is put on the page with textContent, never as markup.
(function () {
  'use strict';

  // Accounts are on for a copy of the site when site.js says so (the one
  // switch, HELMSMAN_ACCOUNTS near its top), or when this page is served from
  // this machine with a local ?accounts= address. Otherwise the page says
  // so and asks the service nothing.
  var localHost = /^(localhost|127\.0\.0\.1|\[::1\])$/.test(location.hostname);
  var localOverride = localHost && /^http:\/\/(127\.0\.0\.1|localhost)(:[0-9]{1,5})?$/.test(new URLSearchParams(location.search).get('accounts') || '');
  if (window.HELMSMAN_ACCOUNTS !== true && !localOverride) {
    var intro = document.getElementById('intro');
    if (intro) { intro.textContent = 'Accounts are not available on this site.'; }
    var offApp = document.getElementById('app');
    if (offApp) { offApp.textContent = ''; }
    var keep = document.querySelector('section.keep');
    if (keep) { keep.hidden = true; }
    return;
  }

  var app = document.getElementById('app');
  var bannerHost = document.getElementById('banner');
  var NET = 'Could not reach the Helmsman service. Nothing was changed. Check your connection and try again.';
  var NET_WRITE = 'The Helmsman service did not answer, so this may or may not have gone through. Reload the page to see where things stand, then try again.';
  var SLOW = 'The Helmsman service took too long to answer, so the request timed out. Nothing was changed. Try again.';
  var SLOW_WRITE = 'The Helmsman service took too long to answer, so the request timed out and may or may not have gone through. Reload the page to see where things stand, then try again.';
  var ROLES = { owner: 'Owner', admin: 'Admin', member: 'Member', guest: 'Guest' };
  var MAILBOXES = ['admin', 'administrator', 'webmaster', 'hostmaster', 'postmaster'];

  // Where the accounts service is: the page's own meta tag (the address a
  // publish step sets for production or staging), and a local address only
  // when this page itself is served from this machine.
  function apiBase() {
    var m = document.querySelector('meta[name="helmsman-accounts"]');
    var base = (m && m.content) || 'https://api.helmsman.advin.io';
    var host = location.hostname;
    if (host === 'localhost' || host === '127.0.0.1' || host === '[::1]') {
      var q = new URLSearchParams(location.search).get('accounts');
      if (q && /^http:\/\/(127\.0\.0\.1|localhost)(:[0-9]{1,5})?$/.test(q)) { base = q; }
    }
    return base.replace(/\/+$/, '');
  }
  var BASE = apiBase();

  var me = null;
  var wantedInvitation = null;

  // ---- small helpers -------------------------------------------------

  // A name, address or domain that came from the service and sits inside a
  // sentence is wrapped with B(). fillText turns each wrapped value into a
  // <bdi> element, so a direction control inside a name cannot reorder the
  // words around it. The markers are private-use characters; attributes get
  // the text without them.
  var B0 = '\uE000', B1 = '\uE001';
  function B(x) { return B0 + String(x === null || x === undefined ? '' : x).replace(/[\uE000\uE001]/g, '') + B1; }
  function plain(t) { return String(t).replace(/[\uE000\uE001]/g, ''); }
  function fillText(el, t) {
    while (el.firstChild) { el.removeChild(el.firstChild); }
    var parts = String(t === null || t === undefined ? '' : t).split(B0);
    if (parts[0]) { el.appendChild(document.createTextNode(plain(parts[0]))); }
    for (var i = 1; i < parts.length; i++) {
      var j = parts[i].indexOf(B1);
      if (j < 0) { el.appendChild(document.createTextNode(plain(parts[i]))); continue; }
      var b = document.createElement('bdi');
      b.textContent = parts[i].slice(0, j);
      el.appendChild(b);
      var rest = plain(parts[i].slice(j + 1));
      if (rest) { el.appendChild(document.createTextNode(rest)); }
    }
  }

  function h(tag, props) {
    var el = document.createElement(tag);
    var p = props || {};
    Object.keys(p).forEach(function (k) {
      var v = p[k];
      if (v === null || v === undefined || v === false) { return; }
      if (k === 'text') { fillText(el, v); }
      else if (k === 'on') { Object.keys(v).forEach(function (ev) { el.addEventListener(ev, v[ev]); }); }
      else { el.setAttribute(k, v === true ? '' : plain(v)); }
    });
    for (var i = 2; i < arguments.length; i++) {
      var kid = arguments[i];
      if (kid === null || kid === undefined || kid === false) { continue; }
      el.appendChild(typeof kid === 'string' ? document.createTextNode(kid) : kid);
    }
    return el;
  }
  function clear(el) { while (el.firstChild) { el.removeChild(el.firstChild); } }
  var uid = 0;
  function nextId(p) { uid += 1; return p + uid; }
  function role(r) { return ROLES[r] || r; }
  function date(ms) { return ms ? new Date(ms).toLocaleDateString() : ''; }
  function domainOf(addr) { return String(addr || '').split('@').pop().toLowerCase(); }
  // An address read from a link is shown only when it looks like one.
  function looksLikeEmail(s) {
    return typeof s === 'string' && s.length <= 254 && /^[^@\s<>,;"\\]+@[^@\s<>,;"\\]+\.[^@\s<>,;"\\]+$/.test(s) && !/[\u0000-\u001f\u007f-\u009f]/.test(s);
  }
  function cleanEmail(s) { return String(s || '').trim().toLowerCase(); }
  function wait(s) {
    if (s < 90) { return s + ' seconds'; }
    if (s < 5400) { return Math.ceil(s / 60) + ' minutes'; }
    return Math.ceil(s / 3600) + ' hours';
  }

  function field(label, input, hint) {
    if (!input.id) { input.id = nextId('f'); }
    var hid = null;
    if (hint) { hid = input.id + '-hint'; input.setAttribute('aria-describedby', hid); }
    return h('div', { class: 'field' },
      h('label', { for: input.id, text: label }),
      input,
      hint ? h('p', { class: 'hint', id: hid, text: hint }) : null);
  }
  function button(text, onclick, cls, extra) {
    var b = h('button', Object.assign({ type: 'button', class: 'btn ' + (cls || ''), text: text }, extra || {}));
    if (onclick) { b.addEventListener('click', onclick); }
    return b;
  }
  function note() { return h('p', { class: 'note', role: 'status', 'aria-live': 'polite' }); }
  function say(el, text, bad) {
    el.setAttribute('aria-live', bad ? 'assertive' : 'polite');
    fillText(el, text || '');
    el.className = 'note' + (text ? (bad ? ' bad' : ' good') : '');
  }
  function busy(btn, label, work) {
    var old = btn.textContent;
    btn.disabled = true;
    btn.textContent = label;
    return work().then(function (r) { btn.disabled = false; btn.textContent = old; return r; },
      function (e) { btn.disabled = false; btn.textContent = old; throw e; });
  }
  function form(children, onsubmit) {
    var f = h('form', { novalidate: true });
    children.forEach(function (c) { f.appendChild(c); });
    f.addEventListener('submit', function (e) { e.preventDefault(); onsubmit(f); });
    return f;
  }

  // A button that asks once, in the page, before it does something that
  // cannot be taken back.
  function askButton(label, question, yes, onyes, aria) {
    var host = h('span', { class: 'ask' });
    function rest() {
      clear(host);
      host.appendChild(button(label, ask, 'danger small', aria ? { 'aria-label': aria } : {}));
    }
    function ask() {
      clear(host);
      var no = button('Cancel', function () { rest(); host.firstChild.focus(); }, 'small');
      var go = button(yes, function () { go.disabled = true; no.disabled = true; onyes(); }, 'danger go small');
      host.appendChild(h('span', { role: 'group', 'aria-label': question },
        h('span', { text: question + ' ' }), go, document.createTextNode(' '), no));
      no.focus();
    }
    rest();
    return host;
  }

  // ---- talking to the service ---------------------------------------

  function errFrom(res, d) {
    var e = (d && d.error) || {};
    var msg = e.message;
    if (!msg) {
      if (res.status === 401) { msg = 'You are not signed in. Sign in again.'; }
      else if (e.type && res.status < 500) { msg = 'The service refused that request, and nothing was changed.'; }
      else { msg = 'The service had a problem or answered in a way this page could not read, so this may not have been done. Reload the page to see where things stand.'; }
    }
    if (e.type === 'wrong_code' && typeof e.tries_left === 'number' && !/[0-9]/.test(msg)) {
      msg += ' ' + e.tries_left + ' ' + (e.tries_left === 1 ? 'try' : 'tries') + ' left.';
    }
    if (e.type === 'rate_limited' && typeof e.retry_after_s === 'number' && !/second|minute|hour/.test(msg)) {
      msg += ' Try again in ' + wait(e.retry_after_s) + '.';
    } else if (e.type === 'rate_limited' && !/try again|wait/i.test(msg)) {
      msg += ' Wait a while and try again.';
    }
    return { type: e.type || 'error', message: msg, tries_left: e.tries_left, retry_after_s: e.retry_after_s };
  }

  function api(method, path, body) {
    var opt = { method: method, credentials: 'include', headers: {} };
    var timer = null;
    var hadSession = !!me;
    var timedOut = false;
    if (typeof AbortController === 'function') {
      var ac = new AbortController();
      opt.signal = ac.signal;
      timer = setTimeout(function () { timedOut = true; ac.abort(); }, 30000);
    }
    if (body !== undefined) { opt.headers['content-type'] = 'application/json'; opt.body = JSON.stringify(body); }
    return fetch(BASE + '/accounts/v1' + path, opt).then(function (r) {
      if (timer) { clearTimeout(timer); }
      if (r.status === 204) { return { ok: true, status: 204, data: null }; }
      return r.json().then(function (d) { return d; }, function () { return null; }).then(function (d) {
        return r.ok ? { ok: true, status: r.status, data: d } : { ok: false, status: r.status, err: errFrom(r, d) };
      });
    }, function () {
      if (timer) { clearTimeout(timer); }
      var read = method === 'GET';
      return { ok: false, status: 0, err: { type: timedOut ? 'timeout' : 'network', message: timedOut ? (read ? SLOW : SLOW_WRITE) : (read ? NET : NET_WRITE) } };
    }).then(function (res) {
      if (!res.ok && res.err.type === 'signed_out' && me) {
        me = null;
        signedOut({ notice: 'Your sign-in has ended, and nothing was changed. Sign in again to carry on.', bad: true });
        res.gone = true;
      } else if (hadSession && !me) {
        // The sign-in ended (or the person left) while this request was out:
        // whatever drew it must not go on drawing from a cleared account.
        res.gone = true;
      }
      return res;
    });
  }
  function noAnswer(err) { return !!err && (err.type === 'network' || err.type === 'timeout'); }
  function enc(s) { return encodeURIComponent(s); }

  function setView(node) {
    clear(app);
    app.appendChild(node);
  }
  function banner(text, bad) {
    clear(bannerHost);
    if (!text) { return; }
    bannerHost.appendChild(h('div', { class: 'banner ' + (bad ? 'bad' : 'good'), role: bad ? 'alert' : 'status' },
      h('p', { text: text })));
  }
  // A confirmation card that is open keeps the focus: whatever else finishes
  // loading must not take it away.
  function cardOpen() { return !!confirmHost.querySelector('h2'); }
  function focusUnlessCard(el) { if (!cardOpen()) { el.focus(); } }
  function focusHeading(root) {
    var t = root.querySelector('h2');
    if (t) { t.setAttribute('tabindex', '-1'); focusUnlessCard(t); }
  }

  // ---- signed out ------------------------------------------------------

  function signedOut(opts) {
    opts = opts || {};
    var card = h('div', { class: 'card' });
    setView(card);

    function stepEmail(email, notice, bad) {
      clear(card);
      var input = h('input', { type: 'email', autocomplete: 'email', inputmode: 'email', maxlength: '254', required: true, value: email || '', autocapitalize: 'none', spellcheck: 'false' });
      var msg = note();
      var send = button('Send code', null, 'primary', { type: 'submit' });
      card.appendChild(h('h2', { text: 'Sign in' }));
      card.appendChild(h('p', { text: 'Enter your email address and we send you an eight-digit code. There is no password, and the first sign-in makes your account.' }));
      card.appendChild(form([field('Email address', input), send, msg], function () {
        var addr = cleanEmail(input.value);
        if (!addr) { say(msg, 'Enter your email address first.', true); input.focus(); return; }
        say(msg, '');
        busy(send, 'Sending', function () { return api('POST', '/signin/start', { email: addr }); }).then(function (res) {
          if (res.gone) { return; }
          if (res.ok) { stepCode(addr, 'We sent an eight-digit code to ' + B(addr) + '. It works for 10 minutes.', false); }
          else { say(msg, res.err.message, true); input.focus(); }
        });
      }));
      if (notice) { say(msg, notice, bad); }
      if (!opts.noFocus) { focusHeading(card); }
    }

    function stepCode(email, notice, bad, code) {
      clear(card);
      var input = h('input', { type: 'text', class: 'code', inputmode: 'numeric', autocomplete: 'one-time-code', maxlength: '8', pattern: '[0-9]*', value: code || '' });
      var msg = note();
      var go = button('Sign in', null, 'primary', { type: 'submit' });
      var again = button('Send a new code', function () {
        say(msg, '');
        busy(again, 'Sending', function () { return api('POST', '/signin/start', { email: email }); }).then(function (res) {
          if (res.gone) { return; }
          if (res.ok) { input.value = ''; say(msg, 'We sent a new code to ' + B(email) + '. The earlier one no longer works.'); input.focus(); }
          else { say(msg, res.err.message, true); }
        });
      }, 'small');
      var other = button('Use a different address', function () { stepEmail(email, '', false); }, 'small');
      card.appendChild(h('h2', { text: 'Enter your code' }));
      card.appendChild(h('p', { text: 'The code was sent to ' + B(email) + '.' }));
      function verify() {
        var c = input.value.replace(/\s+/g, '');
        if (!/^[0-9]{8}$/.test(c)) { say(msg, 'The code is eight digits. Check the email and type it again.', true); input.focus(); return; }
        say(msg, '');
        busy(go, 'Checking', function () { return api('POST', '/signin/verify', { email: email, code: c }); }).then(function (res) {
          if (res.gone) { return; }
          if (res.ok) { input.value = ''; me = res.data; banner(''); home(); }
          else {
            var m = res.err.message;
            if (res.err.type === 'code_expired') { m += ' Use "Send a new code".'; }
            if (noAnswer(res.err)) {
              m = (res.err.type === 'timeout' ? 'The Helmsman service took too long to answer, so you may or may not be signed in.' : 'The Helmsman service did not answer, so you may or may not be signed in.') + ' Your code is still filled in: press Sign in again. If it then says the code has been used, reload the page, because you may already be signed in.';
            }
            if (res.err.type === 'other_browser') {
              m = 'This code was asked for in a different browser, or that request has run out, so it does not work here. Nothing was changed. Press "Send a new code" to get one for this browser.';
            }
            // a code that was refused is cleared; one that never reached the service stays for a retry
            if (!noAnswer(res.err)) { input.value = ''; }
            say(msg, m, true);
            if (res.err.type === 'other_browser') { again.focus(); } else { input.focus(); }
          }
        });
      }
      card.appendChild(form([field('Eight-digit code', input), h('div', { class: 'row' }, go, again, other), msg], verify));
      if (notice) { say(msg, notice, bad); }
      focusUnlessCard(input);
    }

    if (opts.email && opts.code && /^[0-9]{8}$/.test(opts.code)) {
      stepCode(opts.email, 'The link filled in your address and code. Press Sign in to finish.', false, opts.code);
    } else if (opts.email) {
      stepEmail(opts.email, opts.notice, !!opts.bad);
    } else {
      stepEmail('', opts.notice, !!opts.bad);
    }
  }

  // ---- signed in: you --------------------------------------------------

  function refreshMe() {
    return api('GET', '/me').then(function (res) {
      if (res.ok) { me = res.data; }
      return res;
    });
  }

  // Load the account again, then go on. If that cannot be done the reason is
  // shown and the view stays as it was.
  function afterRefresh(next) {
    return refreshMe().then(function (res) {
      if (res.gone) { return; }
      if (res.ok) { next(); return; }
      banner(res.err.message, true);
      if (me) { home(); }
    });
  }

  // Leaving ends the person's sign-ins, so the next look at the account may
  // be refused. That is not an error: they did leave.
  function afterLeaving(name) {
    var keep = me;
    me = null;
    refreshMe().then(function (res) {
      if (res.ok) { home('You left ' + name + '.'); return; }
      if (res.status === 401) { signedOut({ notice: 'You left ' + name + '. Sign in again to carry on.' }); return; }
      me = keep;
      banner('You left ' + name + ', but the account could not be loaded again: ' + res.err.message, true);
      home('You left ' + name + '.');
    });
  }

  function home(msg) {
    var root = h('div');
    setView(root);
    var person = me.person;

    root.appendChild(h('h2', { text: 'You' }));
    root.appendChild(h('p', { text: 'Signed in as ' + B(person.email) + '.' }));

    // name
    var nameIn = h('input', { type: 'text', maxlength: '80', autocomplete: 'name', value: person.name || '' });
    var nameMsg = note();
    var nameSave = button('Save name', null, 'primary', { type: 'submit' });
    root.appendChild(h('div', { class: 'blk' },
      h('h3', { text: 'Your name' }),
      form([field('Name', nameIn, 'Your colleagues see this in member lists and on programs you save.'), nameSave, nameMsg], function () {
        var n = nameIn.value.trim();
        if (!n) { say(nameMsg, 'Enter a name first.', true); nameIn.focus(); return; }
        busy(nameSave, 'Saving', function () { return api('PATCH', '/me', { name: n }); }).then(function (res) {
          if (res.gone) { return; }
          if (res.ok) { me = res.data; say(nameMsg, 'Name saved.'); } else { say(nameMsg, res.err.message, true); }
        });
      })));

    // invitations
    var wanted = wantedInvitation;
    wantedInvitation = null;
    var invList = (me.invitations || []).slice();
    if (wanted) {
      var hit = invList.filter(function (i) { return i.id === wanted; })[0];
      if (hit) { invList.splice(invList.indexOf(hit), 1); invList.unshift(hit); }
      else { banner('The invitation in your link is not waiting for ' + B(person.email) + '. It is meant for another address, or it has expired or been answered. Sign out and sign in with the address that was invited to see it.', true); }
    }
    if (invList.length) {
      var invMsg = note();
      var ul = h('ul', { class: 'plain' });
      invList.forEach(function (inv) {
        var acc = button('Accept', null, 'primary small');
        var dec = button('Decline', null, 'small');
        acc.setAttribute('aria-label', 'Accept the invitation to ' + inv.org.name);
        dec.setAttribute('aria-label', 'Decline the invitation to ' + inv.org.name);
        acc.addEventListener('click', function () {
          acc.disabled = dec.disabled = true;
          api('POST', '/invitations/' + enc(inv.id) + '/accept').then(function (res) {
            if (res.gone) { return; }
            if (res.ok) { me = res.data; banner(''); home('You joined ' + B(inv.org.name) + ' as ' + role(inv.role).toLowerCase() + '.'); }
            else { acc.disabled = dec.disabled = false; say(invMsg, res.err.message, true); }
          });
        });
        dec.addEventListener('click', function () {
          acc.disabled = dec.disabled = true;
          api('POST', '/invitations/' + enc(inv.id) + '/decline').then(function (res) {
            if (res.gone) { return; }
            if (res.ok) { banner(''); return afterRefresh(function () { home('Invitation to ' + B(inv.org.name) + ' declined.'); }); }
            acc.disabled = dec.disabled = false; say(invMsg, res.err.message, true);
          });
        });
        ul.appendChild(h('li', null,
          h('p', { text: B(inv.org.name) + ' invites you as ' + role(inv.role).toLowerCase() + (inv.invited_by ? ' (from ' + B(inv.invited_by) + ')' : '') + '. Open until ' + date(inv.expires_at_ms) + '.' }),
          h('div', { class: 'row' }, acc, dec)));
      });
      root.appendChild(h('div', { class: 'blk' }, h('h3', { text: 'Invitations waiting' }), ul, invMsg));
    }

    // what Helmsman has learned
    habitsBlock(root);

    // organizations
    var orgUl = h('ul', { class: 'plain' });
    (me.memberships || []).forEach(function (m) {
      var li = h('li', null, h('strong', { text: m.org.name }), h('span', { class: 'tag', text: role(m.role) }));
      if (m.role !== 'guest') {
        var open = button('Open', function () { orgPage(m.org.id); }, 'small');
        open.setAttribute('aria-label', 'Open ' + m.org.name);
        li.appendChild(h('div', { class: 'row' }, open));
      } else {
        li.appendChild(h('p', { class: 'hint', text: 'You see the programs shared with you.' }));
      }
      orgUl.appendChild(li);
    });
    var orgName = h('input', { type: 'text', maxlength: '80', autocomplete: 'off' });
    var orgMsg = note();
    var orgMake = button('Create organization', null, 'primary', { type: 'submit' });
    root.appendChild(h('div', { class: 'blk' },
      h('h3', { text: 'Your organizations' }),
      (me.memberships || []).length ? orgUl : h('p', { text: 'You are not in an organization yet.' }),
      h('h3', { text: 'Create an organization' }),
      form([field('Organization name', orgName, 'You become its owner. Invite people by address, or claim your company domain inside it so everyone with an address there joins.'), orgMake, orgMsg], function () {
        var n = orgName.value.trim();
        if (!n) { say(orgMsg, 'Enter a name first.', true); orgName.focus(); return; }
        busy(orgMake, 'Creating', function () { return api('POST', '/orgs', { name: n }); }).then(function (res) {
          if (res.gone) { return; }
          if (!res.ok) { say(orgMsg, res.err.message, true); return; }
          var id = res.data && res.data.id;
          afterRefresh(function () { if (id) { orgPage(id, B(n) + ' created. You are its owner.'); } else { home(); } });
        });
      })));

    // sign out
    var soMsg = note();
    var so = button('Sign out', function () { signOut(false, so, soMsg); }, 'small');
    var soAll = button('Sign out everywhere', function () { signOut(true, soAll, soMsg); }, 'small');
    root.appendChild(h('div', { class: 'blk' },
      h('h3', { text: 'Sign out' }),
      h('p', { text: 'Sign out ends this browser’s sign-in. Sign out everywhere also ends it on every other computer where you are signed in.' }),
      h('div', { class: 'row' }, so, soAll), soMsg));

    // delete account
    var delIn = h('input', { type: 'text', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false' });
    var delMsg = note();
    var delGo = button('Delete my account', null, 'danger', { type: 'submit', disabled: true });
    delIn.addEventListener('input', function () { delGo.disabled = cleanEmail(delIn.value) !== cleanEmail(person.email); });
    root.appendChild(h('div', { class: 'blk' },
      h('h3', { text: 'Delete your account' }),
      h('p', { text: 'This signs you out everywhere. Your own programs, settings and history with Helmsman are removed after 30 days, and signing in again before then brings them back. Programs you saved to an organization stay with it.' }),
      form([field('To confirm, type your email address (' + B(person.email) + ')', delIn), delGo, delMsg], function () {
        if (cleanEmail(delIn.value) !== cleanEmail(person.email)) { return; }
        busy(delGo, 'Deleting', function () { return api('DELETE', '/me'); }).then(function (res) {
          if (res.gone) { return; }
          if (res.ok) { me = null; signedOut({ notice: 'Your account is marked for deletion and you are signed out. Sign in within 30 days to keep it.', noFocus: false }); }
          else { say(delMsg, res.err.message, true); }
        });
      })));

    if (msg) { var top = note(); root.insertBefore(top, root.children[1]); say(top, msg); }
    focusHeading(root);
  }

  // A readable name for a kind of habit; one the page does not know is shown
  // as the service named it, with the separators opened up.
  var KINDS = {};
  function kindLabel(k) {
    if (Object.prototype.hasOwnProperty.call(KINDS, k)) { return KINDS[k]; }
    var t = String(k).replace(/[_\-.]+/g, ' ').trim();
    return t ? t.charAt(0).toUpperCase() + t.slice(1) : String(k);
  }

  function habitsBlock(root) {
    var s = section(root, 'What Helmsman has learned about how you work', function (body, s) {
      return api('GET', '/me/habits').then(function (res) {
        clear(body);
        if (res.gone) { return; }
        body.appendChild(h('p', { text: 'Only you can see these. Not even the owners of your organizations can. You can clear one, or all of them, at any time.' }));
        if (!res.ok) { body.appendChild(failP(res)); return; }
        var list = res.data.habits || [];
        if (!list.length) { body.appendChild(h('p', { class: 'hint', text: 'Nothing yet. What Helmsman notices about how you work will be listed here.' })); return; }
        var ul = h('ul', { class: 'plain' });
        list.forEach(function (x) {
          var b = button('Clear', function () {
            b.disabled = true;
            api('DELETE', '/me/habits/' + enc(x.id)).then(function (r) {
              if (r.gone) { return; }
              if (r.ok) { s.reload('Cleared.'); } else { b.disabled = false; s.say(r.err.message, true); }
            });
          }, 'small', { 'aria-label': 'Clear: ' + x.text });
          ul.appendChild(h('li', null,
            h('p', null, h('strong', { text: kindLabel(x.kind) }), ': ' + x.text),
            h('p', { class: 'hint', text: 'Seen ' + x.count + ' ' + (x.count === 1 ? 'time' : 'times') + ', last on ' + date(x.last_at_ms) + '.' }),
            b));
        });
        body.appendChild(ul);
        body.appendChild(h('div', { class: 'row' }, askButton('Clear all', 'Clear everything listed here?', 'Yes, clear all', function () {
          api('DELETE', '/me/habits').then(function (r) {
            if (r.gone) { return; }
            if (r.ok) { s.reload('All cleared.'); } else { s.reload(r.err.message, true); }
          });
        })));
      });
    });
    s.load();
  }

  function signOut(everywhere, btn, msg) {
    busy(btn, 'Signing out', function () { return api('POST', '/signout', everywhere ? { everywhere: true } : {}); }).then(function (res) {
      if (res.gone) { return; }
      if (res.ok) { me = null; signedOut({ notice: everywhere ? 'You are signed out everywhere.' : 'You are signed out.' }); }
      else { say(msg, res.err.message, true); }
    });
  }

  // ---- one organization --------------------------------------------------

  // A block of the page that can be loaded again on its own, so a change
  // to the members does not move the reader off the domains.
  function section(parent, title, build) {
    var el = h('div', { class: 'blk' });
    var hd = h('h3', { text: title, tabindex: '-1' });
    var msg = note();
    var body = h('div');
    el.appendChild(hd); el.appendChild(msg); el.appendChild(body);
    parent.appendChild(el);
    var s = {
      say: function (t, bad) { say(msg, t, bad); },
      load: function (t, bad) {
        return Promise.resolve(build(body, s)).then(function () { if (t) { s.say(t, bad); } });
      },
      reload: function (t, bad) {
        s.say('');
        return s.load(t, bad).then(function () { hd.focus(); });
      }
    };
    return s;
  }
  function failP(res) { return h('p', { class: 'note bad', text: res.err.message }); }

  function orgPage(orgId, msg) {
    var m = (me.memberships || []).filter(function (x) { return x.org.id === orgId; })[0];
    var root = h('div');
    setView(root);
    if (!m) { home(); return; }
    var myRole = m.role;
    var isOwner = myRole === 'owner';
    var isAdmin = isOwner || myRole === 'admin';
    var ctx = { org: m.org };

    root.appendChild(button('Back to your account', function () { afterRefresh(function () { home(); }); }, 'small'));
    var title = h('h2', { text: m.org.name, tabindex: '-1' });
    root.appendChild(title);
    var sub = h('p');
    root.appendChild(sub);
    var topMsg = note();
    root.appendChild(topMsg);
    if (msg) { say(topMsg, msg); }
    focusUnlessCard(title);

    function drawSub() {
      var d = ctx.org.domains || [];
      fillText(sub, 'Your role: ' + role(myRole).toLowerCase() + '.' + (d.length ? ' Domains: ' + d.map(B).join(', ') + '.' : ''));
    }
    drawSub();

    function leaveBlock() {
      var byDomain = (ctx.org.domains || []).indexOf(domainOf(me.person.email)) >= 0;
      var s = section(root, 'Leave', function (body) {
        clear(body);
        if (byDomain) {
          body.appendChild(h('p', { text: 'You belong to ' + B(ctx.org.name) + ' through your address at ' + B(domainOf(me.person.email)) + ', so you cannot leave it. An owner or admin can remove you.' }));
          return;
        }
        body.appendChild(h('p', { text: 'You lose access to what this organization shares with you. The only owner cannot leave. Make someone else an owner first, or, if you are the only person here, delete the organization.' }));
        body.appendChild(askButton('Leave ' + ctx.org.name, 'Leave this organization?', 'Yes, leave', function () {
          api('DELETE', '/orgs/' + enc(orgId) + '/members/' + enc(me.person.id)).then(function (res) {
            if (res.gone) { return; }
            if (res.ok) { afterLeaving(B(ctx.org.name)); }
            else if (res.err.type === 'sole_owner') {
              s.reload('You are the only owner, so you cannot leave. If other people are members, make one of them an owner first. If you are the only person here, delete the organization instead. Nothing was changed.', true);
            } else { s.reload(res.err.message, true); }
          });
        }));
      });
      return s;
    }

    if (myRole === 'guest') {
      root.appendChild(h('p', { text: 'As a guest you see only the programs that are shared with you.' }));
      leaveBlock().load();
      return;
    }

    // keep the org (name, domains, switch) fresh
    function loadOrg() {
      return api('GET', '/orgs/' + enc(orgId)).then(function (res) {
        if (res.gone) { return res; }
        if (res.ok && res.data) {
          ctx.org = Object.assign({}, ctx.org, res.data);
          clear(title); title.textContent = ctx.org.name;
          drawSub();
        } else if (!res.ok) { say(topMsg, res.err.message, true); }
        return res;
      });
    }

    // members
    var members = section(root, 'Members', function (body, s) {
      return api('GET', '/orgs/' + enc(orgId) + '/members').then(function (res) {
        clear(body);
        if (res.gone) { return; }
        if (!res.ok) { body.appendChild(failP(res)); return; }
        var all = res.data.members || [];
        var live = all.filter(function (x) { return !x.removed; });
        var gone = all.filter(function (x) { return x.removed; });
        var domains = ctx.org.domains || [];
        var tbody = h('tbody');
        live.forEach(function (p) {
          var self = p.person_id === me.person.id;
          var who = p.name || p.email;
          var roleCell = h('td', { 'data-label': 'Role' });
          var canChange = isAdmin && (isOwner || p.role === 'member' || p.role === 'admin');
          if (canChange) {
            var opts = [];
            if (!isOwner) { opts = ['admin', 'member']; }
            else if (domains.length === 0) { opts = ['owner', 'admin', 'member', 'guest']; }
            else if (domains.indexOf(domainOf(p.email)) >= 0) { opts = ['owner', 'admin', 'member']; }
            else { opts = ['guest']; }
            if (opts.indexOf(p.role) < 0) { opts.unshift(p.role); }
            var sel = h('select', { 'aria-label': 'Role of ' + who });
            opts.forEach(function (o) { var op = h('option', { value: o, text: role(o) }); if (o === p.role) { op.selected = true; } sel.appendChild(op); });
            var setb = button('Change role', null, 'small', { 'aria-label': 'Change the role of ' + who });
            var doChange = function () {
              setb.disabled = true;
              api('PATCH', '/orgs/' + enc(orgId) + '/members/' + enc(p.person_id), { role: sel.value }).then(function (r) {
                if (r.gone) { return; }
                if (!r.ok) { setb.disabled = false; s.reload(r.err.message, true); return; }
                if (self) { afterRefresh(function () { orgPage(orgId, 'Your role is now ' + role(sel.value).toLowerCase() + '.'); }); }
                else { s.reload(B(who) + ' is now ' + role(sel.value).toLowerCase() + '.'); }
              });
            };
            setb.addEventListener('click', function () {
              if (sel.value === p.role) { s.say('That is already ' + B(who) + '\u2019s role.'); return; }
              if (self && (p.role === 'owner' || p.role === 'admin')) {
                var yes = button('Yes, change my role', function () { yes.disabled = true; no.disabled = true; doChange(); }, 'danger go small');
                var no = button('Cancel', function () { s.reload(); }, 'small');
                var q = h('span', { role: 'group', 'aria-label': p.role === 'owner' ? 'Give up ownership' : 'Give up your admin role' },
                  h('span', { text: 'You will no longer be ' + (p.role === 'owner' ? 'an owner' : 'an admin') + ' and cannot undo this yourself. Change your role to ' + role(sel.value).toLowerCase() + '? ' }),
                  yes, document.createTextNode(' '), no);
                clear(roleCell); roleCell.appendChild(q); no.focus();
                return;
              }
              doChange();
            });
            roleCell.appendChild(h('div', { class: 'row' }, sel, setb));
          } else { roleCell.textContent = role(p.role); }
          var act = h('td', { class: 'act' });
          if (isAdmin && !self && (isOwner || p.role !== 'owner')) {
            var byDom = domains.indexOf(domainOf(p.email)) >= 0;
            act.appendChild(askButton('Remove', 'Remove ' + B(who) + '?' + (byDom ? ' They cannot sign in until you restore them.' : ' They lose their place in this organization.'), 'Yes, remove', function () {
              api('DELETE', '/orgs/' + enc(orgId) + '/members/' + enc(p.person_id)).then(function (r) {
                if (r.gone) { return; }
                if (r.ok) { s.reload(B(who) + ' was removed. Their sign-ins ended.'); } else { s.reload(r.err.message, true); }
              });
            }, 'Remove ' + who));
          }
          tbody.appendChild(h('tr', null,
            h('td', { 'data-label': 'Name', text: (p.name || 'No name yet') + (self ? ' (you)' : '') }),
            h('td', { 'data-label': 'Address', text: p.email }),
            roleCell,
            h('td', { 'data-label': 'Joined', text: date(p.joined_at_ms) }),
            isAdmin ? act : null));
        });
        var head = h('tr', null, h('th', { scope: 'col', text: 'Name' }), h('th', { scope: 'col', text: 'Address' }), h('th', { scope: 'col', text: 'Role' }), h('th', { scope: 'col', text: 'Joined' }), isAdmin ? h('th', { scope: 'col', text: 'Actions' }) : null);
        body.appendChild(h('div', { class: 'table-scroll' }, h('table', null, h('caption', { class: 'sr', text: 'Members of ' + ctx.org.name }), h('thead', null, head), tbody)));
        if (isAdmin && gone.length) {
          body.appendChild(h('h3', { text: 'Removed addresses' }));
          body.appendChild(h('p', { class: 'hint', text: 'These addresses are at one of your domains but cannot sign in until you restore them.' }));
          var ul = h('ul', { class: 'plain' });
          gone.forEach(function (p) {
            var rb = button('Restore', function () {
              rb.disabled = true;
              api('POST', '/orgs/' + enc(orgId) + '/members/' + enc(p.person_id) + '/restore').then(function (r) {
                if (r.gone) { return; }
                if (r.ok) { s.reload(B(p.email) + ' can sign in again.'); } else { rb.disabled = false; s.say(r.err.message, true); }
              });
            }, 'small', { 'aria-label': 'Restore ' + p.email });
            ul.appendChild(h('li', null, h('span', { text: B(p.email) + ' ' }), rb));
          });
          body.appendChild(ul);
        }
      });
    });

    // invitations
    var invites = isAdmin ? section(root, 'Invitations', function (body, s) {
      return api('GET', '/orgs/' + enc(orgId) + '/invitations').then(function (res) {
        clear(body);
        if (res.gone) { return; }
        var emailIn = h('input', { type: 'email', autocomplete: 'off', inputmode: 'email', maxlength: '254', autocapitalize: 'none', spellcheck: 'false' });
        var sel = h('select');
        function roles() {
          var domains = ctx.org.domains || [];
          var o = ['guest'];
          if (domains.length === 0) { o.push('member', 'admin'); }
          else if (domains.indexOf(domainOf(emailIn.value)) >= 0) { o.push('member', 'admin'); }
          var cur = sel.value;
          clear(sel);
          o.forEach(function (r) { var op = h('option', { value: r, text: role(r) }); if (r === cur) { op.selected = true; } sel.appendChild(op); });
        }
        roles();
        emailIn.addEventListener('input', roles);
        var send = button('Send invitation', null, 'primary', { type: 'submit' });
        body.appendChild(form([
          field('Address to invite', emailIn, 'We email the invitation. It is good for 14 days. A guest sees only the programs shared with them. An address outside your domains can join as a guest' + ((ctx.org.domains || []).length ? '.' : ', a member or an admin.')),
          field('Role', sel), send], function () {
          var addr = cleanEmail(emailIn.value);
          if (!addr) { s.say('Enter an address first.', true); emailIn.focus(); return; }
          busy(send, 'Sending', function () { return api('POST', '/orgs/' + enc(orgId) + '/invitations', { email: addr, role: sel.value }); }).then(function (r) {
            if (r.gone) { return; }
            if (r.ok) { s.reload('Invitation sent to ' + B(addr) + '.'); } else { s.say(r.err.message, true); }
          });
        }));
        if (!res.ok) { body.appendChild(failP(res)); return; }
        var list = res.data.invitations || [];
        if (!list.length) { body.appendChild(h('p', { class: 'hint', text: 'No invitations are open.' })); return; }
        body.appendChild(h('h3', { text: 'Open invitations' }));
        var ul = h('ul', { class: 'plain' });
        list.forEach(function (inv) {
          var wb = button('Withdraw', function () {
            wb.disabled = true;
            api('DELETE', '/orgs/' + enc(orgId) + '/invitations/' + enc(inv.id)).then(function (r) {
              if (r.gone) { return; }
              if (r.ok) { s.reload('Invitation to ' + B(inv.email) + ' withdrawn.'); } else { wb.disabled = false; s.say(r.err.message, true); }
            });
          }, 'small', { 'aria-label': 'Withdraw the invitation to ' + inv.email });
          ul.appendChild(h('li', null, h('span', { text: B(inv.email) + ', ' + role(inv.role).toLowerCase() + ', open until ' + date(inv.expires_at_ms) + '. ' }), wb));
        });
        body.appendChild(ul);
      });
    }) : null;

    // domains
    var settings;
    var domainsBlock = isAdmin ? section(root, 'Domains', function (body, s) {
      return api('GET', '/orgs/' + enc(orgId) + '/domains').then(function (res) {
        clear(body);
        if (res.gone) { return; }
        body.appendChild(h('p', { text: 'When you prove your organization holds a domain, everyone who already has an account with an address there becomes a member at once, and the programs in their personal spaces move into it. People at the domain who sign in later join when they first sign in. Each person already there is told by email.' }));
        var claims = res.ok ? (res.data.domains || []) : [];
        if (!res.ok) { body.appendChild(failP(res)); }
        var ul = h('ul', { class: 'plain' });
        claims.forEach(function (c) { ul.appendChild(claimItem(c, s)); });
        if (claims.length) { body.appendChild(ul); }

        var domIn = h('input', { type: 'text', autocomplete: 'off', inputmode: 'url', autocapitalize: 'none', spellcheck: 'false' });
        var rDns = h('input', { type: 'radio', name: nextId('m'), value: 'dns', checked: true });
        var rMail = h('input', { type: 'radio', name: rDns.name, value: 'mailbox' });
        var boxSel = h('select');
        var boxField = field('Which mailbox gets the confirmation', boxSel);
        boxField.hidden = true;
        function boxes() {
          var d = domIn.value.trim().toLowerCase() || 'your domain';
          var cur = boxSel.value;
          clear(boxSel);
          MAILBOXES.forEach(function (n) { var op = h('option', { value: n, text: n + '@' + d }); if (n === cur) { op.selected = true; } boxSel.appendChild(op); });
        }
        boxes();
        domIn.addEventListener('input', boxes);
        function pick() { boxField.hidden = !rMail.checked; }
        rDns.addEventListener('change', pick);
        rMail.addEventListener('change', pick);
        var start = button('Start the claim', null, 'primary', { type: 'submit' });
        body.appendChild(h('h3', { text: 'Claim a domain' }));
        body.appendChild(form([
          field('Domain', domIn, 'For example, example.com. Public mail services cannot be claimed.'),
          h('fieldset', null, h('legend', { text: 'How to prove it' }),
            h('label', null, rDns, 'Add a DNS record'),
            h('label', null, rMail, 'Confirm from a mailbox at the domain')),
          boxField, start], function () {
          var d = domIn.value.trim().toLowerCase();
          if (!d) { s.say('Enter a domain first.', true); domIn.focus(); return; }
          var payload = rMail.checked ? { domain: d, method: 'mailbox', mailbox: boxSel.value } : { domain: d, method: 'dns' };
          busy(start, 'Starting', function () { return api('POST', '/orgs/' + enc(orgId) + '/domains', payload); }).then(function (r) {
            if (r.gone) { return; }
            if (!r.ok) { s.say(r.err.message, true); return; }
            s.reload(rMail.checked ? 'We sent a confirmation to ' + boxSel.value + '@' + d + '. Open the link in it to finish.'
              : 'Claim started. Add the record shown below, then press Check now.');
          });
        }));
      });
    }) : null;

    function copyBtn(label, text, msgEl) {
      return button('Copy', function () {
        var done = function () { say(msgEl, label + ' copied.'); };
        var fail = function () { say(msgEl, 'Copying did not work. Select the text and copy it by hand.', true); };
        if (navigator.clipboard && navigator.clipboard.writeText) { navigator.clipboard.writeText(text).then(done, fail); } else { fail(); }
      }, 'small', { 'aria-label': 'Copy the ' + label });
    }

    function claimItem(c, s) {
      var verified = c.status === 'verified';
      var li = h('li', null,
        h('strong', { text: c.domain }),
        h('span', { class: 'tag ' + (verified ? 'ok' : 'wait'), text: verified ? 'Verified' : 'Waiting' }));
      var how = c.method === 'dns' ? 'DNS record' : c.method === 'mailbox' ? 'Mailbox confirmation' : 'Set by hand by Helmsman';
      li.appendChild(h('p', { class: 'hint', text: verified ? 'Verified by ' + (c.method === 'dns' ? 'DNS record' : c.method === 'mailbox' ? 'mailbox confirmation' : 'Helmsman, by hand') + (c.verified_at_ms ? ' on ' + date(c.verified_at_ms) : '') + '.' : how + '. A claim that is not finished within 7 days lapses.' }));
      if (!verified && c.method === 'dns' && c.dns) {
        var cm = note();
        var result = note();
        li.appendChild(h('p', { text: 'At your DNS provider, add a TXT record with this name and this value, then press Check now. A new record can take a few minutes to show up.' }));
        li.appendChild(h('div', null, h('strong', { text: 'Name' }), h('span', { class: 'val', text: c.dns.name }), copyBtn('name', c.dns.name, cm)));
        li.appendChild(h('div', null, h('strong', { text: 'Value' }), h('span', { class: 'val', text: c.dns.value }), copyBtn('value', c.dns.value, cm)));
        var chk = button('Check now', null, 'primary small', { 'aria-label': 'Check the DNS record for ' + c.domain });
        chk.addEventListener('click', function () {
          busy(chk, 'Looking', function () { return api('POST', '/orgs/' + enc(orgId) + '/domains/' + enc(c.domain) + '/check'); }).then(function (r) {
            if (r.gone) { return; }
            if (!r.ok) { say(result, r.err.message, true); return; }
            if (r.data.status === 'verified') {
              loadOrg().then(function (lo) { if (lo && lo.gone) { return; } s.reload(B(c.domain) + ' is verified. Everyone who already has an account with an address there is now a member of ' + B(ctx.org.name) + ', and their personal programs have moved into it. People who sign in later join when they first sign in.'); if (settings) { settings.load(); } });
              return;
            }
            var seen = r.data.seen || [];
            say(result, seen.length ? 'Not verified yet. We found ' + seen.length + ' TXT ' + (seen.length === 1 ? 'record' : 'records') + ' at that name, and none is the value above: ' + seen.join(' | ')
              : 'Not verified yet. We found no TXT record at that name. Check the name and value at your DNS provider and try again in a few minutes.', true);
          });
        });
        li.appendChild(h('div', { class: 'row' }, chk));
        li.appendChild(cm); li.appendChild(result);
      } else if (!verified && c.method === 'mailbox') {
        li.appendChild(h('p', { text: 'A confirmation went to ' + B(c.mailbox + '@' + c.domain) + '. Open the link in it to finish. To send it again, release this claim and start a new one.' }));
      }
      if (isOwner) {
        li.appendChild(askButton(verified ? 'Release' : 'Cancel claim', (verified ? 'Release ' : 'Cancel the claim on ') + B(c.domain) + '?' + (verified ? ' Members stay, and later sign-ins no longer join.' : ''),
          verified ? 'Yes, release' : 'Yes, cancel it', function () {
            api('DELETE', '/orgs/' + enc(orgId) + '/domains/' + enc(c.domain)).then(function (r) {
              if (r.gone) { return; }
              loadOrg().then(function (lo) {
                if (lo && lo.gone) { return; }
                s.reload(r.ok ? B(c.domain) + ' released.' : r.err.message, !r.ok);
                if (settings) { settings.load(); }
              });
            });
          }, (verified ? 'Release ' : 'Cancel the claim on ') + c.domain));
      }
      return li;
    }

    // settings: sign-in switch, rename, delete
    settings = isAdmin ? section(root, 'Settings', function (body, s) {
      clear(body);
      if (!me) { return; }
      var hasDomain = (ctx.org.domains || []).length > 0;
      var sw = h('input', { type: 'checkbox', role: 'switch', id: nextId('sw'), checked: !!ctx.org.require_org_sign_in, disabled: !hasDomain });
      sw.checked = !!ctx.org.require_org_sign_in;
      sw.addEventListener('change', function () {
        var want = sw.checked;
        sw.disabled = true;
        api('PATCH', '/orgs/' + enc(orgId), { require_org_sign_in: want }).then(function (r) {
          if (r.gone) { return; }
          if (r.ok) { ctx.org.require_org_sign_in = want; s.reload(want ? 'Organization sign-in is now required.' : 'Organization sign-in is no longer required.'); }
          else { sw.disabled = false; sw.checked = !want; s.say(r.err.message, true); }
        });
      });
      body.appendChild(h('div', { class: 'field' },
        h('label', { for: sw.id }, sw, 'Require organization sign-in'),
        h('p', { class: 'hint', text: hasDomain
          ? 'When this is on, people with an address at your verified domains belong to this organization, and cannot make or join another one as a member.'
          : 'Available once one of your domains is verified.' })));

      var nameIn = h('input', { type: 'text', maxlength: '80', value: ctx.org.name, autocomplete: 'off' });
      var nameBtn = button('Rename', null, 'primary', { type: 'submit' });
      body.appendChild(form([field('Organization name', nameIn), nameBtn], function () {
        var n = nameIn.value.trim();
        if (!n) { s.say('Enter a name first.', true); nameIn.focus(); return; }
        busy(nameBtn, 'Saving', function () { return api('PATCH', '/orgs/' + enc(orgId), { name: n }); }).then(function (r) {
          if (r.gone) { return; }
          if (r.ok) { loadOrg().then(function () { return refreshMe(); }).then(function (rr) { if (rr && rr.gone) { return; } s.reload('Renamed to ' + B(n) + '.'); }); }
          else { s.say(r.err.message, true); }
        });
      }));

      var others = (me.memberships || []).filter(function (x) { return x.role === 'owner' && x.org.id !== orgId && !(x.org.domains || []).length; });
      if (isOwner && hasDomain && others.length) {
        var mSel = h('select');
        others.forEach(function (x) { mSel.appendChild(h('option', { value: x.org.id, text: x.org.name })); });
        var mHost = h('div', { class: 'row' });
        var drawMerge = function () {
          clear(mHost);
          var from = mSel.options[mSel.selectedIndex].text;
          mHost.appendChild(askButton('Merge into ' + ctx.org.name, 'Fold ' + B(from) + ' into ' + B(ctx.org.name) + '? Its programs move here and it is deleted.', 'Yes, merge', function () {
            api('POST', '/orgs/' + enc(orgId) + '/merge', { from: mSel.value }).then(function (r) {
              if (r.gone) { return; }
              if (r.ok) { afterRefresh(function () { orgPage(orgId, 'The organization was folded into ' + B(ctx.org.name) + '.'); }); }
              else { s.reload(r.err.message, true); }
            });
          }));
        };
        mSel.addEventListener('change', drawMerge);
        drawMerge();
        body.appendChild(h('h3', { text: 'Fold in another organization' }));
        body.appendChild(field('An organization you own', mSel, 'Its programs move here and it is deleted. This works only when every one of its members has an address at one of your domains.'));
        body.appendChild(mHost);
      }
      if (isOwner) {
        body.appendChild(h('h3', { text: 'Delete this organization' }));
        body.appendChild(h('p', { text: 'You can delete an organization when you are its only member and it holds no programs.' }));
        body.appendChild(askButton('Delete organization', 'Delete ' + B(ctx.org.name) + ' for good?', 'Yes, delete it', function () {
          api('DELETE', '/orgs/' + enc(orgId)).then(function (r) {
            if (r.gone) { return; }
            if (r.ok) { afterRefresh(function () { home(B(ctx.org.name) + ' was deleted.'); }); }
            else { s.reload(r.err.message, true); }
          });
        }));
      }
    }) : null;

    leaveBlock().load();
    members.load();
    if (invites) { invites.load(); }
    if (domainsBlock) { domainsBlock.load(); }
    var first = loadOrg();
    if (settings) { first.then(function (lo) { if (lo && lo.gone) { return; } settings.load(); }); }
    return first;
  }

  // ---- the link in a mailbox confirmation -------------------------------

  var confirmHost = h('div');
  bannerHost.parentNode.insertBefore(confirmHost, bannerHost);

  var DEAD_LINK = 'This confirmation link has already been used or has run out. Nothing was changed by opening it. An admin of the organization can look in its Domains list to see whether the domain is already confirmed, or start the claim again.';

  // Opening the link only asks what it would do. Nothing is confirmed until
  // the person presses Confirm.
  function confirmDomain(token) {
    clear(confirmHost);
    var card = h('div', { class: 'banner', role: 'region', 'aria-label': 'Confirm a domain' });
    confirmHost.appendChild(card);
    var msg = note();

    function failed(text) {
      clear(card);
      card.className = 'banner bad';
      card.appendChild(h('p', { text: text, role: 'alert' }));
      card.appendChild(h('div', { class: 'row' }, button('Close', function () { clear(confirmHost); }, 'small')));
    }
    function look() {
      clear(card);
      card.className = 'banner';
      card.appendChild(h('p', { text: 'Checking what this link would do.', role: 'status' }));
      api('POST', '/domains/confirm/preview', { token: token }).then(function (res) {
        if (res.gone) { return; }
        if (res.ok) { ask(res.data || {}); return; }
        if (res.err.type === 'not_found') { token = null; failed(DEAD_LINK); return; }
        clear(card);
        card.className = 'banner bad';
        var why = res.err.type === 'timeout' ? 'The Helmsman service took too long to answer, so the request timed out. Nothing was changed by opening the link. Try again.'
          : res.err.type === 'network' ? 'Could not reach the Helmsman service to check this link. Nothing was changed by opening it. Check your connection and try again.'
          : res.err.message + ' Nothing was changed by opening the link.';
        card.appendChild(h('p', { text: why, role: 'alert' }));
        card.appendChild(h('div', { class: 'row' }, button('Try again', look, 'small'), button('Close', function () { clear(confirmHost); }, 'small')));
      });
    }
    function ask(d) {
      var org = (d.org && d.org.name) || 'the organization';
      var dom = d.domain || 'the domain';
      clear(card);
      card.className = 'banner';
      card.appendChild(h('h2', { text: 'Confirm ' + B(dom), tabindex: '-1' }));
      card.appendChild(h('p', { text: (d.asked_by ? B(d.asked_by) + ' at ' + B(org) : B(org)) + ' asked to take ' + B(dom) + ', and this confirmation was sent to the mailbox ' + (d.mailbox ? B(d.mailbox + '@' + dom) : 'at that domain') + '.' }));
      card.appendChild(h('p', { text: 'If you confirm, everyone who already has an account with an address at ' + B(dom) + ' becomes a member of ' + B(org) + ' at once, and the programs in their personal spaces move into it. People at ' + B(dom) + ' who sign in later join when they first sign in. Each person already there is told by email. Nothing has been changed yet.' }));
      var yes = button('Confirm ' + dom, null, 'primary');
      var no = button('Do not confirm', function () { clear(confirmHost); }, 'small');
      yes.addEventListener('click', function () {
        yes.disabled = no.disabled = true;
        say(msg, '');
        api('POST', '/domains/confirm', { token: token }).then(function (res) {
          if (res.gone) { return; }
          if (res.ok) {
            clear(confirmHost);
            var r = res.data || {};
            banner(B(r.domain || dom) + ' now belongs to ' + B((r.org && r.org.name) || org) + '. Everyone who already has an account with an address there is a member now, and their personal programs have moved into it. People who sign in later join when they first sign in.');
            return;
          }
          if (res.err.type === 'not_found') { token = null; failed(DEAD_LINK); return; }
          yes.disabled = no.disabled = false;
          if (noAnswer(res.err)) {
            say(msg, (res.err.type === 'timeout' ? 'The Helmsman service took too long to answer.' : 'The Helmsman service did not answer.') + ' The domain may or may not be confirmed. Press Confirm again. If it then says the link has been used, the first press went through.', true);
          } else { say(msg, res.err.message, true); }
        });
      });
      card.appendChild(h('div', { class: 'row' }, yes, no));
      card.appendChild(msg);
      var hd = card.querySelector('h2'); if (hd) { hd.focus(); }
    }
    look();
  }

  // ---- start -----------------------------------------------------------

  function fragment() {
    var out = {};
    var raw = location.hash.replace(/^#/, '');
    if (!raw) { return out; }
    raw.split('&').forEach(function (pair) {
      var i = pair.indexOf('=');
      if (i < 1) { return; }
      try { out[pair.slice(0, i)] = decodeURIComponent(pair.slice(i + 1)); } catch (e) { /* ignore a bad escape */ }
    });
    // the code and the token do not stay in the address bar or the history
    history.replaceState(null, '', location.pathname + location.search);
    return out;
  }

  function start() {
    banner('');
    var frag = fragment();
    if (frag.invitation && /^i_[0-9a-f]{32}$/.test(frag.invitation)) { wantedInvitation = frag.invitation; }
    var linkEmail = looksLikeEmail(cleanEmail(frag.email)) ? cleanEmail(frag.email) : '';
    var linkBad = !!frag.email && !linkEmail;
    var linkCode = /^[0-9]{8}$/.test(frag.code || '') ? frag.code : '';
    if (frag.confirm) { confirmDomain(frag.confirm); }
    frag.confirm = null;
    api('GET', '/me').then(function (res) {
      if (res.ok) {
        me = res.data;
        home();
        if (linkEmail && linkEmail !== cleanEmail(me.person.email)) {
          banner('You are signed in as ' + B(me.person.email) + '. To use ' + B(linkEmail) + ', sign out first.');
        }
      } else if (res.status === 401 || (res.err && res.err.type === 'signed_out')) {
        me = null;
        if (wantedInvitation) { banner('Sign in with the address that was invited, and the invitation is shown first.'); }
        signedOut({
          email: linkEmail, code: linkEmail ? linkCode : '', noFocus: !!linkEmail,
          notice: linkBad ? 'The address in that link is not an email address, so it was left out. Enter yours below.' : '', bad: linkBad
        });
      } else {
        var card = h('div', { class: 'card' }, h('h2', { text: 'Account' }), h('p', { class: 'note bad', role: 'alert', text: res.err.message }),
          button('Try again', function () { start(); }, 'primary'));
        setView(card);
      }
      frag.code = null;
      linkCode = '';
    });
  }
  start();
  // a link from an email opened in a tab that already shows this page
  window.addEventListener('hashchange', function () { if (location.hash) { start(); } });
})();
