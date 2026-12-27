//! Script injected into every page of the content webviews.
//!
//! Rondone redirects links that ask for a new window to a new tab and forwards
//! the browser shortcuts to the host through the IPC bridge so they work while
//! a page has focus.
//!
//! The script is generated per session with a random token: `window.ipc` is
//! visible to every page, so the host only accepts messages that carry the
//! token baked into this closure.

pub const CONTENT_INIT_JS: &str = r#"
(function () {
  if (window.top !== window) return;

  var token = '__RONDONE_TOKEN__';
  var isMac = /Mac/.test(navigator.platform || '');

  function send(action, value) {
    try {
      window.ipc.postMessage(JSON.stringify({ action: action, value: value || '', token: token }));
    } catch (_) {}
  }

  try {
    window.open = function (url) {
      if (url) { send('new_tab', String(url)); }
      return null;
    };
  } catch (_) {}

  function webLink(target) {
    var el = target;
    while (el && el.tagName !== 'A') { el = el.parentElement; }
    if (!el || !el.href) return null;
    if (!/^(https?|file):/i.test(el.href)) return null;
    return el;
  }

  document.addEventListener('click', function (e) {
    var el = e.target;
    while (el && el.tagName !== 'A') { el = el.parentElement; }
    if (!el || !el.href) return;
    var blank = el.target === '_blank' || el.getAttribute('target') === '_blank';
    // Cmd/Ctrl+click on a web link opens it in a new tab; other links keep
    // their normal behaviour.
    var newTabClick = e.button === 0 && (e.metaKey || e.ctrlKey) && /^(https?|file):/i.test(el.href);
    if (blank || newTabClick) {
      e.preventDefault();
      send('new_tab', el.href);
    }
  }, true);

  // Middle click on a web link opens it in a new tab.
  document.addEventListener('auxclick', function (e) {
    if (e.button !== 1) return;
    var el = webLink(e.target);
    if (!el) return;
    e.preventDefault();
    send('new_tab', el.href);
  }, true);

  window.addEventListener('keydown', function (e) {
    var mod = e.metaKey || e.ctrlKey;
    var key = (e.key || '').toLowerCase();
    var action = null;
    if (e.ctrlKey && key === 'tab') {
      e.preventDefault();
      send(e.shiftKey ? 'prev_tab' : 'next_tab');
      return;
    }
    if (key === 'f11' || (mod && e.altKey && key === 'f')) {
      action = 'toggle_fullscreen';
    } else if (mod && !e.altKey) {
      if (key === 'l') { action = 'focus_address'; }
      else if (key === 'r') { action = 'reload'; }
      else if (key === 'd') { action = 'toggle_bookmark'; }
      else if (key === 't') { action = e.shiftKey ? 'reopen_tab' : 'new_tab'; }
      else if (key === 'w') { action = 'close_tab'; }
      else if (key === '[') { action = 'back'; }
      else if (key === ']') { action = 'forward'; }
      else if (key === 'p') { action = 'print'; }
      else if (key === 'f') { action = 'find_open'; }
      else if (key === '=' || key === '+') { action = 'zoom_in'; }
      else if (key === '-' || key === '_') { action = 'zoom_out'; }
      else if (key === '0') { action = 'zoom_reset'; }
      else if (key === 'n' && e.shiftKey) { action = 'new_private_tab'; }
      else if ((isMac && key === 'y') || (!isMac && key === 'h')) { action = 'open_history'; }
    } else if (e.altKey && !mod) {
      if (key === 'arrowleft') { action = 'back'; }
      else if (key === 'arrowright') { action = 'forward'; }
    }
    if (!action && mod && !e.altKey && key >= '1' && key <= '9') {
      e.preventDefault();
      send('select_tab_index', key);
      return;
    }
    if (!action && key === 'escape') {
      if (document.readyState !== 'complete') {
        action = 'stop';
      } else if (window.__rondoneFindOpen === true) {
        action = 'find_close';
      }
    }
    if (!action) return;
    e.preventDefault();
    send(action);
  }, true);

  // ---- find in page ------------------------------------------------------
  // `window.find` scrolls to the next match and keeps the selection, so the
  // page DOM is never touched. The occurrence count is computed separately
  // for the status label and is capped to keep huge pages cheap.
  function findInPage(query, backwards) {
    var result = { found: false, count: 0 };
    if (typeof query !== 'string' || !query) return result;
    try {
      result.found = window.find(query, false, !!backwards, true, false, true, false);
    } catch (_) {
      try {
        result.found = window.find(query, false, !!backwards, true, false, false, false);
      } catch (_) {
        result.found = false;
      }
    }
    try {
      var text = document.body ? (document.body.innerText || '') : '';
      if (text.length <= 2000000) {
        var hay = text.toLowerCase();
        var needle = query.toLowerCase();
        var index = 0;
        var guard = 0;
        while ((index = hay.indexOf(needle, index)) !== -1) {
          result.count++;
          index += needle.length;
          if (++guard >= 1000) break;
        }
      }
    } catch (_) {}
    return result;
  }

  window.__rondoneFind = findInPage;

  // ---- credential manager ------------------------------------------------
  // Only https origins and loopback http may store or receive credentials.
  function loginOrigin() {
    var origin = '';
    try { origin = window.location.origin || ''; } catch (_) { return ''; }
    if (origin.indexOf('https://') === 0) return origin;
    if (origin.indexOf('http://localhost') === 0 || origin.indexOf('http://127.0.0.1') === 0 || origin.indexOf('http://[::1]') === 0) return origin;
    return '';
  }

  function visibleInput(el) {
    if (!el || el.disabled || el.readOnly) return false;
    var style = window.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity || '1') === 0) return false;
    var rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function findLoginForm() {
    var passwords = [];
    var inputs = document.querySelectorAll('input[type="password"]');
    for (var i = 0; i < inputs.length; i++) {
      if (visibleInput(inputs[i])) passwords.push(inputs[i]);
    }
    if (passwords.length !== 1) return null;
    var password = passwords[0];
    var scope = password.form || document;
    var fields = scope.querySelectorAll('input');
    var username = null;
    for (var j = 0; j < fields.length; j++) {
      var el = fields[j];
      if (el === password) break;
      var type = (el.getAttribute('type') || 'text').toLowerCase();
      if ((type === 'text' || type === 'email' || type === 'tel') && visibleInput(el)) username = el;
    }
    return { username: username, password: password };
  }

  function fillCredential(cred) {
    if (!cred || typeof cred.username !== 'string' || typeof cred.password !== 'string') return;
    var form = findLoginForm();
    if (!form || form.password.value) return;
    var setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set;
    if (form.username && !form.username.value) {
      setter.call(form.username, cred.username);
      form.username.dispatchEvent(new Event('input', { bubbles: true }));
      form.username.dispatchEvent(new Event('change', { bubbles: true }));
    }
    setter.call(form.password, cred.password);
    form.password.dispatchEvent(new Event('input', { bubbles: true }));
    form.password.dispatchEvent(new Event('change', { bubbles: true }));
  }

  window.__rondoneVault = { fill: fillCredential };

  function captureCredential() {
    var origin = loginOrigin();
    if (!origin) return;
    var form = findLoginForm();
    if (!form || !form.password.value) return;
    var username = form.username ? form.username.value : '';
    send('credentials_capture', JSON.stringify({ origin: origin, username: username, password: form.password.value }));
  }

  document.addEventListener('submit', function (e) {
    var form = e.target;
    if (form && form.querySelector && form.querySelector('input[type="password"]')) captureCredential();
  }, true);

  document.addEventListener('click', function (e) {
    var el = e.target;
    while (el && el.tagName !== 'BUTTON' && el.tagName !== 'INPUT') { el = el.parentElement; }
    if (!el) return;
    var type = (el.getAttribute('type') || '').toLowerCase();
    var submits = (el.tagName === 'BUTTON' && (type === '' || type === 'submit')) || (el.tagName === 'INPUT' && type === 'submit');
    if (submits) setTimeout(captureCredential, 50);
  }, true);

  function requestCredential() {
    var origin = loginOrigin();
    if (!origin) return;
    var form = findLoginForm();
    if (!form) return;
    var username = form.username ? (form.username.value || '') : '';
    send('credentials_lookup', JSON.stringify({ origin: origin, username: username }));
  }

  function scheduleLookup() {
    setTimeout(requestCredential, 250);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', scheduleLookup);
  } else {
    scheduleLookup();
  }
})();
"#;

/// Build the initialization script for one session.
pub fn content_init_script(token: &str) -> String {
    CONTENT_INIT_JS.replace("__RONDONE_TOKEN__", token)
}
