// Progressive enhancement only: every page is a plain HTML file and reads fine without this script.
// With it, links between pages swap the content in place (no full reload), and the
// copy buttons, tabs and theme switch keep working on every page.
(function () {
  'use strict';

  // ---- per-page behaviour -------------------------------------------------

  // Copy buttons. Terminal blocks get a copy icon automatically; a button with
  // data-copy-target="#id" copies that element instead (the install block, the agent prompts).
  var ICON_COPY = '<svg class="i-copy" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg>';
  var ICON_DONE = '<svg class="i-done" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>';

  // What to put on the clipboard. A prompt for an agent is copied as written. A terminal
  // block is copied as commands you can paste straight into Terminal: no "$ " prompts and no
  // "# comment" lines (zsh does not accept those when pasted).
  function textFor(el) {
    var raw = el.innerText.replace(/\r/g, '');
    if (el.classList.contains('wrap-lines')) return raw.replace(/\n{3,}/g, '\n\n').trim();
    var out = [];
    raw.split('\n').forEach(function (line) {
      if (/^\s*#/.test(line)) return;
      out.push(line.replace(/^\s*\$\s?/, ''));
    });
    return out.join('\n').replace(/\n{2,}/g, '\n').trim();
  }

  function copyText(text, onDone, el) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(function () { onDone(true); }, function () { select(el); onDone(false); });
    } else { select(el); onDone(false); }
  }

  function wire(btn, el) {
    var textual = !btn.classList.contains('icon');
    var label = btn.querySelector('.copy-label');
    var idle = label ? label.textContent : '';
    var timer = null;
    btn.addEventListener('click', function () {
      copyText(textFor(el), function (ok) {
        btn.classList.add('done');
        btn.setAttribute('aria-label', ok ? 'Copied' : 'Press ⌘C to copy');
        if (label) label.textContent = ok ? 'Copied' : 'Press ⌘C';
        clearTimeout(timer);
        timer = setTimeout(function () {
          btn.classList.remove('done');
          btn.setAttribute('aria-label', 'Copy to clipboard');
          if (label) label.textContent = idle;
        }, 2000);
      }, el);
    });
    if (textual && !btn.querySelector('svg')) btn.insertAdjacentHTML('afterbegin', ICON_COPY + ICON_DONE);
  }

  function makeButton(extra) {
    var b = document.createElement('button');
    b.type = 'button';
    b.className = 'copy icon' + (extra || '');
    b.setAttribute('aria-label', 'Copy to clipboard');
    b.title = 'Copy';
    b.innerHTML = ICON_COPY + ICON_DONE;
    return b;
  }

  function bindCopy(scope) {
    // Buttons already in the markup.
    scope.querySelectorAll('[data-copy-target]').forEach(function (btn) {
      var el = document.querySelector(btn.getAttribute('data-copy-target'));
      if (!el) return;
      if (!btn.querySelector('.copy-label')) {
        btn.innerHTML = '<span class="copy-label">' + btn.textContent + '</span>';
      }
      wire(btn, el);
    });
    // A terminal window without a button gets an icon in its title bar.
    scope.querySelectorAll('.term').forEach(function (t) {
      var bar = t.querySelector('.term-bar'), pre = t.querySelector('pre');
      if (!bar || !pre || bar.querySelector('.copy')) return;
      var b = makeButton();
      bar.appendChild(b);
      wire(b, pre);
    });
    // A bare command block gets an icon in its corner.
    scope.querySelectorAll('pre.code').forEach(function (pre) {
      if (pre.closest('.term') || pre.parentNode.classList.contains('code-wrap')) return;
      var box = document.createElement('div');
      box.className = 'code-wrap';
      pre.parentNode.insertBefore(box, pre);
      box.appendChild(pre);
      var b = makeButton(' corner');
      box.appendChild(b);
      wire(b, pre);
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
    if (window.CRDemos) window.CRDemos.bind(scope);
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
