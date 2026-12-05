export function cut(s: string, at: number): number {
  if (at >= s.length) return s.length;
  if (at <= 0) return 0;
  const c = s.charCodeAt(at - 1);
  return c >= 0xd800 && c <= 0xdbff ? at - 1 : at;
}

export function chunks(s: string, max: number): string[] {
  const out: string[] = [];
  for (let i = 0; i < s.length; ) {
    let end = cut(s, i + max);
    if (end <= i) end = Math.min(s.length, i + 2);
    out.push(s.slice(i, end));
    i = end;
  }
  return out;
}
