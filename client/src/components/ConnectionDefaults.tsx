import { useState } from "react";
import { readDefaults, writeDefaults, type Defaults } from "../lib/connection-defaults";
import { useT } from "../lib/i18n";
import { SHORTCUT_MODES } from "../lib/keyboard-lock";

export function ConnectionDefaults({ code = "" }: { code?: string }) {
  const [value, set] = useState(() => readDefaults(code));
  const t = useT();
  const update = (name: keyof Defaults, raw: string) => {
    const next = { ...value, [name]: raw === "" ? undefined : raw === "true" ? true : raw === "false" ? false : raw };
    writeDefaults(code, next);
    set(next);
  };
  const field = (name: keyof Defaults, label: string, options: readonly string[] = ["true","false"]) =>
    <label className="dd-item" style={{display:"flex",justifyContent:"space-between",gap:12}}>
      {label}
      <select style={{maxWidth:150,padding:4,borderRadius:6}} value={String(value[name] ?? "")}
        onChange={e=>update(name,e.target.value)}>
        <option value="">{code?"跟随默认":"自动"}</option>
        {options.map(x=><option key={x} value={x}>{name==="shortcut"?t(`shortcuts.${x as typeof SHORTCUT_MODES[number]}`):name==="mouse"?t(`mouse.${x as "auto"|"desktop"|"game"}`):x==="true"?"开启":"关闭"}</option>)}
      </select>
    </label>;
  return <details style={{minWidth:200}} onClick={e=>e.stopPropagation()}>
    <summary style={{cursor:"pointer",padding:"8px 12px"}}>{code?"此设备连接偏好":"默认连接偏好"}</summary>
    {field("fullscreen","连接后全屏")}
    {field("shortcut","快捷键", SHORTCUT_MODES)}
    {field("mouse","鼠标",["auto","desktop","game"])}
    {field("clipboard","同步剪贴板")}
    {code && field("audio","播放远端声音")}
  </details>;
}
