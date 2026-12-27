import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ binary: vi.fn() }));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  claudeBinaryStatus: mocks.binary,
}));

import SettingsScreen from "@/components/SettingsScreen";
import { setLanguage } from "@/i18n";
import { DEFAULT_SETTINGS } from "@/lib/api";
import { settingsProps } from "@/test/settingsProps";
import type { Settings } from "@/types";

beforeEach(() => mocks.binary.mockResolvedValue({ live: true, data: { found: false, message: "Nothing at C:/claude.exe" } }));
afterEach(() => act(() => setLanguage("system")));

function show(language: Settings["language"]) {
  const update = vi.fn().mockResolvedValue({ revision: 2, settings: DEFAULT_SETTINGS });
  const settings = { ...DEFAULT_SETTINGS, language };
  render(
    <SettingsScreen
      {...settingsProps()}
      runtime={{ snapshot: { revision: 1, settings }, settings, live: true, loading: false, error: null, update, snooze: vi.fn(), resume: vi.fn() }}
      theme="system"
      onThemeChange={vi.fn()}
      update={{ status: null, checking: false, install: { kind: "idle" }, blocked: null, available: false, check: async () => {}, startInstall: async () => {} }}
    />,
  );
  return update;
}
const choices = (name: string) => within(screen.getByRole("radiogroup", { name })).getAllByRole("radio");

describe("SettingsScreen: the language", () => {
  it("offers System, English and Portuguese, and saves the one picked", async () => {
    const update = show("system");
    expect(choices("Language").map((c) => c.textContent)).toEqual(["System", "English", "Português"]);
    expect(choices("Language")[0]).toHaveAttribute("aria-checked", "true");

    await act(async () => fireEvent.click(choices("Language")[2]!));
    expect(update).toHaveBeenCalledExactlyOnceWith({ language: "pt-BR" });
  });

  it("reads settings saved before there were languages as System", () => {
    show(undefined);
    expect(choices("Language")[0]).toHaveAttribute("aria-checked", "true");
  });

  it("redraws the open screen when the language changes", () => {
    show("system");
    act(() => setLanguage("pt-BR"));
    expect(choices("Idioma").map((c) => c.textContent)).toEqual(["Sistema", "English", "Português"]);
    expect(screen.getByRole("heading", { name: "Na sua tela" })).toBeInTheDocument();
  });

  it("asks the backend again for what it words itself", async () => {
    show("system");
    expect(await screen.findByText("Nothing at C:/claude.exe")).toBeInTheDocument();

    mocks.binary.mockResolvedValue({ live: true, data: { found: false, message: "Nada em C:/claude.exe" } });
    act(() => setLanguage("pt-BR"));

    expect(await screen.findByText("Nada em C:/claude.exe")).toBeInTheDocument();
    expect(screen.queryByText("Nothing at C:/claude.exe")).not.toBeInTheDocument();
  });
});
