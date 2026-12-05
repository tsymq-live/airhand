export type GpuPreference =
  | { mode: "auto" }
  | { mode: "software" }
  | { mode: "device"; id: string };

export interface GpuInfo {
  id: string;
  name: string;
  vendor: string;
  backend: string;
  detail?: string | null;
  hasDisplay: boolean;
  hasEncoder: boolean;
}

export interface GpuStatus {
  preference: GpuPreference;
  gpus: GpuInfo[];
  envOverride: boolean;
}

const DEVICE_PREFIX = "device:";

/** Map a structured preference into a <select> option value without splitting colons inside device IDs. */
export function preferenceToOptionValue(pref: GpuPreference): string {
  switch (pref.mode) {
    case "auto":
      return "auto";
    case "software":
      return "software";
    case "device":
      return `${DEVICE_PREFIX}${pref.id}`;
  }
}

/** Parse a <select> option value back into a structured GpuPreference. */
export function optionValueToPreference(value: string): GpuPreference {
  if (value === "auto") return { mode: "auto" };
  if (value === "software") return { mode: "software" };
  if (value.startsWith(DEVICE_PREFIX)) {
    const id = value.slice(DEVICE_PREFIX.length);
    if (id.trim().length > 0) {
      return { mode: "device", id };
    }
  }
  return { mode: "auto" };
}

export function isMissingSelectedGpu(status: GpuStatus): boolean {
  const pref = status.preference;
  return pref.mode === "device" && !status.gpus.some((g) => g.id === pref.id);
}

export function findSelectedGpu(status: GpuStatus): GpuInfo | null {
  const pref = status.preference;
  if (pref.mode !== "device") return null;
  return status.gpus.find((g) => g.id === pref.id) ?? null;
}
