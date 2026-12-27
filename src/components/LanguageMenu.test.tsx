import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "@/App";
import LanguageMenu from "@/components/LanguageMenu";
import type { LanguageSetting } from "@/types";

function show(value: LanguageSetting = "system") {
  const onChange = vi.fn();
  render(
    <>
      <LanguageMenu value={value} disabled={false} onChange={onChange} />
      <p>elsewhere</p>
    </>,
  );
  const button = screen.getByRole("button", { name: "Language" });
  return { button, onChange };
}
const items = () => screen.getAllByRole("menuitemradio");

describe("LanguageMenu", () => {
  it("lists the languages in their own words, with the current one marked and focused", () => {
    const { button } = show("pt-BR");
    expect(button).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(button);

    expect(button).toHaveAttribute("aria-expanded", "true");
    expect(items().map((item) => item.textContent)).toEqual(["System", "English", "Português"]);
    expect(items().map((item) => item.getAttribute("aria-checked"))).toEqual(["false", "false", "true"]);
    expect(items()[2]).toHaveFocus();
  });

  it("saves a choice, closes, and gives the focus back", () => {
    const { button, onChange } = show();
    fireEvent.click(button);
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Português" }));

    expect(onChange).toHaveBeenCalledExactlyOnceWith("pt-BR");
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(button).toHaveFocus();
  });

  it("saves nothing when the current one is picked again", () => {
    const { button, onChange } = show("en");
    fireEvent.click(button);
    fireEvent.click(screen.getByRole("menuitemradio", { name: "English" }));
    expect(onChange).not.toHaveBeenCalled();
  });

  it("moves with the arrows, round the ends", () => {
    const { button } = show();
    fireEvent.click(button);
    fireEvent.keyDown(items()[0]!, { key: "ArrowUp" });
    expect(items()[2]).toHaveFocus();
    fireEvent.keyDown(items()[2]!, { key: "ArrowDown" });
    expect(items()[0]).toHaveFocus();
    fireEvent.keyDown(items()[0]!, { key: "End" });
    expect(items()[2]).toHaveFocus();
    fireEvent.keyDown(items()[2]!, { key: "Home" });
    expect(items()[0]).toHaveFocus();
  });

  it("closes on Esc, and on a press somewhere else", () => {
    const { button } = show();
    fireEvent.click(button);
    fireEvent.keyDown(items()[0]!, { key: "Escape" });
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(button).toHaveFocus();

    fireEvent.click(button);
    fireEvent.pointerDown(screen.getByText("elsewhere"));
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
  });

  it("sits in the nav bar beside Search", async () => {
    render(<App />);
    const search = await screen.findByRole("button", { name: /^Search/ });
    const language = screen.getByRole("button", { name: "Language" });
    expect(search.closest("nav, header")).toBe(language.closest("nav, header"));
  });
});
