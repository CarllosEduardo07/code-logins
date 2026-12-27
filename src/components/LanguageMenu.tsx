import { useEffect, useRef, useState, type KeyboardEvent } from "react";

import { LANGUAGE_NAMES, useT } from "@/i18n";
import type { LanguageSetting } from "@/types";
import Icon from "./Icon";

const LANGUAGES: LanguageSetting[] = ["system", "en", "pt-BR"];

/** The 文A button in the nav bar. Arrow keys move, Esc closes the menu and only the menu. */
export default function LanguageMenu({ value, disabled, onChange }: { value: LanguageSetting; disabled: boolean; onChange: (language: LanguageSetting) => void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const label = t.app.nav.language;

  useEffect(() => {
    if (!open) return;
    wrap.current?.querySelector<HTMLElement>("[aria-checked=true]")?.focus();
    const away = (event: PointerEvent) => {
      if (!wrap.current?.contains(event.target as Node)) setOpen(false);
    };
    const blur = () => setOpen(false);
    document.addEventListener("pointerdown", away);
    window.addEventListener("blur", blur);
    return () => {
      document.removeEventListener("pointerdown", away);
      window.removeEventListener("blur", blur);
    };
  }, [open]);

  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!open) return;
    if (event.key === "Escape" || event.key === "Tab") {
      if (event.key === "Escape") event.preventDefault();
      close();
      return;
    }
    const entries = Array.from(wrap.current?.querySelectorAll<HTMLElement>("[role=menuitemradio]") ?? []);
    const at = entries.indexOf(document.activeElement as HTMLElement);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: entries.length - 1 }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    entries[(to + entries.length) % entries.length]?.focus();
  };

  return (
    <div className="lang" ref={wrap} onKeyDown={onKeyDown}>
      <button
        type="button"
        className="ib"
        ref={button}
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={disabled}
        onClick={() => setOpen(!open)}
      >
        <Icon name="language" />
      </button>
      {open && (
        <div className="lang-menu" role="menu" aria-label={label}>
          {LANGUAGES.map((id) => (
            <button
              key={id}
              type="button"
              role="menuitemradio"
              aria-checked={id === value}
              // Said in its own language, whatever the app is in.
              lang={id === "system" ? undefined : id}
              tabIndex={-1}
              onClick={() => {
                close();
                if (id !== value) onChange(id);
              }}
            >
              {id === "system" ? t.settings.systemLanguage : LANGUAGE_NAMES[id]}
              {id === value && <Icon name="check" />}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
