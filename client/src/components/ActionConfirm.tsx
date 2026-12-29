import { useEffect, useId, useRef, useState } from "react";
import { useT } from "../lib/i18n";

export function ActionConfirm({
  title,
  detail,
  onCancel,
  onConfirm,
  input = false,
}: {
  title: string;
  detail: string;
  onCancel: () => void;
  onConfirm: (value: string) => void;
  input?: boolean;
}) {
  const t = useT();
  const titleId = useId();
  const ref = useRef<HTMLDialogElement>(null);
  const [value, setValue] = useState("");
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    dialog.querySelector<HTMLElement>(input ? "input" : "button")?.focus();
    return () => dialog.close();
  }, [input]);
  return (
    <dialog className="action-confirm" ref={ref} aria-labelledby={titleId} onCancel={onCancel}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onConfirm(value.trim());
        }}
      >
        <h2 id={titleId}>{title}</h2>
        <p>{detail}</p>
        {input && (
          <input
            placeholder={t("transfer.folderName")}
            maxLength={255}
            required
            value={value}
            onChange={(e) => setValue(e.target.value)}
          />
        )}
        <footer>
          <button type="button" className="secondary-btn" onClick={onCancel}>
            {t("common.cancel")}
          </button>
          <button
            type="submit"
            className={"primary-btn" + (input ? "" : " danger")}
            disabled={input && !value.trim()}
          >
            {t("common.confirm")}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
