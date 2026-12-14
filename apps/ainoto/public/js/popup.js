// 팝업 표시(이슈 #154). 서버는 후보를 숨겨 두고, 여기서 "오늘 하루 보지 않기"로 숨기지 않은 첫 번째만 띄운다.
// "오늘 하루"는 한국 시간(KST) 자정까지다. 팝업마다 쿠키(popup_hide_<id>)를 따로 둔다.
(function () {
  'use strict';
  var KST_MS = 9 * 3600 * 1000;
  var DAY_MS = 24 * 3600 * 1000;
  var layer = document.querySelector('[data-popup-layer]');
  if (!layer) return;

  // 다음 KST 자정의 UTC 밀리초
  function nextKstMidnight(now) {
    return (Math.floor((now + KST_MS) / DAY_MS) + 1) * DAY_MS - KST_MS;
  }
  function cookieName(id) { return 'popup_hide_' + id; }
  function isHidden(id) {
    return document.cookie.split('; ').indexOf(cookieName(id) + '=1') !== -1;
  }
  function hideToday(id) {
    var exp = new Date(nextKstMidnight(Date.now())).toUTCString();
    document.cookie = cookieName(id) + '=1; expires=' + exp + '; path=/; SameSite=Lax';
  }

  var popups = Array.prototype.slice.call(layer.querySelectorAll('[data-popup-id]'));
  var popup = null;
  for (var i = 0; i < popups.length; i++) {
    if (!isHidden(popups[i].getAttribute('data-popup-id'))) { popup = popups[i]; break; }
  }
  if (!popup) return;

  var opener = document.activeElement;
  var FOCUSABLE = 'a[href], button:not([disabled]), input, select, textarea, [tabindex]:not([tabindex="-1"])';

  function close() {
    popup.hidden = true;
    layer.hidden = true;
    document.body.classList.remove('popup-open');
    document.removeEventListener('keydown', onKey, true);
    if (opener && typeof opener.focus === 'function' && document.contains(opener)) opener.focus();
  }
  function onKey(e) {
    if (e.key === 'Escape') { e.preventDefault(); close(); return; }
    if (e.key !== 'Tab') return;
    var items = popup.querySelectorAll(FOCUSABLE);
    if (!items.length) { e.preventDefault(); popup.focus(); return; }
    var first = items[0], last = items[items.length - 1];
    if (e.shiftKey && (document.activeElement === first || document.activeElement === popup)) {
      e.preventDefault(); last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault(); first.focus();
    }
  }

  popup.querySelector('[data-popup-close]').addEventListener('click', close);
  popup.querySelector('[data-popup-today]').addEventListener('click', function () {
    hideToday(popup.getAttribute('data-popup-id'));
    close();
  });
  layer.addEventListener('click', function (e) { if (e.target === layer) close(); });

  layer.hidden = false;
  popup.hidden = false;
  document.body.classList.add('popup-open');
  document.addEventListener('keydown', onKey, true);
  var firstBtn = popup.querySelector('[data-popup-close]');
  (firstBtn || popup).focus();

  // 테스트용 노출(순수 계산)
  window.__popupTest = { nextKstMidnight: nextKstMidnight };
})();
