import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { errorText } from "@/i18n/errors";
import { IpcError, type IpcErrorKind } from "@/lib/api";
import { computerSpeaks } from "@/test/language";
import { getLanguage, resolveLanguage, setLanguage, useT } from ".";
import { en } from "./en";
import { ptBR } from "./pt-BR";

afterEach(() => {
  vi.restoreAllMocks();
  act(() => setLanguage("system"));
});

/** Every message with its path: "home.sheet.keep" and the message itself. */
function entries(node: object, path = ""): Array<[string, unknown]> {
  return Object.entries(node).flatMap(([key, value]) => {
    const here = path ? `${path}.${key}` : key;
    return typeof value === "object" && value !== null ? entries(value, here) : [[here, value] as [string, unknown]];
  });
}

describe("the messages", () => {
  it("has the same keys in both languages, each of the same kind", () => {
    const kinds = (messages: object) => entries(messages).map(([path, value]) => `${path}: ${value === null ? "none" : typeof value}`);
    expect(kinds(ptBR)).toEqual(kinds(en));
  });

  it.each([
    ["English", en],
    ["Portuguese", ptBR],
  ])("has no empty text in %s", (_name, messages) => {
    expect(entries(messages).filter(([, value]) => typeof value === "string" && value.trim() === "")).toEqual([]);
  });

  it("counts one and many", () => {
    expect([en.common.time.days(1), en.common.time.days(3)]).toEqual(["1 day", "3 days"]);
    expect([ptBR.common.time.days(1), ptBR.common.time.days(3)]).toEqual(["1 dia", "3 dias"]);
    expect([en.folders.openIn(1), en.folders.openIn(2)]).toEqual(["Claude is open in 1 folder", "Claude is open in 2 folders"]);
    expect([ptBR.folders.openIn(1), ptBR.folders.openIn(2)]).toEqual(["O Claude está aberto em 1 pasta", "O Claude está aberto em 2 pastas"]);
    expect([ptBR.folders.missing(1), ptBR.folders.missing(2)]).toEqual([
      "1 pasta que não está mais neste computador ficou de fora.",
      "2 pastas que não estão mais neste computador ficaram de fora.",
    ]);
    expect([ptBR.usage.hitTimes(1), ptBR.usage.hitTimes(4)]).toEqual([", chegou ao limite 1 vez", ", chegou ao limite 4 vezes"]);
    expect([ptBR.app.notify.signInEnds("Casa", 0), ptBR.app.notify.signInEnds("Casa", 1), ptBR.app.notify.signInEnds("Casa", 7)]).toEqual([
      "O login de Casa expira hoje",
      "O login de Casa expira amanhã",
      "O login de Casa expira em 7 dias",
    ]);
  });

  it("puts the right little word before a time in Portuguese", () => {
    const { when } = ptBR.common.time;
    expect(when({ kind: "time", clock: "16:05", about: false })).toBe("às 16:05");
    expect(when({ kind: "time", clock: "01:05", about: false })).toBe("à 01:05");
    expect(when({ kind: "time", clock: "13:00", about: true })).toBe("por volta das 13:00");
    expect(when({ kind: "tomorrow", clock: "09:00" })).toBe("amanhã às 09:00");
    expect(when({ kind: "weekday", day: "quinta" })).toBe("na quinta");
    expect(when({ kind: "weekday", day: "sábado" })).toBe("no sábado");
    expect(when({ kind: "date", day: "26 de dez" })).toBe("em 26 de dez");
  });
});

describe("the language", () => {
  it.each([
    [["pt-BR", "en-US"], "pt-BR"],
    [["pt-PT"], "pt-BR"],
    [["pt"], "pt-BR"],
    [["en-GB", "pt-BR"], "pt-BR"],
    [["en-US"], "en"],
    [["fr-FR", "de"], "en"],
    [[], "en"],
  ])("follows a computer set to %j", (languages, expected) => {
    expect(resolveLanguage("system", languages)).toBe(expected);
  });

  it("puts the user's choice before the computer's", () => {
    expect(resolveLanguage("en", ["pt-BR"])).toBe("en");
    expect(resolveLanguage("pt-BR", ["en-US"])).toBe("pt-BR");
  });

  it.each([undefined, null, "", "fr"])("reads %j as system", (setting) => {
    expect(resolveLanguage(setting, ["pt-BR"])).toBe("pt-BR");
    expect(resolveLanguage(setting, ["en-US"])).toBe("en");
  });

  it("redraws what is on screen, and tells the page and the next visit", () => {
    function Sign() {
      return <p>{useT().common.signIn}</p>;
    }
    render(<Sign />);
    expect(screen.getByText("Sign in")).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("en");

    act(() => setLanguage("pt-BR"));

    expect(screen.getByText("Entrar")).toBeInTheDocument();
    expect(document.documentElement.lang).toBe("pt-BR");
    expect(localStorage.getItem("code-logins:language")).toBe("pt-BR");

    act(() => setLanguage("en"));
    expect(screen.getByText("Sign in")).toBeInTheDocument();
  });

  it("follows the computer while it runs, unless the user chose", () => {
    setLanguage("system");
    computerSpeaks("pt-BR");
    window.dispatchEvent(new Event("languagechange"));
    expect(getLanguage()).toBe("pt-BR");

    setLanguage("en");
    window.dispatchEvent(new Event("languagechange"));
    expect(getLanguage()).toBe("en");
  });

  it("starts in the language of the last visit", async () => {
    localStorage.setItem("code-logins:language", "pt-BR");
    vi.resetModules();
    const fresh = await import(".");
    expect(fresh.getLanguage()).toBe("pt-BR");
  });
});

describe("what went wrong", () => {
  const kinds = Object.keys(en.common.errors.byKind) as IpcErrorKind[];

  it("has words of its own for all 16 kinds", () => {
    expect(kinds).toHaveLength(16);
    setLanguage("pt-BR");
    const texts = kinds.map((kind) => errorText(new IpcError(kind, "raw words"), "Reserva"));
    expect(new Set(texts).size).toBe(16);
    expect(texts).not.toContain("Reserva");
  });

  it("keeps the backend's reason only where the kind does not say it", () => {
    setLanguage("pt-BR");
    expect(errorText(new IpcError("internal", "disk full"), "Reserva")).toBe("Algo deu errado. (disk full)");
    expect(errorText(new IpcError("busy", "lock held"), "Reserva")).toBe("Outro aplicativo está usando suas contas agora. Tente de novo daqui a pouco.");
    expect(errorText(new Error("boom"), "Reserva")).toBe("Reserva");
    expect(errorText("boom", "Reserva")).toBe("Reserva");
  });
});
