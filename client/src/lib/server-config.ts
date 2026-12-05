const BAD_HOST_CHAR = /[\s\u0000-\u001f\u007f-\u009f]/;

export function validServer(value: string): boolean {
  const s = value.trim();
  const i = s.lastIndexOf(":");
  if (i <= 0) return false;
  const host = s.slice(0, i);
  const port = s.slice(i + 1);
  if (!/^\d+$/.test(port)) return false;
  const n = Number(port);
  if (n < 1 || n > 65535) return false;
  if (BAD_HOST_CHAR.test(host)) return false;
  const bracketed = host.startsWith("[");
  return bracketed === host.endsWith("]") && (bracketed || !host.includes(":"));
}

export function normalizeFingerprint(value: string): string | null {
  if (/[^0-9a-fA-F:\s]/.test(value)) return null;
  const hex = value.replace(/[:\s]/g, "").toLowerCase();
  return hex.length === 0 || hex.length === 64 ? hex : null;
}
