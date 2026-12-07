import { readFileSync, writeFileSync } from "node:fs";

const version = process.argv[2] ?? "";
const m = /^(\d+)\.(\d+)\.(\d+)(?:-rc\.\d+)?$/.exec(version);
if (!m) {
  console.error(`expected X.Y.Z or X.Y.Z-rc.N (e.g. 0.4.0, 0.4.0-rc.1), got "${version}"`);
  process.exit(1);
}
const base = `${m[1]}.${m[2]}.${m[3]}`;
const root = new URL("../../", import.meta.url);

const targets = [
  ["client/src-tauri/tauri.conf.json", /("version"\s*:\s*")([^"]*)(")/, version],
  ["client/src-tauri/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["android/app/build.gradle.kts", /^(val appVersion\s*=\s*")([^"]*)(")/m, version],
  ["android/native/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["ios/native/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["ios/project.yml", /^(\s*MARKETING_VERSION:\s*")([^"]*)(")/m, base],
  ["ios/project.yml", /^(\s*AIRHAND_VERSION:\s*")([^"]*)(")/m, version],
  ["web/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["web/Cargo.lock", /^(name = "airhand-web"\r?\nversion = ")([^"]*)(")/m, version],
  ["crates/airhand-link/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["Cargo.lock", /^(name = "airhand-link"\r?\nversion = ")([^"]*)(")/m, version],
  ["web/Cargo.lock", /^(name = "airhand-link"\r?\nversion = ")([^"]*)(")/m, version],
  ["client/src-tauri/Cargo.lock", /^(name = "airhand-link"\r?\nversion = ")([^"]*)(")/m, version],
  ["android/native/Cargo.lock", /^(name = "airhand-link"\r?\nversion = ")([^"]*)(")/m, version],
  ["ios/native/Cargo.lock", /^(name = "airhand-link"\r?\nversion = ")([^"]*)(")/m, version],
];

for (const [file, pattern, value] of targets) {
  const url = new URL(file, root);
  const text = readFileSync(url, "utf8");
  const found = pattern.exec(text);
  if (!found) {
    console.error(`${file}: version field not found`);
    process.exit(1);
  }
  writeFileSync(url, text.replace(pattern, (_, pre, _old, post) => pre + value + post));
  console.log(`${file}: ${found[2]} -> ${value}`);
}
