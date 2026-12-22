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

  document.addEventListener('click', function (e) {
    var el = e.target;
    while (el && el.tagName !== 'A') { el = el.parentElement; }
    if (!el) return;
    if ((el.target === '_blank' || el.getAttribute('target') === '_blank') && el.href) {
      e.preventDefault();
      send('new_tab', el.href);
    }
  }, true);

  window.addEventListener('keydown', function (e) {
    var mod = e.metaKey || e.ctrlKey;
    var key = (e.key || '').toLowerCase();
    var action = null;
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
    } else if (e.altKey && !mod) {
      if (key === 'arrowleft') { action = 'back'; }
      else if (key === 'arrowright') { action = 'forward'; }
    }
    if (!action && key === 'escape' && document.readyState !== 'complete') {
      action = 'stop';
    }
    if (!action) return;
    e.preventDefault();
    send(action);
  }, true);
})();
"#;

/// Build the initialization script for one session.
pub fn content_init_script(token: &str) -> String {
    CONTENT_INIT_JS.replace("__RONDONE_TOKEN__", token)
}
