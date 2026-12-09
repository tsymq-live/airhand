import {
  toProblem,
  type FileError,
  type GamepadSupport,
  type Platform,
  type Problem,
  type RemoteNotice,
  type UpdateProblem,
} from "./api";
import { t } from "./i18n";
import type { Session } from "./store";

export type LocalNotice =
  | { kind: "h264Undecodable" }
  | { kind: "codecFallback"; codec: string; to: string }
  | { kind: "encoderFallback"; codec: string; to: string }
  | { kind: "noOpus" }
  | { kind: "androidNoInput" }
  | { kind: "iosViewOnly" }
  | { kind: "fileError"; name: string; error: FileError }
  | { kind: "filesUnsupported" }
  | { kind: "gamepadUnavailable"; state: GamepadSupport; platform: Platform | null; detail: string | null }
  | { kind: "unlockSucceeded" }
  | { kind: "unlockFailed" }
  | { kind: "unlockBlocked" }
  | { kind: "unlockUnsupported" };

export type RecoveredNotice = Extract<RemoteNotice, { kind: "captureRecovered" | "audioRecovered" }>;

export const RECOVERS: Record<RecoveredNotice["kind"], SessionNotice["kind"]> = {
  captureRecovered: "captureFailed",
  audioRecovered: "audioFailed",
};

export type SessionNotice = Exclude<RemoteNotice, RecoveredNotice> | LocalNotice;

export const PAIRING_PROBLEMS = new Set(["pairingRequired", "pairingFailed", "pairingUnavailable", "hostKeyChanged"]);

export function problemText(p: Problem): string {
  const { kind, ...params } = p;
  return t(`problem.${kind}` as const, params);
}

export function updateProblemText(p: UpdateProblem): string {
  const { kind, ...params } = p;
  return t(`update.problem.${kind}` as const, params);
}

export function gamepadHint(state: GamepadSupport, platform: Platform | null, detail: string | null): string {
  switch (state) {
    case "ready":
      return t("gamepad.ready");
    case "noDriver":
      return t(platform === "linux" ? "gamepad.noDriverLinux" : "gamepad.noDriverWindows");
    case "noPermission":
      return t("gamepad.noPermission");
    case "failed":
      return t("gamepad.failed", { detail: detail ?? "—" });
    case "unsupported":
      return t(platform === "mac" ? "gamepad.unsupportedMac" : "gamepad.unsupported");
  }
}

export function noticeText(n: SessionNotice): string {
  if (n.kind === "fileError") return t("notice.fileError", { name: n.name, reason: t(`fileError.${n.error}` as const) });
  if (n.kind === "gamepadUnavailable") {
    return t("notice.gamepadUnavailable", { reason: gamepadHint(n.state, n.platform, n.detail) });
  }
  const { kind, ...params } = n;
  return t(`notice.${kind}` as const, params);
}

export function sessionStateText(s: Session): string {
  switch (s.state) {
    case "live": {
      if (s.kind === "terminal") return `${t("terminal.label")} · ${s.rttMs != null ? Math.round(s.rttMs) : "—"} ms`;
      return `${Math.round(s.stats.fps)} fps · ${s.stats.rttMs != null ? Math.round(s.stats.rttMs) : "—"} ms`;
    }
    case "reconnecting":
      return t("common.reconnecting");
    case "waiting":
      return t("common.waiting");
    case "connecting":
      return t("common.connecting");
    case "closed":
      return s.closedReason ? problemText(s.closedReason) : t("common.disconnected");
  }
}

export function errorText(e: unknown): string {
  return problemText(toProblem(e));
}
