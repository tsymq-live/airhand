import assert from "node:assert/strict";
import { test } from "node:test";
import {
  findSelectedGpu,
  isMissingSelectedGpu,
  optionValueToPreference,
  preferenceToOptionValue,
  type GpuInfo,
  type GpuPreference,
  type GpuStatus,
} from "../src/lib/gpu.ts";

const sampleGpus: GpuInfo[] = [
  {
    id: "dxgi:10de:2786:0",
    name: "NVIDIA GeForce RTX 4060 Ti",
    vendor: "NVIDIA",
    backend: "Media Foundation",
    detail: "8 GB",
    hasDisplay: true,
    hasEncoder: true,
  },
  {
    id: "vaapi:pci:0000:00:02.0",
    name: "Intel Iris Xe Graphics",
    vendor: "Intel",
    backend: "VA-API",
    detail: "/dev/dri/renderD128",
    hasDisplay: false,
    hasEncoder: true,
  },
];

test("gpu preference option mapping round-trips auto, software, and multi-colon device IDs", () => {
  const cases: GpuPreference[] = [
    { mode: "auto" },
    { mode: "software" },
    { mode: "device", id: "dxgi:10de:2786:0" },
    { mode: "device", id: "vaapi:pci:0000:00:02.0" },
    { mode: "device", id: "nvenc:pci:0000:01:00.0" },
    { mode: "device", id: "vt:1000003a4" },
  ];
  for (const pref of cases) {
    const value = preferenceToOptionValue(pref);
    assert.deepEqual(optionValueToPreference(value), pref);
  }

  assert.deepEqual(optionValueToPreference("device:"), { mode: "auto" });
  assert.deepEqual(optionValueToPreference("device:   "), { mode: "auto" });
  assert.deepEqual(optionValueToPreference("unexpected"), { mode: "auto" });
});

test("gpu selection helpers detect missing and matched GPUs", () => {
  const present: GpuStatus = {
    preference: { mode: "device", id: "vaapi:pci:0000:00:02.0" },
    gpus: sampleGpus,
    envOverride: false,
  };
  assert.equal(isMissingSelectedGpu(present), false);
  assert.equal(findSelectedGpu(present)?.id, "vaapi:pci:0000:00:02.0");

  const missing: GpuStatus = {
    preference: { mode: "device", id: "dxgi:1002:744c:0" },
    gpus: sampleGpus,
    envOverride: false,
  };
  assert.equal(isMissingSelectedGpu(missing), true);
  assert.equal(findSelectedGpu(missing), null);

  const autoStatus: GpuStatus = {
    preference: { mode: "auto" },
    gpus: sampleGpus,
    envOverride: false,
  };
  assert.equal(isMissingSelectedGpu(autoStatus), false);
  assert.equal(findSelectedGpu(autoStatus), null);
});
