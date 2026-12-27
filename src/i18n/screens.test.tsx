import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import App from "@/App";
import PopoverPanel from "@/components/PopoverPanel";
import NotchPanel from "@/components/notch/NotchPanel";
import { DEFAULT_SETTINGS } from "@/lib/api";
import { mockSnapshot } from "@/lib/mock";
import { SCENARIOS } from "@/lib/notchScenarios";
import { computerSpeaks, englishIn } from "@/test/language";
import { displayName } from "@/types";
import { setLanguage } from ".";

// Everything runs on the app's sample data, on a computer set to Portuguese.
const settings = { ...DEFAULT_SETTINGS };
const { environments, activeAccountNumber } = mockSnapshot;

beforeEach(() => {
  computerSpeaks("pt-BR");
  setLanguage("system");
});

afterEach(() => {
  vi.restoreAllMocks();
  Object.assign(DEFAULT_SETTINGS, settings);
  Object.assign(mockSnapshot, { environments, activeAccountNumber });
  window.history.replaceState(null, "", "/");
  act(() => setLanguage("system"));
});

/** Names from the samples, and the ones the app does not translate. */
const names = () => [
  ...mockSnapshot.environments.flatMap((environment) => [
    environment.label,
    ...environment.accounts.flatMap((a) => [displayName(a), a.email, a.organizationName ?? ""]),
  ]),
  // The page of the Claude Console, which is in English.
  "Settings, Admin keys",
  "claude setup-token",
  // Reasons the backend gives, kept as it wrote them beside a translated message.
  "The last switch did not finish.",
  "Not running in the desktop app, so a new sign-in cannot be started.",
];

describe("the main window in Portuguese", () => {
  async function mount() {
    render(<App />);
    await screen.findByRole("button", { name: "Configurações" });
  }
  const nav = () => within(screen.getByRole("navigation", { name: "Principal" }));

  it("has no English on Home, nor in an account's details", async () => {
    await mount();
    await screen.findByRole("heading", { name: "Suas outras contas" });
    expect(englishIn(document.body, names())).toEqual([]);

    for (const account of mockSnapshot.environments[0]!.accounts) {
      const open = screen.getAllByRole("button", { name: new RegExp(`^${displayName(account)}.*, detalhes`) })[0]!;
      fireEvent.click(open);
      expect(await screen.findByRole("button", { name: "Fechar" })).toBeInTheDocument();
      expect(englishIn(document.body, names())).toEqual([]);
      fireEvent.click(screen.getByRole("button", { name: "Fechar" }));
    }
  });

  it.each(["Pastas", "Uso", "Configurações"])("has no English on %s", async (name) => {
    await mount();
    fireEvent.click(await nav().findByRole("button", { name }));
    await waitFor(() => expect(document.querySelector(".main .load, .main [aria-busy=true]")).toBeNull());
    await act(async () => {});
    expect(document.querySelector("h1, h2")).not.toBeNull();
    // Paths of folders are not words.
    expect(englishIn(document.body, names()).filter((text) => !text.startsWith("/"))).toEqual([]);
  });

  it("has no English in the palette or while adding an account", async () => {
    await mount();
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input = await screen.findByRole("combobox");
    expect(englishIn(document.body, names())).toEqual([]);

    // Typed without its accents.
    fireEvent.change(input, { target: { value: "configuracoes" } });
    expect(screen.getAllByRole("option")[0]).toHaveTextContent("Ir para Configurações");
    fireEvent.change(input, { target: { value: "adicionar uma" } });
    fireEvent.click(screen.getAllByRole("option")[0]!);

    expect(await screen.findByText("Entrar com o Claude")).toBeInTheDocument();
    expect(englishIn(document.body, names())).toEqual([]);
  });
});

describe("the widget and the small panel in Portuguese", () => {
  const all = Object.keys(SCENARIOS);

  it.each(all.flatMap((id) => (["collapsed", "peek", "expanded"] as const).map((mode) => [id, mode] as const)))(
    "has no English in the widget, scenario %s, %s",
    async (id, mode) => {
      window.history.replaceState(null, "", `/?scenario=${id}&mode=${mode}`);
      const { container } = render(<NotchPanel />);
      await act(async () => {});
      expect(container.textContent).not.toBe("");
      expect(englishIn(container, names())).toEqual([]);
    },
  );

  it.each(all)("has no English in the small panel, scenario %s", async (id) => {
    window.history.replaceState(null, "", `/?scenario=${id}`);
    const { container } = render(<PopoverPanel />);
    await act(async () => {});
    expect(container.textContent).not.toBe("");
    expect(englishIn(container, names())).toEqual([]);
  });

  it("does find English, when there is some", () => {
    const { container } = render(<p title="Your accounts">Client work, 39% left</p>);
    expect(englishIn(container, ["Client work"])).toEqual(["Client work, 39% left", "Your accounts"]);
  });
});
