import { useT } from "../lib/i18n";
import { IconAppWindow, IconFileTransfer, IconPortMapping, IconTerminal, IconWatch, IconEye, IconNetworkTree } from "./Icons";

interface Props {
  compact?: boolean;
  disabled: boolean;
  onFiles?: () => void;
  onPorts?: () => void;
  onApp?: () => void;
  onViewOnly: () => void;
  onTerminal: () => void;
  connectingApp?: boolean;
  connectingViewOnly?: boolean;
  connectingTerminal?: boolean;
}

export function DeviceActions(props: Props) {
  const t = useT();
  const actions = [
    { label: t("devices.files"), icon: IconFileTransfer, run: props.onFiles },
    { label: t("devices.watch"), icon: props.compact ? IconEye : IconWatch, run: props.onViewOnly, pending: props.connectingViewOnly },
    { label: t("connect.terminal"), icon: IconTerminal, run: props.onTerminal, pending: props.connectingTerminal },
    { label: t("devices.ports"), icon: props.compact ? IconNetworkTree : IconPortMapping, run: props.onPorts },
    ...(props.onApp ? [{ label: t("connect.application"), icon: IconAppWindow, run: props.onApp, pending: props.connectingApp }] : []),
  ];
  return (
    <div className="device-actions" role="group" aria-label={t("home.colActions")} onClick={e => e.stopPropagation()}>
      {actions.map(({ label, icon: Icon, run, pending }) => (
        <button key={label} type="button" className={run ? undefined : "reserved"}
          disabled={!run || props.disabled || pending} aria-busy={pending}
          aria-label={label} data-tooltip={run ? label : t("devices.unavailable")} onClick={run}>
          {pending ? <span className="spinner tiny" /> : <Icon />}
          <span>{label}</span>
          {!run && <span className="visually-hidden">{t("devices.unavailable")}</span>}
        </button>
      ))}
    </div>
  );
}
