import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { DEFAULT_SETTINGS, IpcError, reorderAccounts } from "@/lib/api";
import { mockSnapshot } from "@/lib/mock";
import type { Snapshot } from "@/types";
import App from "./App";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  reorderAccounts: vi.fn(),
}));

/** What the backend answers with: the same accounts, in the order asked for. */
const inOrder = (order: number[]): Snapshot => ({
  ...mockSnapshot,
  environments: mockSnapshot.environments.map((e) => ({ ...e, accounts: order.map((n) => e.accounts.find((a) => a.number === n)!) })),
});
const names = () => within(screen.getByRole("list", { name: "Order of your accounts" })).getAllByRole("listitem").map((row) => row.querySelector("b")!.textContent);

async function openFromHome() {
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Order" }));
  await waitFor(() => expect(screen.getByRole("heading", { name: "Order of your accounts" })).toHaveFocus());
}

beforeEach(() => {
  vi.mocked(reorderAccounts).mockImplementation(async (order) => inOrder(order));
});

describe("the order of the accounts", () => {
  it("is in reach from Home and from search, even with auto-switch off", async () => {
    expect(DEFAULT_SETTINGS.autoSwitchEnabled).toBe(false);
    await openFromHome();
    expect(names()).toEqual(["naim", "personal", "work", "spare"]);

    // Going there is not remembered: Settings opens at its top the next time.
    fireEvent.click(screen.getByRole("button", { name: "Home" }));
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(await screen.findByRole("heading", { name: "Order of your accounts" })).not.toHaveFocus();

    fireEvent.click(screen.getByRole("button", { name: "Home" }));
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    fireEvent.click(await screen.findByRole("option", { name: /Go to Order of your accounts/ }));
    await waitFor(() => expect(screen.getByRole("heading", { name: "Order of your accounts" })).toHaveFocus());
  });

  it("saves a move, one after another", async () => {
    await openFromHome();
    const work = () => screen.getByRole("button", { name: /^work,/ });
    fireEvent.keyDown(work(), { key: "ArrowUp" });
    await act(async () => {});
    expect(reorderAccounts).toHaveBeenLastCalledWith([1, 3, 2, 4]);
    fireEvent.keyDown(work(), { key: "ArrowUp" });
    await act(async () => {});
    expect(reorderAccounts).toHaveBeenLastCalledWith([3, 1, 2, 4]);
    expect(names()).toEqual(["work", "naim", "personal", "spare"]);
  });

  it("says so and puts the list back when it could not be saved", async () => {
    vi.mocked(reorderAccounts).mockRejectedValue(new IpcError("busy", "lock held"));
    await openFromHome();
    fireEvent.keyDown(screen.getByRole("button", { name: /^work,/ }), { key: "ArrowUp" });
    expect(names()).toEqual(["naim", "work", "personal", "spare"]);
    expect(await screen.findByText(/Another app is using your accounts/)).toBeInTheDocument();
    expect(names()).toEqual(["naim", "personal", "work", "spare"]);
  });
});
