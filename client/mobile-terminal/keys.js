(function (root) {
  "use strict";
  var ESC = "\x1b";

  var CURSOR = { ArrowUp: "A", ArrowDown: "B", ArrowRight: "C", ArrowLeft: "D", Home: "H", End: "F" };
  var SS3 = { F1: "P", F2: "Q", F3: "R", F4: "S" };
  var TILDE = {
    Insert: 2, Delete: 3, PageUp: 5, PageDown: 6,
    F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24,
  };

  function modParam(m) {
    return 1 + (m.shift ? 1 : 0) + (m.alt ? 2 : 0) + (m.ctrl ? 4 : 0);
  }

  function key(name, mods, appCursor) {
    var m = mods || {};
    var p = modParam(m);
    if (Object.prototype.hasOwnProperty.call(CURSOR, name)) {
      if (p > 1) return ESC + "[1;" + p + CURSOR[name];
      return ESC + (appCursor ? "O" : "[") + CURSOR[name];
    }
    if (Object.prototype.hasOwnProperty.call(SS3, name)) {
      return p > 1 ? ESC + "[1;" + p + SS3[name] : ESC + "O" + SS3[name];
    }
    if (Object.prototype.hasOwnProperty.call(TILDE, name)) {
      return ESC + "[" + TILDE[name] + (p > 1 ? ";" + p : "") + "~";
    }
    var alt = m.alt ? ESC : "";
    switch (name) {
      case "Escape":
        return alt + ESC;
      case "Tab":
        return m.shift ? ESC + "[Z" : alt + "\t";
      case "Enter":
        return alt + "\r";
      case "Backspace":
        return alt + (m.ctrl ? "\b" : "\x7f");
      case " ":
      case "Space":
        return alt + (m.ctrl ? "\x00" : " ");
    }
    return null;
  }

  function ctrlChar(ch) {
    var c = ch.charCodeAt(0);
    if (ch.length !== 1) return null;
    if (c >= 97 && c <= 122) return String.fromCharCode(c - 96);
    if (c >= 65 && c <= 90) return String.fromCharCode(c - 64);
    switch (ch) {
      case "@":
      case " ":
      case "2":
        return "\x00";
      case "[":
      case "3":
        return ESC;
      case "\\":
      case "4":
        return "\x1c";
      case "]":
      case "5":
        return "\x1d";
      case "^":
      case "6":
        return "\x1e";
      case "_":
      case "-":
      case "/":
      case "7":
        return "\x1f";
      case "?":
      case "8":
        return "\x7f";
    }
    return null;
  }

  function text(s, mods) {
    var m = mods || {};
    s = String(s).replace(/\r?\n/g, "\r");
    if (!m.ctrl && !m.alt) return s;
    var out = "";
    for (var ch of s) {
      var c = m.ctrl ? ctrlChar(ch) || ch : ch;
      out += (m.alt ? ESC : "") + c;
    }
    return out;
  }

  root.AirhandKeys = { key: key, text: text };
})(globalThis);
