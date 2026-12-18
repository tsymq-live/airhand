import { useRef, useState, useSyncExternalStore } from "react";
import { useT } from "../lib/i18n";

const key = "airhand.plus.wallpaper";
const changed = "airhand-wallpaper";
function subscribe(refresh: () => void) {
  window.addEventListener(changed, refresh);
  window.addEventListener("storage", refresh);
  return () => {
    window.removeEventListener(changed, refresh);
    window.removeEventListener("storage", refresh);
  };
}
function read() {
  try {
    const value = localStorage.getItem(key);
    return value?.startsWith("data:image/jpeg;base64,") ? value : null;
  } catch { return null; }
}
export function useWallpaper() {
  return useSyncExternalStore(subscribe, read);
}

async function encode(file: File) {
  if (file.size > 12 * 1024 * 1024 || !/^image\/(png|jpeg|webp)$/.test(file.type)) throw Error();
  const image = await createImageBitmap(file);
  try {
    const scale = Math.min(1, 1920 / Math.max(image.width, image.height));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(image.width * scale));
    canvas.height = Math.max(1, Math.round(image.height * scale));
    const ctx = canvas.getContext("2d");
    if (!ctx) throw Error();
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
    const data = canvas.toDataURL("image/jpeg", .8);
    if (!data.startsWith("data:image/jpeg;") || data.length > 2_000_000) throw Error();
    return data;
  } finally { image.close(); }
}

export function Wallpaper() {
  const t = useT();
  const current = useWallpaper();
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  async function save(file?: File) {
    setBusy(true);
    try {
      if (file) localStorage.setItem(key, await encode(file));
      else localStorage.removeItem(key);
      window.dispatchEvent(new Event(changed));
      setError(false);
    } catch { setError(true); }
    finally { setBusy(false); }
  }
  return <div className="am-row wallpaper-row">
    <span className="am-label">{t("wallpaper.title")}
      <span className="small muted block">{t("wallpaper.hint")}</span>
      {error && <span role="alert" className="small block">{t("wallpaper.error")}</span>}
    </span>
    <input hidden type="file" accept="image/png,image/jpeg,image/webp" ref={input} onChange={e => {
      const file = e.target.files?.[0];
      e.target.value = "";
      if (file) void save(file);
    }} />
    {current && <button type="button" className="chip-btn" disabled={busy} onClick={() => void save()}>{t("wallpaper.reset")}</button>}
    <button type="button" className="chip-btn accent" disabled={busy} onClick={() => input.current?.click()}>{t("wallpaper.choose")}</button>
  </div>;
}
