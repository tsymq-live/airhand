import { readFileSync, writeFileSync } from "node:fs";

const version = process.argv[2] ?? "";
const m = /^(\d+)\.(\d+)\.(\d+)(?:-rc\.\d+)?$/.exec(version);
if (!m) {
  console.error(`expected X.Y.Z or X.Y.Z-rc.N (e.g. 0.4.0, 0.4.0-rc.1), got "${version}"`);
  process.exit(1);
}
const base = `${m[1]}.${m[2]}.${m[3]}`;
const root = new URL("../../", import.meta.url);

const lockPkg = (file, pkg) => [
  file,
  new RegExp(`^(name = "${pkg}"\\r?\\nversion = ")([^"]*)(")`, "m"),
  version,
];

const npmLockPkg = (file, pkg) => [
  [file, new RegExp(`^(\\{\\r?\\n\\s*"name"\\s*:\\s*"${pkg}",\\r?\\n\\s*"version"\\s*:\\s*")([^"]*)(")`), version],
  [file, new RegExp(`^(\\s*""\\s*:\\s*\\{\\r?\\n\\s*"name"\\s*:\\s*"${pkg}",\\r?\\n\\s*"version"\\s*:\\s*")([^"]*)(")`, "m"), version],
];

const targets = [
  ["Cargo.toml", /^(\[workspace\.package\]\r?\nversion\s*=\s*")([^"]*)(")/m, version],
  ["crates/airhand-proto/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["crates/airhand-link/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["crates/airhand-mobile/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["client/package.json", /^(\s*"version"\s*:\s*")([^"]*)(")/m, version],
  ...npmLockPkg("client/package-lock.json", "airhand-client"),
  ["admin/package.json", /^(\s*"version"\s*:\s*")([^"]*)(")/m, version],
  ...npmLockPkg("admin/package-lock.json", "airhand-admin"),
  ["client/src-tauri/tauri.conf.json", /("version"\s*:\s*")([^"]*)(")/, version],
  ["client/src-tauri/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["android/app/build.gradle.kts", /^(val appVersion\s*=\s*")([^"]*)(")/m, version],
  ["android/native/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["ios/native/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  ["ios/project.yml", /^(\s*MARKETING_VERSION:\s*")([^"]*)(")/m, base],
  ["ios/project.yml", /^(\s*AIRHAND_VERSION:\s*")([^"]*)(")/m, version],
  ["web/Cargo.toml", /^(version\s*=\s*")([^"]*)(")/m, version],
  lockPkg("Cargo.lock", "airhand-proto"),
  lockPkg("Cargo.lock", "airhand-link"),
  lockPkg("Cargo.lock", "airhand-mobile"),
  lockPkg("Cargo.lock", "airhand-server"),
  lockPkg("web/Cargo.lock", "airhand-proto"),
  lockPkg("web/Cargo.lock", "airhand-link"),
  lockPkg("web/Cargo.lock", "airhand-web"),
  lockPkg("client/src-tauri/Cargo.lock", "airhand-proto"),
  lockPkg("client/src-tauri/Cargo.lock", "airhand-link"),
  lockPkg("client/src-tauri/Cargo.lock", "airhand-plus"),
  lockPkg("android/native/Cargo.lock", "airhand-proto"),
  lockPkg("android/native/Cargo.lock", "airhand-link"),
  lockPkg("android/native/Cargo.lock", "airhand-mobile"),
  lockPkg("android/native/Cargo.lock", "airhand-android"),
  lockPkg("ios/native/Cargo.lock", "airhand-proto"),
  lockPkg("ios/native/Cargo.lock", "airhand-link"),
  lockPkg("ios/native/Cargo.lock", "airhand-mobile"),
  lockPkg("ios/native/Cargo.lock", "airhand-ios"),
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
