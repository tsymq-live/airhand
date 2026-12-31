import assert from "node:assert/strict";
import { test } from "node:test";
import fs from "node:fs";
import vm from "node:vm";
import { stripTypeScriptTypes } from "node:module";
import { readDefaults, writeDefaults } from "../src/lib/connection-defaults.ts";

test("connection defaults distinguish inheritance, disabled and device-only settings", t => {
  const data = new Map<string,string>();
  const original = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {configurable:true, value:{
    getItem:(k:string)=>data.get(k),
    setItem:(k:string,v:string)=>data.set(k,v),
  }});
  t.after(()=>{
    if (original) Object.defineProperty(globalThis,"localStorage",original);
    else Reflect.deleteProperty(globalThis,"localStorage");
  });
  writeDefaults("", { fullscreen:true, clipboard:false, mouse:"desktop" });
  writeDefaults("123 456", { fullscreen:false, shortcut:"focus" });
  assert.deepEqual({...readDefaults(), ...readDefaults("123456")}, {
    fullscreen:false, clipboard:false, mouse:"desktop", shortcut:"focus",
  });
  assert.deepEqual(readDefaults("999999"), {});
  writeDefaults("123456", { fullscreen:undefined });
  assert.deepEqual(readDefaults("123456"), {});
});

test("shell tabs isolate output and close a shared connection only once", () => {
  const sent: any[] = [];
  class Terminal {
    cols = 80; rows = 24; unicode = {}; options = {}; lines:string[]=[];
    loadAddon() {} onData() {} onResize() {} attachCustomKeyEventHandler() {}
    focus() {} blur() {} reset() {} dispose() {}
    write(text:string, cb:()=>void) { this.lines.push(text); cb?.(); }
  }
  const source = fs.readFileSync(new URL("../src/lib/terminal.ts",import.meta.url),"utf8");
  const code = source.slice(source.indexOf("const NO_SERVER_RETRY_MS")).replaceAll("export ","");
  const Root = vm.runInNewContext(stripTypeScriptTypes(code,{mode:"transform"})+"\nTerminalSession", {
    Terminal, ConnectionAttempt:class {invalidate() {}}, FitAddon:class {}, Unicode11Addon:class {},
    document:{createElement:()=>({addEventListener(){}})}, clearTimeout, window:{setTimeout:()=>1},
    api:{command:async(c:any)=>{sent.push(c)}},
  });
  const root = new Root("123456");
  root.sid = 12;
  root.state = "live";
  root.openTerminal();
  for(let i=0;i<10;i++) root.newShell();
  assert.equal(root.tabs.length,8);
  assert.equal(new Set(sent.map(c=>c.term)).size,8);
  const child = root.tabs[1];
  root.onEvent({type:"terminalOutput",term:child.termId,data:"hi",bytes:2});
  assert.deepEqual(child.term.lines,["hi"]);
  assert.deepEqual(root.term.lines,[]);
  assert.equal(child.unread,true);
  root.selectShell(child);
  assert.equal(child.unread,false);
  root.closeShell(root);
  assert.equal(sent.filter(c=>c.cmd==="disconnect").length,0);
  root.setAppLocked(true);
  root.newShell();
  assert.equal(root.tabs.length,7);
  root.dispose();
  assert.equal(sent.filter(c=>c.cmd==="disconnect").length,1);
});
