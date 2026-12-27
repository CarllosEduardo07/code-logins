import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

import { useT } from "@/i18n";
import { moveInOrder } from "@/lib/coverage";
import { isPaused } from "@/lib/limits";
import { displayName, isApiAccount, type Account, type Settings } from "@/types";
import Avatar, { colourClass } from "../Avatar";
import Icon from "../Icon";

/** A press moves this far, in px, before it is a drag and not a click. */
const DRAG_START = 4;

interface Drag {
  number: number;
  pointer: number;
  from: number;
  to: number;
  startY: number;
  dy: number;
  moving: boolean;
  /** Where every row was when the drag began. */
  rects: Array<{ top: number; bottom: number }>;
}

/** The place the dragged row would take: past every row whose middle its leading edge has crossed. */
function placeAt({ rects, from }: Drag, dy: number): number {
  const own = rects[from]!;
  let to = from;
  rects.forEach(({ top, bottom }, i) => {
    const middle = (top + bottom) / 2;
    if (i > from && own.bottom + dy > middle) to = Math.max(to, i);
    if (i < from && own.top + dy < middle) to = Math.min(to, i);
  });
  return to;
}

interface AccountOrderProps {
  accounts: Account[];
  strategy: Settings["strategy"];
  /** Auto-switch is on. */
  auto: boolean;
  /** Another change is under way: they all share one lock. */
  locked: boolean;
  /** Every slot number once, in the new order. Resolves to whether it was saved. */
  onReorder: (order: number[]) => Promise<boolean>;
  /** Choose the rule that goes by this order. */
  onFollow: () => void;
  /** Opened from the shortcut on Home, so this is what to show. */
  arrive: boolean;
  onArrived: () => void;
}

/** Which account comes 1st, 2nd, 3rd: drag a row, or use the arrow keys on its handle. */
export default function AccountOrder({ accounts, strategy, auto, locked, onReorder, onFollow, arrive, onArrived }: AccountOrderProps) {
  const { common, home, settings } = useT();
  const t = settings.order;
  const heading = useRef<HTMLHeadingElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  /** The account moved last, for the announcement. */
  const [moved, setMoved] = useState<number | null>(null);
  // The new order, until the accounts themselves come back in it.
  const [draft, setDraft] = useState<{ order: number[]; over: string } | null>(null);

  const saved = accounts.map((a) => a.number).join();
  const shown = draft?.over === saved ? draft.order.flatMap((n) => accounts.find((a) => a.number === n) ?? []) : accounts;

  // Saved, or changed somewhere else: either way the draft is old.
  useEffect(() => setDraft(null), [saved]);

  useEffect(() => {
    if (!arrive || !heading.current) return;
    heading.current.scrollIntoView({ block: "start" });
    heading.current.focus({ preventScroll: true });
    onArrived();
  }, [arrive, onArrived]);

  const dragging = drag !== null;
  useEffect(() => {
    if (!dragging) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setDrag(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dragging]);

  if (accounts.length < 2) return null;

  const save = (number: number, order: number[]) => {
    if (locked || order.join() === shown.map((a) => a.number).join()) return;
    setDraft({ order, over: saved });
    setMoved(number);
    void onReorder(order).then((ok) => {
      if (ok) return;
      setDraft(null);
      setMoved(null);
    });
  };

  const onKeyDown = (e: KeyboardEvent, number: number) => {
    const direction = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : null;
    if (direction === null) return;
    e.preventDefault();
    if (!drag) save(number, moveInOrder(shown, number, direction));
  };

  const onPointerDown = (e: PointerEvent<HTMLLIElement>, number: number, from: number) => {
    if (locked || drag || e.button !== 0 || !e.isPrimary) return;
    // Not in jsdom.
    e.currentTarget.setPointerCapture?.(e.pointerId);
    const rects = Array.from(list.current?.children ?? [], (row) => {
      const { top, bottom } = row.getBoundingClientRect();
      return { top, bottom };
    });
    setDrag({ number, pointer: e.pointerId, from, to: from, startY: e.clientY, dy: 0, moving: false, rects });
  };
  const onPointerMove = (e: PointerEvent<HTMLLIElement>) => {
    if (!drag || e.pointerId !== drag.pointer) return;
    const dy = e.clientY - drag.startY;
    if (!drag.moving && Math.abs(dy) < DRAG_START) return;
    setDrag({ ...drag, dy, moving: true, to: placeAt(drag, dy) });
  };
  const onPointerUp = (e: PointerEvent<HTMLLIElement>) => {
    if (!drag || e.pointerId !== drag.pointer) return;
    setDrag(null);
    if (!drag.moving) return;
    const order = shown.map((a) => a.number);
    order.splice(drag.from, 1);
    order.splice(drag.to, 0, drag.number);
    save(drag.number, order);
  };

  /** The place row `i` would have if the drag ended here. */
  const placeOf = (i: number): number => {
    if (!drag?.moving) return i;
    const { from, to } = drag;
    if (i === from) return to;
    if (i > from && i <= to) return i - 1;
    if (i < from && i >= to) return i + 1;
    return i;
  };
  /** How far row `i` stands from its own place while another passes it. */
  const offset = (i: number): number => {
    if (!drag?.moving) return 0;
    if (i === drag.from) return drag.dy;
    const { rects, from } = drag;
    const gap = Math.max(0, rects[1]!.top - rects[0]!.bottom);
    return (placeOf(i) - i) * (rects[from]!.bottom - rects[from]!.top + gap);
  };

  const follows = strategy === "next-available";
  const movedAt = shown.findIndex((a) => a.number === moved);

  return (
    <div className="order">
      <h3 id="account-order" ref={heading} tabIndex={-1}>
        {t.title}
      </h3>
      <p className="s m">{t.how}</p>
      <ol ref={list} aria-labelledby="account-order" className={drag?.moving ? "moving" : undefined}>
        {shown.map((account, i) => {
          const name = displayName(account);
          const y = offset(i);
          return (
            <li
              key={account.number}
              className={`${colourClass(account)}${drag?.moving && drag.number === account.number ? " held" : ""}${locked ? " locked" : ""}`}
              style={y ? { transform: `translateY(${y}px)` } : undefined}
              onPointerDown={(e) => onPointerDown(e, account.number, i)}
              onPointerMove={onPointerMove}
              onPointerUp={onPointerUp}
              onPointerCancel={() => setDrag(null)}
              onLostPointerCapture={() => setDrag(null)}
            >
              <button
                type="button"
                className="grip"
                aria-label={t.move(name, i + 1, shown.length)}
                // Not `disabled`: that would drop the focus on every save.
                aria-disabled={locked || undefined}
                onKeyDown={(e) => onKeyDown(e, account.number)}
              >
                <Icon name="grip" />
              </button>
              <span className="nth">{t.nth(placeOf(i) + 1)}</span>
              <Avatar account={account} />
              <span className="who">
                <b>{name}</b>
                {isApiAccount(account) && <span className="s m">{home.row.whenOthersEmpty}</span>}
              </span>
              {account.active ? <span className="pill">{common.inUseNow}</span> : isPaused(account) && <span className="pill">{common.paused}</span>}
            </li>
          );
        })}
      </ol>
      <div className="row">
        <p className="s m">{!follows ? t.ignored(settings.strategies[strategy].title) : auto ? t.followed : t.whenOn}</p>
        {!follows && (
          <button type="button" className={`btn${moved !== null ? " p" : ""}`} onClick={onFollow}>
            {t.follow}
          </button>
        )}
      </div>
      <span className="sr" role="status">
        {movedAt >= 0 ? t.moved(displayName(shown[movedAt]!), movedAt + 1, shown.length) : ""}
      </span>
    </div>
  );
}
