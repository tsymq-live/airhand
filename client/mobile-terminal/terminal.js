// 手机上的远程终端页面（Android 的 WebView、iOS 的 WKWebView 打开 index.html）：用 xterm.js 显示对方电脑的终端，
(function () {
  "use strict";

  var THEME = {
    background: "#111815",
    foreground: "#E4EFE8",
    cursor: "#6DE0A4",
    cursorAccent: "#111815",
    selectionBackground: "rgba(109, 224, 164, 0.28)",
    black: "#1C2621",
    red: "#F27474",
    green: "#5CD696",
    yellow: "#EBC06D",
    blue: "#6FB3F2",
    magenta: "#C79CE8",
    cyan: "#5ED3C6",
    white: "#D6E3DB",
    brightBlack: "#64766C",
    brightRed: "#FF9292",
    brightGreen: "#84EAB4",
    brightYellow: "#F6D48E",
    brightBlue: "#93C9FA",
    brightMagenta: "#DAB7F5",
    brightCyan: "#89E6DC",
    brightWhite: "#FFFFFF",
  };
  var FONT_MIN = 8;
  var FONT_MAX = 28;
  var FONT_DEFAULT = 13;
  var ACK_BYTES = 32 * 1024;
  var ACK_DELAY_MS = 30;
  var RESIZE_DELAY_MS = 80;
  var SLOP = 10;
  var LONG_PRESS_MS = 550;
  var FLING_DECAY_MS = 325;
  var FLING_START = 0.25;
  var FLING_MIN = 0.02;
  var PAD_X = 4;
  var PAD_Y = 2;

  var android = !!window.AirhandAndroid;

  function post(msg) {
    var s = JSON.stringify(msg);
    try {
      if (android) {
        window.AirhandAndroid.post(s);
      } else if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.airhand) {
        window.webkit.messageHandlers.airhand.postMessage(s);
      }
    } catch (e) {
    }
  }

  function clampFont(px) {
    px = Math.round(Number(px));
    if (!isFinite(px) || px <= 0) return FONT_DEFAULT;
    return Math.min(FONT_MAX, Math.max(FONT_MIN, px));
  }

  var fontSize = clampFont(new URLSearchParams(location.search).get("font") || FONT_DEFAULT);

  var term = new Terminal({
    allowProposedApi: true,
    cursorBlink: android,
    cursorInactiveStyle: "block",
    fontFamily:
      'ui-monospace, Menlo, "SF Mono", "Roboto Mono", "Droid Sans Mono", "Noto Sans Mono", "Cascadia Mono", monospace',
    fontSize: fontSize,
    lineHeight: 1.1,
    scrollback: 10000,
    smoothScrollDuration: 0,
    theme: THEME,
  });
  term.loadAddon(new Unicode11Addon.Unicode11Addon());
  term.unicode.activeVersion = "11";
  var box = document.getElementById("term");
  term.open(box);
  if (term.textarea) {
    term.textarea.setAttribute("inputmode", "none");
    term.textarea.readOnly = true;
    term.textarea.tabIndex = -1;
    // xterm.js 首次获焦才初始化光标，获焦时才闪烁。只通知 xterm，不调用 focus() 抢原生输入框的焦点。
    if (android) term.textarea.dispatchEvent(new FocusEvent("focus"));
  }
  var screen = term.element.querySelector(".xterm-screen") || term.element;

  term.onData(function (d) {
    post({ t: "data", d: d });
  });
  term.onBell(function () {
    post({ t: "bell" });
  });

  function cell() {
    var core = term._core;
    var d = core && core._renderService && core._renderService.dimensions;
    return d && d.css && d.css.cell && d.css.cell.width > 0 && d.css.cell.height > 0 ? d.css.cell : null;
  }

  function fit() {
    var c = cell();
    if (!c && box.clientWidth > 0) {
      try {
        term._core._charSizeService.measure();
      } catch (e) {
      }
      c = cell();
    }
    var w = box.clientWidth - 2 * PAD_X;
    var h = box.clientHeight - 2 * PAD_Y;
    if (!c || w <= 0 || h <= 0) return false;
    var cols = Math.max(2, Math.floor(w / c.width));
    var rows = Math.max(1, Math.floor(h / c.height));
    if (cols !== term.cols || rows !== term.rows) {
      term._core._renderService.clear();
      term.resize(cols, rows);
    }
    return true;
  }

  var reportTimer = 0;
  var reported = "";
  function report() {
    clearTimeout(reportTimer);
    reportTimer = 0;
    var s = term.cols + "x" + term.rows;
    if (s === reported) return;
    reported = s;
    post({ t: "size", cols: term.cols, rows: term.rows });
  }
  term.onResize(function () {
    clearTimeout(reportTimer);
    reportTimer = setTimeout(report, RESIZE_DELAY_MS);
  });
  new ResizeObserver(function () {
    fit();
  }).observe(box);
  window.addEventListener("resize", fit);
  if (document.fonts && document.fonts.ready) document.fonts.ready.then(fit);

  function setFont(px) {
    px = clampFont(px);
    if (px === fontSize) return;
    fontSize = px;
    term.options.fontSize = px;
    fit();
    requestAnimationFrame(fit);
  }

  var inset = 0;
  var shift = 0;

  function updateShift() {
    var want = 0;
    var c = cell();
    if (inset > 0 && c) {
      var b = term.buffer.active;
      var row = b.viewportY === b.baseY ? b.cursorY : term.rows - 1;
      var bottom = PAD_Y + (row + 1) * c.height + 4;
      want = Math.max(0, Math.min(inset, bottom - (box.clientHeight - inset)));
    }
    if (want === shift) return;
    shift = want;
    box.style.transform = want ? "translateY(" + -want + "px)" : "";
  }
  term.onCursorMove(updateShift);
  term.onScroll(updateShift);
  term.onResize(updateShift);

  var gen = 0;
  var processed = 0;
  var acked = 0;
  var ackTimer = 0;

  function scheduleAck() {
    if (processed - acked >= ACK_BYTES) sendAck();
    else if (!ackTimer) ackTimer = setTimeout(sendAck, ACK_DELAY_MS);
  }

  function sendAck() {
    clearTimeout(ackTimer);
    ackTimer = 0;
    if (processed <= acked) return;
    acked = processed;
    post({ t: "ack", term: gen, offset: acked });
  }

  var touch = null;
  var pinch = null;
  var waitAllUp = false;
  var longTimer = 0;
  var scrollRest = 0;
  var flingFrame = 0;

  function wheelReports() {
    var m = term.modes.mouseTrackingMode;
    return m === "vt200" || m === "drag" || m === "any";
  }

  function scrollLines(n, x, y) {
    if (!n) return;
    var count = Math.abs(n);
    if (wheelReports()) {
      for (var i = 0; i < count; i++) {
        screen.dispatchEvent(
          new WheelEvent("wheel", {
            deltaY: n > 0 ? -1 : 1,
            deltaMode: 1,
            clientX: x,
            clientY: y,
            bubbles: true,
            cancelable: true,
          }),
        );
      }
      return;
    }
    if (term.buffer.active.type === "alternate") {
      var seq = "\x1b" + (term.modes.applicationCursorKeysMode ? "O" : "[") + (n > 0 ? "A" : "B");
      var s = "";
      for (var j = 0; j < count; j++) s += seq;
      term.input(s, true);
      return;
    }
    term.scrollLines(-n);
  }

  function scrollPixels(dy, x, y) {
    scrollRest += dy;
    var c = cell();
    var h = c ? c.height : fontSize * 1.1;
    var n = scrollRest > 0 ? Math.floor(scrollRest / h) : Math.ceil(scrollRest / h);
    if (n) {
      scrollRest -= n * h;
      scrollLines(n, x, y);
    }
  }

  function canFling() {
    return term.buffer.active.type === "normal" && !wheelReports();
  }

  function stopFling() {
    if (flingFrame) cancelAnimationFrame(flingFrame);
    flingFrame = 0;
  }

  function startFling(v, x, y) {
    stopFling();
    if (Math.abs(v) < FLING_START || !canFling()) return;
    var last = performance.now();
    function step(now) {
      var dt = Math.min(now - last, 50);
      last = now;
      scrollPixels(v * dt, x, y);
      v *= Math.exp(-dt / FLING_DECAY_MS);
      flingFrame = Math.abs(v) > FLING_MIN && canFling() ? requestAnimationFrame(step) : 0;
    }
    flingFrame = requestAnimationFrame(step);
  }

  function distance(e) {
    var a = e.touches[0];
    var b = e.touches[1];
    return Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY) || 1;
  }

  function velocity(samples) {
    if (samples.length < 2) return 0;
    var a = samples[0];
    var b = samples[samples.length - 1];
    var dt = b.t - a.t;
    return dt > 0 ? (b.y - a.y) / dt : 0;
  }

  box.addEventListener(
    "touchstart",
    function (e) {
      e.preventDefault();
      stopFling();
      clearTimeout(longTimer);
      if (e.touches.length >= 2) {
        touch = null;
        pinch = { d: distance(e), size: fontSize };
        return;
      }
      if (waitAllUp || pinch) return;
      var t = e.touches[0];
      var now = performance.now();
      touch = { x: t.clientX, y: t.clientY, lastY: t.clientY, start: now, moved: false, long: false, samples: [] };
      scrollRest = 0;
      longTimer = setTimeout(function () {
        if (touch && !touch.moved) {
          touch.long = true;
          post({ t: "longPress" });
        }
      }, LONG_PRESS_MS);
    },
    { passive: false },
  );

  box.addEventListener(
    "touchmove",
    function (e) {
      e.preventDefault();
      if (pinch) {
        if (e.touches.length >= 2) setFont(Math.round((pinch.size * distance(e)) / pinch.d));
        return;
      }
      if (!touch || touch.long) return;
      var t = e.touches[0];
      if (!touch.moved) {
        if (Math.hypot(t.clientX - touch.x, t.clientY - touch.y) < SLOP) return;
        touch.moved = true;
        clearTimeout(longTimer);
      }
      var now = performance.now();
      touch.samples.push({ t: now, y: t.clientY });
      while (touch.samples.length > 2 && now - touch.samples[0].t > 100) touch.samples.shift();
      var dy = t.clientY - touch.lastY;
      touch.lastY = t.clientY;
      scrollPixels(dy, t.clientX, t.clientY);
    },
    { passive: false },
  );

  function touchEnd(e, cancelled) {
    e.preventDefault();
    clearTimeout(longTimer);
    if (pinch) {
      if (e.touches.length < 2) {
        post({ t: "font", size: fontSize });
        pinch = null;
        waitAllUp = e.touches.length > 0;
      }
      return;
    }
    if (waitAllUp) {
      waitAllUp = e.touches.length > 0;
      return;
    }
    var t = touch;
    touch = null;
    if (!t || cancelled) return;
    if (t.moved) {
      var last = e.changedTouches[0];
      startFling(velocity(t.samples), last ? last.clientX : t.x, last ? last.clientY : t.y);
    } else if (!t.long) {
      post({ t: "tap" });
    }
  }
  box.addEventListener("touchend", function (e) {
    touchEnd(e, false);
  }, { passive: false });
  box.addEventListener("touchcancel", function (e) {
    touchEnd(e, true);
  }, { passive: false });
  box.addEventListener("contextmenu", function (e) {
    e.preventDefault();
  });

  window.airhand = {
    begin: function (g, offset) {
      gen = g;
      processed = acked = offset;
      clearTimeout(ackTimer);
      ackTimer = 0;
    },
    write: function (data, end, g) {
      term.write(data, function () {
        if (g !== gen) return;
        if (end > processed) processed = end;
        scheduleAck();
      });
    },
    note: function (text) {
      term.write("\r\n\x1b[2m" + text + "\x1b[0m\r\n");
    },
    reset: function () {
      term.reset();
      // xterm.reset() 会保留上个程序关闭闪烁或隐藏光标的设置。只在新开终端时恢复，不干扰断线重连。
      if (android) term.write("\x1b[?12;25h");
    },
    key: function (name, mods) {
      var s = AirhandKeys.key(name, mods, term.modes.applicationCursorKeysMode);
      if (s) term.input(s, true);
    },
    text: function (s, mods) {
      var d = AirhandKeys.text(s, mods);
      if (d) term.input(d, true);
    },
    paste: function (s) {
      term.paste(s);
    },
    font: setFont,
    inset: function (px) {
      inset = Math.max(0, Number(px) || 0);
      updateShift();
    },
    windows: function (on) {
      term.options.windowsPty = on ? { backend: "conpty", buildNumber: 22000 } : {};
    },
    copyText: function (max) {
      var b = term.buffer.active;
      var n = b.length;
      var lines = [];
      var cur = null;
      for (var i = Math.max(0, n - (max || 2000)); i < n; i++) {
        var line = b.getLine(i);
        if (!line) continue;
        var next = b.getLine(i + 1);
        var s = line.translateToString(!(next && next.isWrapped));
        if (line.isWrapped && cur !== null) {
          cur += s;
        } else {
          if (cur !== null) lines.push(cur);
          cur = s;
        }
      }
      if (cur !== null) lines.push(cur);
      while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
      return lines.join("\n");
    },
    bottom: function () {
      stopFling();
      term.scrollToBottom();
    },
    state: function () {
      var b = term.buffer.active;
      return { cols: term.cols, rows: term.rows, cursorX: b.cursorX, cursorY: b.cursorY, baseY: b.baseY, viewportY: b.viewportY, type: b.type, gen: gen, processed: processed, acked: acked };
    },
  };

  setTimeout(function () {
    var measured = fit();
    reported = term.cols + "x" + term.rows;
    post({ t: "ready", cols: term.cols, rows: term.rows, measured: measured });
  }, 0);
})();
