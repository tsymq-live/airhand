export type DeviceForm = "desktop" | "laptop" | "phone" | "tablet" | "tv" | "server";

export type OsBrand = "windows" | "apple" | "android" | "ubuntu" | "linux" | "harmony" | "none";

export interface DeviceIconSpec {
  form: DeviceForm;
  brand: OsBrand;
}

const OS_ANDROID = /android/;
const OS_HARMONY = /harmonyos|openharmony|鸿蒙/;
const OS_IOS = /ipados|iphone|ipad|\bios\b|\bios\d/;
const OS_WINDOWS = /windows|\bwin(?:10|11|7|8|xp|nt|32|64)\b/;
const OS_MACOS = /macos|mac\s*os|\bos\s*x\b|darwin/;
const OS_UBUNTU = /ubuntu/;
const OS_LINUX =
  /linux|debian|fedora|arch|centos|rhel|red\s*hat|rocky|alma|alpine|opensuse|suse|manjaro|mint|kali|pop!?_?os|gentoo|nixos|deepin|uos|kylin|elementary|zorin|raspbian|armbian|openwrt|freebsd|unix/;

const HINT_ANDROID =
  /\bandroid\b|\bpixel\b|\bredmi\b|\bxiaomi\b|\bhuawei\b|\boppo\b|\bvivo\b|\boneplus\b|\brealme\b|\bhonor\b|\bmeizu\b|\biqoo\b|galaxy\s*(?:s|a|z|note|fold|flip|tab)|小米|红米|华为|荣耀|魅族|一加/;
const HINT_HARMONY = /harmonyos|openharmony|鸿蒙/;
const HINT_APPLE = /iphone|ipad|ipados|\bios\b|macbook|\bimac\b|\bmac\s*(?:mini|studio|pro)\b|\bmacos\b/;
const HINT_WINDOWS = /\bwindows\b|\bwin(?:10|11)\b|\bsurface\b/;
const HINT_UBUNTU = /\bubuntu\b/;
const HINT_LINUX = /\blinux\b|\bdebian\b|\bfedora\b|\barchlinux\b|\bcentos\b|\bmanjaro\b|\bnixos\b|\bpve\b|\bproxmox\b|\braspberry\b/;

const TV_HINT =
  /\btv\b|television|google\s*tv|apple\s*tv|smart\s*tv|fire\s*tv|chromecast|shield|mi\s*box|智慧屏|电视|机顶盒|盒子/;
const TABLET_HINT = /ipad|ipados|\btablet\b|matepad|galaxy\s*tab|mi\s*pad|\bpad\b|\btab\b|平板/;
const SERVER_OS = /server|\bnas\b|truenas|unraid|synology|proxmox|esxi|openwrt|fnos/;
const SERVER_HINT = /\bnas\b|\bserver\b|\bsrv\b|\brack\b|\bpve\b|proxmox|synology|truenas|unraid|qnap|群晖|威联通|飞牛|节点|服务器/;
const LAPTOP_HINT =
  /macbook|laptop|notebook|thinkpad|ideapad|thinkbook|zenbook|vivobook|zephyrus|matebook|magicbook|redmibook|xiaomibook|surface\s*(?:laptop|book)|xps\s*1[34567]|elitebook|probook|spectre|envy|latitude|\bgram\b|ultrabook|笔记本|轻薄本|游戏本/;
const PHONE_HINT = /iphone|\bphone\b|\bandroid\b|\bpixel\b|手机/;

function resolveBrand(osLower: string, hintText: string): { brand: OsBrand; osIsDesktop: boolean } {
  if (OS_ANDROID.test(osLower)) return { brand: "android", osIsDesktop: false };
  if (OS_HARMONY.test(osLower)) return { brand: "harmony", osIsDesktop: false };
  if (OS_IOS.test(osLower)) return { brand: "apple", osIsDesktop: false };
  if (OS_WINDOWS.test(osLower)) return { brand: "windows", osIsDesktop: true };
  if (OS_MACOS.test(osLower)) return { brand: "apple", osIsDesktop: true };
  if (OS_UBUNTU.test(osLower)) return { brand: "ubuntu", osIsDesktop: true };
  if (OS_LINUX.test(osLower)) return { brand: "linux", osIsDesktop: true };

  if (HINT_ANDROID.test(hintText)) return { brand: "android", osIsDesktop: false };
  if (HINT_HARMONY.test(hintText)) return { brand: "harmony", osIsDesktop: false };
  if (HINT_APPLE.test(hintText)) return { brand: "apple", osIsDesktop: false };
  if (HINT_WINDOWS.test(hintText)) return { brand: "windows", osIsDesktop: false };
  if (HINT_UBUNTU.test(hintText)) return { brand: "ubuntu", osIsDesktop: false };
  if (HINT_LINUX.test(hintText)) return { brand: "linux", osIsDesktop: false };
  return { brand: "none", osIsDesktop: false };
}

function resolveForm(osLower: string, hintText: string, osIsDesktop: boolean): DeviceForm {
  if (/ipados|ipad/.test(osLower)) return "tablet";
  if (OS_ANDROID.test(osLower)) {
    if (TV_HINT.test(osLower) || TV_HINT.test(hintText)) return "tv";
    if (/tablet|\bpad\b/.test(osLower) || TABLET_HINT.test(hintText)) return "tablet";
    return "phone";
  }
  if (/\bios\b|\bios\d|iphone/.test(osLower)) {
    return hintText.includes("ipad") ? "tablet" : "phone";
  }
  if (OS_HARMONY.test(osLower)) {
    if (TABLET_HINT.test(osLower) || TABLET_HINT.test(hintText)) return "tablet";
    if (TV_HINT.test(osLower) || TV_HINT.test(hintText)) return "tv";
    return "phone";
  }
  if (SERVER_OS.test(osLower) || SERVER_HINT.test(hintText)) return "server";
  if (LAPTOP_HINT.test(hintText)) return "laptop";
  if (!osIsDesktop) {
    if (TV_HINT.test(hintText)) return "tv";
    if (TABLET_HINT.test(hintText)) return "tablet";
    if (PHONE_HINT.test(hintText)) return "phone";
  }
  return "desktop";
}

export function resolveDeviceIcon(
  os?: string | null,
  hostname?: string | null,
  name?: string | null,
): DeviceIconSpec {
  const osLower = (os ?? "").trim().toLowerCase();
  const hintText = `${hostname ?? ""} ${name ?? ""}`.toLowerCase();
  const { brand, osIsDesktop } = resolveBrand(osLower, hintText);
  const form = resolveForm(osLower, hintText, osIsDesktop);
  return { form, brand };
}
