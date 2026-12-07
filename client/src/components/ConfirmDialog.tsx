import { useEffect, useRef } from "react";
import { quit, runHostSettingsAction } from "../lib/actions";
import { useT } from "../lib/i18n";
import { store, useStore, type Confirm } from "../lib/store";
import { IconKey, IconPower, IconRefresh, IconTrash } from "./Icons";

const ICONS = {
  close: IconPower,
  newCode: IconRefresh,
  forgetPaired: IconKey,
  uninstall: IconTrash,
} as const;

function run(c: NonNullable<Confirm>) {
  switch (c.kind) {
    case "close":
      void quit();
      return;
    case "newCode":
      store.setConfirm(null);
      void runHostSettingsAction("newCode").catch((err) => console.warn("newCode failed", err));
      return;
    case "forgetPaired":
      store.setConfirm(null);
      void runHostSettingsAction("forgetPaired").catch((err) => console.warn("forgetPaired failed", err));
      return;
    case "uninstall":
      store.setConfirm(null);
      void runHostSettingsAction("uninstall").catch((err) => console.warn("uninstall failed", err));
      return;
  }
}

export function ConfirmDialog() {
  const t = useT();
  const c = useStore((s) => s.confirm);
  const appLocked = useStore((s) => s.appLocked);
  const ref = useRef<HTMLDialogElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (c && !appLocked) {
      if (!d.open) {
        d.showModal();
        cancelRef.current?.focus();
      }
    } else if (d.open) {
      d.close();
    }
  }, [c, appLocked]);

  const cancel = () => store.setConfirm(null);
  const visible = c && !appLocked ? c : null;
  const n = visible?.kind === "close" ? visible.sessions : visible?.kind === "forgetPaired" ? visible.n : 0;
  const Icon = visible ? ICONS[visible.kind] : IconPower;

  return (
    <dialog
      ref={ref}
      className="dialog"
      aria-labelledby="confirm-title"
      aria-describedby="confirm-body"
      {...({ closedby: "any" } as object)}
      onClose={() => {
        if (store.get().confirm) store.setConfirm(null);
      }}
      onPointerDown={(e) => {
        if (e.target === e.currentTarget) cancel();
      }}
      data-tauri-drag-region="false"
    >
      {visible && (
        <div className="dialog-card">
          <div className={`dialog-icon ${visible.kind === "newCode" ? "accent" : "danger"}`}>
            <Icon size={20} />
          </div>
          <h3 id="confirm-title" className="dialog-title">
            {t(`confirm.${visible.kind}.title`)}
          </h3>
          <p id="confirm-body" className="dialog-body">
            {t(`confirm.${visible.kind}.body`, { n })}
          </p>
          <div className="dialog-actions">
            <button ref={cancelRef} type="button" className="ghost-btn" autoFocus onClick={cancel}>
              {t("confirm.cancel")}
            </button>
            <button
              type="button"
              className={visible.kind === "newCode" ? "primary-btn" : "danger-btn"}
              onClick={() => run(visible)}
            >
              {t(`confirm.${visible.kind}.ok`)}
            </button>
          </div>
        </div>
      )}
    </dialog>
  );
}
