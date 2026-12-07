import assert from "node:assert/strict";
import { test } from "node:test";
import { resolveDeviceIcon, type DeviceIconSpec } from "../src/lib/device-icon.ts";

const cases: Array<[string, string | null | undefined, string | null | undefined, string | null | undefined, DeviceIconSpec]> = [
  ["Android phone with numeric model", "Android 15", "23116PN5BC", "备用机", { form: "phone", brand: "android" }],
  ["Android phone with Mac in hostname/alias stays Android phone", "Android 15", "Mac-Phone", "Mac's Phone", { form: "phone", brand: "android" }],
  ["Android Tablet via OS string", "Android Tablet 15", "Pixel Tablet", "", { form: "tablet", brand: "android" }],
  ["Android Pad via hostname hint", "Android 14", "Xiaomi Pad 6", "", { form: "tablet", brand: "android" }],
  ["Android TV via OS string", "Android TV 14", "SHIELD", "", { form: "tv", brand: "android" }],
  ["Android TV via Chinese TV hint", "Android 14", "客厅电视", "", { form: "tv", brand: "android" }],
  ["iPhone via iOS string", "iOS 18.2", "iPhone", "主力机", { form: "phone", brand: "apple" }],
  ["iPad via iPadOS string", "iPadOS 18.2", "iPad Pro", "", { form: "tablet", brand: "apple" }],
  ["HarmonyOS phone", "HarmonyOS 4.2", "Mate 60 Pro", "", { form: "phone", brand: "harmony" }],
  ["HarmonyOS tablet", "HarmonyOS 4.2", "MatePad Pro", "", { form: "tablet", brand: "harmony" }],
  ["Windows desktop", "Windows 11 Pro 24H2", "DESKTOP-9F2A", "", { form: "desktop", brand: "windows" }],
  ["Windows laptop via ThinkPad hint", "Windows 11 Home", "ThinkPad-X1", "", { form: "laptop", brand: "windows" }],
  ["Windows desktop named Launch Pad stays desktop", "Windows 11", "Launch Pad", "", { form: "desktop", brand: "windows" }],
  ["Windows Server", "Windows Server 2022", "AD-DC01", "", { form: "server", brand: "windows" }],
  ["macOS laptop via MacBook hint", "macOS 15.2", "MacBook-Pro", "工作本", { form: "laptop", brand: "apple" }],
  ["macOS desktop Mac mini", "macOS 15.2", "Mac-mini", "", { form: "desktop", brand: "apple" }],
  ["Ubuntu workstation", "Ubuntu 24.04.1 LTS", "workstation", "", { form: "desktop", brand: "ubuntu" }],
  ["Ubuntu server via hostname", "Ubuntu 24.04.1 LTS", "prod-server-01", "", { form: "server", brand: "ubuntu" }],
  ["Debian dev-machine stays Linux, not Apple", "Debian GNU/Linux 12", "dev-machine", "", { form: "desktop", brand: "linux" }],
  ["Arch Linux ThinkPad laptop", "Arch Linux", "ThinkPad-T14", "", { form: "laptop", brand: "linux" }],
  ["Unknown OS dev-machine has no brand", "", "dev-machine", "", { form: "desktop", brand: "none" }],
  ["Unknown OS NAS hostname detects server", "", "群晖 NAS", "", { form: "server", brand: "none" }],
  ["Unknown OS and numeric code fallback", "", "", "482 913", { form: "desktop", brand: "none" }],
  ["Unknown OS with Pixel hostname detects Android phone", "", "Pixel 9", "", { form: "phone", brand: "android" }],
  ["Unknown OS with iPhone hostname detects Apple phone", "", "iPhone 16 Pro", "", { form: "phone", brand: "apple" }],
  ["Unknown OS with iPad hostname detects Apple tablet", "", "iPad Air", "", { form: "tablet", brand: "apple" }],
  ["Unknown OS with Apple TV hostname detects TV form", "", "Apple TV 4K", "", { form: "tv", brand: "none" }],
];

test("resolveDeviceIcon accurately resolves device form-factor and OS brand", () => {
  for (const [label, os, hostname, name, expected] of cases) {
    assert.deepEqual(resolveDeviceIcon(os, hostname, name), expected, label);
  }
});
