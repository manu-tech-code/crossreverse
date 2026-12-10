// Animated walkthroughs for the docs. Each one is a small mock of the app that plays a
// scripted sequence (cursor, clicks, typing) with a caption for every step.
// Progressive enhancement: without JavaScript the page keeps its screenshots and text.
(function () {
  'use strict';

  var W = 720, H = 440;                // design size of every mock window
  var CANCEL = {};
  var calm = function () { return window.matchMedia && matchMedia('(prefers-reduced-motion: reduce)').matches; };

  // ---- the mock app -------------------------------------------------------

  function side(opts) {
    opts = opts || {};
    return '<div class="m-side">' +
      '<div class="m-brand"><img src="/img/icon.webp" alt=""><div><b>CrossReverse</b><small>Version 0.1.2</small></div></div>' +
      '<div class="m-nav"><a data-t="lib" class="on">Library</a><a data-t="inst">Install Software</a><a>Runtimes</a><a>Settings</a></div>' +
      '<div class="m-h"><span>BOTTLES</span><i data-t="plus">+</i></div>' +
      '<div class="m-list" data-t="blist">' + (opts.bottles || '') + '</div>' +
      '<div class="m-ready"><i></i><div><b>System ready</b><small>Default runtime: wine-devel-11.23</small></div></div>' +
      '</div>';
  }
  var BOTTLE_ROW = '<div class="m-brow" data-t="brow"><span class="m-badge">S</span><div><b>Steam</b><small>Windows 10 · wine-devel-11.23</small></div><em>★</em></div>';

  function bottleHead(extra) {
    return '<div class="m-bhead"><span class="m-badge big">S</span><div><h4>Steam <u>Default</u></h4>' +
      '<p><s>Windows 10</s><s>64-bit</s><s>Runtime: wine-devel-11.23</s><s>Graphics: Best</s></p></div>' +
      '<div class="m-acts"><span class="m-btn">⤓ Install…</span><span class="m-btn pri" data-t="runbtn">▷ Run Program…</span></div></div>' +
      '<div class="m-tabs"><span class="' + (extra === 'settings' ? '' : 'on') + '">Programs</span><span>Installed</span><span>Windows Tools</span><span>Logs</span><span class="' + (extra === 'settings' ? 'on' : '') + '">Settings</span></div>';
  }

  function dialog(id, title, sub, body, foot) {
    return '<div class="m-dim" data-t="' + id + '"><div class="m-dialog"><h5>' + title + '</h5><p>' + sub + '</p>' + body +
      '<div class="m-foot">' + foot + '</div></div></div>';
  }

  // ---- scenes -------------------------------------------------------------

  var DEMOS = {};

  DEMOS['install-app'] = {
    title: 'Installing the app',
    steps: ['Open the disk image.', 'Drag CrossReverse onto Applications.', 'Right-click it and choose Open the first time.', 'CrossReverse is ready.'],
    render: function () {
      return '<div class="m-desk">' +
        '<div class="m-win dmg" data-t="dmg"><div class="m-title"><i></i><i></i><i></i><span>CrossReverse</span></div>' +
        '<div class="m-dmg"><div class="m-ico" data-t="app"><img src="/img/icon.webp" alt=""><span>CrossReverse</span></div>' +
        '<div class="m-arrow">→</div>' +
        '<div class="m-ico folder" data-t="apps"><div class="fold"></div><span>Applications</span></div></div>' +
        '<div class="m-copy" data-t="copy"><b>Copying…</b><div class="m-bar"><i data-t="copybar"></i></div></div></div>' +
        '<div class="m-win apps" data-t="appsw"><div class="m-title"><i></i><i></i><i></i><span>Applications</span></div><div class="m-grid">' +
        '<div class="m-ico ghost"><b></b><span>Calculator</span></div><div class="m-ico ghost"><b></b><span>Notes</span></div><div class="m-ico ghost"><b></b><span>Safari</span></div>' +
        '<div class="m-ico" data-t="app2"><img src="/img/icon.webp" alt=""><span>CrossReverse</span>' +
        '<div class="m-menu" data-t="ctx"><span>Open</span><span>Show Package Contents</span><span>Get Info</span></div></div></div></div>' +
        '<div class="m-alert" data-t="gate"><img src="/img/icon.webp" alt=""><div><b>“CrossReverse” can’t be verified</b><p>Are you sure you want to open it?</p></div><span class="m-btn pri" data-t="gateopen">Open</span></div>' +
        '<div class="m-win app" data-t="appwin"><div class="m-title"><i></i><i></i><i></i></div><div class="m-frame">' + side() +
        '<div class="m-main"><div class="m-welcome"><h4>Run Windows apps on your Mac</h4><p>Create a bottle, install a program, run it.</p></div></div></div></div>' +
        '</div>';
    },
    script: async function (a) {
      a.step(0); a.cursor(560, 380); await a.show('dmg'); await a.wait(900);
      a.step(1); await a.drag('app', 'apps'); await a.show('copy'); await a.progress('copybar', 1100); await a.wait(300); await a.hide('copy');
      a.step(2); await a.hide('dmg'); await a.show('appsw'); await a.click('app2'); await a.show('ctx'); await a.wait(600); await a.click('ctx span'); await a.hide('ctx'); await a.hide('appsw');
      await a.show('gate'); await a.wait(700); await a.click('gateopen'); await a.hide('gate');
      a.step(3); await a.show('appwin'); await a.wait(2200);
    }
  };

  DEMOS['create-bottle'] = {
    title: 'Creating a bottle',
    steps: ['Click + next to Bottles.', 'Give the bottle a name.', 'Press Create.', 'The new bottle is ready to use.'],
    render: function () {
      return '<div class="m-win full"><div class="m-title"><i></i><i></i><i></i></div><div class="m-frame">' + side({ bottles: '' }) +
        '<div class="m-main"><div class="m-view on" data-t="empty"><div class="m-card center"><div class="m-big">▢</div><b>No bottles yet</b><p>Create a bottle to start installing Windows software.</p><span class="m-btn pri">+ New Bottle</span></div></div>' +
        '<div class="m-view" data-t="bview">' + bottleHead() +
        '<div class="m-card center slim"><b>No programs yet</b><p>Add a game or program you already have, install software, or run a program directly.</p><div class="m-row"><span class="m-btn">＋ Add Program…</span><span class="m-btn">⤓ Install Software</span><span class="m-btn">▷ Run Program…</span></div></div></div></div>' +
        dialog('nb', 'New Bottle', 'A fresh, self-contained Windows environment.',
          '<div class="m-form"><label>Name</label><div class="m-input" data-t="nameinput"><span class="ph">My Windows Apps</span><span class="val" data-t="nameval"></span><i class="caret"></i></div>' +
          '<label>Windows</label><div class="m-input sel">Windows 10 (64-bit)<em>▾</em></div>' +
          '<label>Runtime</label><div class="m-input sel">Default (wine-devel-11.23)<em>▾</em></div></div>' +
          '<div class="m-making" data-t="making"><b>Creating bottle…</b><div class="m-bar"><i data-t="makebar"></i></div></div>',
          '<span class="m-btn">Cancel</span><span class="m-btn pri" data-t="create">✓ Create</span>') +
        '</div></div>';
    },
    script: async function (a) {
      a.step(0); a.cursor(360, 300); await a.wait(500); await a.click('plus'); await a.show('nb'); await a.wait(400);
      a.step(1); await a.click('nameinput'); await a.type('nameval', 'Steam', 'nameinput'); await a.wait(500);
      a.step(2); await a.click('create'); await a.show('making'); await a.progress('makebar', 1300); await a.wait(200);
      await a.hide('nb'); await a.hide('empty'); await a.html('blist', BOTTLE_ROW); await a.show('bview'); await a.wait(300);
      a.step(3); await a.move('brow'); await a.wait(2200);
    }
  };

  DEMOS['install-software'] = {
    title: 'Installing a program from the catalog',
    steps: ['Open Install Software.', 'Pick a program. Steam is selected here.', 'Choose a new bottle and press Install.', 'It downloads, installs and appears as a bottle.'],
    render: function () {
      return '<div class="m-win full"><div class="m-title"><i></i><i></i><i></i></div><div class="m-frame">' + side() +
        '<div class="m-main"><div class="m-view on" data-t="libv"><div class="m-card center"><div class="m-big">▢</div><b>No bottles yet</b><p>Install a program and it gets its own bottle.</p></div></div>' +
        '<div class="m-view" data-t="instv"><h4 class="m-h4">Install Software</h4><p class="m-sub">Pick an app from the catalog, or run any Windows installer.</p>' +
        '<div class="m-cols"><div class="m-card list"><div class="m-seg"><span class="on">All Apps</span><span>Featured</span></div>' +
        '<div class="m-app"><span class="ic">⚒</span><div><b>7-Zip</b><small>Utilities</small></div></div>' +
        '<div class="m-app"><span class="ic">✎</span><div><b>Notepad++</b><small>Productivity</small></div></div>' +
        '<div class="m-app" data-t="steamrow"><span class="ic">🎮</span><div><b>Steam</b><small>Games</small></div></div></div>' +
        '<div class="m-card detail"><div class="m-hint on" data-t="hint">Select a program</div><div class="m-det" data-t="det"><h4>Steam</h4><p>Valve’s game store and launcher, for Windows-only games.</p>' +
        '<div class="m-note">Sign in, then install games from the library. Games that need kernel anti-cheat will not run.</div>' +
        '<div class="m-dest"><b>Destination</b><div class="m-seg"><span class="on">New bottle</span><span>Existing bottle</span></div><div class="m-frow"><label>Bottle name</label><div class="m-input">Steam</div></div></div>' +
        '<div class="m-right"><span class="m-btn pri" data-t="doinstall">⤓ Install</span></div></div></div></div></div></div>' +
        '<div class="m-dim" data-t="prog"><div class="m-dialog"><h5>Installing Steam</h5><ul class="m-steps">' +
        '<li data-t="s1"><i></i>Downloading SteamSetup.exe</li><li data-t="s2"><i></i>Creating the Steam bottle</li><li data-t="s3"><i></i>Running the installer</li><li data-t="s4"><i></i>Making a launcher</li></ul>' +
        '<div class="m-bar"><i data-t="pbar"></i></div></div></div>' +
        '<div class="m-toast" data-t="toast">✓ Steam is installed</div></div></div>';
    },
    script: async function (a) {
      a.step(0); a.cursor(380, 330); await a.wait(500); await a.click('inst'); await a.cls('lib', 'on', false); await a.cls('inst', 'on', true); await a.hide('libv'); await a.show('instv'); await a.wait(500);
      a.step(1); await a.click('steamrow'); await a.cls('steamrow', 'sel', true); await a.hide('hint'); await a.show('det'); await a.wait(900);
      a.step(2); await a.click('doinstall'); await a.show('prog');
      await a.cls('s1', 'on', true); await a.progress('pbar', 1000, 0.25); await a.cls('s1', 'done', true);
      await a.cls('s2', 'on', true); await a.progress('pbar', 600, 0.5); await a.cls('s2', 'done', true);
      await a.cls('s3', 'on', true); await a.progress('pbar', 900, 0.85); await a.cls('s3', 'done', true);
      await a.cls('s4', 'on', true); await a.progress('pbar', 500, 1); await a.cls('s4', 'done', true); await a.wait(400);
      a.step(3); await a.hide('prog'); await a.html('blist', BOTTLE_ROW); await a.show('toast'); await a.wait(2400);
    }
  };

  var PROGRAM_TILE = '<div class="m-tile" data-t="tile"><span class="tic">S</span><b>Steam</b></div>';
  DEMOS['run-program'] = {
    title: 'Running a program',
    steps: ['Open the bottle that has your program.', 'Click the program in its Programs tab.', 'Windows starts up in the background.', 'The program opens in its own window.'],
    render: function () {
      return '<div class="m-desk"><div class="m-win full" style="inset:0"><div class="m-title"><i></i><i></i><i></i></div><div class="m-frame">' + side({ bottles: BOTTLE_ROW }) +
        '<div class="m-main"><div class="m-view on">' + bottleHead() +
        '<div class="m-over"><span>1 program</span><span class="m-btn">＋ Add Program…</span></div><div class="m-tiles">' + PROGRAM_TILE + '</div></div></div></div>' +
        '<div class="m-status" data-t="status"><i class="spin"></i>Starting Steam…</div></div>' +
        '<div class="m-win prog" data-t="pwin"><div class="m-title dark"><i></i><i></i><i></i><span>Steam</span></div><div class="m-steam"><div class="m-logo">S</div><h4>Sign in to Steam</h4>' +
        '<div class="m-input dk">Account name</div><div class="m-input dk">Password</div><span class="m-btn blue">Sign In</span></div></div></div>';
    },
    script: async function (a) {
      a.step(0); a.cursor(360, 260); await a.wait(400); await a.click('brow'); await a.wait(500);
      a.step(1); await a.click('tile'); await a.cls('tile', 'sel', true); await a.wait(400);
      a.step(2); await a.show('status'); await a.wait(1500); await a.hide('status');
      a.step(3); await a.show('pwin'); await a.wait(2600);
    }
  };

  DEMOS['add-program'] = {
    title: 'Adding a program that has no installer',
    steps: ['Open the bottle and press Add Program…', 'Point to the .exe inside the unpacked folder.', 'Name it and press Add.', 'It shows up in the Programs tab, ready to run.'],
    render: function () {
      return '<div class="m-win full"><div class="m-title"><i></i><i></i><i></i></div><div class="m-frame">' + side({ bottles: BOTTLE_ROW }) +
        '<div class="m-main"><div class="m-view on">' + bottleHead() +
        '<div class="m-card center slim" data-t="none"><b>No programs yet</b><p>Add a game or program you already have.</p><div class="m-row"><span class="m-btn" data-t="addbtn">＋ Add Program…</span><span class="m-btn">⤓ Install Software</span><span class="m-btn">▷ Run Program…</span></div></div>' +
        '<div class="m-tiles" data-t="tiles"><div class="m-tile" data-t="newtile"><span class="tic g">M</span><b>MyGame</b></div></div></div></div></div>' +
        dialog('ap', 'Add Program', 'A game or program that is already on this Mac or in the bottle.',
          '<div class="m-form"><label>Program</label><div class="m-input mono" data-t="pathbox"><span class="val" data-t="pathval"></span><i class="caret"></i></div>' +
          '<label>Name</label><div class="m-input" data-t="nbox"><span class="val" data-t="nval"></span><i class="caret"></i></div></div>',
          '<span class="m-btn">Cancel</span><span class="m-btn pri" data-t="addok">＋ Add</span>') +
        '</div>';
    },
    script: async function (a) {
      a.step(0); a.cursor(380, 360); await a.wait(500); await a.click('addbtn'); await a.show('ap'); await a.wait(400);
      a.step(1); await a.click('pathbox'); await a.type('pathval', 'C:\\Games\\MyGame\\MyGame.exe', 'pathbox'); await a.wait(500);
      a.step(2); await a.click('nbox'); await a.type('nval', 'MyGame', 'nbox'); await a.wait(300); await a.click('addok'); await a.hide('ap'); await a.cls('none', 'gone', true);
      a.step(3); await a.show('tiles'); await a.wait(300); await a.move('newtile'); await a.wait(2200);
    }
  };

  // ---- player -------------------------------------------------------------

  function build(host) {
    var d = DEMOS[host.getAttribute('data-demo')];
    if (!d || host.getAttribute('data-bound')) return;
    host.setAttribute('data-bound', '1');
    host.classList.add('demo');

    host.innerHTML =
      '<div class="demo-frame"><div class="demo-stage" aria-hidden="true"></div>' +
      '<button type="button" class="demo-btn" aria-label="Pause animation"><svg class="i-pause" width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><rect x="6" y="5" width="4" height="14" rx="1"/><rect x="14" y="5" width="4" height="14" rx="1"/></svg><svg class="i-play" width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><path d="M7 5l12 7-12 7z"/></svg></button></div>' +
      '<ol class="demo-steps">' + d.steps.map(function (s, i) { return '<li><button type="button" data-i="' + i + '"><span>' + (i + 1) + '</span>' + s + '</button></li>'; }).join('') + '</ol>';
    host.setAttribute('role', 'group');
    host.setAttribute('aria-label', d.title + ': animated walkthrough');

    var frame = host.querySelector('.demo-frame'), stage = host.querySelector('.demo-stage');
    var steps = host.querySelectorAll('.demo-steps button'), btn = host.querySelector('.demo-btn');
    var st = { token: 0, paused: false, visible: false, ff: false, resume: null, cursor: null, cx: 0, cy: 0, scale: 1 };

    function fit() { st.scale = frame.clientWidth / W; frame.style.setProperty('--s', st.scale); frame.style.height = (H * st.scale) + 'px'; }
    fit();
    if (window.ResizeObserver) new ResizeObserver(fit).observe(frame);

    function $(sel) { return stage.querySelector('[data-t="' + sel.split(' ')[0] + '"]' + (sel.indexOf(' ') > 0 ? ' ' + sel.slice(sel.indexOf(' ') + 1) : '')); }
    function gone() { return !host.isConnected; }

    async function gate(my) {
      if (gone() || my !== st.token) throw CANCEL;
      while (st.paused || !st.visible) {
        await new Promise(function (r) { st.resume = r; });
        if (gone() || my !== st.token) throw CANCEL;
      }
    }
    function sleep(ms) { return new Promise(function (r) { setTimeout(r, ms); }); }

    function api(my, from) {
      var a = {};
      var pace = async function (ms) { await gate(my); if (!st.ff) await sleep(ms); await gate(my); };
      a.wait = function (ms) { return pace(ms); };
      a.step = function (i) {
        if (i === from) { st.ff = false; stage.classList.remove('ff'); }
        steps.forEach(function (b, k) { b.parentNode.className = k === i ? 'on' : (k < i ? 'past' : ''); });
        if (i === 0 && from === 0) { /* fresh run */ }
      };
      a.cursor = function (x, y) { place(x, y); };
      function place(x, y) { st.cx = x; st.cy = y; st.cursor.style.transform = 'translate(' + x + 'px,' + y + 'px)'; }
      a.move = async function (sel) {
        await gate(my);
        var el = $(sel); if (!el) return;
        var r = el.getBoundingClientRect(), s = stage.getBoundingClientRect();
        place((r.left - s.left) / st.scale + Math.min(r.width / st.scale * 0.5, 120), (r.top - s.top) / st.scale + r.height / st.scale * 0.55);
        await pace(650);
      };
      a.click = async function (sel) {
        await a.move(sel); var el = $(sel);
        if (!st.ff) { st.cursor.classList.add('press'); await sleep(140); st.cursor.classList.remove('press'); ripple(); }
        if (el) { el.classList.add('hit'); setTimeout(function () { el.classList.remove('hit'); }, 300); }
        await pace(150);
      };
      function ripple() {
        var r = document.createElement('i'); r.className = 'ripple';
        r.style.left = (st.cx - 14) + 'px'; r.style.top = (st.cy - 14) + 'px'; stage.appendChild(r);
        setTimeout(function () { r.remove(); }, 600);
      }
      a.drag = async function (from, to) {
        await a.move(from);
        if (!st.ff) { st.cursor.classList.add('press'); await sleep(120); }
        var src = $(from), el = $(to), r = el.getBoundingClientRect(), s = stage.getBoundingClientRect();
        var sr = src.getBoundingClientRect();
        var dx = (r.left - sr.left) / st.scale + 8, dy = (r.top - sr.top) / st.scale + 6;
        src.classList.add('drag'); src.style.transform = 'translate(' + dx + 'px,' + dy + 'px)';
        place((r.left - s.left) / st.scale + r.width / st.scale * 0.5, (r.top - s.top) / st.scale + r.height / st.scale * 0.4);
        await pace(800); st.cursor.classList.remove('press');
        src.classList.add('dropped');
        await pace(250);
      };
      a.show = async function (sel) { await gate(my); var el = $(sel); if (el) el.classList.add('on'); await pace(380); };
      a.hide = async function (sel) { await gate(my); var el = $(sel); if (el) el.classList.remove('on'); await pace(300); };
      a.cls = async function (sel, c, on) { await gate(my); var el = $(sel); if (el) el.classList.toggle(c, on); await pace(150); };
      a.html = async function (sel, h) { await gate(my); var el = $(sel); if (el) el.innerHTML = h; await pace(300); };
      a.type = async function (sel, text, box) {
        await gate(my); var el = $(sel), b = box && $(box);
        if (b) b.classList.add('typing');
        for (var i = 1; i <= text.length; i++) {
          el.textContent = text.slice(0, i);
          if (!st.ff) await pace(70 + Math.random() * 50);
        }
        await gate(my); if (b) b.classList.remove('typing');
        if (b) b.classList.add('filled');
      };
      a.progress = async function (sel, ms, to) {
        await gate(my); var el = $(sel); if (!el) return; to = to || 1;
        el.style.transition = st.ff ? 'none' : 'width ' + ms + 'ms linear';
        el.style.width = (to * 100) + '%';
        await pace(ms);
      };
      return a;
    }

    async function run(from) {
      var my = ++st.token;
      st.ff = from > 0;
      stage.classList.toggle('ff', st.ff);
      stage.innerHTML = d.render() + '<i class="cur"></i>';
      st.cursor = stage.querySelector('.cur'); st.cx = 40; st.cy = 40;
      st.cursor.style.transform = 'translate(560px,330px)';
      var a = api(my, from);
      try {
        await gate(my);
        await d.script(a);
        await a.wait(1400);
        await gate(my);
        if (my === st.token) run(0);
      } catch (e) { if (e !== CANCEL) throw e; }
    }

    function finalFrame() {
      // Reduced motion: run everything instantly once and stay on the last step.
      var my = ++st.token; st.ff = true; stage.classList.add('ff');
      stage.innerHTML = d.render() + '<i class="cur" style="display:none"></i>';
      st.cursor = stage.querySelector('.cur');
      var a = api(my, 99); st.visible = true; st.paused = false;
      d.script(a).then(function () { st.paused = true; setPaused(true); }, function () {});
    }

    function setPaused(p) {
      st.paused = p; host.classList.toggle('paused', p);
      btn.setAttribute('aria-label', p ? 'Play animation' : 'Pause animation');
      if (!p && st.resume) { var r = st.resume; st.resume = null; r(); }
    }
    btn.addEventListener('click', function () { setPaused(!st.paused); });
    steps.forEach(function (b) {
      b.addEventListener('click', function () {
        st.token++; if (st.resume) { var r = st.resume; st.resume = null; r(); }
        setPaused(false); st.visible = true; run(+b.getAttribute('data-i'));
      });
    });

    if (calm()) {
      host.classList.add('reduced'); finalFrame();
      btn.addEventListener('click', function () { host.classList.remove('reduced'); st.token++; st.paused = false; st.visible = true; run(0); }, { once: true });
      return;
    }
    run(0);
    if ('IntersectionObserver' in window) {
      new IntersectionObserver(function (es) {
        st.visible = es[0].isIntersecting;
        if (st.visible && st.resume && !st.paused) { var r = st.resume; st.resume = null; r(); }
      }, { threshold: 0.35 }).observe(frame);
    } else { st.visible = true; }
  }

  function bind(scope) {
    (scope || document).querySelectorAll('[data-demo]').forEach(build);
  }
  window.CRDemos = { bind: bind };
  bind(document);
})();
