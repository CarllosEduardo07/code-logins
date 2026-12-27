import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import AccountOrder from "@/components/settings/AccountOrder";
import type { Account } from "@/types";

const account = (number: number, alias: string, over: Partial<Account> = {}): Account => ({
  number,
  email: `a${number}@example.com`,
  alias,
  active: false,
  usageStatus: "ok",
  ...over,
});
const three = [account(4, "Alpha", { active: true }), account(2, "Beta"), account(7, "Gamma", { usageStatus: "disabled" })];

type Props = Parameters<typeof AccountOrder>[0];

function show(over: Partial<Props> = {}) {
  const props: Props = {
    accounts: three,
    strategy: "next-available",
    auto: true,
    locked: false,
    onReorder: vi.fn().mockResolvedValue(true),
    onFollow: vi.fn(),
    arrive: false,
    onArrived: vi.fn(),
    ...over,
  };
  const view = render(<AccountOrder {...props} />);
  return { props, again: (next: Partial<Props>) => view.rerender(<AccountOrder {...props} {...next} />) };
}

const rows = () => within(screen.getByRole("list", { name: "Order of your accounts" })).getAllByRole("listitem");
const names = () => rows().map((row) => row.querySelector("b")!.textContent);
const grip = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name},`) });

/** jsdom lays nothing out: rows of 50px, one every 60px. */
function layOut() {
  rows().forEach((row, i) => {
    row.getBoundingClientRect = () => ({ top: i * 60, bottom: i * 60 + 50, height: 50 }) as DOMRect;
  });
}
const press = (row: HTMLElement, y: number, over = {}) => fireEvent.pointerDown(row, { pointerId: 1, button: 0, isPrimary: true, clientY: y, ...over });
const drag = (row: HTMLElement, y: number) => fireEvent.pointerMove(row, { pointerId: 1, isPrimary: true, clientY: y });
const drop = (row: HTMLElement) => fireEvent.pointerUp(row, { pointerId: 1, isPrimary: true });

describe("AccountOrder", () => {
  it("numbers the accounts and marks the one in use and the paused one", () => {
    show();
    expect(rows().map((row) => row.textContent)).toEqual([
      expect.stringMatching(/1st.*Alpha.*In use now/),
      expect.stringMatching(/2nd.*Beta/),
      expect.stringMatching(/3rd.*Gamma.*Paused/),
    ]);
  });

  it("says nothing with a single account, where there is no order to choose", () => {
    show({ accounts: [three[0]!] });
    expect(screen.queryByRole("list")).not.toBeInTheDocument();
  });

  it("moves an account with the arrow keys, by slot number, and says where it went", async () => {
    const { props, again } = show();
    fireEvent.keyDown(grip("Beta"), { key: "ArrowUp" });
    expect(props.onReorder).toHaveBeenCalledExactlyOnceWith([2, 4, 7]);
    // Shown at once, before the answer.
    expect(names()).toEqual(["Beta", "Alpha", "Gamma"]);

    await act(async () => {});
    again({ accounts: [three[1]!, three[0]!, three[2]!] });
    expect(names()).toEqual(["Beta", "Alpha", "Gamma"]);
    expect(screen.getByRole("status")).toHaveTextContent("Beta is now 1st of 3");
  });

  it("keeps the focus on the account that moved", () => {
    show();
    grip("Alpha").focus();
    fireEvent.keyDown(grip("Alpha"), { key: "ArrowDown" });
    expect(names()).toEqual(["Beta", "Alpha", "Gamma"]);
    expect(grip("Alpha")).toHaveFocus();
  });

  it("does nothing past either end, or while another change is under way", () => {
    const { props, again } = show();
    fireEvent.keyDown(grip("Alpha"), { key: "ArrowUp" });
    fireEvent.keyDown(grip("Gamma"), { key: "ArrowDown" });
    again({ locked: true });
    fireEvent.keyDown(grip("Beta"), { key: "ArrowUp" });
    layOut();
    press(rows()[0]!, 25);
    drag(rows()[0]!, 145);
    drop(rows()[0]!);
    expect(props.onReorder).not.toHaveBeenCalled();
  });

  it("drags an account over several others at once", () => {
    const { props } = show();
    layOut();
    const row = rows()[0]!;
    press(row, 25);
    drag(row, 145);
    expect(props.onReorder).not.toHaveBeenCalled();
    // The numbers already say where everyone would land.
    expect(rows().map((r) => r.querySelector(".nth")!.textContent)).toEqual(["3rd", "1st", "2nd"]);
    drop(row);
    expect(props.onReorder).toHaveBeenCalledExactlyOnceWith([2, 7, 4]);
    expect(names()).toEqual(["Beta", "Gamma", "Alpha"]);
  });

  it("saves nothing for a click, a right click, or a drop back in place", () => {
    const { props } = show();
    layOut();
    const row = rows()[1]!;
    press(row, 85);
    drag(row, 87);
    drop(row);
    press(row, 85, { button: 2 });
    drag(row, 25);
    drop(row);
    press(row, 85);
    drag(row, 20);
    drag(row, 84);
    drop(row);
    expect(props.onReorder).not.toHaveBeenCalled();
  });

  it("lets go without saving on Esc, or when the drag is taken away", () => {
    const { props } = show();
    layOut();
    const row = rows()[2]!;
    press(row, 145);
    drag(row, 25);
    fireEvent.keyDown(window, { key: "Escape" });
    drop(row);
    press(row, 145);
    drag(row, 25);
    fireEvent.pointerCancel(row, { pointerId: 1 });
    expect(props.onReorder).not.toHaveBeenCalled();
    expect(names()).toEqual(["Alpha", "Beta", "Gamma"]);
  });

  it("puts the list back when the new order could not be saved", async () => {
    show({ onReorder: vi.fn().mockResolvedValue(false) });
    fireEvent.keyDown(grip("Beta"), { key: "ArrowUp" });
    expect(names()).toEqual(["Beta", "Alpha", "Gamma"]);
    await act(async () => {});
    expect(names()).toEqual(["Alpha", "Beta", "Gamma"]);
    expect(screen.getByRole("status")).toHaveTextContent("");
  });

  it("offers the rule that follows this order, and only while another one is chosen", () => {
    const { props, again } = show({ strategy: "most-headroom" });
    expect(screen.getByText("The rule chosen now, “Least used”, ignores this order.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Use my order" }));
    expect(props.onFollow).toHaveBeenCalledOnce();

    again({ strategy: "next-available" });
    expect(screen.queryByRole("button", { name: "Use my order" })).not.toBeInTheDocument();
    expect(screen.getByText(/goes to the first account here that still has something left/)).toBeInTheDocument();
    again({ strategy: "next-available", auto: false });
    expect(screen.getByText("This order counts once auto-switch is on.")).toBeInTheDocument();
  });

  it("takes the focus when opened from the shortcut", () => {
    const { props } = show({ arrive: true });
    expect(screen.getByRole("heading", { name: "Order of your accounts" })).toHaveFocus();
    expect(props.onArrived).toHaveBeenCalledOnce();
  });
});
