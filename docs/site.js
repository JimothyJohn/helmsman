// Shared by the site's pages (index, programming/, skipper/, security/):
// the sun/moon theme switch and the menu. The theme itself is set before
// paint by a one-line script in each page's head.
// The one switch for accounts on this copy of the site. While it is false the
// Account entry is not added to the menus and the account page says accounts
// are not available here. scripts/account-page.sh sets it to true in the copy
// it prepares; to switch accounts on for the committed site, change false to
// true on the next line.
window.HELMSMAN_ACCOUNTS = false;

(function () {
  var h = document.documentElement;
  var b = document.querySelector('header.top .theme');
  function show() {
    var light = h.dataset.theme === 'light';
    if (!b) { return; }
    b.setAttribute('aria-pressed', light ? 'true' : 'false');
    b.setAttribute('aria-label', light ? 'Switch to dark' : 'Switch to light');
    b.title = b.getAttribute('aria-label');
  }
  if (b) {
    b.addEventListener('click', function () {
      var light = h.dataset.theme === 'light';
      if (light) { delete h.dataset.theme; } else { h.dataset.theme = 'light'; }
      try { localStorage.setItem('helmsman-theme', light ? 'dark' : 'light'); } catch (e) {}
      show();
    });
    show();
  }
  // The Account entry, beside Docs in the menu and the footer, only when accounts are on.
  if (window.HELMSMAN_ACCOUNTS === true) {
    var here = /\/account\/?$/.test(location.pathname);
    [['details.menu nav a[href$="help/"]', true], ['footer nav a[href$="help/"]', false]].forEach(function (x) {
      var docs = document.querySelector(x[0]);
      if (!docs) { return; }
      var a = document.createElement('a');
      a.href = docs.getAttribute('href').replace(/help\/$/, 'account/');
      a.appendChild(document.createTextNode('Account'));
      if (x[1]) {
        var sp = document.createElement('span');
        sp.textContent = 'Sign in, and manage your organizations.';
        a.appendChild(sp);
      }
      if (here && x[1]) { a.setAttribute('aria-current', 'page'); }
      docs.parentNode.insertBefore(a, docs);
    });
  }
  var menu = document.querySelector('details.menu');
  if (menu) {
    document.addEventListener('click', function (e) {
      if (menu.open && !menu.contains(e.target)) { menu.open = false; }
    });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && menu.open) { menu.open = false; menu.querySelector('summary').focus(); }
    });
  }
})();
