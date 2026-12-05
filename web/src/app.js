// Remo Frost Web — ブラウザで動くリモートデスクトップ(Phase 1: VNC)
import RFB from '../node_modules/@novnc/novnc/core/rfb.js';
import KeyTable from '../node_modules/@novnc/novnc/core/input/keysym.js';
import keysyms from '../node_modules/@novnc/novnc/core/input/keysymdef.js';

const $ = (id) => document.getElementById(id);
const show = (el, on = true) => el.classList.toggle('hidden', !on);
const views = ['login', 'status', 'session'];
function view(name) { views.forEach((v) => show($(v), v === name)); }

const api = async (path, opt = {}) => {
  const r = await fetch(path, { credentials: 'same-origin', headers: { 'Content-Type': 'application/json' }, ...opt });
  let j = {};
  try { j = await r.json(); } catch { /* 空 */ }
  return { ok: r.ok && j.ok !== false, status: r.status, ...j };
};

let info = {};      // 接続先の情報(PC名・別名・アドレス)
let sess = {};      // ログイン後の情報(検出結果・モニター)
let rfb = null;
let current = 'all'; // 表示中のタブ(all またはモニター番号)
let retries = 0;
let userClosed = false;

/* ---------- ステータス表示 ---------- */
function status(title, text = '', { spin = true, retry = false, logout = false } = {}) {
  view('status');
  $('statusTitle').textContent = title;
  $('statusText').textContent = text;
  show($('statusSpin'), spin);
  show($('retryBtn'), retry);
  show($('logoutBtn'), logout);
}
let toastTimer;
function toast(msg) {
  const t = $('toast');
  t.textContent = msg;
  show(t);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => show(t, false), 2600);
}

/* ---------- 起動 ---------- */
async function boot() {
  info = await api('/api/info').catch(() => ({}));
  // Android 版はログイン名が決まっている(remo)
  if (info.login_user && !$('user').value) $('user').value = info.login_user;
  const name = info.alias ? `${info.alias}(${info.pc})` : (info.pc || '');
  $('hostLabel').textContent = name ? `接続先: ${name}` : '接続先の PC';
  document.title = name ? `${name} - Remo Frost` : 'Remo Frost Web';
  if (info.setup) $('setupLink').href = info.setup; else show($('setupLink'), false);
  const s = await api('/api/session');
  if (s.ok) { sess = s; return start(); }
  view('login');
  const last = localStorage.getItem('remo.user');
  if (last) { $('user').value = last; $('pass').focus(); } else { $('user').focus(); }
}

$('loginForm').addEventListener('submit', async (e) => {
  e.preventDefault();
  const btn = $('loginBtn');
  btn.disabled = true;
  $('loginError').textContent = '';
  const user = $('user').value.trim();
  const r = await api('/api/login', { method: 'POST', body: JSON.stringify({ user, pass: $('pass').value }) })
    .catch(() => ({ ok: false, error: '接続先に届きません。ネットワークを確認してください' }));
  btn.disabled = false;
  if (!r.ok) { $('loginError').textContent = r.error || 'ログインできません'; return; }
  try { localStorage.setItem('remo.user', user); } catch { /* 保存できない環境 */ }
  $('pass').value = '';
  sess = await api('/api/session');
  start();
});

$('retryBtn').onclick = () => { retries = 0; start(); };
$('logoutBtn').onclick = async () => { await api('/api/logout', { method: 'POST' }); location.reload(); };

/* ---------- 接続 ---------- */
async function start() {
  userClosed = false;
  status('接続しています…', info.alias || info.pc || '');
  if (!sess.ok) sess = await api('/api/session');
  if (!sess.ok) { view('login'); return; }
  const p = sess.probe || {};
  if (!p.vnc && !p.rdp) {
    status('画面サーバーが見つかりません', '接続先で画面サーバーが動いていません。Linux は x11vnc か xrdp を入れてください。Mac は「画面共有」をオンにしてください(Ventura 以降は「システム設定」→「一般」→「共有」、それより前は「システム環境設定」→「共有」)。', { spin: false, retry: true, logout: true });
    return;
  }
  mode = pickMode();
  connect();
}

// 方式:vnc(いまの画面)/ rdp(RDP サーバー経由)。両方使えるときは前回の選択を使う
let mode = 'vnc';
let everConnected = false;
function pickMode() {
  const p = sess.probe || {};
  let m = '';
  try { m = localStorage.getItem('remo.mode') || ''; } catch { /* 無視 */ }
  if (m === 'rdp' && p.rdp) return 'rdp';
  if (m === 'vnc' && p.vnc) return 'vnc';
  return p.vnc ? 'vnc' : 'rdp';
}
function setMode(m) {
  if (m === mode) return;
  try { localStorage.setItem('remo.mode', m); } catch { /* 無視 */ }
  mode = m;
  markMode();
  show($('panel'), false);
  userClosed = true;
  closeAux();
  try { rfb?.disconnect(); } catch { /* 無視 */ }
  retries = 0;
  setTimeout(() => { userClosed = false; status('接続しています…', m === 'rdp' ? 'RDP でログインしています' : ''); connect(); }, 300);
}
function markMode() {
  const p = sess.probe || {};
  show($('modeRow'), !!(p.vnc && p.rdp));
  document.querySelectorAll('#modeSeg button').forEach((b) => b.classList.toggle('on', b.dataset.v === mode));
}
document.querySelectorAll('#modeSeg button').forEach((b) => { b.onclick = () => setMode(b.dataset.v); });
// RDP のときの画面の大きさ(この端末の画面に合わせる)
function rdpSize() {
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  let w = Math.round(window.innerWidth * dpr), h = Math.round(window.innerHeight * dpr);
  const k = Math.min(1, 1920 / Math.max(w, h));
  w = Math.max(800, Math.round(w * k)); h = Math.max(600, Math.round(h * k));
  return [w & ~1, h & ~1];
}

function connect() {
  if (rfb) { try { rfb.disconnect(); } catch { /* 既に切断 */ } }
  $('stage').innerHTML = '';
  everConnected = false;
  let url = `wss://${location.host}/ws/vnc`;
  if (mode === 'rdp') { const [w, h] = rdpSize(); url += `?mode=rdp&w=${w}&h=${h}`; }
  rfb = new RFB($('stage'), url, { wsProtocols: ['binary'] });
  rfb.scaleViewport = true;
  rfb.resizeSession = false;
  rfb.qualityLevel = 6;
  rfb.compressionLevel = 2;
  rfb.background = '#000';
  // 一定時間つながらないときは、待たせずに理由の候補を出す
  clearTimeout(connectTimer);
  connectTimer = setTimeout(() => {
    if (!$('cred').classList.contains('hidden')) return;
    status('画面サーバーから応答がありません', '画面サーバー(x11vnc など)が止まっているか、応答できない状態の可能性があります。接続先で画面サーバーを起動し直してから、再接続してください。', { spin: false, retry: true, logout: true });
    userClosed = true;
    try { rfb.disconnect(); } catch { /* 無視 */ }
  }, 20000);
  rfb.addEventListener('connect', onConnect);
  rfb.addEventListener('disconnect', onDisconnect);
  rfb.addEventListener('credentialsrequired', (e) => {
    $('statusTitle').textContent = '画面サーバーのパスワードを入れてください';
    // Mac の画面共有はユーザー名も求める
    const needUser = (e.detail?.types || []).includes('username');
    show($('credUser'), needUser);
    if (needUser && !$('credUser').value) $('credUser').value = sess.user || '';
    show($('cred'));
    (needUser && !$('credUser').value ? $('credUser') : $('credPass')).focus();
  });
  rfb.addEventListener('securityfailure', (e) => {
    clearTimeout(connectTimer);
    show($('cred'), false);
    status('画面サーバーの認証に失敗しました', e.detail.reason || '', { spin: false, retry: true, logout: true });
  });
  rfb.addEventListener('clipboard', (e) => {
    if (auxCaps.clip) return; // 補助チャネルの方で受け取る(日本語が化けないため)
    $('clipIn').value = e.detail.text;
    toast('接続先でコピーされました(コピペ欄に表示)');
  });
}

let connectTimer;
function onConnect() {
  clearTimeout(connectTimer);
  everConnected = true;
  lastFb = '';
  applyAndroid();
  // マウスの形が送られてこない接続先(Android・RDP)では、位置が分かるよう点を出す
  if (isAndroid() || mode === 'rdp') rfb.showDotCursor = true;
  retries = 0;
  view('session');
  buildTabs();
  setTab(current);
  $('session').classList.toggle('srv-cursor', serverCursor());
  requestAnimationFrame(balanceTools);
  openAux();
  applyTouch();
  toast('接続しました');
  hideToolbarSoon();
  if (window.matchMedia('(pointer: fine)').matches) rfb.focus();
}

function onDisconnect(e) {
  clearTimeout(connectTimer);
  closeAux();
  show($('cred'), false);
  if (userClosed) return;
  // RDP のログイン失敗などは理由を出す(再接続はしない)
  if (mode === 'rdp' && !everConnected) {
    api('/api/last-error').then((r) => {
      status('RDP で接続できませんでした', r.error || 'RDP サーバーに接続できませんでした', { spin: false, retry: true, logout: true });
    }).catch(() => status('RDP で接続できませんでした', '', { spin: false, retry: true, logout: true }));
    return;
  }
  if (!e.detail.clean && retries < 3) {
    retries++;
    status('接続が切れました', `再接続しています(${retries}/3)…`);
    setTimeout(connect, 1200 * retries);
    return;
  }
  status('接続が終了しました', e.detail.clean ? '' : '接続先との通信が途切れました', { spin: false, retry: true, logout: true });
}

$('credForm').addEventListener('submit', (e) => {
  e.preventDefault();
  $('statusTitle').textContent = '接続しています…';
  show($('cred'), false);
  const c = { password: $('credPass').value };
  if (!$('credUser').classList.contains('hidden')) c.username = $('credUser').value;
  rfb.sendCredentials(c);
  $('credPass').value = '';
});

/* ---------- モニターのタブ ---------- */
// xrdp の別セッションにつないでいるか(FreeRDP shadow は実機の画面なので含めない)
const rdpSeparate = () => mode === 'rdp' && !(sess.probe?.servers || []).includes('freerdp-shadow');
function monitors() {
  // xrdp の別セッションは実機のモニター配置と関係ないので、タブを出さない
  if (rdpSeparate()) return [];
  return (sess.monitors || []).slice().sort((a, b) => (b.primary - a.primary) || (a.x - b.x) || (a.y - b.y)); }

function buildTabs() {
  const tabs = $('tabs');
  tabs.innerHTML = '';
  const ms = monitors();
  if (ms.length < 2) { current = 'all'; return; }
  const mk = (key, label) => {
    const b = document.createElement('button');
    b.textContent = label;
    b.dataset.tab = key;
    b.setAttribute('role', 'tab');
    b.onclick = () => setTab(key);
    tabs.appendChild(b);
  };
  ms.forEach((m, i) => mk(String(i), m.primary ? 'メイン画面' : `サブ画面${ms.length > 2 ? i : ''}`));
  mk('all', 'すべて');
  if (current === 'all' && !localStorage.getItem('remo.tab')) current = '0';
}

function setTab(key) {
  current = key;
  resetView();
  try { localStorage.setItem('remo.tab', key); } catch { /* 無視 */ }
  document.querySelectorAll('#tabs button').forEach((b) => b.classList.toggle('on', b.dataset.tab === key));
  layout();
}

// 表示の倍率と位置(接続先には送らない、この端末での見え方だけ)
const vw = { z: 1, cx: null, cy: null };
const ZMIN = 0.5, ZMAX = 6;
function region() {
  const fbW = rfb?._fbWidth || 0, fbH = rfb?._fbHeight || 0;
  const m = current === 'all' ? null : monitors()[Number(current)];
  return m || { x: 0, y: 0, w: fbW, h: fbH };
}
function resetView() { vw.z = 1; vw.cx = null; vw.cy = null; updateZoomUi(); }
function scales() {
  const vp = $('viewport').getBoundingClientRect();
  const r = region();
  const fit = Math.min(vp.width / (r.w || 1), vp.height / (r.h || 1));
  return { vp, r, fit, S: fit * vw.z };
}

// 選んだモニターの、決めた倍率・位置で映るよう、描画領域の大きさと位置を合わせる
function layout() {
  const st = $('stage').style;
  const fbW = rfb?._fbWidth || 0, fbH = rfb?._fbHeight || 0;
  const { vp, r, S } = scales();
  if (!fbW) {
    Object.assign(st, { left: '0px', top: '0px', width: `${vp.width}px`, height: `${vp.height}px` });
    return;
  }
  if (vw.cx === null) { vw.cx = r.x + r.w / 2; vw.cy = r.y + r.h / 2; }
  vw.cx = Math.max(0, Math.min(fbW, vw.cx));
  vw.cy = Math.max(0, Math.min(fbH, vw.cy));
  const left = vp.width / 2 - vw.cx * S;
  const top = vp.height / 2 - vw.cy * S;
  Object.assign(st, { left: `${left}px`, top: `${top}px`, width: `${fbW * S}px`, height: `${fbH * S}px` });
  if (touchMode === 'pad') requestAnimationFrame(placePointer);
}

// 画面上の点(sx, sy)を動かさずに倍率を変える
function zoomTo(z, sx, sy) {
  const { vp, S } = scales();
  if (sx === undefined) { sx = vp.width / 2; sy = vp.height / 2; }
  const px = vw.cx + (sx - vp.width / 2) / S, py = vw.cy + (sy - vp.height / 2) / S;
  vw.z = Math.max(ZMIN, Math.min(ZMAX, z));
  const S2 = scales().S;
  vw.cx = px - (sx - vp.width / 2) / S2;
  vw.cy = py - (sy - vp.height / 2) / S2;
  layout();
  updateZoomUi();
}
function panBy(dx, dy) {
  const { S } = scales();
  vw.cx -= dx / S; vw.cy -= dy / S;
  layout();
}
function updateZoomUi() {
  const pct = Math.round(vw.z * 100);
  $('zoomSlider').value = String(pct);
  $('zoomPct').textContent = `${pct}%`;
}
window.addEventListener('resize', () => requestAnimationFrame(layout));
let lastFb = '';
setInterval(() => {
  if (!rfb) return;
  const k = `${rfb._fbWidth}x${rfb._fbHeight}`;
  // 画面の大きさが変わった(端末を回した、解像度を変えた)ときは、全体表示に戻す
  if (k !== lastFb) { const first = !lastFb; lastFb = k; if (!first) resetView(); layout(); }
}, 300);

/* ---------- ツールバー ---------- */
const bar = $('toolbar');
let hideTimer;
function showToolbar() { bar.classList.remove('off'); balanceTools(); hideToolbarSoon(); }
// スマホでは触れたあと「上に乗ったまま」と判定され続けるので、マウスのときだけ見る
let mouseOnBar = false;
bar.addEventListener('pointerenter', (e) => { if (e.pointerType === 'mouse') mouseOnBar = true; });
bar.addEventListener('pointerleave', (e) => { if (e.pointerType === 'mouse') { mouseOnBar = false; hideToolbarSoon(); } });
let pinned = localStorage.getItem('remo.pin') === '1';
function hideToolbarSoon() {
  clearTimeout(hideTimer);
  if (pinned) return;
  hideTimer = setTimeout(() => {
    if (!pinned && !mouseOnBar && $('panel').classList.contains('hidden')) bar.classList.add('off');
  }, 3500);
}
function hideToolbar() { clearTimeout(hideTimer); mouseOnBar = false; setPin(false); bar.classList.add('off'); }
function setPin(on) {
  pinned = on;
  try { localStorage.setItem('remo.pin', on ? '1' : '0'); } catch { /* 無視 */ }
  $('pinBtn').classList.toggle('on', on);
  $('pinLabel').textContent = on ? '固定中' : '固定';
  if (on) { clearTimeout(hideTimer); bar.classList.remove('off'); } else hideToolbarSoon();
}
setPin(pinned);

// 折り返すとき、行数に合わせてボタンを均等に割り振る
function balanceTools() {
  const tools = bar.querySelector('.tools');
  const btns = [...tools.children].filter((b) => !b.classList.contains('hidden'));
  const n = btns.length;
  const bw = Math.max(...btns.map((b) => b.scrollWidth), 48) + 2;
  const avail = window.innerWidth - 32;
  const rows = Math.max(1, Math.ceil((n * bw) / avail));
  tools.style.setProperty('--cols', String(Math.ceil(n / rows)));
}
window.addEventListener('resize', balanceTools);
$('handle').onclick = () => (bar.classList.contains('off') ? showToolbar() : bar.classList.add('off'));
// 画面の上端にマウスを寄せるとツールバーを出す(noVNC がイベントを止めるため capture で受ける)
// 画面の上の端にマウスを近づけたらメニューを開く(Mac などで上にメニューバーがあると邪魔なので、切れる)
let hoverOpen = (() => { try { return localStorage.getItem('remo.hoverOpen') !== '0'; } catch { return true; } })();
function markHover() {
  document.querySelectorAll('#hoverSeg button').forEach((b) => b.classList.toggle('on', (b.dataset.v === '1') === hoverOpen));
}
document.querySelectorAll('#hoverSeg button').forEach((b) => {
  b.onclick = () => {
    hoverOpen = b.dataset.v === '1';
    try { localStorage.setItem('remo.hoverOpen', hoverOpen ? '1' : '0'); } catch { /* 無視 */ }
    markHover();
  };
});
markHover();
document.addEventListener('mousemove', (e) => { if (hoverOpen && e.clientY < 12 && !$('session').classList.contains('hidden')) showToolbar(); }, true);
bar.addEventListener('pointerdown', hideToolbarSoon);

bar.addEventListener('click', (e) => {
  const b = e.target.closest('[data-act]');
  if (!b) return;
  ({ fullscreen, keyboard, keys, touch: toggleTouch, zoom: toggleZoom, audio: toggleAudio, files: openFiles, clipboard, info: openInfo, disconnect, hide: hideToolbar, pin: () => setPin(!pinned) })[b.dataset.act]();
});

async function fullscreen() {
  const d = document;
  if (!d.fullscreenElement && !d.webkitFullscreenElement) {
    const el = d.documentElement;
    try {
      if (el.requestFullscreen) await el.requestFullscreen({ navigationUI: 'hide' });
      else if (el.webkitRequestFullscreen) el.webkitRequestFullscreen();
      else { toast('この端末はホーム画面に追加すると全画面で使えます'); return; }
      if (navigator.keyboard?.lock) navigator.keyboard.lock().catch(() => {});
    } catch { toast('この端末はホーム画面に追加すると全画面で使えます'); }
  } else {
    (d.exitFullscreen || d.webkitExitFullscreen).call(d);
  }
}
document.addEventListener('fullscreenchange', () => {
  if (!document.fullscreenElement) navigator.keyboard?.unlock?.();
  setTimeout(layout, 50);
});

function disconnect() {
  userClosed = true;
  closeAux();
  rfb?.disconnect();
  status('切断しました', '', { spin: false, retry: true, logout: true });
}

/* ---------- パネル ---------- */
function openPanel(kind, title) {
  $('panelTitle').textContent = title;
  show($('panelClip'), kind === 'clip');
  show($('panelInfo'), kind === 'info');
  show($('panelFile'), kind === 'file');
  show($('panel'));
  showToolbar();
}
$('panelClose').onclick = () => { show($('panel'), false); hideToolbarSoon(); };

// 接続先が拡張クリップボード(UTF-8)に対応していれば日本語も通る
const clipUtf8 = () => !!rfb?._clipboardServerCapabilitiesFormats?.[1] || !!auxCaps.clip;
function clipboard() {
  $('clipNote').textContent = rdpSeparate() ? 'RDP の別セッションでは、コピペは今後対応です' : clipUtf8()
    ? '日本語もそのまま送れます'
    : (auxCaps.note && auxCaps.note.includes('xclip'))
      ? '日本語のコピペには、接続先に xclip が必要です。接続先のターミナルで「sudo apt install xclip」を実行してください(今は英数字のみ)'
      : 'この接続先は英数字のみ対応です';
  openPanel('clip', 'コピペ');
}
$('clipSend').onclick = () => {
  const t = $('clipOut').value;
  if (!t) return;
  if (auxCaps.clip && aux?.readyState === 1) aux.send(JSON.stringify({ t: 'clip', text: t }));
  else rfb.clipboardPasteFrom(t);
  toast('送りました。接続先で Ctrl+V で貼り付けできます');
};
$('clipCopy').onclick = async () => {
  try { await navigator.clipboard.writeText($('clipIn').value); toast('この端末にコピーしました'); }
  catch { $('clipIn').select(); toast('選択しました。長押しでコピーしてください'); }
};

function openInfo() {
  const p = sess.probe || {};
  const rows = [
    ['接続先', info.alias ? `${info.alias}(PC名: ${info.pc})` : info.pc],
    ['ユーザー', sess.user],
    ['方式', mode === 'rdp' ? 'RDP' : 'VNC'],
    ['画面サーバー', (p.servers || []).join(', ') || '—'],
    ['画面サイズ', rfb ? `${rfb._fbWidth} × ${rfb._fbHeight}` : '—'],
    ['モニター数', String((sess.monitors || []).length || 1)],
    ['使える機能', rdpSeparate() ? '画面・マウス・キーボード(RDP の別セッションでは、コピペと音声は今後対応)' : `画面・マウス・キーボード・コピペ(${clipUtf8() ? '日本語可' : '英数字'})`],
    ['音声', auxCaps.audio ? '使えます(メニューの「音声」)' : (auxCaps.note || '使えません')],
    ['ファイル転送', 'メニューの「ファイル」'],
    ...(info.update ? [['新しい版', updateText()]] : []),
  ];
  $('infoList').innerHTML = '';
  document.querySelectorAll('#panelInfo .cmd').forEach((e) => e.remove());
  for (const [k, v] of rows) {
    const dt = document.createElement('dt'); dt.textContent = k;
    const dd = document.createElement('dd'); dd.textContent = v || '—';
    $('infoList').append(dt, dd);
  }
  addUpdateCmd();
  markMode();
  openPanel('info', '接続情報');
}

/* ---------- 特殊キー ---------- */
const MODS = { ctrl: [KeyTable.XK_Control_L, 'ControlLeft'], alt: [KeyTable.XK_Alt_L, 'AltLeft'], win: [KeyTable.XK_Super_L, 'MetaLeft'], shift: [KeyTable.XK_Shift_L, 'ShiftLeft'] };
const held = new Set();
const KEYS = [
  ['Esc', KeyTable.XK_Escape, 'Escape'], ['Tab', KeyTable.XK_Tab, 'Tab'], ['←', KeyTable.XK_Left, 'ArrowLeft'],
  ['↑', KeyTable.XK_Up, 'ArrowUp'], ['↓', KeyTable.XK_Down, 'ArrowDown'], ['→', KeyTable.XK_Right, 'ArrowRight'],
  ['Del', KeyTable.XK_Delete, 'Delete'], ['BS', KeyTable.XK_BackSpace, 'Backspace'], ['Enter', KeyTable.XK_Return, 'Enter'],
  ['Home', KeyTable.XK_Home, 'Home'], ['End', KeyTable.XK_End, 'End'], ['PgUp', KeyTable.XK_Prior, 'PageUp'], ['PgDn', KeyTable.XK_Next, 'PageDown'],
  ...Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, KeyTable.XK_F1 + i, `F${i + 1}`]),
  ['PrtSc', KeyTable.XK_Print, 'PrintScreen'],
];
for (const [label, sym, code] of KEYS) {
  const b = document.createElement('button');
  b.textContent = label;
  b.onclick = () => { rfb?.sendKey(sym, code); releaseMods(); };
  $('keyList').appendChild(b);
}
{
  const cad = document.createElement('button');
  cad.textContent = 'Ctrl+Alt+Del';
  cad.className = 'cad';
  cad.onclick = () => { rfb?.sendCtrlAltDel(); releaseMods(); };
  $('keyList').appendChild(cad);
}
document.querySelectorAll('[data-mod]').forEach((b) => {
  b.onclick = () => {
    const k = b.dataset.mod, [sym, code] = MODS[k];
    if (held.has(k)) { held.delete(k); rfb?.sendKey(sym, code, false); } else { held.add(k); rfb?.sendKey(sym, code, true); }
    b.classList.toggle('on', held.has(k));
  };
});
// Android の端末を見ているときのボタン(戻る・ホームなど)
const ANDROID_KEYS = [['戻る', 0x1008ff26], ['ホーム', 0x1008ff18], ['履歴', 0x1008ff7f], ['通知', 0x1008ff90]];
for (const [label, sym] of ANDROID_KEYS) {
  const b = document.createElement('button');
  b.textContent = label;
  b.onclick = () => rfb?.sendKey(sym, null);
  $('androidKeys').appendChild(b);
}
const isAndroid = () => (sess.probe?.servers || []).includes('Android');
// マウスの形が届かない接続先で出す、大きめの薄い丸
RFB.cursors.dot = (() => {
  const n = 26, c = (n - 1) / 2, px = new Uint8Array(n * n * 4);
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    const d = Math.hypot(x - c, y - c), i = (y * n + x) * 4;
    if (d > c) continue;
    const edge = d > c - 2;
    px.set(edge ? [20, 40, 60, 170] : [255, 255, 255, 110], i);
  }
  return { rgbaPixels: px, w: n, h: n, hotx: Math.round(c), hoty: Math.round(c) };
})();
function applyAndroid() {
  const a = isAndroid();
  $('pointer').classList.toggle('dot', a);
  show($('androidKeys'), a);
  show(document.querySelector('#keybar .mods'), !a);
}
function releaseMods() {
  for (const k of held) { const [sym, code] = MODS[k]; rfb?.sendKey(sym, code, false); }
  held.clear();
  document.querySelectorAll('[data-mod]').forEach((b) => b.classList.remove('on'));
}
function keys() {
  const kb = $('keybar');
  show(kb, kb.classList.contains('hidden'));
  document.querySelector('[data-act="keys"]').classList.toggle('on', !kb.classList.contains('hidden'));
}

/* ---------- スマホのキーボード(日本語入力の確定文字も送る) ---------- */
const kbd = $('kbd');
let composing = false;
function keyboard() { kbd.value = ''; kbd.focus(); toast('入力した文字は接続先に送られます'); }
function sendText(text) {
  for (const ch of text) {
    if (ch === '\n') { rfb?.sendKey(KeyTable.XK_Return, 'Enter'); continue; }
    const sym = keysyms.lookup(ch.codePointAt(0));
    rfb?.sendKey(sym, null);
  }
  releaseMods();
}
kbd.addEventListener('compositionstart', () => { composing = true; kbd.classList.add('ime'); });
kbd.addEventListener('compositionend', (e) => { composing = false; kbd.classList.remove('ime'); if (e.data) sendText(e.data); kbd.value = ''; });
kbd.addEventListener('blur', () => kbd.classList.remove('ime'));
// PC で日本語入力(IME)を使うと、画面の上では変換できないので、入力欄に切り替える
document.addEventListener('keydown', (e) => {
  if ($('session').classList.contains('hidden') || document.activeElement === kbd) return;
  const a = document.activeElement;
  if (a && (a.tagName === 'INPUT' || a.tagName === 'TEXTAREA')) return;
  if (['Process', 'Zenkaku', 'Hankaku', 'KanjiMode', 'Romaji', 'HiraganaKatakana'].includes(e.key) || e.keyCode === 229) {
    kbd.value = '';
    kbd.focus();
    toast('日本語入力に切り替えました(画面をクリックすると元に戻ります)');
  }
}, true);
kbd.addEventListener('beforeinput', (e) => {
  if (composing) return;
  if (e.inputType === 'deleteContentBackward') { rfb?.sendKey(KeyTable.XK_BackSpace, 'Backspace'); e.preventDefault(); }
  else if (e.inputType === 'insertLineBreak' || e.inputType === 'insertParagraph') { rfb?.sendKey(KeyTable.XK_Return, 'Enter'); e.preventDefault(); }
});
kbd.addEventListener('input', (e) => {
  if (composing || e.isComposing) return;
  if (e.inputType === 'insertText' && e.data) sendText(e.data);
  kbd.value = '';
});
kbd.addEventListener('keydown', (e) => {
  if (composing || e.isComposing) return;
  const map = { Escape: KeyTable.XK_Escape, Tab: KeyTable.XK_Tab, ArrowLeft: KeyTable.XK_Left, ArrowRight: KeyTable.XK_Right, ArrowUp: KeyTable.XK_Up, ArrowDown: KeyTable.XK_Down };
  if (map[e.key]) { rfb?.sendKey(map[e.key], e.code); e.preventDefault(); }
});

/* ---------- タッチ操作(直接 / トラックパッド) ---------- */
let touchMode = localStorage.getItem('remo.touch') || 'direct';
// 接続先がマウスカーソルを画面に描き込んでいる(Windows の内蔵サーバー)ときは、
// こちらのカーソルを出さない(2 つ表示されるのを防ぐ)
const serverCursor = () => (sess.probe?.servers || []).some((x) => x.includes('内蔵'));
function applyTouch() {
  const pad = touchMode === 'pad';
  show($('pad'), pad);
  show($('pointer'), pad && !serverCursor());
  $('touchLabel').textContent = pad ? 'パッド' : '直接';
  show($('icoMouse'), pad);
  show($('icoFinger'), !pad);
  if (pad) placePointer();
}
function toggleTouch() {
  touchMode = touchMode === 'pad' ? 'direct' : 'pad';
  try { localStorage.setItem('remo.touch', touchMode); } catch { /* 無視 */ }
  applyTouch();
  toast(touchMode === 'pad' ? 'トラックパッド操作:指でカーソルを動かし、タップでクリック' : '直接操作:触れた場所をクリック');
}
const cur = { x: 100, y: 100 };
let padSpeed = Number(localStorage.getItem('remo.padSpeed') || '1');
function applyPadSpeed() {
  document.querySelectorAll('#padSpeed button').forEach((b) => b.classList.toggle('on', Number(b.dataset.v) === padSpeed));
}
document.querySelectorAll('#padSpeed button').forEach((b) => {
  b.onclick = () => { padSpeed = Number(b.dataset.v); try { localStorage.setItem('remo.padSpeed', String(padSpeed)); } catch { /* 無視 */ } applyPadSpeed(); };
});
applyPadSpeed();
const scale = () => rfb?._display?.scale || 1;
function canvasRect() { return $('stage').querySelector('canvas')?.getBoundingClientRect(); }
function placePointer() {
  const r = canvasRect();
  if (!r) return;
  const s = r.width / (rfb._fbWidth || 1);
  Object.assign($('pointer').style, { left: `${r.left + cur.x * s}px`, top: `${r.top + cur.y * s}px` });
}
function mouse(mask) {
  if (!rfb) return;
  cur.x = Math.max(0, Math.min((rfb._fbWidth || 1) - 1, Math.round(cur.x)));
  cur.y = Math.max(0, Math.min((rfb._fbHeight || 1) - 1, Math.round(cur.y)));
  // noVNC は「画面に映っている大きさ」の座標を受け取るので、表示の倍率を掛けて渡す
  const sc = rfb._display?._scale || 1;
  rfb._sendMouse(cur.x * sc, cur.y * sc, mask);
  placePointer();
}
const pts = new Map();
let gesture = null;
let lastTap = 0;
let dragging = false;
$('pad').addEventListener('pointerdown', (e) => {
  e.preventDefault();
  $('pad').setPointerCapture(e.pointerId);
  pts.set(e.pointerId, { x: e.clientX, y: e.clientY, sx: e.clientX, sy: e.clientY, t: performance.now() });
  if (pts.size === 1) {
    const now = performance.now();
    dragging = now - lastTap < 300; // ダブルタップして押したまま → ドラッグ
    if (dragging) mouse(1);
    gesture = { n: 1, moved: 0, scroll: 0, t: now };
  } else if (gesture) {
    gesture.n = Math.max(gesture.n, pts.size);
  }
});
$('pad').addEventListener('pointermove', (e) => {
  const p = pts.get(e.pointerId);
  if (!p || !gesture) return;
  const dx = e.clientX - p.x, dy = e.clientY - p.y;
  p.x = e.clientX; p.y = e.clientY;
  gesture.moved += Math.abs(dx) + Math.abs(dy);
  if (pts.size === 1) {
    // ゆっくり動かすと細かく、速く動かすと大きく動く(加速つき)
    const v = Math.hypot(dx, dy);
    const accel = 0.45 + Math.min(v, 24) / 24 * 0.75;
    const k = padSpeed * accel / scale();
    cur.x += dx * k; cur.y += dy * k;
    mouse(dragging ? 1 : 0);
  } else if (pts.size === 2) {
    gesture.scroll += dy;
    while (Math.abs(gesture.scroll) > 28) {
      const up = gesture.scroll > 0;
      mouse(up ? 8 : 16); mouse(0);
      gesture.scroll += up ? -28 : 28;
    }
  }
});
function padUp(e) {
  if (!pts.has(e.pointerId)) return;
  pts.delete(e.pointerId);
  if (pts.size > 0 || !gesture) return;
  const quick = performance.now() - gesture.t < 280 && gesture.moved < 12;
  if (dragging) { mouse(0); dragging = false; }
  else if (quick && gesture.n === 1) { mouse(1); mouse(0); lastTap = performance.now(); }
  else if (quick && gesture.n === 2) { mouse(4); mouse(0); }
  gesture = null;
}
$('pad').addEventListener('pointerup', padUp);
$('pad').addEventListener('pointercancel', padUp);

/* ---------- 拡大縮小モード(この端末での見え方だけを変える) ---------- */
let zoomMode = false;
function toggleZoom() {
  zoomMode = !zoomMode;
  show($('zoomLayer'), zoomMode);
  show($('zoombar'), zoomMode);
  $('zoomBtn').classList.toggle('on', zoomMode);
  const touch = window.matchMedia('(pointer: coarse)').matches;
  $('zoomHint').textContent = touch
    ? '指2本で広げる/つまむと拡大縮小、指でなぞると映す場所を移動します。接続先には何も送りません'
    : 'スライダーかホイールで拡大縮小、ドラッグで映す場所を移動します。接続先には何も送りません';
  updateZoomUi();
  if (zoomMode) hideToolbar();
}
$('zoomDone').onclick = () => { if (zoomMode) toggleZoom(); };
$('zoomReset').onclick = () => { resetView(); layout(); };
$('zoomIn').onclick = () => zoomTo(vw.z * 1.25);
$('zoomOut').onclick = () => zoomTo(vw.z / 1.25);
$('zoomSlider').addEventListener('input', (e) => zoomTo(Number(e.target.value) / 100));
{
  const zl = $('zoomLayer');
  const zp = new Map();
  let pinch = null;
  const mid = () => { const a = [...zp.values()]; return { x: (a[0].x + a[1].x) / 2, y: (a[0].y + a[1].y) / 2, d: Math.hypot(a[0].x - a[1].x, a[0].y - a[1].y) }; };
  zl.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    zl.setPointerCapture(e.pointerId);
    zp.set(e.pointerId, { x: e.clientX, y: e.clientY });
    zl.classList.add('dragging');
    if (zp.size === 2) { const m = mid(); pinch = { ...m, z: vw.z }; }
  });
  zl.addEventListener('pointermove', (e) => {
    const p = zp.get(e.pointerId);
    if (!p) return;
    const vp = $('viewport').getBoundingClientRect();
    if (zp.size === 1) {
      panBy(e.clientX - p.x, e.clientY - p.y);
      p.x = e.clientX; p.y = e.clientY;
    } else if (zp.size === 2 && pinch) {
      p.x = e.clientX; p.y = e.clientY;
      const m = mid();
      panBy(m.x - pinch.x, m.y - pinch.y);
      zoomTo(pinch.z * (m.d / (pinch.d || 1)), m.x - vp.left, m.y - vp.top);
      pinch.x = m.x; pinch.y = m.y;
    }
  });
  const up = (e) => {
    zp.delete(e.pointerId);
    if (zp.size < 2) pinch = null;
    if (zp.size === 0) zl.classList.remove('dragging');
  };
  zl.addEventListener('pointerup', up);
  zl.addEventListener('pointercancel', up);
  zl.addEventListener('wheel', (e) => {
    e.preventDefault();
    const vp = $('viewport').getBoundingClientRect();
    zoomTo(vw.z * Math.exp(-e.deltaY / 400), e.clientX - vp.left, e.clientY - vp.top);
  }, { passive: false });
}

// 新しい版の案内(Windows はタスクトレイから更新、Linux・Mac はコマンドをコピー)
const UPDATE_CMD = 'curl -fsSL https://github.com/compact-git/remo-frost/releases/latest/download/install.sh | sudo sh';
function updateText() {
  if (info.os === 'windows') return `v${info.update} が公開されています。接続先の PC のタスクトレイのアイコンのメニューから「新しい版 v${info.update} に更新する」を選んでください`;
  if (info.os === 'linux' || info.os === 'macos') return `v${info.update} が公開されています。接続先のターミナルで、下のコマンドを実行してください`;
  return `v${info.update} が公開されています`;
}
function addUpdateCmd() {
  if (!info.update || !(info.os === 'linux' || info.os === 'macos')) return;
  const box = document.createElement('div');
  box.className = 'cmd';
  const code = document.createElement('code');
  code.textContent = UPDATE_CMD;
  const b = document.createElement('button');
  b.className = 'ghost small';
  b.textContent = 'コピー';
  b.onclick = async () => {
    try { await navigator.clipboard.writeText(UPDATE_CMD); toast('コマンドをコピーしました'); }
    catch { const r = document.createRange(); r.selectNodeContents(code); const sel = getSelection(); sel.removeAllRanges(); sel.addRange(r); toast('選択しました。コピーしてください'); }
  };
  box.append(code, b);
  $('infoList').after(box);
}

/* ---------- 補助チャネル(音声・クリップボード) ---------- */
let aux = null;
let auxCaps = {};
let audio = null;
function openAux() {
  closeAux();
  auxCaps = {};
  const ws = new WebSocket(`wss://${location.host}/ws/aux`);
  ws.binaryType = 'arraybuffer';
  ws.onmessage = (e) => {
    if (typeof e.data !== 'string') { audio?.node?.port.postMessage(e.data, [e.data]); return; }
    let m; try { m = JSON.parse(e.data); } catch { return; }
    if (m.t === 'caps') {
      // xrdp の別セッションは実機の画面とは別なので、実機の音・クリップボードは使わない
      auxCaps = rdpSeparate() ? { note: 'RDP の別セッションでは、音声は今後対応です' } : m;
      updateAudioBtn();
    }
    else if (m.t === 'rate') audio?.node?.port.postMessage({ rate: m.rate });
    else if (m.t === 'clip') { $('clipIn').value = m.text; toast('接続先でコピーされました(コピペ欄に表示)'); }
  };
  ws.onclose = () => { if (aux === ws) { aux = null; stopAudio(false); } };
  aux = ws;
}
function closeAux() {
  stopAudio(false);
  if (aux) { const a = aux; aux = null; try { a.close(); } catch { /* 無視 */ } }
}
function updateAudioBtn() {
  const b = $('audioBtn');
  b.classList.toggle('on', !!audio);
  b.style.opacity = auxCaps.audio ? '' : '.45';
  $('audioLabel').textContent = audio ? '音声オン' : '音声';
}
// 受け取った 16bit・ステレオの音を鳴らす(周波数の違いは間引き/水増しで合わせる)
const PCM_WORKLET = `class P extends AudioWorkletProcessor{constructor(){super();this.q=[];this.cur=null;this.pos=0;this.step=1;this.frac=0;this.started=false;
this.port.onmessage=e=>{const d=e.data;if(d&&d.rate){this.step=d.rate/sampleRate;return}this.q.push(new Int16Array(d));if(this.q.length>40)this.q.splice(0,this.q.length-8)}}
process(_,o){const L=o[0][0],R=o[0][1]||L;if(!this.started){if(this.q.length<4){L.fill(0);R.fill(0);return true}this.started=true}
for(let i=0;i<L.length;i++){while(!this.cur||this.pos>=this.cur.length){this.cur=this.q.shift();this.pos=0;if(!this.cur)break}
if(!this.cur){this.started=false;L[i]=0;R[i]=0;continue}L[i]=this.cur[this.pos]/32768;R[i]=this.cur[this.pos+1]/32768;
this.frac+=this.step;const a=Math.floor(this.frac);this.frac-=a;this.pos+=a*2}return true}}registerProcessor('remo-pcm',P)`;
async function toggleAudio() {
  if (audio) { stopAudio(true); return; }
  if (!auxCaps.audio) { toast(auxCaps.note || 'この接続先では音声を使えません'); return; }
  if (!aux || aux.readyState !== 1) { toast('接続先の準備ができていません。少し待ってからもう一度押してください'); return; }
  try {
    const ctx = new (window.AudioContext || window.webkitAudioContext)();
    const url = URL.createObjectURL(new Blob([PCM_WORKLET], { type: 'text/javascript' }));
    await ctx.audioWorklet.addModule(url);
    URL.revokeObjectURL(url);
    const node = new AudioWorkletNode(ctx, 'remo-pcm', { outputChannelCount: [2] });
    node.connect(ctx.destination);
    await ctx.resume();
    audio = { ctx, node };
    aux.send(JSON.stringify({ t: 'audio', on: true }));
    toast('接続先の音を再生します');
  } catch {
    audio = null;
    toast('この端末・ブラウザでは音声を再生できません(HTTPS で開いているか確認してください)');
  }
  updateAudioBtn();
}
function stopAudio(send) {
  if (!audio) return;
  if (send && aux?.readyState === 1) aux.send(JSON.stringify({ t: 'audio', on: false }));
  try { audio.ctx.close(); } catch { /* 無視 */ }
  audio = null;
  updateAudioBtn();
}

/* ---------- ファイル転送 ---------- */
let xferLimitMb = 2048;
const fmtSize = (n) => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : n < 1073741824 ? `${(n / 1048576).toFixed(1)} MB` : `${(n / 1073741824).toFixed(2)} GB`;
const fmtLimit = (mb) => mb >= 1024 ? `${+(mb / 1024).toFixed(1)} GB` : `${mb} MB`;
const fmtTime = (s) => { const d = new Date(s * 1000); return `${d.getMonth() + 1}/${d.getDate()} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`; };
function openFiles() {
  openPanel('file', 'ファイル');
  loadFiles();
}
async function loadFiles() {
  try {
    const r = await fetch('/api/files', { cache: 'no-store' });
    const j = await r.json();
    if (!j.ok) throw new Error(j.error);
    xferLimitMb = j.limit_mb;
    $('fileDir').textContent = `${j.dir}(1ファイル ${fmtLimit(j.limit_mb)} まで)`;
    if (document.activeElement !== $('xferDir')) $('xferDir').value = j.custom ? j.dir : '';
    markLimit(j.limit_mb);
    const ul = $('fileList');
    ul.innerHTML = '';
    if (!j.files.length) {
      const li = document.createElement('li'); li.className = 'empty'; li.textContent = 'まだファイルはありません';
      ul.append(li);
    }
    for (const f of j.files) {
      const li = document.createElement('li');
      const a = document.createElement('a');
      a.href = `/api/files/get?name=${encodeURIComponent(f.name)}`;
      a.download = f.name;
      a.textContent = f.name;
      a.title = 'この端末に保存';
      const meta = document.createElement('span');
      meta.className = 'meta';
      meta.textContent = `${fmtSize(f.size)}・${fmtTime(f.mtime)}`;
      li.append(a, meta);
      ul.append(li);
    }
  } catch (e) {
    $('fileDir').textContent = `一覧を読み込めません(${e.message || e})`;
  }
}
function markLimit(v) {
  for (const b of $('xferLimit').children) b.classList.toggle('on', Number(b.dataset.v) === Number(v));
}
$('xferLimit').onclick = (e) => { const b = e.target.closest('button'); if (b) markLimit(b.dataset.v); };
$('xferSave').onclick = async () => {
  const on = $('xferLimit').querySelector('.on');
  const body = { dir: $('xferDir').value.trim(), limit_mb: Number(on?.dataset.v || xferLimitMb) };
  try {
    const r = await fetch('/api/files/settings', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    const j = await r.json();
    if (!j.ok) throw new Error(j.error);
    toast('保存先と上限を変更しました');
    $('xferDir').blur();
    loadFiles();
  } catch (e) { toast(e.message || '変更できませんでした'); }
};
$('fileReload').onclick = loadFiles;
$('filePick').onclick = () => $('fileInput').click();
$('fileInput').onchange = () => { sendFiles([...$('fileInput').files]); $('fileInput').value = ''; };

// 送る順番待ち(1つずつ送る)
const queue = [];
let sending = false;
function sendFiles(list) {
  if (!list.length) return;
  for (const f of list) {
    if (f.size > xferLimitMb * 1048576) { toast(`${f.name} は大きすぎます(1ファイル ${fmtLimit(xferLimitMb)} まで)`); continue; }
    queue.push(addXferRow(f));
  }
  if ($('panelFile').classList.contains('hidden') || $('panel').classList.contains('hidden')) openFiles();
  pump();
}
function addXferRow(file) {
  const row = document.createElement('div');
  row.className = 'xfer';
  row.innerHTML = '<div class="xfer-top"><span class="xfer-name"></span><button class="x" aria-label="取り消し" title="取り消し">×</button></div><div class="bar"><i></i></div><div class="xfer-info">待っています</div>';
  row.querySelector('.xfer-name').textContent = file.name;
  $('xferList').prepend(row);
  const job = { file, row, xhr: null, canceled: false };
  row.querySelector('.x').onclick = () => {
    if (job.done) { row.remove(); return; }
    job.canceled = true;
    job.xhr?.abort();
    setRow(job, 'canceled', '取り消しました');
  };
  return job;
}
function setRow(job, state, text, pct) {
  job.row.className = `xfer ${state}`;
  job.row.querySelector('.xfer-info').textContent = text;
  if (pct != null) job.row.querySelector('.bar i').style.width = `${pct}%`;
  if (state !== 'run') { job.done = true; job.row.querySelector('.x').title = '一覧から消す'; }
}
async function pump() {
  if (sending) return;
  sending = true;
  while (queue.length) {
    const job = queue.shift();
    if (job.canceled) continue;
    await upload(job);
    loadFiles();
  }
  sending = false;
}
function upload(job) {
  return new Promise((done) => {
    const xhr = new XMLHttpRequest();
    job.xhr = xhr;
    const t0 = performance.now();
    let lastT = t0, lastB = 0, speed = 0;
    setRow(job, 'run', '送っています…', 0);
    xhr.upload.onprogress = (e) => {
      const now = performance.now();
      if (now - lastT > 400) {
        const inst = (e.loaded - lastB) / ((now - lastT) / 1000);
        speed = speed ? speed * 0.6 + inst * 0.4 : inst;
        lastT = now; lastB = e.loaded;
      }
      const total = e.total || job.file.size;
      const pct = total ? (e.loaded / total) * 100 : 0;
      const left = speed > 0 ? Math.max(0, (total - e.loaded) / speed) : 0;
      const eta = left >= 60 ? `残り約${Math.ceil(left / 60)}分` : left > 0 ? `残り約${Math.ceil(left)}秒` : '';
      setRow(job, 'run', `${fmtSize(e.loaded)} / ${fmtSize(total)}・${speed ? fmtSize(speed) + '/秒' : ''}${eta ? '・' + eta : ''}`, pct);
    };
    xhr.onload = () => {
      let j = {};
      try { j = JSON.parse(xhr.responseText); } catch { /* 無視 */ }
      if (xhr.status === 200 && j.ok) {
        const sec = (performance.now() - t0) / 1000;
        setRow(job, 'ok', `送りました(${fmtSize(job.file.size)}・${sec < 1 ? '1秒未満' : Math.round(sec) + '秒'})→ ${j.name}`, 100);
        toast(`${j.name} を接続先に保存しました`);
      } else setRow(job, 'err', j.error || `送れませんでした(${xhr.status})`);
      done();
    };
    xhr.onerror = () => { setRow(job, 'err', '送れませんでした(接続が切れました)'); done(); };
    xhr.onabort = () => { setRow(job, 'canceled', '取り消しました'); done(); };
    xhr.open('POST', `/api/files/upload?name=${encodeURIComponent(job.file.name)}`);
    xhr.send(job.file);
  });
}
// 画面やパネルにファイルをドロップしても送れる
for (const el of [$('session')]) {
  el.addEventListener('dragover', (e) => { if (e.dataTransfer?.types?.includes('Files')) { e.preventDefault(); $('fileDrop').classList.add('over'); } });
  el.addEventListener('dragleave', () => $('fileDrop').classList.remove('over'));
  el.addEventListener('drop', (e) => {
    if (!e.dataTransfer?.files?.length) return;
    e.preventDefault();
    $('fileDrop').classList.remove('over');
    sendFiles([...e.dataTransfer.files]);
  });
}
window.addEventListener('beforeunload', (e) => { if (sending) { e.preventDefault(); e.returnValue = ''; } });

applyTouch();
boot();
