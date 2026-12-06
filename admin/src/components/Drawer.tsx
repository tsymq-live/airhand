import { useEffect, type ReactNode } from "react";
import { useI18n } from "../lib/i18n";
import { IconClose } from "./Icons";

interface DrawerProps {
  open: boolean;
  title: string;
  subtitle?: string;
  headerActions?: ReactNode;
  footer?: ReactNode;
  wide?: boolean;
  onClose: () => void;
  children: ReactNode;
}

export function Drawer({
  open,
  title,
  subtitle,
  headerActions,
  footer,
  wide,
  onClose,
  children,
}: DrawerProps) {
  const { t } = useI18n();

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      className="drawer-backdrop"
      role="presentation"
      onClick={(e) => {
        if (e.target === e.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        className={wide ? "drawer-panel drawer-panel-wide" : "drawer-panel"}
        role="dialog"
        aria-modal="true"
        aria-label={title}
      >
        <div className="drawer-head">
          <div style={{ minWidth: 0 }}>
            <h2 className="drawer-title">{title}</h2>
            {subtitle ? <div className="small muted mono">{subtitle}</div> : null}
          </div>
          <div className="drawer-head-actions">
            {headerActions}
            <button
              type="button"
              className="btn btn-secondary btn-sm btn-icon"
              onClick={onClose}
              aria-label={t.common.close}
              title={t.common.close}
            >
              <IconClose />
            </button>
          </div>
        </div>
        <div className="drawer-body">{children}</div>
        {footer ? <div className="drawer-foot">{footer}</div> : null}
      </div>
    </div>
  );
}
