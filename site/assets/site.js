// Progressive enhancement only: every page reads fine without this file.
(function () {
  // Copy buttons: <button class="copy" data-copy-target="#id"> copies that element's text.
  document.querySelectorAll('[data-copy-target]').forEach(function (btn) {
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
  function select(el) {
    var r = document.createRange();
    r.selectNodeContents(el);
    var s = window.getSelection();
    s.removeAllRanges();
    s.addRange(r);
  }

  // Tabs: <div class="tabs" role="tablist"> with <button role="tab" aria-controls="panel-id">.
  document.querySelectorAll('[role="tablist"]').forEach(function (list) {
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
})();

;(function(){var c=document.querySelector('.side a[aria-current="page"]');var s=c&&c.closest('.side');if(s&&window.matchMedia&&matchMedia('(max-width:720px)').matches){s.scrollLeft=Math.max(0,c.offsetLeft-20);}})();

;(function(){
  var btn=document.querySelector('.theme-toggle'); if(!btn) return;
  var root=document.documentElement, mq=window.matchMedia&&matchMedia('(prefers-color-scheme: dark)');
  function current(){return root.dataset.theme||(mq&&mq.matches?'dark':'light');}
  function label(){var d=current()==='dark';btn.setAttribute('aria-label',d?'Switch to light theme':'Switch to dark theme');btn.setAttribute('aria-pressed',d?'true':'false');}
  btn.addEventListener('click',function(){var n=current()==='dark'?'light':'dark';root.dataset.theme=n;try{localStorage.setItem('cr-theme',n);}catch(e){}label();});
  if(mq&&mq.addEventListener)mq.addEventListener('change',label);
  label();
})();
