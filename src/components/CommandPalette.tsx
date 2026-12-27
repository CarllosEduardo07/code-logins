import { Command } from "cmdk";
import { useEffect, useRef } from "react";

import { useT } from "@/i18n";
import Icon, { type IconName } from "./Icon";
import Dialog from "./ui/Dialog";

export interface PaletteCommand {
  id: string;
  group: "switch" | "go" | "action";
  icon: IconName;
  label: string;
  /** Right-aligned detail, e.g. "23% left". */
  meta?: string;
  /** Extra words that should match, e.g. the masked email of an aliased account. */
  keywords?: string[];
  run: () => void;
}

const GROUPS: PaletteCommand["group"][] = ["switch", "go", "action"];

/** Capitals and accents do not matter: "configuracoes" finds "Configurações". */
const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** Every typed word has to start a word of the command. Scattered letters would let "paste" switch accounts. */
function matches(value: string, search: string, keywords: string[] = []): number {
  const words = fold([value, ...keywords].join(" ")).split(/\s+/);
  return fold(search).trim().split(/\s+/).every((typed) => words.some((word) => word.startsWith(typed))) ? 1 : 0;
}

/**
 * ⌘K / Ctrl+K: switch accounts, move between screens and run the common
 * actions without the mouse — the audience lives on the keyboard.
 *
 * Filtering, keyboard navigation and the combobox semantics come from `cmdk`
 * (a combobox with active-descendant is the pattern most often hand-rolled
 * wrong); the modal shell is the app's native `<dialog>`. Every command is an
 * explicit choice confirmed with Enter or a click — nothing runs on open.
 *
 * Default-exported for `React.lazy`, so `cmdk` loads the first time the
 * palette opens rather than with the app.
 */
export default function CommandPalette({ open, commands, onClose }: { open: boolean; commands: PaletteCommand[]; onClose: () => void }) {
  const t = useT().app;
  const input = useRef<HTMLInputElement>(null);
  // Opening the dialog focuses its first focusable part, which is not the box you type in.
  useEffect(() => {
    if (open) input.current?.focus();
  }, [open]);

  return (
    <Dialog open={open} onClose={onClose} label={t.nav.search} className="cmd">
      <Command label={t.palette.prompt} loop filter={matches}>
        <Command.Input ref={input} placeholder={t.palette.prompt} />
        <Command.List>
          <Command.Empty>{t.palette.nothing}</Command.Empty>
          {GROUPS.map((group) => {
            const items = commands.filter((c) => c.group === group);
            if (items.length === 0) return null;
            return (
              <Command.Group key={group} heading={t.palette.groups[group]}>
                {items.map((command) => (
                  <Command.Item
                    key={command.id}
                    value={`${t.palette.groups[group]} ${command.label}`}
                    keywords={command.keywords}
                    onSelect={() => {
                      onClose();
                      command.run();
                    }}
                  >
                    <Icon name={command.icon} />
                    <span>{command.label}</span>
                    {command.meta ? <span className="meta">{command.meta}</span> : null}
                  </Command.Item>
                ))}
              </Command.Group>
            );
          })}
        </Command.List>
      </Command>
    </Dialog>
  );
}
