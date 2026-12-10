// Progressive enhancement only: every page is a plain HTML file and reads fine without this script.
// With it, links between pages swap the content in place (no full reload), and the
// copy buttons, tabs and theme switch keep working on every page.
(function () {
  'use strict';

  // ---- per-page behaviour -------------------------------------------------

  // Copy buttons: <button class="copy" data-copy-target="#id"> copies that element's text.
  function bindCopy(scope) {
    scope.querySelectorAll('[data-copy-target]').forEach(function (btn) {
      var idle = btn.textContent;
      btn.addEventListener('click', function () {
        var el = document.querySelector(btn.getAttribute('data-copy-target'));
        if (!el) return;
        var text = el.innerText.replace(/\n{3,}/g, '\n\n').trim();
        var done = function (label) {
          btn.textContent = label;
          setTimeout(function () { btn.textContent = idle; }, 2000);
        };
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(text).then(function () { done('Copied'); }, function () { select(el); done('Press ⌘C'); });
        } else { select(el); done('Press ⌘C'); }
      });
    });
  }
  function select(el) {
    var r = document.createRange();
    r.selectNodeContents(el);
    var s = window.getSelection();
    s.removeAllRanges();
    s.addRange(r);
  }

  // Tabs: <div class="tabs" role="tablist"> with <button role="tab" aria-controls="panel-id">.
  function bindTabs(scope) {
    scope.querySelectorAll('[role="tablist"]').forEach(function (list) {
      var tabs = Array.prototype.slice.call(list.querySelectorAll('[role="tab"]'));
      function show(tab, focus) {
        tabs.forEach(function (t) {
          var on = t === tab;
          t.setAttribute('aria-selected', on ? 'true' : 'false');
          t.tabIndex = on ? 0 : -1;
          var p = document.getElementById(t.getAttribute('aria-controls'));
          if (p) p.hidden = !on;
        });
        if (focus) tab.focus();
      }
      tabs.forEach(function (t, i) {
        t.addEventListener('click', function () { show(t); });
        t.addEventListener('keydown', function (e) {
          var n = null;
          if (e.key === 'ArrowRight') n = tabs[(i + 1) % tabs.length];
          if (e.key === 'ArrowLeft') n = tabs[(i - 1 + tabs.length) % tabs.length];
          if (n) { e.preventDefault(); show(n, true); }
        });
      });
      var first = list.querySelector('[aria-selected="true"]') || tabs[0];
      if (first) show(first);
    });
  }

  // On phones the docs menu is a swipeable row: bring the current page into view.
  function revealCurrentDoc(scope) {
    var c = scope.querySelector('.side a[aria-current="page"]');
    var s = c && c.closest('.side');
    if (s && window.matchMedia && matchMedia('(max-width:720px)').matches) {
      s.scrollLeft = Math.max(0, c.offsetLeft - 20);
    }
  }

  // Light / dark switch in the header. The choice is remembered per device.
  function bindTheme(scope) {
    var btn = scope.querySelector('.theme-toggle');
    if (!btn) return;
    var root = document.documentElement;
    var mq = window.matchMedia && matchMedia('(prefers-color-scheme: dark)');
    function current() { return root.dataset.theme || (mq && mq.matches ? 'dark' : 'light'); }
    function label() {
      var d = current() === 'dark';
      btn.setAttribute('aria-label', d ? 'Switch to light theme' : 'Switch to dark theme');
      btn.setAttribute('aria-pressed', d ? 'true' : 'false');
    }
    btn.addEventListener('click', function () {
      var n = current() === 'dark' ? 'light' : 'dark';
      root.dataset.theme = n;
      try { localStorage.setItem('cr-theme', n); } catch (e) { /* private mode */ }
      label();
    });
    if (mq && mq.addEventListener) mq.addEventListener('change', label);
    label();
  }

  function init(scope) {
    bindCopy(scope);
    bindTabs(scope);
    bindTheme(scope);
    revealCurrentDoc(scope);
  }

  // ---- in-place navigation ------------------------------------------------

  var pages = new Map();   // url -> Promise<Document|null>
  var token = 0;           // drops answers to clicks that are no longer current
  var shown = location.pathname + location.search;  // the page on screen

  function wrapOf(doc) { return doc.querySelector('.wrap'); }

  function fetchPage(url) {
    if (!pages.has(url)) {
      pages.set(url, fetch(url, { credentials: 'same-origin' }).then(function (r) {
        var type = r.headers.get('content-type') || '';
        if (!r.ok || type.indexOf('text/html') === -1) return null;
        return r.text();
      }).then(function (html) {
        if (!html) return null;
        var doc = new DOMParser().parseFromString(html, 'text/html');
        return wrapOf(doc) ? doc : null;
      }).catch(function () { return null; }));
    }
    return pages.get(url);
  }

  function swap(doc) {
    var next = wrapOf(doc);
    var cur = wrapOf(document);
    document.title = doc.title;
    var d = doc.querySelector('meta[name="description"]');
    var cd = document.querySelector('meta[name="description"]');
    if (d && cd) cd.setAttribute('content', d.getAttribute('content'));
    // The new page's markup carries URLs relative to its own address, and the
    // address bar has already moved there, so they resolve correctly.
    var fresh = document.importNode(next, true);
    cur.replaceWith(fresh);
    init(fresh);
  }

  function show(url, opts) {
    var mine = ++token;
    return fetchPage(url).then(function (doc) {
      if (mine !== token) return;
      if (!doc) { location.href = url; return; }
      var target = new URL(url, location.href);
      if (opts.push) history.pushState({}, '', target.href);
      shown = target.pathname + target.search;
      var go = function () {
        swap(doc);
        var anchor = target.hash && document.getElementById(decodeURIComponent(target.hash.slice(1)));
        if (anchor) anchor.scrollIntoView();
        else window.scrollTo({ top: opts.y || 0, left: 0, behavior: 'instant' });
        var main = document.getElementById('main');
        if (main) { main.tabIndex = -1; main.focus({ preventScroll: true }); }
      };
      var calm = window.matchMedia && matchMedia('(prefers-reduced-motion: reduce)').matches;
      if (document.startViewTransition && !calm) document.startViewTransition(go);
      else go();
    });
  }

  function ours(a, e) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return false;
    if (a.target && a.target !== '_self') return false;
    if (a.hasAttribute('download') || a.origin !== location.origin) return false;
    var p = a.pathname;
    if (!(p.endsWith('.html') || p.endsWith('/'))) return false;
    // A link to a spot on the page you are already on: the browser handles it.
    if (p === location.pathname && a.search === location.search && a.hash) return false;
    return true;
  }

  if (window.history && history.pushState && window.fetch && window.DOMParser && 'scrollRestoration' in history) {
    history.scrollRestoration = 'manual';
    history.replaceState({ y: window.scrollY }, '');

    document.addEventListener('click', function (e) {
      var a = e.target.closest && e.target.closest('a[href]');
      if (!a || !ours(a, e)) return;
      e.preventDefault();
      // Remember where this page was scrolled to, for the Back button.
      history.replaceState({ y: window.scrollY }, '');
      show(a.href, { push: true });
    });

    // Start loading a page as soon as the pointer or keyboard reaches its link.
    function warm(e) {
      var a = e.target.closest && e.target.closest('a[href]');
      if (a && ours(a, { button: 0 })) fetchPage(a.href);
    }
    document.addEventListener('mouseover', warm);
    document.addEventListener('focusin', warm);

    window.addEventListener('popstate', function (e) {
      // Moving between anchors on one page is the browser's job.
      if (location.pathname + location.search === shown) return;
      show(location.href, { push: false, y: (e.state && e.state.y) || 0 });
    });
  }

  init(document);
})();
