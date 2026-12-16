import { invoke, convertFileSrc } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { open } from '@tauri-apps/plugin-dialog';

const state = {
  media_kind: 'builtin',
  builtin_theme: 'glacier',
  media_path: null,
  fps: 24,
  brightness: 88,
  pushing: true,
  swap_rb: false,
  show_cpu_temp: true,
  show_cpu_usage: true,
  show_cpu_power: false,
  show_cpu_freq: false,
  show_gpu_temp: true,
  show_gpu_hotspot: false,
  show_gpu_usage: false,
  show_gpu_power: false,
  show_gpu_freq: false,
  show_ram_usage: false,
  show_clock: true,
};

let lastTelemetry = {
  cpu_usage: 0,
  cpu_temp: null,
  cpu_power_w: null,
  cpu_freq_ghz: null,
  cpu_temp_note: null,
  gpu_temp: null,
  gpu_hotspot: null,
  gpu_usage: null,
  gpu_power_w: null,
  gpu_freq_mhz: null,
  ram_usage: 0,
  clock: '--:--',
  clock_sec: '--:--:--',
  hour: 10,
  minute: 10,
  second: 30,
  date_str: '---',
};
let lastDevice = { connected: false, device_name: 'Vk-Copl-08', resolution: '480x480', error: null };
let syncTimer = null;
let syncSeq = 0;

// Elements
const syncStatus = document.getElementById('sync-status');
const syncText = document.getElementById('sync-text');
const devLed = document.getElementById('dev-led');
const devText = document.getElementById('dev-text');
const stageMeta = document.getElementById('stage-meta');
const cacheMeta = document.getElementById('cache-meta');

const lcdScreen = document.getElementById('lcd-screen');
const themeCanvas = document.getElementById('theme-canvas');
const previewCanvas = document.getElementById('preview-canvas');
const previewCtx = previewCanvas.getContext('2d', { alpha: false });
const previewImg = document.getElementById('preview-img');

const hudLayer = document.getElementById('hud-layer');
const hudCpu = document.getElementById('hud-cpu');
const hudCpuL1 = document.getElementById('hud-cpu-l1');
const hudCpuL2 = document.getElementById('hud-cpu-l2');
const hudGpu = document.getElementById('hud-gpu');
const hudGpuL1 = document.getElementById('hud-gpu-l1');
const hudGpuL2 = document.getElementById('hud-gpu-l2');
const hudGpuHotspot = document.getElementById('hud-gpu-hotspot');
const hudCenter = document.getElementById('hud-center');
const hudCenterClock = document.getElementById('hud-center-clock');
const hudCenterDate = document.getElementById('hud-center-date');
const hudBottom = document.getElementById('hud-bottom');
const hudBottomClock = document.getElementById('hud-bottom-clock');
const hudBottomRam = document.getElementById('hud-bottom-ram');

const brightnessRange = document.getElementById('brightness-range');
const brightnessVal = document.getElementById('brightness-val');
const pushToggle = document.getElementById('push-toggle');
const pushStateLabel = document.getElementById('push-state-label');

const dropzone = document.getElementById('dropzone');
const kindChip = document.getElementById('kind-chip');
const fileLabel = document.getElementById('file-label');
const adminBtn = document.getElementById('admin-btn');

const valClock = document.getElementById('val-clock');
const valCpuUsage = document.getElementById('val-cpu-usage');
const valCpuTemp = document.getElementById('val-cpu-temp');
const valCpuPower = document.getElementById('val-cpu-power');
const valCpuFreq = document.getElementById('val-cpu-freq');
const valGpuTemp = document.getElementById('val-gpu-temp');
const valGpuHotspot = document.getElementById('val-gpu-hotspot');
const valGpuUsage = document.getElementById('val-gpu-usage');
const valGpuPower = document.getElementById('val-gpu-power');
const valGpuFreq = document.getElementById('val-gpu-freq');
const valRamUsage = document.getElementById('val-ram-usage');

const swClock = document.getElementById('sw-clock');
const swCpuUsage = document.getElementById('sw-cpu-usage');
const swCpuTemp = document.getElementById('sw-cpu-temp');
const swCpuPower = document.getElementById('sw-cpu-power');
const swCpuFreq = document.getElementById('sw-cpu-freq');
const swGpuTemp = document.getElementById('sw-gpu-temp');
const swGpuHotspot = document.getElementById('sw-gpu-hotspot');
const swGpuUsage = document.getElementById('sw-gpu-usage');
const swGpuPower = document.getElementById('sw-gpu-power');
const swGpuFreq = document.getElementById('sw-gpu-freq');
const swRamUsage = document.getElementById('sw-ram-usage');
const swSwapRb = document.getElementById('sw-swap-rb');

function detectKindByExt(path) {
  const ext = (path.split('.').pop() || '').toLowerCase();
  if (ext === 'gif') return 'gif';
  if (['png', 'jpg', 'jpeg', 'webp', 'bmp'].includes(ext)) return 'image';
  return 'video';
}

function setSyncState(mode, msg) {
  syncStatus.className = `sync-status ${mode}`;
  syncText.textContent = msg;
}

let currentUiScale = 1;

function updateViewportScale() {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  // Default window (960x640) stays 1.0x; maximized 1080p/2K/4K smoothly scales up with vector sharpness
  const target = Math.min(vw / 1160, vh / 700);
  const scale = target > 1.05 ? Math.min(3.2, Math.round(target * 100) / 100) : 1;
  if (scale !== currentUiScale) {
    currentUiScale = scale;
    document.documentElement.style.setProperty('--ui-scale', String(scale));
  }
  if (state.media_kind === 'builtin') {
    drawBuiltinThemeCanvas(state.builtin_theme);
  }
}

const LIGHT_THEMES = new Set(['glacier', 'daylight', 'sky', 'mint']);

/**
  * Draw crisp procedural 480x480-equivalent builtin theme + live ticking second hand onto HiDPI 2D canvas.
  * Matches Rust compositor 1:1 with zero GPU decode overhead (updates only at 1 Hz when second ticks).
  */
function drawBuiltinThemeCanvas(theme) {
  // Keep the composited frame at its native resolution, even on resize.
  if (theme === 'moontide') return;
  const dpr = (window.devicePixelRatio || 1) * currentUiScale;
  const size = Math.round((themeCanvas.clientWidth || 330) * dpr);
  if (themeCanvas.width !== size || themeCanvas.height !== size) {
    themeCanvas.width = size;
    themeCanvas.height = size;
  }
  const ctx = themeCanvas.getContext('2d');
  if (!ctx) return;

  const s = size / 480;
  const cx = 240 * s;
  const cy = 256 * s;

  const drawTicks = (majorCol, minorCol, cardinalCol) => {
    for (let i = 0; i < 60; i++) {
      const a = (i / 60) * Math.PI * 2 - Math.PI / 2;
      const isCard = i % 15 === 0;
      const isMaj = i % 5 === 0;
      const rOut = 148 * s;
      const rIn = (isCard ? 128 : isMaj ? 133 : 141) * s;
      ctx.strokeStyle = isCard ? cardinalCol : isMaj ? majorCol : minorCol;
      ctx.lineWidth = (isCard ? 6.8 : isMaj ? 4.6 : 2.0) * s;
      ctx.lineCap = 'round';
      ctx.beginPath();
      ctx.moveTo(cx + Math.cos(a) * rIn, cy + Math.sin(a) * rIn);
      ctx.lineTo(cx + Math.cos(a) * rOut, cy + Math.sin(a) * rOut);
      ctx.stroke();
    }
  };

  // 1. Background + dial face
  if (theme === 'glacier') {
    const grad = ctx.createLinearGradient(0, 0, size * 0.6, size);
    grad.addColorStop(0, '#f4f9ff');
    grad.addColorStop(1, '#dcebf9');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = '#cbd5e1';
    ctx.beginPath(); ctx.arc(cx, cy, 160 * s, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#ffffff';
    ctx.beginPath(); ctx.arc(cx, cy, 156 * s, 0, Math.PI * 2); ctx.fill();
    drawTicks('#0f172a', 'rgba(100,116,139,0.58)', '#0284c7');
  } else if (theme === 'daylight') {
    const grad = ctx.createLinearGradient(0, 0, 0, size);
    grad.addColorStop(0, '#fdfcf8');
    grad.addColorStop(1, '#f3f0e8');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = 'rgba(255,255,255,0.9)';
    ctx.beginPath(); ctx.arc(cx, cy, 162 * s, 0, Math.PI * 2); ctx.fill();
    ctx.strokeStyle = '#e2e8f0';
    ctx.lineWidth = 10.4 * s;
    ctx.beginPath(); ctx.arc(cx, cy, 156 * s, 0, Math.PI * 2); ctx.stroke();
    for (let i = 0; i < 12; i++) {
      const a = (i / 12) * Math.PI * 2 - Math.PI / 2;
      ctx.fillStyle = 'rgba(148,163,184,0.86)';
      ctx.beginPath(); ctx.arc(cx + Math.cos(a) * 138 * s, cy + Math.sin(a) * 138 * s, (i % 3 === 0 ? 3.5 : 2.2) * s, 0, Math.PI * 2); ctx.fill();
    }
  } else if (theme === 'sky') {
    const grad = ctx.createLinearGradient(0, 0, size * 0.4, size);
    grad.addColorStop(0, '#cfeafe');
    grad.addColorStop(1, '#f8fcff');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = 'rgba(255,255,255,0.92)';
    ctx.beginPath(); ctx.arc(cx, cy, 162 * s, 0, Math.PI * 2); ctx.fill();
    ctx.strokeStyle = '#bae6fd';
    ctx.lineWidth = 10.4 * s;
    ctx.beginPath(); ctx.arc(cx, cy, 156 * s, 0, Math.PI * 2); ctx.stroke();
    for (let i = 0; i < 12; i++) {
      const a = (i / 12) * Math.PI * 2 - Math.PI / 2;
      ctx.fillStyle = 'rgba(56,189,248,0.86)';
      ctx.beginPath(); ctx.arc(cx + Math.cos(a) * 138 * s, cy + Math.sin(a) * 138 * s, (i % 3 === 0 ? 3.6 : 2.2) * s, 0, Math.PI * 2); ctx.fill();
    }
  } else if (theme === 'mint') {
    const grad = ctx.createLinearGradient(0, 0, size * 0.6, size);
    grad.addColorStop(0, '#ecfdf5');
    grad.addColorStop(1, '#d0f3e3');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = '#a7f3d0';
    ctx.beginPath(); ctx.arc(cx, cy, 160 * s, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#ffffff';
    ctx.beginPath(); ctx.arc(cx, cy, 156 * s, 0, Math.PI * 2); ctx.fill();
    drawTicks('#064e3b', 'rgba(110,175,150,0.62)', '#10b981');
  } else if (theme === 'aurora') {
    ctx.fillStyle = '#0a1222';
    ctx.fillRect(0, 0, size, size);
    const g1 = ctx.createRadialGradient(size * 0.28, size * 0.42, 0, size * 0.28, size * 0.42, size * 0.55);
    g1.addColorStop(0, 'rgba(20, 184, 166, 0.65)');
    g1.addColorStop(1, 'rgba(20, 184, 166, 0)');
    ctx.fillStyle = g1;
    ctx.fillRect(0, 0, size, size);
    const g2 = ctx.createRadialGradient(size * 0.72, size * 0.62, 0, size * 0.72, size * 0.62, size * 0.55);
    g2.addColorStop(0, 'rgba(129, 140, 248, 0.58)');
    g2.addColorStop(1, 'rgba(129, 140, 248, 0)');
    ctx.fillStyle = g2;
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = 'rgba(10, 18, 34, 0.58)';
    ctx.beginPath(); ctx.arc(cx, cy, 162 * s, 0, Math.PI * 2); ctx.fill();
    ctx.strokeStyle = 'rgba(51, 65, 85, 0.78)';
    ctx.lineWidth = 10.4 * s;
    ctx.beginPath(); ctx.arc(cx, cy, 156 * s, 0, Math.PI * 2); ctx.stroke();
  } else {
    const bg = ctx.createRadialGradient(cx, cy, 0, cx, cy, size * 0.62);
    bg.addColorStop(0, '#1e293b');
    bg.addColorStop(1, '#0d121c');
    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = '#334155';
    ctx.beginPath(); ctx.arc(cx, cy, 160 * s, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#0f172a';
    ctx.beginPath(); ctx.arc(cx, cy, 156 * s, 0, Math.PI * 2); ctx.fill();
    drawTicks('#f1f5f9', 'rgba(100,116,139,0.68)', '#38bdf8');
  }

  if (!state.show_clock) return;

  // 2. Live clock hands / 60-second sweeping arc (1:1 matching Rust compositor)
  const now = new Date();
  const sec = lastTelemetry.second != null ? lastTelemetry.second : now.getSeconds();
  const min = (lastTelemetry.minute != null ? lastTelemetry.minute : now.getMinutes()) + sec / 60;
  const hr = ((lastTelemetry.hour != null ? lastTelemetry.hour : now.getHours()) % 12) + min / 60;
  const clockStr = lastTelemetry.clock && lastTelemetry.clock !== '--:--'
    ? lastTelemetry.clock
    : `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
  const clockSecStr = lastTelemetry.clock_sec && lastTelemetry.clock_sec !== '--:--:--'
    ? lastTelemetry.clock_sec
    : `${clockStr}:${String(sec).padStart(2, '0')}`;
  const dateStr = lastTelemetry.date_str && lastTelemetry.date_str !== '---' ? lastTelemetry.date_str : '';

  const secAng = (sec / 60) * Math.PI * 2 - Math.PI / 2;
  const minAng = (min / 60) * Math.PI * 2 - Math.PI / 2;
  const hrAng = (hr / 12) * Math.PI * 2 - Math.PI / 2;

  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';

  if (theme === 'glacier' || theme === 'mint' || theme === 'precision') {
    const palette = theme === 'glacier'
      ? { hr: '#0f172a', min: '#1e293b', sec: '#f97316', piv: '#ffffff', date: '#475569', dig: '#0284c7', bg: 'rgba(241,245,249,0.92)' }
      : theme === 'mint'
      ? { hr: '#064e3b', min: '#0f766e', sec: '#10b981', piv: '#ffffff', date: 'rgba(15,118,110,0.86)', dig: '#059669', bg: 'rgba(236,253,245,0.92)' }
      : { hr: '#f8fafc', min: '#cbd5e1', sec: '#ef4444', piv: '#0f172a', date: '#94a3b8', dig: '#38bdf8', bg: 'rgba(15,23,42,0.82)' };

    if (dateStr) {
      ctx.fillStyle = palette.date;
      ctx.font = `700 ${19 * s}px "JetBrains Mono", Consolas, monospace`;
      ctx.fillText(dateStr, cx, cy - 72 * s);
    }

    // Digital HH:MM:SS sub-pill
    ctx.fillStyle = palette.bg;
    const pw = 132 * s, ph = 34 * s, rx = 10 * s;
    const px0 = cx - pw / 2, py0 = cy + 48 * s;
    ctx.beginPath();
    ctx.roundRect(px0, py0, pw, ph, rx);
    ctx.fill();
    ctx.fillStyle = palette.dig;
    ctx.font = `700 ${22 * s}px "JetBrains Mono", Consolas, monospace`;
    ctx.fillText(clockSecStr, cx, py0 + ph / 2 + 1 * s);

    // Hands
    const drawHand = (ang, tail, len, w, col) => {
      ctx.strokeStyle = col;
      ctx.lineWidth = w * s;
      ctx.lineCap = 'round';
      ctx.beginPath();
      ctx.moveTo(cx - Math.cos(ang) * tail * s, cy - Math.sin(ang) * tail * s);
      ctx.lineTo(cx + Math.cos(ang) * len * s, cy + Math.sin(ang) * len * s);
      ctx.stroke();
    };
    drawHand(hrAng, 16, 76, 10.4, palette.hr);
    drawHand(minAng, 20, 114, 7.2, palette.min);
    drawHand(secAng, 28, 128, 3.8, palette.sec);

    ctx.fillStyle = palette.sec;
    ctx.beginPath(); ctx.arc(cx, cy, 8.5 * s, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = palette.piv;
    ctx.beginPath(); ctx.arc(cx, cy, 3.6 * s, 0, Math.PI * 2); ctx.fill();
  } else {
    const palette = theme === 'daylight'
      ? { ring: '#ef4444', dot: '#dc2626', clk: '#0f172a', sec: '#ef4444', date: '#64748b' }
      : theme === 'sky'
      ? { ring: '#0284c7', dot: '#0ea5e9', clk: '#0c4a6e', sec: '#0284c7', date: '#475569' }
      : { ring: '#22d3ee', dot: '#e0f2fe', clk: '#f8fafc', sec: '#22d3ee', date: '#94a3b8' };

    const sweep = ((sec + 1) / 60) * Math.PI * 2;
    ctx.strokeStyle = palette.ring;
    ctx.lineWidth = 10.4 * s;
    ctx.lineCap = 'round';
    ctx.beginPath();
    ctx.arc(cx, cy, 156 * s, -Math.PI / 2, -Math.PI / 2 + sweep);
    ctx.stroke();

    const tipX = cx + Math.cos(secAng) * 156 * s;
    const tipY = cy + Math.sin(secAng) * 156 * s;
    ctx.fillStyle = palette.dot;
    ctx.beginPath(); ctx.arc(tipX, tipY, 9 * s, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#ffffff';
    ctx.beginPath(); ctx.arc(tipX, tipY, 3.8 * s, 0, Math.PI * 2); ctx.fill();

    ctx.fillStyle = palette.clk;
    ctx.font = `700 ${80 * s}px "JetBrains Mono", Consolas, monospace`;
    ctx.fillText(clockStr, cx, cy - 22 * s);

    ctx.fillStyle = palette.sec;
    ctx.font = `700 ${34 * s}px "JetBrains Mono", Consolas, monospace`;
    ctx.fillText(`:${String(sec).padStart(2, '0')}`, cx, cy + 44 * s);

    if (dateStr) {
      ctx.fillStyle = palette.date;
      ctx.font = `600 ${20 * s}px "JetBrains Mono", Consolas, monospace`;
      ctx.fillText(dateStr, cx, cy + 84 * s);
    }
  }
}

let previewRafId = null;
let previewLastDrawMs = 0;
let previewActiveFps = 0;
let previewInFlight = false;
let lastCachedFrames = -1;

function stopVideoPreviewLoop() {
  if (previewRafId !== null) {
    cancelAnimationFrame(previewRafId);
    previewRafId = null;
  }
  previewActiveFps = 0;
}

async function fetchSinglePreviewFrame() {
  if (previewInFlight || state.media_kind === 'builtin' || state.media_kind === 'image') return;
  previewInFlight = true;
  try {
    const buf = await invoke('get_preview_frame');
    if (buf && buf.byteLength === 240 * 240 * 4 && previewCtx) {
      const imgData = new ImageData(new Uint8ClampedArray(buf), 240, 240);
      previewCtx.putImageData(imgData, 0, 0);
    }
  } catch (_) {
  } finally {
    previewInFlight = false;
  }
}

function previewRafTick(now) {
  previewRafId = null;
  const targetFps = Math.max(1, Math.min(60, state.fps || 0));
  const intervalMs = 1000 / targetFps;
  if (now - previewLastDrawMs >= intervalMs - 1.5) {
    previewLastDrawMs = now;
    fetchSinglePreviewFrame();
  }
  if (previewActiveFps > 0) {
    previewRafId = requestAnimationFrame(previewRafTick);
  }
}

function syncPreviewLoopState() {
  const needsAnimated =
    (state.media_kind === 'video' || state.media_kind === 'gif') &&
    state.media_path &&
    state.pushing &&
    state.fps > 0;
  const activeWindow = document.visibilityState === 'visible' && document.hasFocus();

  if (needsAnimated && activeWindow) {
    const targetFps = Math.max(1, Math.min(60, state.fps));
    if (previewActiveFps !== targetFps || previewRafId === null) {
      stopVideoPreviewLoop();
      previewActiveFps = targetFps;
      previewLastDrawMs = 0;
      previewRafId = requestAnimationFrame(previewRafTick);
    }
  } else {
    stopVideoPreviewLoop();
  }
}

function isMoontide() {
  return state.media_kind === 'builtin' && state.builtin_theme === 'moontide';
}

let moonInFlight = false;
async function refreshMoontide() {
  if (!isMoontide() || moonInFlight) return;
  const seq = syncSeq;
  moonInFlight = true;
  try {
    const buf = await invoke('get_moontide_preview');
    if (seq !== syncSeq || !isMoontide()) return;
    if (buf?.byteLength !== 240 * 240 * 4) throw new Error('月潮预览帧尺寸错误');
    const frame = new ImageData(new Uint8ClampedArray(buf), 240, 240);
    themeCanvas.getContext('2d').putImageData(frame, 0, 0);
  } catch (err) {
    if (seq === syncSeq && isMoontide()) console.warn('月潮预览失败', err);
  } finally {
    moonInFlight = false;
  }
}

function updatePreviewMedia() {
  // The native frame includes the HUD but still needs the LCD brightness filter.
  const moon = isMoontide();
  if (moon && hudLayer.style.display !== 'none') {
    themeCanvas.width = themeCanvas.height = 240;
  }
  hudLayer.style.display = moon ? 'none' : '';
  lcdScreen.style.filter = `brightness(${Math.max(20, state.brightness)}%)`;

  if (state.media_kind === 'builtin' || !state.media_path) {
    stopVideoPreviewLoop();
    previewImg.style.display = 'none';
    previewCanvas.style.display = 'none';
    themeCanvas.style.display = 'block';
    drawBuiltinThemeCanvas(state.builtin_theme);
    return;
  }

  themeCanvas.style.display = 'none';

  if (state.media_kind === 'video' || state.media_kind === 'gif') {
    previewImg.style.display = 'none';
    previewCanvas.style.display = 'block';
    fetchSinglePreviewFrame();
    syncPreviewLoopState();
  } else {
    stopVideoPreviewLoop();
    previewCanvas.style.display = 'none';
    previewImg.style.display = 'block';
    const src = convertFileSrc(state.media_path);
    if (previewImg.src !== src) previewImg.src = src;
  }
}

function setLiveVal(el, text, ok) {
  el.textContent = text;
  el.className = ok ? 'live-val' : 'live-val muted';
}

function renderTelemetry(t) {
  lastTelemetry = t;
  valClock.textContent = t.clock || '--:--';
  valCpuUsage.textContent = `${t.cpu_usage}%`;
  valRamUsage.textContent = `${t.ram_usage ?? 0}%`;

  if (t.cpu_temp != null) {
    setLiveVal(valCpuTemp, `${t.cpu_temp}°C`, true);
    adminBtn.style.display = 'none';
  } else {
    setLiveVal(valCpuTemp, '--°C', false);
    if (t.cpu_temp_action === 'install_pawnio') {
      adminBtn.textContent = '装驱动';
      adminBtn.title = '一键安装内置的微软签名 PawnIO 驱动以直读 CPU 温度与功耗';
      adminBtn.dataset.action = 'install_pawnio';
      adminBtn.style.display = 'inline-block';
    } else if (t.cpu_temp_action === 'relaunch_admin') {
      adminBtn.textContent = '提权';
      adminBtn.title = '以管理员身份重启以读取 CPU 温度与功耗传感器';
      adminBtn.dataset.action = 'relaunch_admin';
      adminBtn.style.display = 'inline-block';
    } else {
      adminBtn.style.display = 'none';
    }
  }

  setLiveVal(valCpuPower, t.cpu_power_w != null ? `${t.cpu_power_w}W` : '--W', t.cpu_power_w != null);
  setLiveVal(valCpuFreq, t.cpu_freq_ghz != null ? `${t.cpu_freq_ghz.toFixed(2)}G` : '--G', t.cpu_freq_ghz != null);
  setLiveVal(valGpuTemp, t.gpu_temp != null ? `${t.gpu_temp}°C` : '--°C', t.gpu_temp != null);
  setLiveVal(valGpuUsage, t.gpu_usage != null ? `${t.gpu_usage}%` : '--%', t.gpu_usage != null);
  setLiveVal(valGpuPower, t.gpu_power_w != null ? `${t.gpu_power_w}W` : '--W', t.gpu_power_w != null);
  setLiveVal(valGpuFreq, t.gpu_freq_mhz != null ? `${t.gpu_freq_mhz}M` : '--M', t.gpu_freq_mhz != null);

  const hotspot = t.gpu_hotspot != null ? `${t.gpu_hotspot}°C` : '--°C';
  setLiveVal(valGpuHotspot, hotspot, t.gpu_hotspot != null);
  if (isMoontide()) return;

  // Match HUD theme & layout 1:1 with Rust compositor
  const isLightHud = state.media_kind === 'builtin' && LIGHT_THEMES.has(state.builtin_theme);
  hudLayer.className = `hud-layer ${isLightHud ? 'light-hud' : 'dark-hud'}`;

  const cpuL1 = [];
  if (state.show_cpu_temp) cpuL1.push(t.cpu_temp != null ? `${t.cpu_temp}°C` : '--°C');
  if (state.show_cpu_usage) cpuL1.push(`${t.cpu_usage}%`);
  const cpuL2 = [];
  if (state.show_cpu_power) cpuL2.push(t.cpu_power_w != null ? `${t.cpu_power_w}W` : '--W');
  if (state.show_cpu_freq) cpuL2.push(t.cpu_freq_ghz != null ? `${t.cpu_freq_ghz.toFixed(2)}G` : '--G');

  if (cpuL1.length && cpuL2.length) {
    hudCpu.style.display = 'flex';
    hudCpuL1.textContent = `CPU ${cpuL1.join(' · ')}`;
    hudCpuL2.textContent = cpuL2.join(' · ');
    hudCpuL2.style.display = 'block';
  } else if (cpuL1.length || cpuL2.length) {
    hudCpu.style.display = 'flex';
    hudCpuL1.textContent = `CPU ${(cpuL1.length ? cpuL1 : cpuL2).join(' · ')}`;
    hudCpuL2.style.display = 'none';
  } else {
    hudCpu.style.display = 'none';
  }

  const gpuL1 = [];
  if (state.show_gpu_temp) gpuL1.push(t.gpu_temp != null ? `${t.gpu_temp}°C` : '--°C');
  if (state.show_gpu_usage) gpuL1.push(t.gpu_usage != null ? `${t.gpu_usage}%` : '--%');
  const gpuL2 = [];
  if (state.show_gpu_power) gpuL2.push(t.gpu_power_w != null ? `${t.gpu_power_w}W` : '--W');
  if (state.show_gpu_freq) gpuL2.push(t.gpu_freq_mhz != null ? `${t.gpu_freq_mhz}M` : '--M');

  const hotspotOnly = state.show_gpu_hotspot && !gpuL1.length && !gpuL2.length;
  if (hotspotOnly) gpuL1.push('HOT ' + hotspot);
  hudGpuHotspot.style.display = state.show_gpu_hotspot && !hotspotOnly ? 'block' : 'none';
  hudGpuHotspot.textContent = 'HOT ' + hotspot;

  if (gpuL1.length && gpuL2.length) {
    hudGpu.style.display = 'flex';
    hudGpuL1.textContent = `GPU ${gpuL1.join(' · ')}`;
    hudGpuL2.textContent = gpuL2.join(' · ');
    hudGpuL2.style.display = 'block';
  } else if (gpuL1.length || gpuL2.length) {
    hudGpu.style.display = 'flex';
    hudGpuL1.textContent = `GPU ${(gpuL1.length ? gpuL1 : gpuL2).join(' · ')}`;
    hudGpuL2.style.display = 'none';
  } else {
    hudGpu.style.display = 'none';
  }

  const showBottomClock = state.show_clock && state.media_kind !== 'builtin';
  const showBottomRam = Boolean(state.show_ram_usage);

  // Builtin themes render their integrated analog/sweeping-second clock directly on themeCanvas
  hudCenter.style.display = 'none';
  if (state.media_kind === 'builtin') {
    drawBuiltinThemeCanvas(state.builtin_theme);
  }

  if (showBottomClock || showBottomRam) {
    hudBottom.style.display = 'flex';
    hudBottomClock.style.display = showBottomClock ? 'block' : 'none';
    if (showBottomClock) hudBottomClock.textContent = t.clock || '--:--';
    hudBottomRam.style.display = showBottomRam ? 'block' : 'none';
    if (showBottomRam) hudBottomRam.textContent = `RAM ${t.ram_usage ?? 0}%`;
  } else {
    hudBottom.style.display = 'none';
  }
}

function renderDevice(dev) {
  lastDevice = dev;
  const air = dev.connected && dev.resolution === '240x240';
  swSwapRb.checked = air ? !state.swap_rb : state.swap_rb;
  document.querySelector('.res-chip').textContent = dev.connected ? dev.resolution.replace('x','×') : 'USB';
  document.querySelector('.stage-label').textContent = air ? 'AL125 方屏预览' : '屏幕实时预览';
  if (dev.connected) {
    devLed.className = 'dev-led on';
    devText.textContent = dev.error || `${dev.device_name} · ${!state.pushing ? "已暂停" : dev.sent_frames ? `${dev.sent_frames} 帧` : "等待首帧"}`;
    const isStatic = state.fps === 0 || state.media_kind === 'builtin' || state.media_kind === 'image';
    stageMeta.textContent = !state.pushing ? '已暂停' : isStatic ? 'STATIC' : `${air ? Math.min(30, state.fps) : state.fps} FPS`;
  } else {
    devLed.className = 'dev-led off';
    devText.textContent = dev.error ? `未连接 (${dev.error})` : '未连接';
    stageMeta.textContent = 'OFFLINE';
  }
}

function syncUi() {
  brightnessRange.value = state.brightness;
  brightnessVal.textContent = `${state.brightness}%`;
  pushToggle.checked = state.pushing;
  pushStateLabel.textContent = state.pushing ? '推流中' : '已暂停';

  swClock.checked = state.show_clock;
  swCpuUsage.checked = state.show_cpu_usage;
  swCpuTemp.checked = state.show_cpu_temp;
  swCpuPower.checked = Boolean(state.show_cpu_power);
  swCpuFreq.checked = Boolean(state.show_cpu_freq);
  swGpuTemp.checked = state.show_gpu_temp;
  swGpuHotspot.checked = Boolean(state.show_gpu_hotspot);
  swGpuUsage.checked = state.show_gpu_usage;
  swGpuPower.checked = Boolean(state.show_gpu_power);
  swGpuFreq.checked = Boolean(state.show_gpu_freq);
  swRamUsage.checked = Boolean(state.show_ram_usage);

  document.querySelectorAll('#fps-seg .seg-btn').forEach((btn) => {
    btn.classList.toggle('active', Number(btn.dataset.fps) === state.fps);
  });

  document.querySelectorAll('#theme-grid .theme-btn').forEach((btn) => {
    btn.classList.toggle(
      'active',
      state.media_kind === 'builtin' && btn.dataset.theme === state.builtin_theme
    );
  });

  kindChip.textContent = state.media_kind.toUpperCase();
  if (state.media_kind === 'builtin' || !state.media_path) {
    fileLabel.textContent = '拖入或选择 MP4 / GIF / PNG / JPG';
  } else {
    const parts = state.media_path.split(/[/\\]/);
    fileLabel.textContent = parts[parts.length - 1] || state.media_path;
  }

  updatePreviewMedia();
  renderTelemetry(lastTelemetry);
  renderDevice(lastDevice);
}

/**
  * Push config to Rust backend with explicit in-flight state & debounce support.
  */
function scheduleApply(delayMs = 0, busyMsg = '同步中...') {
  if (syncTimer) clearTimeout(syncTimer);
  const mySeq = ++syncSeq;
  syncTimer = setTimeout(async () => {
    setSyncState('busy', busyMsg);
    try {
      const snap = await invoke('apply_config', { newConfig: { ...state } });
      if (mySeq !== syncSeq) return;
      Object.assign(state, snap.config);
      lastCachedFrames = snap.cached_frames;
      cacheMeta.textContent = `缓存 ${snap.cached_frames} 帧`;
      renderTelemetry(snap.telemetry);
      renderDevice(snap.device);
      refreshMoontide();
      if (state.media_kind === 'video' || state.media_kind === 'gif') {
        fetchSinglePreviewFrame();
        syncPreviewLoopState();
      }
      setSyncState('', '配置已保存');
    } catch (err) {
      if (mySeq !== syncSeq) return;
      setSyncState('error', `失败: ${err}`);
    }
  }, delayMs);
}

function selectLocalFile(path) {
  state.media_path = path;
  state.media_kind = detectKindByExt(path);
  syncUi();
  const msg = state.media_kind === 'video' ? '正在解码视频帧...' : '正在加载媒体...';
  scheduleApply(0, msg);
}

// Theme buttons
document.querySelectorAll('#theme-grid .theme-btn').forEach((btn) => {
  btn.addEventListener('click', () => {
    state.media_kind = 'builtin';
    state.media_path = null;
    state.builtin_theme = btn.dataset.theme;
    syncUi();
    scheduleApply(0, '切换主题中...');
  });
});

// FPS pills
document.querySelectorAll('#fps-seg .seg-btn').forEach((btn) => {
  btn.addEventListener('click', () => {
    state.fps = Number(btn.dataset.fps);
    syncUi();
    const msg = state.media_kind === 'video' ? '正在重新采样帧率...' : '同步中...';
    scheduleApply(0, msg);
  });
});

// Brightness slider (instant preview + 120ms debounced USB push)
brightnessRange.addEventListener('input', () => {
  state.brightness = Number(brightnessRange.value);
  brightnessVal.textContent = `${state.brightness}%`;
  lcdScreen.style.filter = `brightness(${Math.max(20, state.brightness)}%)`;
  scheduleApply(120, '同步亮度...');
});

// Push live toggle
pushToggle.addEventListener('change', () => {
  state.pushing = pushToggle.checked;
  pushStateLabel.textContent = state.pushing ? '推流中' : '已暂停';
  renderDevice(lastDevice);
  syncPreviewLoopState();
  scheduleApply(0, state.pushing ? '恢复推流...' : '暂停推流...');
});

// Telemetry toggles (instant preview + instant push)
[
  [swClock, 'show_clock'],
  [swCpuUsage, 'show_cpu_usage'],
  [swCpuTemp, 'show_cpu_temp'],
  [swCpuPower, 'show_cpu_power'],
  [swCpuFreq, 'show_cpu_freq'],
  [swGpuTemp, 'show_gpu_temp'],
  [swGpuHotspot, 'show_gpu_hotspot'],
  [swGpuUsage, 'show_gpu_usage'],
  [swGpuPower, 'show_gpu_power'],
  [swGpuFreq, 'show_gpu_freq'],
  [swRamUsage, 'show_ram_usage'],
  [swSwapRb, 'swap_rb'],
].forEach(([el, key]) => {
  el.addEventListener('change', () => {
    state[key] = key === 'swap_rb' && lastDevice.resolution === '240x240' ? !el.checked : el.checked;
    renderTelemetry(lastTelemetry);
    scheduleApply(0, '同步叠加项...');
  });
});

// File picker
dropzone.addEventListener('click', async () => {
  const selected = await open({
    multiple: false,
    filters: [
      {
        name: 'Media (Video / GIF / Image)',
        extensions: ['mp4', 'mov', 'mkv', 'webm', 'avi', 'gif', 'png', 'jpg', 'jpeg', 'webp', 'bmp'],
      },
    ],
  });
  if (typeof selected === 'string') {
    selectLocalFile(selected);
  }
});

// Startup belongs to the current user, not the display config or telemetry poll.
const startup = document.getElementById('admin-startup');
const startupStatus = document.getElementById('startup-status');
const startupRetry = document.getElementById('startup-retry');
const startupHint = document.getElementById('startup-hint');
startupHint.title = startupHint.textContent;

function showStartupStatus(message, error = false) {
  startupStatus.textContent = message;
  startupStatus.title = message;
  startupStatus.classList.toggle('error', error);
}

async function syncStartup(enabled) {
  const writing = enabled !== undefined;
  startup.disabled = true;
  startupRetry.hidden = true;
  showStartupStatus(writing ? '保存中…' : '读取中…');
  // Hold the lock through a double click even when IPC returns immediately.
  const cooldown = writing ? new Promise(resolve => setTimeout(resolve, 350)) : null;
  let failure = '';
  try {
    let actual;
    if (writing) {
      startup.checked = !enabled;
      try {
        actual = await invoke('set_admin_startup', { enabled });
      } catch (err) {
        failure = String(err) || '保存失败';
        showStartupStatus(failure + '，正在重新读取…', true);
      }
    }
    if (!writing || failure) actual = await invoke('get_admin_startup');
    startup.indeterminate = false;
    startup.checked = actual;
    showStartupStatus(failure, Boolean(failure));
    await cooldown;
    startup.disabled = false;
  } catch (err) {
    startup.indeterminate = true;
    startupRetry.hidden = false;
    showStartupStatus('状态未知：' + err, true);
  }
}

startup.addEventListener('change', () => {
  if (!startup.disabled) syncStartup(startup.checked);
});
startupRetry.addEventListener('click', () => syncStartup());
syncStartup();

// Install PawnIO driver or elevate to read CPU Temp
adminBtn.addEventListener('click', async () => {
  const action = adminBtn.dataset.action || 'relaunch_admin';
  if (action === 'install_pawnio') {
    setSyncState('busy', '正在启动内置 PawnIO 驱动安装...');
    try {
      await invoke('install_pawnio');
      setSyncState('', '安装完成后温度将自动显示');
    } catch (err) {
      setSyncState('error', `${err}`);
    }
  } else {
    setSyncState('busy', '请求管理员授权...');
    try {
      await invoke('relaunch_admin');
    } catch (err) {
      setSyncState('error', `${err}`);
    }
  }
});

// Native Tauri drag-and-drop
try {
  const appWin = getCurrentWebviewWindow();
  appWin.onDragDropEvent((event) => {
    if (event.payload.type === 'enter' || event.payload.type === 'over') {
      dropzone.classList.add('dragover');
    } else if (event.payload.type === 'leave') {
      dropzone.classList.remove('dragover');
    } else if (event.payload.type === 'drop') {
      dropzone.classList.remove('dragover');
      const paths = event.payload.paths;
      if (paths && paths.length > 0) {
        selectLocalFile(paths[0]);
      }
    }
  });
} catch (_) {}

// Redraw builtin canvas crisply on resize & smoothly scale maximized/4K viewports
window.addEventListener('resize', updateViewportScale);
window.addEventListener('focus', syncPreviewLoopState);
window.addEventListener('blur', syncPreviewLoopState);
document.addEventListener('visibilitychange', syncPreviewLoopState);
new ResizeObserver(() => {
  if (state.media_kind === 'builtin') {
    drawBuiltinThemeCanvas(state.builtin_theme);
  }
}).observe(themeCanvas);
updateViewportScale();

async function poll() {
  refreshMoontide();
  try {
    const snap = await invoke('get_state');
    const framesChanged = snap.cached_frames !== lastCachedFrames;
    lastCachedFrames = snap.cached_frames;
    cacheMeta.textContent = `缓存 ${snap.cached_frames} 帧`;
    renderTelemetry(snap.telemetry);
    renderDevice(snap.device);
    if (framesChanged && (state.media_kind === 'video' || state.media_kind === 'gif')) {
      fetchSinglePreviewFrame();
    }
  } catch (_) {}
}

(async () => {
  try {
    const snap = await invoke('get_state');
    Object.assign(state, snap.config);
    cacheMeta.textContent = `缓存 ${snap.cached_frames} 帧`;
    lastTelemetry = snap.telemetry;
    lastDevice = snap.device;
    syncUi();
  } catch (_) {
    syncUi();
  }
  refreshMoontide();
  setInterval(poll, 1000);
})();
